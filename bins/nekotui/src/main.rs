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
                let (owner, client) =
                    embedded_after_daemon(&paths, cfg.clone(), Duration::from_secs(5)).await?;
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
    let record = match read_daemon(paths) {
        Ok(value) => value,
        Err(_) => return Ok(None),
    };
    if record.schema != 1 || record.api_major != 1 {
        return Err(anyhow::anyhow!("daemon API is incompatible"));
    }
    let token = std::fs::read_to_string(paths.token_file()).context("read daemon token")?;
    let remote = RemoteClient::new(format!("http://{}", record.addr), token.trim().to_owned())
        .map_err(anyhow::Error::msg)?;
    match tokio::time::timeout(
        Duration::from_millis(750),
        Client::Remote(remote.clone()).info(),
    )
    .await
    {
        Ok(Ok(info)) if info.api_major == 1 => Ok(Some(remote)),
        _ => {
            let live = ProcessIdentity::inspect(record.pid)
                .map_err(anyhow::Error::msg)?
                .is_some_and(|process| process.start_id == record.process_start_id);
            if live {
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

fn read_daemon(paths: &AppPaths) -> Result<DaemonRecord> {
    let bytes = std::fs::read(paths.daemon_file())?;
    Ok(serde_json::from_slice(&bytes)?)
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
        paths.daemon_file().exists(),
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
                env!("CARGO_PKG_VERSION"), std::env::consts::OS, groups.len(), paths.owner_file().exists(), paths.daemon_file().exists()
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
