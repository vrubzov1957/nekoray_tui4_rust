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
use neko_api::wire::WarpEnsureResponse;
use neko_control::warp::{PrimarySwitch, WarpEngineContext};
use neko_control::{WarpDoctor, WarpEngineHandle, WarpService};
use neko_domain::warp::{WarpProfileSummary, WarpTunnelKind};
use neko_domain::{PublicError, ServerId, ports};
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
        WarpAction::Up { variant, profile } => {
            let snapshot = client
                .warp_up(profile.as_deref(), variant.as_deref())
                .await
                .map_err(anyhow::Error::msg)?;
            print_snapshot(&snapshot, false)
        }
        WarpAction::Down => print_snapshot(&client.warp_down().await?, false),
        WarpAction::Toggle => print_snapshot(&client.warp_toggle().await?, false),
        WarpAction::Test { json, profile } => {
            print_reports(&client.warp_test(profile.as_deref()).await?, json)
        }
        WarpAction::Ensure { profile, all, json } => {
            let ensured = client
                .warp_ensure(profile.as_deref(), all)
                .await
                .map_err(anyhow::Error::msg)?;
            print_ensured(&ensured, json)
        }
        WarpAction::Doctor { json } => print_doctor(&client.warp_doctor().await?, json),
        WarpAction::Forget { yes } => {
            confirm_forget(yes)?;
            print_forget(&client.warp_forget().await?, false)
        }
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
        WarpAction::Test { json, profile } => print_reports(
            &service
                .test(profile.as_deref())
                .await
                .map_err(anyhow::Error::msg)?,
            json,
        ),
        WarpAction::Ensure { profile, all, json } => {
            // `ensure` writes the catalogue and starts nothing, so it is one of the operations that
            // works without a runtime owner — and it is the one a script uses to make a node visible
            // in the group before anything connects to it.
            let ensured = if all {
                let count = service.ensure_rows().await.map_err(anyhow::Error::msg)?;
                WarpEnsureResponse {
                    ensured: count,
                    ..WarpEnsureResponse::default()
                }
            } else {
                let one = service
                    .ensure(profile.as_deref())
                    .await
                    .map_err(anyhow::Error::msg)?;
                WarpEnsureResponse {
                    server_id: Some(one.server_id),
                    slot: Some(one.slot),
                    port: Some(one.port),
                    ensured: 1,
                }
            };
            print_ensured(&ensured, json)
        }
        WarpAction::Doctor { json } => print_doctor(&service.doctor().await, json),
        WarpAction::Forget { yes } => {
            confirm_forget(yes)?;
            let snapshot = service
                .forget(&DetachedPrimary)
                .await
                .map_err(anyhow::Error::msg)?;
            print_forget(&snapshot, false)
        }
        WarpAction::Profile { action } => run_profile_local(&service, action).await,
        WarpAction::Up { .. } | WarpAction::Down | WarpAction::Toggle => {
            unreachable!("refused above")
        }
    }
}

/// `nekotui warp profile …`: the catalogue's own commands.
///
/// Every one of them is local — the catalogue is the database and the `0600` files beside it, and a
/// daemon running elsewhere reads the same rows on its next compose.
async fn run_profile_local(service: &WarpService, action: WarpProfileAction) -> Result<()> {
    match action {
        WarpProfileAction::Add {
            transport,
            accept_tos,
            via,
        } => {
            require_tos(accept_tos)?;
            let added = service
                .profile_add_generated(transport.into(), via.as_deref())
                .await
                .map_err(anyhow::Error::msg)?;
            println!("warp profile — added");
            println!("  id:     {}", added.id);
            println!("  name:   {}", added.name);
            println!();
            println!(
                "select it with `nekotui warp profile use <id>`, then start it with the TUI's `w` key"
            );
            Ok(())
        }
        WarpProfileAction::Import { path } => {
            let added = service
                .profile_add_import(&path)
                .await
                .map_err(anyhow::Error::msg)?;
            println!("warp profile — imported");
            println!("  id:     {}", added.id);
            println!("  name:   {}", added.name);
            Ok(())
        }
        WarpProfileAction::List { json } => {
            let profiles = service.profile_list().await.map_err(anyhow::Error::msg)?;
            print_profiles(
                &profiles,
                service.status().active_profile_id.as_deref(),
                json,
            )
        }
        WarpProfileAction::Use { id } => {
            let snapshot = service.profile_use(&id).await.map_err(anyhow::Error::msg)?;
            println!("warp — active profile set to {id}");
            print_snapshot(&snapshot, false)
        }
        WarpProfileAction::Remove { id, yes } => {
            confirm_profile_remove(&id, yes)?;
            let snapshot = service
                .profile_remove(&id)
                .await
                .map_err(anyhow::Error::msg)?;
            println!("warp — profile {id} removed");
            print_snapshot(&snapshot, false)
        }
        WarpProfileAction::Test { id, json } => {
            let reports = service
                .profile_test(id.as_deref())
                .await
                .map_err(anyhow::Error::msg)?;
            print_reports(&reports, json)
        }
    }
}

fn confirm_profile_remove(id: &str, yes: bool) -> Result<()> {
    if !yes {
        anyhow::bail!(
            "`warp profile remove` deletes {id} and its secrets file; pass --yes to confirm"
        );
    }
    Ok(())
}

/// The catalogue table: `id · name · transport · engine · endpoint · decoy · verdict`.
///
/// The active profile is marked, because "which one will `w` start" is the question a reader of this
/// table is actually asking. No secret is printed; `WarpProfileSummary` cannot hold one (`ADR-0100`).
fn print_profiles(profiles: &[WarpProfileSummary], active: Option<&str>, json: bool) -> Result<()> {
    if json {
        println!("{}", serde_json::to_string_pretty(profiles)?);
        return Ok(());
    }
    println!("warp profiles");
    if profiles.is_empty() {
        println!("  none — add one with `nekotui warp profile add --accept-tos`");
        return Ok(());
    }
    for profile in profiles {
        let marker = if active == Some(profile.id.as_str()) {
            "*"
        } else {
            " "
        };
        println!(
            " {marker} {}  {}  [{}]  {}",
            profile.id,
            profile.name,
            profile.label(),
            profile.verdict_cell()
        );
    }
    Ok(())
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

/// The Primary when this command owns no runtime: it reports no Primary, and refuses to take one.
///
/// `forget` only consults it to decide whether the user is *on* WARP; with no coordinator there is
/// nothing that could be, so `current_primary` is `None` and the removal proceeds. `connect_primary`
/// cannot be reached from `forget`, and returning an error rather than `Ok` keeps that true if it ever
/// is.
struct DetachedPrimary;

impl PrimarySwitch for DetachedPrimary {
    fn current_primary(&self) -> Option<ServerId> {
        None
    }

    fn connect_primary(
        &self,
        _id: ServerId,
    ) -> neko_control::warp::BoxFuture<'_, Result<(), PublicError>> {
        Box::pin(async {
            Err(PublicError::new(
                neko_domain::ErrorCode::RuntimeOwnedElsewhere,
                "no runtime owner in this process",
            ))
        })
    }

    fn disconnect_primary(&self) -> neko_control::warp::BoxFuture<'_, Result<(), PublicError>> {
        Box::pin(async { Ok(()) })
    }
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

fn confirm_forget(yes: bool) -> Result<()> {
    if !yes {
        anyhow::bail!(
            "`warp forget` deletes the account; pass --yes to confirm (a new `warp setup` is needed \
             afterwards and creates a new device)"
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

/// `forget`'s own report: what it destroyed, and the one row it deliberately left.
///
/// The snapshot alone was not enough to answer "did it delete it?" — it is the same status table
/// `status` prints, so a user who asked for a deletion read a table that said nothing about one.
/// §11.2's last clause is stated here because it is the surprising half: the SOCKS row **stays**.
fn print_forget(snapshot: &neko_domain::warp::WarpSnapshot, json: bool) -> Result<()> {
    if json {
        println!("{}", serde_json::to_string_pretty(snapshot)?);
        return Ok(());
    }
    println!("warp — forgotten");
    println!(
        "  account:     deleted ({})",
        if snapshot.registered {
            "STILL PRESENT — the file could not be removed"
        } else {
            "the device and its key are gone from this machine"
        }
    );
    println!("  primary:     returned before the account was removed");
    println!("  socks row:   kept (§11.2 — the next `warp up` heals it)");
    println!();
    println!("register again with `nekotui warp setup --accept-tos`; that creates a NEW device.");
    println!();
    print_snapshot(snapshot, false)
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

fn print_reports(reports: &[neko_domain::warp::WarpProbeReport], json: bool) -> Result<()> {
    if json {
        println!("{}", serde_json::to_string_pretty(reports)?);
        return Ok(());
    }
    println!("warp variants");
    if reports.is_empty() {
        println!("  none probed");
        return Ok(());
    }
    for report in reports {
        println!(
            "  {} {:?}{}{}",
            report.variant,
            report.verdict,
            report
                .latency_ms
                .map_or_else(String::new, |ms| format!(" ({ms} ms)")),
            report
                .detail
                .as_deref()
                .map_or_else(String::new, |d| format!(" — {d}"))
        );
    }
    Ok(())
}

fn print_ensured(ensured: &WarpEnsureResponse, json: bool) -> Result<()> {
    if json {
        println!("{}", serde_json::to_string_pretty(ensured)?);
        return Ok(());
    }
    println!("warp ensure");
    match (ensured.server_id, ensured.slot, ensured.port) {
        // The one-profile case. The row is the node's identity and the port is where its sidecar
        // publishes, so both are printed: a row with the wrong port is a node that dials nothing.
        (Some(server_id), Some(slot), Some(port)) => {
            println!("  server:      {server_id}");
            println!("  slot:        {slot}");
            println!("  port:        {port}");
        }
        // The `--all` case: sixteen rows have sixteen ids, and naming one of them would be a report
        // the reader could only misread.
        _ => println!(
            "  rows:        {} profile(s) now have a row",
            ensured.ensured
        ),
    }
    Ok(())
}

fn print_doctor(doctor: &WarpDoctor, json: bool) -> Result<()> {
    if json {
        println!("{}", serde_json::to_string_pretty(doctor)?);
        return Ok(());
    }
    println!("warp doctor");
    println!("  summary:     {}", doctor.summary);
    println!("  registered:  {}", doctor.registered);
    println!(
        "  tos:         {}",
        if doctor.tos_accepted {
            "accepted"
        } else {
            "not accepted"
        }
    );
    match (&doctor.engine_path, &doctor.engine_version) {
        (Some(path), Some(version)) => println!("  engine:      {path} ({version})"),
        (Some(path), None) => println!("  engine:      {path}"),
        (None, _) => println!("  engine:      not installed"),
    }
    println!("  secret file: {}", doctor.secret_file_mode);
    println!("  variants:    {} known", doctor.variants_known);
    println!(
        "  socks row:   {}{}",
        if doctor.row_present {
            "present"
        } else {
            "absent"
        },
        if doctor.row_present {
            if doctor.row_port_matches {
                " (port matches)"
            } else {
                " (port does NOT match the computed WARP port)"
            }
        } else {
            ""
        }
    );
    println!(
        "  primary:     {}",
        if doctor.primary_held {
            "held by WARP"
        } else {
            "not WARP"
        }
    );
    if !doctor.probes.is_empty() {
        println!("  probes:");
        for probe in &doctor.probes {
            println!("    {} {:?}", probe.variant, probe.verdict);
        }
    }
    Ok(())
}
