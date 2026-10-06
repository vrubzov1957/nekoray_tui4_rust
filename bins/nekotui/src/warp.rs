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
use neko_control::warp::{PrimarySwitch, WarpEngineContext};
use neko_control::{WarpDoctor, WarpEngineHandle, WarpService};
use neko_domain::{PublicError, ServerId, ports};
use neko_platform::{AppConfig, AppPaths};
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
    /// Bring the tunnel up and make it the Primary. **Needs a running runtime owner** (`nekotuid`).
    Up {
        /// Force one transport (`h3` or `h2`) instead of the ordered walk.
        #[arg(long)]
        variant: Option<String>,
    },
    /// Take the tunnel down, returning the previous Primary first. **Needs a running runtime owner.**
    Down,
    /// The `w` key: `Up` if the phase is not `Up`, `Down` otherwise. **Needs a running runtime owner.**
    Toggle,
    /// Probe every variant and print the per-variant table. Works with or without a runtime.
    Test {
        /// Print the reports as JSON.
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
}

/// Dispatch one `nekotui warp …`.
pub(crate) async fn run(
    paths: &AppPaths,
    cfg: AppConfig,
    root: PathBuf,
    action: WarpAction,
) -> Result<()> {
    // A daemon is preferred for **every** command: it is the process whose snapshot describes the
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
        WarpAction::Up { variant } => {
            let snapshot = client
                .warp_up(variant.as_deref())
                .await
                .map_err(anyhow::Error::msg)?;
            print_snapshot(&snapshot, false)
        }
        WarpAction::Down => print_snapshot(&client.warp_down().await?, false),
        WarpAction::Toggle => print_snapshot(&client.warp_toggle().await?, false),
        WarpAction::Test { json } => print_reports(&client.warp_test().await?, json),
        WarpAction::Doctor { json } => print_doctor(&client.warp_doctor().await?, json),
        WarpAction::Forget { yes } => {
            confirm_forget(yes)?;
            print_forget(&client.warp_forget().await?, false)
        }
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
        WarpAction::Test { json } => {
            print_reports(&service.test().await.map_err(anyhow::Error::msg)?, json)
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
        WarpAction::Up { .. } | WarpAction::Down | WarpAction::Toggle => {
            unreachable!("refused above")
        }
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
        resolver: resolver.clone(),
        cfg: cfg.clone(),
        port,
    });
    let service = WarpService::new(
        paths.clone(),
        db,
        Arc::new(handle.clone()),
        Some(handle.clone()),
        resolver,
        cfg.clone(),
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
