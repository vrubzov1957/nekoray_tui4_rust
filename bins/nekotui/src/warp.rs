//! `nekotui warp …` — the acquire surface from a shell (`ADR-0117`).
//!
//! # What this is for
//!
//! The TUI's `a` modal is the ordinary way to acquire a WARP node, and this module is the two
//! callers a shell needs: a script that must be able to ask *what can this machine acquire, and what
//! has it already acquired*, and a developer on a machine where a keypress is not available.
//!
//! # What is deliberately not here any more
//!
//! There were nine subcommands. `up`, `down`, `toggle`, `test`, `doctor`, `ensure`, `profile use`
//! and `profile remove` are gone with the subsystem they drove: a WARP node is an ordinary `servers`
//! row, so connecting it, testing it and deleting it are `nekotui`'s ordinary commands — and a
//! second spelling of each was the thing `ADR-0117` removed. What is left is what only WARP can do:
//! **acquire** a node, **forget** the material, and **report**.
//!
//! # Two sessions, and why the difference is stated rather than hidden
//!
//! * **A daemon is running** (`nekotuid`, discovered the same way the TUI discovers it). Every
//!   command is an HTTP call to the process that owns the database the node will land in.
//! * **No daemon is running.** Then this CLI opens the database itself. That is enough for all five
//!   commands, because none of them starts a sidecar: acquiring writes a row, and a row is written
//!   by whoever holds the database.
//!
//! # Secrets
//!
//! Nothing here prints a credential. The status is four public facts, and the acquire replies name a
//! device id and a row id — the credentials the acquire produced live inside the row's `spec_json`
//! and never reach a terminal (rule §22.11).

use anyhow::Result;
use clap::Subcommand;
use neko_api::Client;
use neko_control::WarpAcquire;
use neko_domain::WarpTunnelKind;
use neko_platform::{AppConfig, AppPaths};
use neko_runtime::XrayResolver;
#[allow(deprecated)]
use neko_runtime::warp::resolver::UsqueResolver;
use neko_store::DbHandle;
use std::path::{Path, PathBuf};

/// The acquire surface, from a shell.
#[derive(Debug, Subcommand)]
pub(crate) enum WarpAction {
    /// Report what this machine can acquire, and how many nodes it already has. Changes nothing.
    Status {
        /// Print the status as JSON instead of `key: value` lines.
        #[arg(long)]
        json: bool,
    },
    /// Register a MASQUE device and write it as an ordinary node.
    ///
    /// Requires `--accept-tos`: the terms are accepted explicitly, never by default (§11.4).
    Setup {
        /// Accept Cloudflare's terms. Required — the command refuses without it.
        #[arg(long)]
        accept_tos: bool,
        /// Send the registration through this proxy (`socks5://…`, `socks5h://…`, `http://…`).
        #[arg(long, value_name = "URL")]
        via: Option<String>,
    },
    /// Register a device of the chosen transport and write it as an ordinary node (`ADR-0101`).
    Add {
        /// The transport to register. `wireguard` is the measured, decoy-carrying path.
        #[arg(long, value_enum, default_value = "wireguard")]
        transport: TransportArg,
        /// Accept Cloudflare's terms. Required, exactly as for `warp setup`.
        #[arg(long)]
        accept_tos: bool,
        /// Register through this proxy (`socks5://…`, `socks5h://…`, `http://…`).
        #[arg(long, value_name = "URL")]
        via: Option<String>,
    },
    /// Import a `wg-quick`/AmneziaWG `.conf` as an ordinary node.
    Import {
        /// The file to import. Private keys are never printed.
        path: PathBuf,
    },
    /// Delete the WARP group, its nodes and the previous model's secret files.
    Forget {
        /// Skip the confirmation prompt.
        #[arg(long)]
        yes: bool,
    },
}

/// The transport a generated node is registered as.
#[derive(Debug, Clone, Copy, PartialEq, Eq, clap::ValueEnum)]
pub(crate) enum TransportArg {
    /// WireGuard through the bundled Xray engine, with the decoy recipe (`ADR-0101`, `ADR-0102`).
    Wireguard,
    /// MASQUE through the Xray sidecar (`ADR-0203`).
    Masque,
}

impl From<TransportArg> for WarpTunnelKind {
    fn from(value: TransportArg) -> Self {
        match value {
            TransportArg::Wireguard => Self::WireGuard,
            TransportArg::Masque => Self::Masque,
        }
    }
}

/// Dispatch one `nekotui warp …`.
pub(crate) async fn run(
    paths: &AppPaths,
    cfg: AppConfig,
    root: PathBuf,
    action: WarpAction,
) -> Result<()> {
    // A daemon is preferred: it is the process whose database the node will land in, and a row
    // written by a short-lived CLI into the same file would be invisible to it until it re-read.
    let remote = super::try_remote(paths).await?;
    if let Some(remote) = remote {
        return run_remote(Client::Remote(remote), action).await;
    }
    run_local(paths, cfg, &root, action).await
}

/// The remote path: every command is an API call to the owner.
async fn run_remote(client: Client, action: WarpAction) -> Result<()> {
    match action {
        WarpAction::Status { json } => print_status(&client.warp_status().await?, json),
        WarpAction::Setup { accept_tos, via } => {
            require_tos(accept_tos)?;
            let setup = client
                .warp_setup(via.as_deref())
                .await
                .map_err(anyhow::Error::msg)?;
            print_setup(&setup.device_id, &setup.node_id, setup.via.as_deref());
            Ok(())
        }
        WarpAction::Add {
            transport,
            accept_tos,
            via,
        } => {
            require_tos(accept_tos)?;
            let added = client
                .warp_profile_add_generated(transport.into(), via.as_deref(), true)
                .await
                .map_err(anyhow::Error::msg)?;
            print_added(&added.name, &added.id);
            Ok(())
        }
        WarpAction::Import { path } => {
            let added = client
                .warp_profile_add_import(&path.to_string_lossy())
                .await
                .map_err(anyhow::Error::msg)?;
            print_added(&added.name, &added.id);
            Ok(())
        }
        WarpAction::Forget { .. } => {
            let removed = client.warp_forget().await.map_err(anyhow::Error::msg)?;
            print_forgotten(removed);
            Ok(())
        }
    }
}

/// The local path: the acquire surface over the database, with no daemon.
async fn run_local(
    paths: &AppPaths,
    cfg: AppConfig,
    root: &Path,
    action: WarpAction,
) -> Result<()> {
    let acquire = local_acquire(paths, &cfg, root)?;
    match action {
        WarpAction::Status { json } => {
            let status = acquire.status().await.map_err(anyhow::Error::msg)?;
            print_status(&status, json)
        }
        WarpAction::Setup { accept_tos, via } => {
            require_tos(accept_tos)?;
            let setup = acquire
                .setup(via.as_deref())
                .await
                .map_err(anyhow::Error::msg)?;
            print_setup(&setup.device_id, &setup.node_id, setup.via.as_deref());
            Ok(())
        }
        WarpAction::Add {
            transport,
            accept_tos,
            via,
        } => {
            require_tos(accept_tos)?;
            let added = acquire
                .add_generated(transport.into(), via.as_deref())
                .await
                .map_err(anyhow::Error::msg)?;
            print_added(&added.name, &added.id);
            Ok(())
        }
        WarpAction::Import { path } => {
            let added = acquire
                .add_import(&path)
                .await
                .map_err(anyhow::Error::msg)?;
            print_added(&added.name, &added.id);
            Ok(())
        }
        WarpAction::Forget { .. } => {
            let removed = acquire.forget().await.map_err(anyhow::Error::msg)?;
            print_forgotten(removed);
            Ok(())
        }
    }
}

/// The acquire surface over the database, with no coordinator.
///
/// Both resolvers are pointed at the installation root so the status can answer "is the engine
/// installed" — the one question this path asks of them, and one it answers without starting
/// anything.
#[allow(deprecated)]
fn local_acquire(paths: &AppPaths, cfg: &AppConfig, root: &Path) -> Result<WarpAcquire> {
    let db = DbHandle::open(paths.db_file()).map_err(anyhow::Error::msg)?;
    Ok(WarpAcquire::new(
        paths.clone(),
        db,
        UsqueResolver {
            install_root: root.to_path_buf(),
            release_mode: false,
        },
        XrayResolver {
            install_root: root.to_path_buf(),
            release_mode: false,
        },
        cfg.clone(),
    ))
}

/// The WARP line for `nekotui doctor` (`ADR-0117`): what the machine can acquire, and what it has.
///
/// A coordinator-free read, so it answers while the TUI is running.
pub(crate) async fn doctor_line(paths: &AppPaths, cfg: &AppConfig, root: &Path) -> String {
    let Ok(acquire) = local_acquire(paths, cfg, root) else {
        return "WARP: cannot open the catalogue".to_owned();
    };
    let Ok(status) = acquire.status().await else {
        return "WARP: cannot read the catalogue".to_owned();
    };
    let engines = match (status.wireguard_engine, status.masque_engine) {
        (true, true) if status.masque_engine_kind == "xray" => "xray (both transports)".to_owned(),
        (true, true) => "xray + legacy usque for MASQUE".to_owned(),
        (true, false) => {
            "xray, but the configured MASQUE engine is missing (usque is optional)".to_owned()
        }
        (false, true) => "usque only (xray is required for WireGuard)".to_owned(),
        (false, false) => "none installed".to_owned(),
    };
    format!(
        "{} node(s) in the WARP group · engines: {engines} · `a` in the group acquires another",
        status.nodes
    )
}

fn require_tos(accept_tos: bool) -> Result<()> {
    if !accept_tos {
        anyhow::bail!(
            "`warp setup`/`warp add` requires --accept-tos: Cloudflare's terms are accepted \
             explicitly, never by default (handbook §11.4)"
        );
    }
    Ok(())
}

fn print_setup(device_id: &str, node_id: &str, via: Option<&str>) {
    println!("warp — registered");
    println!("  device:      {device_id}");
    println!("  node:        {node_id}");
    if let Some(via) = via {
        println!("  via:         {via}");
    }
    println!();
    println!("the node is an ordinary server row; its credentials live inside it and are in");
    println!(
        "every ordinary config backup. Connect it with `Enter` in the group, or `nekotui run`."
    );
}

fn print_added(name: &str, node_id: &str) {
    println!("warp — added");
    println!("  name:        {name}");
    println!("  node:        {node_id}");
    println!();
    println!(
        "the node is in the WARP group; `nekotui` connects, tests and deletes it like any other."
    );
}

fn print_forgotten(removed: usize) {
    println!("warp — forgotten");
    println!("  nodes:       {removed}");
    println!();
    println!("the group, its nodes and the previous model's secret files are gone.");
}

fn print_status(status: &neko_control::WarpStatus, json: bool) -> Result<()> {
    if json {
        println!("{}", serde_json::to_string_pretty(status)?);
        return Ok(());
    }
    println!("warp");
    println!("  nodes:       {}", status.nodes);
    println!(
        "  group:       {}",
        status
            .group_id
            .map_or_else(|| "not created yet".to_owned(), |id| id.to_string())
    );
    println!(
        "  xray:        {}",
        if status.wireguard_engine {
            "available"
        } else {
            "not installed"
        }
    );
    println!(
        "  masque:      {} ({})",
        if status.masque_engine {
            "available"
        } else {
            "not installed"
        },
        status.masque_engine_kind
    );
    println!(
        "  masque SNI:  {} (from {})",
        status.masque_sni, status.masque_sni_source
    );
    if let Some(warning) = &status.masque_sni_warning {
        println!("  warning:     {warning}");
    }
    Ok(())
}
