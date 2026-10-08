//! `nekotui warp …` — the emergency channel from a shell (handbook §5 W-4, §13.5).
//!
//! # What this is for
//!
//! The TUI's `w`/`W` controls are the ordinary way to use WARP, and this module is the two callers the
//! handbook names: a script that must be able to ask *is the emergency channel available, and if not
//! why*, and a developer on a machine where a `w` press is not available.
//!
//! # Two sessions, and why the difference is stated rather than hidden
//!
//! * **A remote daemon is running** (`nekotuid`, discovered the same way the TUI discovers it). Then
//!   every command is an HTTP call to the process that actually owns the sidecar, which is the only
//!   process whose snapshot means anything.
//! * **No daemon is running.** Then this CLI builds a [`WarpService`] over the database and the account
//!   file with **no coordinator** (`runtime: None`). That is enough for `status`, `setup`, `test`,
//!   `doctor` and `forget` — none of them needs a Primary to move — but it is *not* enough for
//!   `up`, `down` and `toggle`: the sidecar belongs to the runtime owner (§7.4), and a sidecar this
//!   command started would die when the command exited. Those three therefore refuse, and say where
//!   the sidecar actually lives, rather than starting something transient.
//!
//! # Secrets
//!
//! Nothing here prints an account field. `WarpSnapshot` and `WarpDoctor` cannot hold one (rule §22.11),
//! so the `--json` output is safe by construction; `setup` prints the device id, which is public.

use anyhow::Result;
use clap::Subcommand;
use neko_api::Client;
use neko_control::warp::WarpEngineContext;
use neko_control::{WarpEngineHandle, WarpService};
use neko_domain::ports;
use neko_domain::warp::WarpTunnelKind;
use neko_platform::{AppConfig, AppPaths};
use neko_runtime::XrayResolver;
use neko_runtime::warp::account::AccountStore;
use neko_runtime::warp::resolver::UsqueResolver;
use neko_store::DbHandle;
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// The emergency channel, from a shell.
#[derive(Debug, Subcommand)]
pub(crate) enum WarpAction {
    /// Report the phase, the variant, the port and whether the Primary is held. Changes nothing.
    Status {
        /// Print the snapshot as JSON instead of `key: value` lines.
        #[arg(long)]
        json: bool,
    },
    /// Register a device and write `account.json`.
    ///
    /// Requires `--accept-tos`: the terms are accepted explicitly, never by default (§11.4).
    Setup {
        /// Accept Cloudflare's terms. Required — the command refuses without it.
        #[arg(long)]
        accept_tos: bool,
        /// Send the registration through this proxy (`socks5://…`, `socks5h://…`, `http://…`). The
        /// one coupling between WARP and the raw tier (handbook W8): when Cloudflare's API host is
        /// blocked, a zapret exit is an ordinary loopback SOCKS listener.
        #[arg(long, value_name = "URL")]
        via: Option<String>,
    },
    /// Bring one node's tunnel up and make it the Primary. **Needs a running runtime owner**
    /// (`nekotuid`).
    Up {
        /// Force one transport (`h3` or `h2`) instead of the ordered walk.
        #[arg(long)]
        variant: Option<String>,
        /// The profile to start. Omit for the active one (`ADR-0112`).
        #[arg(long, value_name = "ID")]
        profile: Option<String>,
    },
    /// Take every sidecar down, returning the previous Primary first. **Needs a running runtime
    /// owner.**
    Down,
    /// The `w` key: `Up` if the phase is not `Up`, `Down` otherwise. **Needs a running runtime owner.**
    Toggle,
    /// Probe every variant and print the per-variant table. Works with or without a runtime.
    Test {
        /// Print the reports as JSON.
        #[arg(long)]
        json: bool,
        /// The profile to sweep. Omit for the active one (`ADR-0112`).
        #[arg(long, value_name = "ID")]
        profile: Option<String>,
    },
    /// Bring a profile's `servers` row to its contract, so the node appears in the WARP group
    /// (`ADR-0112`). Idempotent, and it starts nothing.
    Ensure {
        /// The profile to ensure. Omit for the active one, or pass `--all` for every profile.
        #[arg(long, value_name = "ID")]
        profile: Option<String>,
        /// Ensure every profile's row.
        #[arg(long)]
        all: bool,
        /// Print the answer as JSON.
        #[arg(long)]
        json: bool,
    },
    /// The one line §15.3 asks for: available, or unavailable and why.
    Doctor {
        #[arg(long)]
        json: bool,
    },
    /// Delete the account. Does nothing to a Primary that could not be restored (§11.2).
    Forget {
        /// Skip the confirmation prompt.
        #[arg(long)]
        yes: bool,
    },
    /// Manage the profile catalogue (`ADR-0100`). Always local: it reads and writes the shared
    /// catalogue, and no coordinator is needed to add or list a profile.
    Profile {
        #[command(subcommand)]
        action: WarpProfileAction,
    },
}

/// The transport a generated profile is registered as.
#[derive(Debug, Clone, Copy, PartialEq, Eq, clap::ValueEnum)]
pub(crate) enum TransportArg {
    /// WireGuard through the bundled Xray engine, with the decoy recipe (`ADR-0101`, `ADR-0102`).
    Wireguard,
    /// MASQUE through `usque`.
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

/// `nekotui warp profile …` (`ADR-0100`).
#[derive(Debug, Subcommand)]
pub(crate) enum WarpProfileAction {
    /// Register a new device and add it to the catalogue.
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
    /// Import a `wg-quick`/AmneziaWG `.conf`.
    Import {
        /// The file to import. Private keys are never printed.
        path: PathBuf,
    },
    /// List the catalogue, oldest first.
    List {
        /// Print the profiles as JSON.
        #[arg(long)]
        json: bool,
    },
    /// Choose the profile `up` will start.
    Use {
        /// The profile id from `profile list`.
        id: String,
    },
    /// Remove a profile and its secrets file.
    Remove {
        /// The profile id from `profile list`.
        id: String,
        /// Skip the confirmation prompt.
        #[arg(long)]
        yes: bool,
    },
    /// Probe the active profile's variants.
    Test {
        /// The profile id; must be the active one. Omit to test whatever is active.
        id: Option<String>,
        /// Print the reports as JSON.
        #[arg(long)]
        json: bool,
    },
}

/// Dispatch one `nekotui warp …`.
pub(crate) async fn run(
    paths: &AppPaths,
    cfg: AppConfig,
    root: PathBuf,
    action: WarpAction,
) -> Result<()> {
    // The catalogue is a local operation: it reads and writes the database and the secrets files that
    // every process shares, and it needs no coordinator to add, list or choose a profile. Running it
    // through the daemon would also need an HTTP surface that does not exist yet (`ADR-0100`), so it
    // is routed locally before the daemon is even consulted.
    if matches!(action, WarpAction::Profile { .. }) {
        return run_local(paths, cfg, &root, action).await;
    }
    // A daemon is preferred for **every** other command: it is the process whose snapshot describes the
    // machine. It is only required for the three that move the Primary.
    let remote = super::try_remote(paths).await?;
    if let Some(remote) = remote {
        return run_remote(Client::Remote(remote), action).await;
    }
    run_local(paths, cfg, &root, action).await
}

/// The remote path: every command is an API call to the owner.
async fn run_remote(client: Client, action: WarpAction) -> Result<()> {
    match action {
        WarpAction::Status { json } => print_snapshot(&client.warp_status().await?, json),
        WarpAction::Setup { accept_tos, via } => {
            require_tos(accept_tos)?;
            let setup = client
                .warp_setup(via.as_deref())
                .await
                .map_err(anyhow::Error::msg)?;
            print_setup(&setup.device_id, &setup.account_file, setup.via.as_deref());
            Ok(())
        }
        WarpAction::Up { .. }
        | WarpAction::Down
        | WarpAction::Toggle
        | WarpAction::Test { .. }
        | WarpAction::Ensure { .. }
        | WarpAction::Doctor { .. }
        | WarpAction::Forget { .. } => anyhow::bail!(
            "this operation was removed by `ADR-0117` (iteration 39): WARP nodes are ordinary \
             server rows now - connect, test and delete them with the ordinary server commands, \
             and acquire new ones with `warp profile add`."
        ),
        // Routed local in `run`; this arm exists so the match stays exhaustive and a future caller
        // that reached here would be told rather than silently doing nothing.
        WarpAction::Profile { .. } => anyhow::bail!(
            "`warp profile` runs locally; run it from a process that opens the catalogue directly"
        ),
    }
}

/// The local path: a service over the database and the account file, with no coordinator.
async fn run_local(
    paths: &AppPaths,
    cfg: AppConfig,
    root: &Path,
    action: WarpAction,
) -> Result<()> {
    // The three that move the Primary need a runtime owner, and this process is not one that can keep
    // a sidecar alive past its own exit (§7.4).
    match action {
        WarpAction::Up { .. } | WarpAction::Down | WarpAction::Toggle => {
            anyhow::bail!(
                "this command needs a running runtime owner: start `nekotuid`, or use the TUI's `w` \
                 key. The WARP sidecar belongs to the process that owns the runtime (§7.4), and a \
                 sidecar started here would stop as soon as this command exits."
            );
        }
        _ => {}
    }

    let (service, handle) = local_service(paths, &cfg, root)?;
    // Wait for the actor's first composed snapshot. A freshly spawned actor seeds `watch` with a
    // file-only snapshot (`generation 0`, `tos_accepted: false`) and composes the database facts on
    // its first tick, so a short-lived command that read immediately would report the state row's
    // `tos_accepted` as false. In the daemon and the TUI the actor lives long enough that this is
    // invisible; a one-shot CLI is exactly the caller that has to ask.
    let first = handle.subscribe();
    for _ in 0..40 {
        if first.borrow().generation > 0 {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(25)).await;
    }
    match action {
        WarpAction::Status { json } => print_snapshot(&service.status(), json),
        WarpAction::Setup { accept_tos, via } => {
            require_tos(accept_tos)?;
            let setup = service
                .setup(via.as_deref())
                .await
                .map_err(anyhow::Error::msg)?;
            print_setup(&setup.device_id, &setup.account_file, setup.via.as_deref());
            Ok(())
        }
        WarpAction::Test { .. }
        | WarpAction::Ensure { .. }
        | WarpAction::Doctor { .. }
        | WarpAction::Forget { .. }
        | WarpAction::Profile { .. }
        | WarpAction::Up { .. }
        | WarpAction::Down
        | WarpAction::Toggle => anyhow::bail!(
            "this operation was removed by `ADR-0117` (iteration 39): WARP nodes are ordinary \
             server rows now - connect, test and delete them with the ordinary server commands, \
             and acquire new ones with `warp profile add`."
        ),
    }
}

/// A `WarpService` over the database and the account file, with no coordinator.
///
/// The actor is spawned with `runtime: None`, which is exactly the "client with no coordinator" case
/// `WarpEngineContext` documents: the snapshot still reads `Absent`/`Idle`/`Failed` from the **file**
/// (§8.3), and `setup`/`test`/`doctor` still work, because none of them needs the coordinator.
fn local_service(
    paths: &AppPaths,
    cfg: &AppConfig,
    root: &Path,
) -> Result<(WarpService, WarpEngineHandle)> {
    let db = DbHandle::open(paths.db_file()).map_err(anyhow::Error::msg)?;
    let resolver = UsqueResolver {
        install_root: root.to_path_buf(),
        release_mode: false,
    };
    let port = ports::warp_port(cfg.socks_port);
    let handle = WarpEngineHandle::spawn(WarpEngineContext {
        paths: paths.clone(),
        db: db.clone(),
        runtime: None,
        accounts: AccountStore::new(paths.warp_account_file()),
        profiles: neko_runtime::warp::ProfileStore::new(paths.warp_profiles_dir()),
        resolver: resolver.clone(),
        xray: XrayResolver {
            install_root: root.to_path_buf(),
            release_mode: false,
        },
        cfg: cfg.clone(),
        port,
    });
    let service = WarpService::new(
        paths.clone(),
        db,
        Arc::new(handle.clone()),
        Some(handle.clone()),
        cfg,
    );
    Ok((service, handle))
}

/// The WARP line for `nekotui doctor` (handbook §15.3): "available", or unavailable and the first
/// reason. A coordinator-free read, so it answers while the TUI is running.
pub(crate) async fn doctor_line(paths: &AppPaths, cfg: &AppConfig, root: &Path) -> String {
    match local_service(paths, cfg, root) {
        Ok((service, _handle)) => service.doctor().await.summary,
        Err(error) => format!("WARP недоступен: {error}"),
    }
}

fn require_tos(accept_tos: bool) -> Result<()> {
    if !accept_tos {
        anyhow::bail!(
            "`warp setup` requires --accept-tos: Cloudflare's terms are accepted explicitly, never by \
             default (handbook §11.4)"
        );
    }
    Ok(())
}

fn print_setup(device_id: &str, account_file: &str, via: Option<&str>) {
    println!("warp — registered");
    println!("  device:      {device_id}");
    println!("  account:     {account_file}");
    if let Some(via) = via {
        println!("  via:         {via}");
    }
    println!();
    println!(
        "the account file holds the private key and is written 0600 on unix; it is not in the"
    );
    println!(
        "database, a backup or an export. Start the tunnel with the TUI's `w` key (`nekotui warp up`)."
    );
}

fn print_snapshot(snapshot: &neko_domain::warp::WarpSnapshot, json: bool) -> Result<()> {
    if json {
        println!("{}", serde_json::to_string_pretty(snapshot)?);
        return Ok(());
    }
    println!("warp");
    println!("  phase:       {:?}", snapshot.phase);
    println!("  registered:  {}", snapshot.registered);
    println!(
        "  tos:         {}",
        if snapshot.tos_accepted {
            "accepted"
        } else {
            "not accepted"
        }
    );
    println!(
        "  engine:      {}",
        if snapshot.engine_available {
            "available"
        } else {
            "unavailable"
        }
    );
    println!("  port:        {}", snapshot.port);
    if let Some(variant) = &snapshot.variant {
        println!("  variant:     {variant}");
    }
    println!(
        "  primary:     {}",
        if snapshot.primary_held {
            "held by WARP"
        } else {
            "not WARP"
        }
    );
    match &snapshot.last_probe {
        Some(probe) => println!(
            "  last probe:  {:?}{}",
            probe.verdict,
            probe
                .latency_ms
                .map_or_else(String::new, |ms| format!(" ({ms} ms)"))
        ),
        None => println!("  last probe:  none"),
    }
    if let Some(incident) = &snapshot.incident {
        println!("  incident:    {:?} — {}", incident.code, incident.message);
        for probe in &incident.per_variant {
            println!(
                "    {} {:?}{}",
                probe.variant,
                probe.verdict,
                probe
                    .detail
                    .as_deref()
                    .map_or_else(String::new, |d| format!(" — {d}"))
            );
        }
    }
    Ok(())
}
