use anyhow::{Context, Result};
use clap::{Parser, Subcommand};
use neko_api::{Client, RemoteClient};
use neko_control::{AppService, AppServiceConfig};
use neko_domain::{BackendMode, ErrorCode, InstanceId, PublicError, RuntimeOwner};
use neko_platform::{
    AppConfig, AppPaths, LogComponent, OwnerLock, ProcessIdentity, init_logging,
    owner_lock::OwnerKind,
};
// The WARP engine's resolver, imported separately from the group below because an attribute on a
// nested `use`-tree item is not accepted by rustc — the whole statement has to carry the `cfg`
// (`ADR-0084`).
#[cfg(feature = "warp")]
#[allow(deprecated)]
use neko_runtime::warp::resolver::UsqueResolver;
use neko_runtime::{
    RuntimeManager, SingBoxResolver, XrayResolver, ZapretEngineResolver, ZapretPlacement,
};
use neko_store::DbHandle;
use serde::Deserialize;
use std::{
    path::{Path, PathBuf},
    time::Duration,
};

#[derive(Debug, Parser)]
#[command(
    name = "nekotui",
    version,
    about = "Fast Ratatui control plane for sing-box"
)]
struct Cli {
    /// Default policy: prefer a compatible local daemon and fall back to embedded ownership.
    #[arg(long, default_value_t = false, conflicts_with_all = ["embedded", "remote"])]
    auto: bool,
    #[arg(long, conflicts_with = "remote")]
    embedded: bool,
    #[arg(long, conflicts_with = "embedded")]
    remote: bool,
    #[arg(long)]
    no_effects: bool,
    #[arg(long)]
    safe: bool,
    #[arg(long, hide = true)]
    self_check: bool,
    #[command(subcommand)]
    command: Option<Command>,
}

#[derive(Debug, Subcommand)]
enum Command {
    Doctor {
        #[arg(long)]
        bundle: Option<PathBuf>,
    },
    /// Print the directories this installation resolves, one `key=value` per line.
    ///
    /// The platform layout is not something a script can reconstruct: on macOS the configuration,
    /// the data and the state are one directory, on Linux they are three, on Windows two, and under
    /// `NEKOTUI_HOME` they are subdirectories of it. `scripts/zapret-ctr.sh` has to *report* where a
    /// strategy catalog went and *probe* that the container runtime can see it, and a script that
    /// worked the path out for itself would be a second opinion about a decision this binary already
    /// makes — the two would agree until one of them was changed. So the script asks.
    ///
    /// `key=value` rather than padded columns, and tab-free rather than tab-separated, because the
    /// values are paths: a path may contain a space, and `sed -n "s/^key=//p"` in `sh` reads a line
    /// like that correctly.
    Paths,
    /// Inspect and authorize the privileged helper (`ADR-0056`).
    ///
    /// The helper is the binary that runs as root so this one never has to. `status` is read-only and
    /// answers where it is and whether it is authorized; `install` is the **one-time** authorization —
    /// it asks for the password once, spends it on `chown root` and the setuid bit, and every later
    /// run is root without a prompt. Without it, the TUN asks for a password on every launch, because
    /// `sudo`'s timestamp is the only lease it offers and refreshing it is itself privileged.
    Helper {
        #[command(subcommand)]
        action: HelperAction,
    },
    Migrate {
        #[arg(long)]
        from: PathBuf,
        #[arg(long)]
        dry_run: bool,
    },
    Update {
        #[arg(long)]
        check: bool,
    },
    /// Inspect and operate the zapret raw tier (handbook §9).
    ///
    /// Read-only actions work while another runtime owns the installation; the ones that change the
    /// engine take ownership for their duration.
    Zapret {
        #[command(subcommand)]
        action: zapret::ZapretAction,
    },
    /// Prepare and inspect the DNS resolver (`dns-subsystem-decision-v1.md` §D7–D9).
    ///
    /// `setup` prepares the ecosystem and activates nothing, which is the same contract the zapret
    /// recipe has. The rest report or repair, and none of them takes ownership: a resolver owns no
    /// runtime slot (§D1), so these work while a TUI is running — which is the only moment a
    /// diagnostic is worth having.
    Dns {
        #[command(subcommand)]
        action: dns::DnsAction,
    },
    /// Manage the Cloudflare WARP emergency channel (handbook §5 W-4, §13.5).
    ///
    /// `status`, `setup`, `test`, `doctor` and `forget` work with or without a runtime owner;
    /// `up`, `down` and `toggle` need a running `nekotuid`, because the sidecar lives in the process
    /// that owns the runtime (§7.4) — the TUI's `w` key is the embedded way to move it.
    ///
    /// Gated with the subsystem (`ADR-0084`). A subcommand that exists but has nothing behind it
    /// would be worse than an absent one: `nekotui warp status` would have to fail at runtime, and a
    /// shell script that probes for the command would be told it exists.
    #[cfg(feature = "warp")]
    Warp {
        #[command(subcommand)]
        action: warp::WarpAction,
    },
}

mod dns;
#[cfg(feature = "warp")]
mod warp;
mod zapret;

#[derive(Debug, Subcommand)]
enum HelperAction {
    /// Report where the helper is and whether it is authorized.
    Status,
    /// Run the one-time authorization. Asks for the password once and never again.
    Install,
}

#[derive(Debug, Deserialize)]
struct DaemonRecord {
    schema: u32,
    #[serde(rename = "instance_id")]
    _instance_id: InstanceId,
    addr: String,
    api_major: u32,
    pid: u32,
    process_start_id: String,
}

#[tokio::main]
async fn main() -> Result<()> {
    let cli = Cli::parse();
    let paths = AppPaths::resolve().map_err(anyhow::Error::msg)?;
    paths.ensure().map_err(anyhow::Error::msg)?;
    let interactive = cli.command.is_none() && !cli.self_check;
    let mut cfg = AppConfig::load_or_create(&paths).map_err(anyhow::Error::msg)?;
    let logging = init_logging(&paths, cfg.file_log_mode, LogComponent::Tui, !interactive)
        .map_err(anyhow::Error::msg)?;
    tracing::info!(
        full_log = ?logging.paths().full,
        lite_log = %logging.paths().lite.display(),
        import_log = %logging.paths().import.display(),
        "file logging initialized"
    );
    // The one configuration note that could not be logged when it was produced: the policy variable
    // is read before this subscriber exists (`AppConfig::load_or_create`).
    if let Some(note) = cfg.restore_note.as_deref() {
        tracing::warn!("{note}");
    }

    if cli.self_check {
        return self_check(&paths).await;
    }
    match cli.command {
        Some(Command::Doctor { bundle }) => return doctor(&paths, bundle).await,
        Some(Command::Paths) => {
            paths_report(&paths);
            return Ok(());
        }
        Some(Command::Helper { action }) => return helper_command(&action, &paths),
        Some(Command::Migrate { from, dry_run }) => return migrate(&paths, &from, dry_run),
        Some(Command::Zapret { action }) => {
            return zapret::run(&paths, cfg, install_root(), action).await;
        }
        Some(Command::Dns { action }) => return dns::run(&paths, action).await,
        #[cfg(feature = "warp")]
        Some(Command::Warp { action }) => {
            return warp::run(&paths, cfg, install_root(), action).await;
        }
        Some(Command::Update { check: _ }) => {
            println!(
                "verified update transport is staged in the release tooling; no installation mutation was requested"
            );
            return Ok(());
        }
        None => {}
    }

    if cli.no_effects || cli.safe {
        cfg.effects = neko_platform::EffectsMode::Off;
    }

    // `--auto` is explicit documentation of the default behavior. It does not need a separate
    // branch; keeping it in the CLI makes scripts self-describing.
    let mut backend = if cli.remote {
        (None, Client::Remote(require_remote(&paths).await?))
    } else if cli.embedded {
        let (owner, client) = embedded(&paths, cfg.clone(), !cli.safe)
            .await
            .map_err(anyhow::Error::msg)?;
        (Some(owner), client)
    } else {
        auto_backend(&paths, cfg.clone(), !cli.safe).await?
    };

    loop {
        let (owner, client) = backend;
        let outcome = neko_tui::run(client).await.map_err(anyhow::Error::msg)?;
        // Embedded ownership must be released before starting the daemon. In remote mode this is
        // simply `None`, but keeping one handoff path makes the single-owner ordering explicit.
        drop(owner);

        match outcome {
            neko_tui::RunOutcome::Quit => break,
            neko_tui::RunOutcome::BackendTransition {
                target: BackendMode::Daemon,
                uninstall_service: false,
            } => {
                neko_platform::service::start().map_err(anyhow::Error::msg)?;
                let remote = wait_remote(&paths, Duration::from_secs(5)).await?;
                backend = (None, Client::Remote(remote));
            }
            neko_tui::RunOutcome::BackendTransition {
                target: BackendMode::Embedded,
                uninstall_service,
            } => {
                if uninstall_service {
                    neko_platform::service::uninstall().map_err(anyhow::Error::msg)?;
                } else {
                    // Stopping is not the same as staying stopped. The registration — a `LaunchAgent`
                    // in `~/Library/LaunchAgents`, a `WantedBy` symlink, a `ONLOGON` task — is what
                    // the platform consults at the next login, and it outlives a stop by design. So a
                    // user who switched the engine to Temporary got the background daemon back after
                    // a reboot, and since `--auto` prefers a daemon that answers, the engine they
                    // chose had switched itself to Background again.
                    //
                    // The engine choice is therefore two facts and this writes both: stopped now, and
                    // not registered to start later.
                    neko_platform::service::stop().map_err(anyhow::Error::msg)?;
                    neko_platform::service::set_autostart(false).map_err(anyhow::Error::msg)?;
                }
                // The daemon is **gone at this point**, deliberately: the single-owner rule forbids
                // taking the lock before it releases it. That makes this the one window in which a
                // failure has nothing to fall back to, so a failure puts the background service back
                // rather than leaving the installation with no owner at all — the state the
                // maintainer described as "the TUI broke the backend".
                let (owner, client) = match embedded_after_daemon(
                    &paths,
                    cfg.clone(),
                    Duration::from_secs(5),
                )
                .await
                {
                    Ok(replacement) => replacement,
                    Err(error) => {
                        let restored =
                            neko_platform::service::perform(neko_domain::ServiceAction::Install)
                                .and_then(|_| neko_platform::service::start());
                        match restored {
                            Ok(()) => return Err(error.context(
                                "the Temporary engine could not start; the background service was \
                                 restored",
                            )),
                            Err(restore_error) => {
                                return Err(error.context(format!(
                                    "the Temporary engine could not start and the background \
                                     service could not be restored either: {}",
                                    restore_error.message
                                )));
                            }
                        }
                    }
                };
                backend = (Some(owner), client);
            }
            neko_tui::RunOutcome::BackendTransition {
                target: BackendMode::Daemon,
                uninstall_service: true,
            } => {
                return Err(anyhow::anyhow!(
                    "invalid backend transition: cannot uninstall service while switching to background"
                ));
            }
        }
    }
    Ok(())
}

async fn wait_remote(paths: &AppPaths, timeout: Duration) -> Result<RemoteClient> {
    let deadline = tokio::time::Instant::now() + timeout;
    let mut last_error = None;
    loop {
        match try_remote(paths).await {
            Ok(Some(remote)) => return Ok(remote),
            Ok(None) => {}
            Err(error) => last_error = Some(error.to_string()),
        }
        if tokio::time::Instant::now() >= deadline {
            return Err(anyhow::anyhow!(
                "background service did not become ready within {}s{}",
                timeout.as_secs(),
                last_error.map_or_else(String::new, |error| format!(": {error}"))
            ));
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

async fn embedded_after_daemon(
    paths: &AppPaths,
    cfg: AppConfig,
    timeout: Duration,
) -> Result<(OwnerLock, Client)> {
    let deadline = tokio::time::Instant::now() + timeout;
    loop {
        match embedded(paths, cfg.clone(), false).await {
            Ok(backend) => return Ok(backend),
            Err(error)
                if error.code == ErrorCode::RuntimeOwnedElsewhere
                    && tokio::time::Instant::now() < deadline =>
            {
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
            Err(error) => return Err(anyhow::Error::msg(error)),
        }
    }
}

async fn auto_backend(
    paths: &AppPaths,
    cfg: AppConfig,
    recover_runtime: bool,
) -> Result<(Option<OwnerLock>, Client)> {
    if let Some(remote) = try_remote(paths).await? {
        return Ok((None, Client::Remote(remote)));
    }

    match embedded(paths, cfg, recover_runtime).await {
        Ok((owner, client)) => Ok((Some(owner), client)),
        Err(err) if err.code == ErrorCode::RuntimeOwnedElsewhere => {
            // Startup race from handbook §5.1: daemon may have acquired ownership after our first
            // 750 ms probe. Retry daemon discovery/probe for up to one second instead of creating
            // a second runtime owner or failing spuriously.
            let deadline = tokio::time::Instant::now() + Duration::from_secs(1);
            while tokio::time::Instant::now() < deadline {
                tokio::time::sleep(Duration::from_millis(100)).await;
                if let Some(remote) = try_remote(paths).await? {
                    return Ok((None, Client::Remote(remote)));
                }
            }
            Err(anyhow::Error::msg(err))
        }
        Err(err) => Err(anyhow::Error::msg(err)),
    }
}

// The embedded runtime resolves the deprecated `usque` engine for the TUN process list only; MASQUE
// runs on Xray (`ADR-0203`), and this call is removed with the resolver next release.
#[allow(deprecated)]
async fn embedded(
    paths: &AppPaths,
    cfg: AppConfig,
    recover_runtime: bool,
) -> Result<(OwnerLock, Client), PublicError> {
    let instance = InstanceId::new();
    let owner = OwnerLock::acquire(paths, OwnerKind::EmbeddedTui, instance)?;
    let db = DbHandle::open(paths.db_file())?;
    let recovery = neko_control::runtime_recovery::recover_before_runtime_start(&db, paths).await?;
    if recovery.stopped > 0 || recovery.stale_files_removed > 0 {
        tracing::warn!(
            stopped = recovery.stopped,
            stale_files_removed = recovery.stale_files_removed,
            "recovered stale managed runtime before embedded startup"
        );
    }
    // Every row recovery declined to act on is said out loud, one line each, with its pid: the
    // startup proceeds (`ADR-0174`), so the log is the only place the reason survives.
    for warning in &recovery.warnings {
        tracing::warn!("{warning}");
    }
    let resolver = SingBoxResolver {
        install_root: install_root(),
        release_mode: false,
    };
    let sing = resolver.resolve(&cfg)?;
    let xray = match (XrayResolver {
        install_root: install_root(),
        release_mode: false,
    })
    .resolve_optional(&cfg)
    {
        Ok(value) => value,
        Err(error) => {
            tracing::warn!(message=%error.message, detail=?error.detail, "Xray auxiliary backend is unavailable");
            None
        }
    };
    // Resolved once, here, for the same reason Xray is: the coordinator must not search for a
    // binary per apply (handbook §13.2). `None` is an ordinary state — nothing is installed.
    //
    // Gated with the subsystem (`ADR-0084`), together with the `spawn` argument and the
    // `AppServiceConfig` field it feeds. A build without the feature has nothing to resolve and
    // nothing to pass.
    #[cfg(feature = "warp")]
    let usque = UsqueResolver {
        install_root: install_root(),
        release_mode: false,
    }
    .resolve_optional(&cfg)
    .unwrap_or_else(|error| {
        tracing::warn!(message=%error.message, detail=?error.detail, "the WARP engine is unavailable");
        None
    });
    let runtime = RuntimeManager::spawn(
        paths.clone(),
        sing.clone(),
        xray.clone(),
        #[cfg(feature = "warp")]
        usque.clone(),
        // See `nekotuid`: the raw-tier engine is searched for lazily, on the first `ZapretApply`.
        ZapretEngineResolver {
            install_root: install_root(),
            release_mode: false,
        }, // An embedded runtime owns its raw tier: the daemon is this process's child and goes away
        // with it (D1). A "background" engine would be exactly the always-on daemon the product is
        // deliberately moving away from.
        ZapretPlacement::Embed,
        RuntimeOwner::EmbeddedTui,
        instance,
        cfg.socks_port,
        cfg.controller_port,
        cfg.linux_tun_auto_redirect,
    );

    let app = AppService::new(
        AppServiceConfig {
            mode: BackendMode::Embedded,
            app_version: env!("CARGO_PKG_VERSION").into(),
            sing_box_version: Some(sing.version),
            xray_version: xray.as_ref().map(|info| info.version.clone()),
            instance_id: instance,
            paths: paths.clone(),
            app_config: cfg,
            #[cfg(feature = "warp")]
            warp_resolver: UsqueResolver {
                install_root: install_root(),
                release_mode: false,
            },
            #[cfg(feature = "warp")]
            warp_xray_resolver: XrayResolver {
                install_root: install_root(),
                release_mode: false,
            },
            recover_runtime,
            zapret_runtime: neko_runtime::zapret::runtime_from_env(),
        },
        db,
        runtime,
    )
    .await?;
    Ok((owner, Client::Embedded(app)))
}

async fn try_remote(paths: &AppPaths) -> Result<Option<RemoteClient>> {
    let Some(discovery) = discovery(paths) else {
        return Ok(None);
    };
    let record = &discovery.record;
    if record.schema != 1 || record.api_major != 1 {
        return Err(anyhow::anyhow!("daemon API is incompatible"));
    }
    // A record whose token is gone names a daemon that is either dead — a killed process left its
    // record behind — or alive and unreachable, and the two are different answers. A dead one is no
    // daemon at all; a live one has to be reported, because falling back to an embedded runtime
    // would ask the owner lock for a runtime this process does not own and produce an error about
    // the lock instead of about the credential (`ADR-0202`).
    let token = match std::fs::read_to_string(&discovery.token_file) {
        Ok(text) if !text.trim().is_empty() => Some(text.trim().to_owned()),
        Ok(_) => None,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
        Err(error) => {
            return Err(error)
                .with_context(|| format!("read daemon token {}", discovery.token_file.display()));
        }
    };
    let Some(token) = token else {
        if !daemon_is_live(record)? {
            return Ok(None);
        }
        return Err(anyhow::anyhow!(
            "the daemon at {} (pid {}) is running but its API token {} is missing or empty; \
             restart the daemon (`nekotuid service stop` then `nekotuid service start`, or stop the \
             process and relaunch) so it mints a new token, then launch nekotui again",
            record.addr,
            record.pid,
            discovery.token_file.display()
        ));
    };
    let remote =
        RemoteClient::new(format!("http://{}", record.addr), token).map_err(anyhow::Error::msg)?;
    match tokio::time::timeout(
        Duration::from_millis(750),
        Client::Remote(remote.clone()).info(),
    )
    .await
    {
        Ok(Ok(info)) if info.api_major == 1 => Ok(Some(remote)),
        _ => {
            if daemon_is_live(record)? {
                Err(anyhow::anyhow!(
                    "daemon discovery exists and owner process is live but API probe failed; refusing a second runtime owner"
                ))
            } else {
                Ok(None)
            }
        }
    }
}

async fn require_remote(paths: &AppPaths) -> Result<RemoteClient> {
    try_remote(paths)
        .await?
        .ok_or_else(|| anyhow::anyhow!("compatible nekotuid daemon is not running"))
}

/// A discovery record and the token file that belongs to it.
///
/// The two travel together because one daemon wrote both. The record at the current location pairs
/// with the current token, and a record at the pre-iteration-73 location can only be authenticated
/// with the token from that location: it was written by a daemon started by an older build, still
/// holding the runtime, and that process never saw the token of the newer installation. Reading the
/// newest token with the oldest record would pair a value with a process that does not accept it
/// (`ADR-0202`).
struct Discovery {
    record: DaemonRecord,
    token_file: PathBuf,
}

/// The first readable discovery record, current location first, and the token path that goes with it.
///
/// An unreadable or malformed record is skipped rather than reported: it is a file that was being
/// replaced, or one written by a killed process, and the previous location may still hold a live
/// daemon's own record.
fn discovery(paths: &AppPaths) -> Option<Discovery> {
    [
        (paths.daemon_file(), paths.token_file()),
        (paths.legacy_daemon_file(), paths.legacy_token_file()),
    ]
    .into_iter()
    .find_map(|(record_path, token_file)| {
        let bytes = std::fs::read(&record_path).ok()?;
        let record = serde_json::from_slice(&bytes).ok()?;
        Some(Discovery { record, token_file })
    })
}

/// Whether the process a record names is still the process that wrote it.
///
/// A pid alone is not an identity — the OS recycles them — so the recorded start id has to match.
fn daemon_is_live(record: &DaemonRecord) -> Result<bool> {
    Ok(ProcessIdentity::inspect(record.pid)
        .map_err(anyhow::Error::msg)?
        .is_some_and(|process| process.start_id == record.process_start_id))
}

fn install_root() -> PathBuf {
    std::env::current_exe()
        .ok()
        .and_then(|path| path.parent().map(Path::to_path_buf))
        .unwrap_or_else(|| PathBuf::from("."))
}

async fn self_check(paths: &AppPaths) -> Result<()> {
    let cfg = AppConfig::load_or_create(paths).map_err(anyhow::Error::msg)?;
    let resolver = SingBoxResolver {
        install_root: install_root(),
        release_mode: false,
    };
    let sing = resolver.resolve(&cfg).map_err(anyhow::Error::msg)?;
    let db = DbHandle::open(paths.db_file()).map_err(anyhow::Error::msg)?;
    let groups = db.list_groups().await.map_err(anyhow::Error::msg)?;
    println!(
        "self-check: ok; sing-box={}; groups={}",
        sing.version,
        groups.len()
    );
    Ok(())
}

async fn doctor(paths: &AppPaths, bundle: Option<PathBuf>) -> Result<()> {
    let cfg = AppConfig::load_or_create(paths).map_err(anyhow::Error::msg)?;
    let db = DbHandle::open(paths.db_file()).map_err(anyhow::Error::msg)?;
    let groups = db.list_groups().await.map_err(anyhow::Error::msg)?;
    let current = db.current_group().await.map_err(anyhow::Error::msg)?;
    let plan = if let Some(group) = current {
        db.explain_summary_query(group).await.unwrap_or_default()
    } else {
        Vec::new()
    };
    let sing = SingBoxResolver {
        install_root: install_root(),
        release_mode: false,
    }
    .resolve(&cfg);
    let service = neko_platform::service::status();
    // The emergency channel's one line (§15.3): available, or unavailable and why. Read with no
    // coordinator, so it answers even when this process is not the runtime owner.
    //
    // Gated with the subsystem (`ADR-0084`). The report keeps its shape either way — the line is
    // simply absent — because a `warp: unavailable` row in a build that has no WARP would describe
    // the build rather than the machine, in the one command whose whole job is to describe the
    // machine.
    #[cfg(feature = "warp")]
    let warp = format!(
        "\nwarp: {}",
        warp::doctor_line(paths, &cfg, &install_root()).await
    );
    #[cfg(not(feature = "warp"))]
    let warp = String::new();
    println!(
        "nekotui doctor\nversion: {}\nplatform: {}\nconfig: OK ({})\ndb: OK ({} groups)\ncurrent_group: {:?}\nsummary_query_plan: {:?}\nowner_lock: {}\ndaemon_discovery: {}\nsing-box: {}\nservice: {:?}{warp}",
        env!("CARGO_PKG_VERSION"),
        std::env::consts::OS,
        paths.config_file().display(),
        groups.len(),
        current,
        plan,
        paths.owner_file().exists(),
        discovery(paths).is_some(),
        sing.as_ref().map_or_else(
            |e| format!("ERROR {}", e.message),
            |s| format!("OK {}", s.version)
        ),
        service,
    );
    if let Some(path) = bundle {
        // Bootstrap 1.1 keeps the bundle deliberately metadata-only: no DB/specs/token/config body.
        std::fs::write(
            &path,
            format!(
                "NekoTUI diagnostic summary\nversion={}\nplatform={}\ngroups={}\nowner_lock={}\ndaemon={}\n",
                env!("CARGO_PKG_VERSION"), std::env::consts::OS, groups.len(), paths.owner_file().exists(), discovery(paths).is_some()
            ),
        )
        .with_context(|| format!("write {}", path.display()))?;
        println!("diagnostic summary written: {}", path.display());
    }
    Ok(())
}

/// The resolved directories, in the shape a shell script can read: one `key=value` per line.
///
/// The keys are the names a caller asks for — `db` and `zapret-catalog` are what
/// `scripts/zapret-ctr.sh` needs to say *where* a catalog went, and `zapret-ctr` is where the
/// container exits' bundles live. Everything the process resolves is printed rather than a selection,
/// so that adding a directory is not a change to this function's contract.
///
/// It cannot fail: printing a `PathBuf` is infallible, and a path that does not exist yet is a fact
/// worth reporting rather than an error — this command's whole purpose is to be asked *before* the
/// directories are used.
fn paths_report(paths: &AppPaths) {
    for (key, value) in [
        ("config", paths.config_dir.clone()),
        ("data", paths.data_dir.clone()),
        ("state", paths.state_dir.clone()),
        ("runtime", paths.runtime_dir.clone()),
        ("logs", paths.log_dir.clone()),
        ("config-file", paths.config_file()),
        ("db", paths.db_file()),
        ("daemon-file", paths.daemon_file()),
        ("token-file", paths.token_file()),
        ("zapret-catalog", paths.zapret_catalog_dir()),
        ("zapret-ctr", paths.zapret_ctr_dir()),
    ] {
        println!("{key}={}", value.display());
    }
}

/// Report on, or perform, the one-time authorization that makes the helper promptless.
///
/// The command exists on every platform and answers on every platform, so a script or a user does not
/// have to know which one they are on to ask — the same shape `install_zapret_jobs` has. Where the
/// platform has no such mechanism the answer is `privileged=no` and an install that has nothing to
/// run, rather than an error about a platform the caller did not choose.
///
/// # Why this one runs the commands itself
///
/// Everywhere else a privileged step is run by the coordinator, which has to keep going when one
/// fails. Here the opposite is true: this is the one operation the user typed a password for, so a
/// failure has to reach them as a sentence and a non-zero exit rather than a log line. It is also why
/// the success line is re-*read* rather than assumed — `helper_is_privileged` is the same check the
/// TUN path makes, so "it worked" here means the thing that will actually be consulted later.
fn helper_command(action: &HelperAction, paths: &AppPaths) -> Result<()> {
    match action {
        HelperAction::Status => {
            // Windows crosses its privilege boundary differently: the elevated binary is
            // `nekotui-win-helper.exe`, launched through UAC for each TUN, so the setuid question
            // `helper_is_privileged` answers on Unix has no Windows answer. Reporting the Unix
            // helper's path here would name a binary that has no work to do on this platform.
            #[cfg(windows)]
            {
                match neko_platform::elevation::win_helper_path() {
                    Some(path) => println!("helper={}", path.display()),
                    None => println!(
                        "helper=missing (expected {}.exe beside this binary)",
                        neko_platform::elevation::WIN_HELPER_EXE
                    ),
                }
                println!("privileged=on demand (UAC per TUN launch)");
                Ok(())
            }
            #[cfg(not(windows))]
            {
                match neko_platform::elevation::helper_path() {
                    Some(path) => println!("helper={}", path.display()),
                    None => println!(
                        "helper=missing (expected {} beside this binary)",
                        neko_platform::elevation::HELPER_EXE
                    ),
                }
                println!(
                    "privileged={}",
                    yes_no(neko_platform::elevation::helper_is_privileged())
                );
                Ok(())
            }
        }
        HelperAction::Install => {
            // There is no one-time authorization to spend on Windows: the helper is elevated by UAC
            // when it is launched, not granted a setuid bit beforehand. Saying so is better than the
            // Unix branch's "nothing to authorize; privileged=no", which reads as a failure.
            #[cfg(windows)]
            {
                let _ = paths;
                println!(
                    "nothing to authorize: the Windows TUN helper is elevated by UAC for each launch; `helper status` names it"
                );
                return Ok(());
            }
            #[cfg(not(windows))]
            {
                let commands =
                    neko_platform::elevation::helper_install_commands(&paths.runtime_dir)
                        .map_err(anyhow::Error::msg)?;
                if commands.is_empty() {
                    // Either it is already authorized or this platform has no helper. Both mean the same
                    // thing to the user: there is nothing to type a password for.
                    println!(
                        "nothing to authorize; privileged={}",
                        yes_no(neko_platform::elevation::helper_is_privileged())
                    );
                    return Ok(());
                }
                for command in &commands {
                    let status = std::process::Command::new(&command.program)
                        .args(&command.args)
                        .envs(&command.env)
                        .status()
                        .with_context(|| format!("run {}", command.program.display()))?;
                    if !status.success() {
                        return Err(anyhow::anyhow!(
                            "{} exited with {status}",
                            command.program.display()
                        ));
                    }
                }
                let privileged = neko_platform::elevation::helper_is_privileged();
                println!("privileged={}", yes_no(privileged));
                if !privileged {
                    return Err(anyhow::anyhow!(
                        "the authorization did not take effect: the helper is still not root-owned with its setuid bit"
                    ));
                }
                Ok(())
            }
        }
    }
}

/// The Unix branches below print a boolean; the Windows branches have no setuid bit to report, so
/// the formatter is only compiled where it is used.
#[cfg(not(windows))]
const fn yes_no(value: bool) -> &'static str {
    if value { "yes" } else { "no" }
}

fn migrate(_paths: &AppPaths, from: &Path, dry_run: bool) -> Result<()> {
    if !from.exists() {
        return Err(anyhow::anyhow!(
            "migration source does not exist: {}",
            from.display()
        ));
    }
    println!("legacy migration source detected: {}", from.display());
    println!(
        "dry_run={dry_run}. Automatic legacy Go schema conversion remains blocked until released schema fixtures/provenance are supplied; source was not modified."
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch_paths(label: &str) -> (AppPaths, PathBuf) {
        let root =
            std::env::temp_dir().join(format!("nekotui-discovery-{label}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let paths = AppPaths {
            config_dir: root.join("config"),
            data_dir: root.join("data"),
            state_dir: root.join("state"),
            runtime_dir: root.join("runtime"),
            log_dir: root.join("logs"),
        };
        paths.ensure().expect("create the application directories");
        (paths, root)
    }

    fn record_json(pid: u32, start_id: &str) -> Vec<u8> {
        serde_json::to_vec(&serde_json::json!({
            "schema": 1,
            "instance_id": "01a1d3d2-113f-727e-8417-f59348629148",
            "addr": "127.0.0.1:47310",
            "api_major": 1,
            "pid": pid,
            "process_start_id": start_id,
        }))
        .expect("serialize a discovery record")
    }

    /// The record and the token it pairs with are read from one location or the other, never mixed:
    /// a token from one daemon cannot authenticate another (`ADR-0202`).
    #[test]
    fn the_record_and_token_of_the_current_location_win() {
        let (paths, root) = scratch_paths("prefer-current");
        std::fs::write(paths.daemon_file(), record_json(11, "a"))
            .expect("write the current record");
        std::fs::write(paths.legacy_daemon_file(), record_json(22, "b"))
            .expect("write the legacy record");
        let found = discovery(&paths).expect("a record");
        assert_eq!(found.record.pid, 11);
        assert_eq!(found.token_file, paths.token_file());
        let _ = std::fs::remove_dir_all(root);
    }

    /// A daemon started by the previous build advertises itself in `runtime_dir` and has to keep
    /// working across the upgrade, with the token it has actually read.
    #[test]
    fn a_daemon_started_before_the_move_is_found_where_it_advertised_itself() {
        let (paths, root) = scratch_paths("legacy-only");
        std::fs::write(paths.legacy_daemon_file(), record_json(33, "c"))
            .expect("write the legacy record");
        let found = discovery(&paths).expect("a record");
        assert_eq!(found.record.pid, 33);
        assert_eq!(found.token_file, paths.legacy_token_file());
        let _ = std::fs::remove_dir_all(root);
    }

    /// A record that cannot be parsed is a file being replaced or one a killed daemon left; it must
    /// not hide a live daemon that still advertises itself at the previous location.
    #[test]
    fn a_malformed_current_record_falls_through_to_the_previous_location() {
        let (paths, root) = scratch_paths("malformed");
        std::fs::write(paths.daemon_file(), b"{ not json").expect("write a broken record");
        std::fs::write(paths.legacy_daemon_file(), record_json(44, "d"))
            .expect("write the legacy record");
        let found = discovery(&paths).expect("a record");
        assert_eq!(found.record.pid, 44);
        assert_eq!(found.token_file, paths.legacy_token_file());
        let _ = std::fs::remove_dir_all(root);
    }

    /// The incident `ADR-0202` fixes, reproduced as a state: a live process owns the runtime, and the
    /// credential that would let this client in is gone. The answer must name the daemon and the
    /// file, and must not fall through to an embedded runtime beside a live owner.
    #[tokio::test]
    async fn a_live_daemon_without_a_token_is_reported_rather_than_second_guessed() {
        let (paths, root) = scratch_paths("live-missing-token");
        let identity = ProcessIdentity::current().expect("this process has an identity");
        std::fs::write(
            paths.daemon_file(),
            record_json(identity.pid, &identity.start_id),
        )
        .expect("write the record of a live process");
        let error = try_remote(&paths)
            .await
            .expect_err("a live daemon nobody can authenticate is not 'no daemon'");
        let text = error.to_string();
        assert!(text.contains("is running but its API token"), "{text}");
        assert!(
            text.contains(&paths.token_file().display().to_string()),
            "{text}"
        );
        assert!(text.contains("restart the daemon"), "{text}");
        let _ = std::fs::remove_dir_all(root);
    }

    /// The same state with a dead process is not a daemon at all: the record is stale, and `--auto`
    /// has to be free to start the embedded runtime.
    #[tokio::test]
    async fn a_record_left_by_a_process_that_is_gone_is_no_daemon() {
        let (paths, root) = scratch_paths("dead-process");
        let identity = ProcessIdentity::current().expect("this process has an identity");
        // The pid exists, but the start id does not: the OS recycles pids, and identity is the pair.
        std::fs::write(
            paths.daemon_file(),
            record_json(identity.pid, "Thu Jan  1 00:00:00 1970"),
        )
        .expect("write a record that is not this process");
        assert!(
            try_remote(&paths)
                .await
                .expect("a stale record is answered, not raised")
                .is_none()
        );
        let _ = std::fs::remove_dir_all(root);
    }
}
