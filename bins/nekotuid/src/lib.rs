//! The daemon body, shared by the two entry points.
//!
//! `nekotuid` is the console binary — the CLI a person types (`run`, `service …`). The Windows
//! service registration does **not** start it: Task Scheduler launches its action in the user's
//! interactive session, where a console-subsystem program is given a console window, and closing
//! that window delivers `CTRL_CLOSE_EVENT` and ends the daemon with `STATUS_CONTROL_C_EXIT` while
//! its engines keep running. `nekotuid-background` is the same daemon compiled as a GUI-subsystem
//! executable: no console is ever allocated, so there is no window to close (`ADR-0162`).
//!
//! One body and two entry points, rather than two programs: the only difference that is allowed to
//! exist between them is how the bound address is announced, and that is an argument.

use anyhow::{Context, Result};
use neko_api::ApiServer;
use neko_control::{AppService, AppServiceConfig};
use neko_domain::{BackendMode, InstanceId, RuntimeOwner};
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
use serde::Serialize;
use std::{
    io::Write,
    net::SocketAddr,
    path::{Path, PathBuf},
};

/// The address the daemon listens on unless `--addr` says otherwise.
///
/// A constant because two binaries and the service task definition all default to it; the task XML
/// passes no argument at all, so the value here *is* the registered address.
pub const DEFAULT_ADDR: &str = "127.0.0.1:47310";

/// How the daemon announces the address it bound.
///
/// This is the one thing the two entry points do differently, so it is the one thing they pass in.
/// A windowless process has no stdout: writing to it is at best a no-op and at worst a panic on a
/// closed handle, and either way nobody is looking.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Announce {
    /// The console binary, whose user is watching this terminal.
    Stdout,
    /// The windowless binary: the file log is the only place a person can read it.
    LogOnly,
}

#[derive(Debug, Serialize)]
struct Discovery {
    schema: u32,
    instance_id: InstanceId,
    addr: String,
    api_major: u32,
    pid: u32,
    process_start_id: String,
}

/// Run the daemon until it is asked to stop.
///
/// # Errors
///
/// Anything that prevents the daemon from serving: an unusable application home, a runtime this
/// installation does not own, a missing sing-box, an address that cannot be bound.
pub async fn run_daemon(addr: SocketAddr, announce: Announce) -> Result<()> {
    if !addr.ip().is_loopback() {
        return Err(anyhow::anyhow!("daemon address must be loopback"));
    }
    let paths = AppPaths::resolve().map_err(anyhow::Error::msg)?;
    paths.ensure().map_err(anyhow::Error::msg)?;
    let cfg = AppConfig::load_or_create(&paths).map_err(anyhow::Error::msg)?;
    let logging = init_logging(&paths, cfg.file_log_mode, LogComponent::Daemon, true)
        .map_err(anyhow::Error::msg)?;
    tracing::info!(
        full_log = ?logging.paths().full,
        lite_log = %logging.paths().lite.display(),
        import_log = %logging.paths().import.display(),
        "daemon file logging initialized"
    );
    // See `AppConfig::restore_note`: the policy variable is read before this subscriber exists, so a
    // mistyped one would otherwise leave no trace anywhere.
    if let Some(note) = cfg.restore_note.as_deref() {
        tracing::warn!("{note}");
    }
    let instance = InstanceId::new();
    let _owner =
        OwnerLock::acquire(&paths, OwnerKind::Daemon, instance).map_err(anyhow::Error::msg)?;
    let db = DbHandle::open(paths.db_file()).map_err(anyhow::Error::msg)?;
    // Before anything is started: a journalled engine left by a daemon that died is stopped here,
    // by identity, on every platform. This is what makes an abruptly killed daemon recoverable
    // instead of permanently blocking the next start.
    let recovery = neko_control::runtime_recovery::recover_before_runtime_start(&db, &paths)
        .await
        .map_err(anyhow::Error::msg)?;
    if recovery.stopped > 0 || recovery.stale_files_removed > 0 {
        tracing::warn!(
            stopped = recovery.stopped,
            stale_files_removed = recovery.stale_files_removed,
            "recovered stale managed runtime before daemon startup"
        );
    }
    // See `nekotui`'s embedded path: a declined row no longer stops startup (`ADR-0174`), so each
    // one's reason and pid are the only record that the engine was left running.
    for warning in &recovery.warnings {
        tracing::warn!("{warning}");
    }
    let resolver = SingBoxResolver {
        install_root: install_root(),
        release_mode: false,
    };
    let sing = resolver
        .resolve(&cfg)
        .map_err(anyhow::Error::msg)
        .context("sing-box is required; run `just sing-box`")?;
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
    // Resolved once, beside Xray: the coordinator must not search for a binary per apply
    // (handbook §13.2). `None` is an ordinary state — nothing is installed.
    //
    // Gated with the subsystem (`ADR-0084`), with the `spawn` argument and the
    // `AppServiceConfig` field below. The daemon is the process that owns the sidecar, so this is
    // the one place a remote `warp up` would have got its engine from.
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
        usque,
        // The raw-tier engine is resolved lazily by the coordinator, on the first `ZapretApply`, so
        // an installation without zapret pays nothing at startup and gains no new startup failure
        // mode. Only the *search* is deferred: it is the one step that must not repeat per apply.
        ZapretEngineResolver {
            install_root: install_root(),
            release_mode: false,
        },
        // The daemon runtime is the one that must survive the UI, so on macOS its raw tier is the
        // installed system service (D1); off macOS the placement is ignored and the engine is this
        // process's child, which is already the whole lifecycle there.
        ZapretPlacement::Service,
        RuntimeOwner::Daemon,
        instance,
        cfg.socks_port,
        cfg.controller_port,
        cfg.linux_tun_auto_redirect,
    );
    let app = AppService::new(
        AppServiceConfig {
            mode: BackendMode::Daemon,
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
            recover_runtime: true,
            zapret_runtime: neko_runtime::zapret::runtime_from_env(),
        },
        db,
        runtime,
    )
    .await
    .map_err(anyhow::Error::msg)?;
    let token = load_or_create_token(&paths)?;
    let listener = tokio::net::TcpListener::bind(addr)
        .await
        .context("bind daemon API")?;
    let actual = listener.local_addr()?;
    write_discovery(&paths, instance, actual)?;
    tracing::info!(addr = %actual, "daemon listening");
    if announce == Announce::Stdout {
        println!("nekotuid listening on http://{actual}");
    }
    let server = ApiServer::serve_listener(app.clone(), token, listener);
    tokio::select! {
        result = server => result.map_err(anyhow::Error::msg)?,
        () = shutdown_signal() => {
            // The windowless binary has no console, so the only console events it can ever
            // receive are `CTRL_LOGOFF_EVENT` and `CTRL_SHUTDOWN_EVENT` — the session itself is
            // ending. A graceful stop there spawns console children (the WARP sidecar's
            // `taskkill`, and anything else the teardown reaches for) into a session that is
            // already being torn down: each child fails to initialize with `0xC0000142` and
            // Windows announces it with an error dialog on the way out. The teardown is also
            // moot — logoff and shutdown terminate every process in the session, engines
            // included — and the aftermath is exactly what the identity-checked journal
            // recovery at the next start exists for. So the windowless binary skips it and
            // exits; only the console binary, whose `ctrl_c` is a person in a terminal, runs
            // the graceful stop.
            if announce == Announce::Stdout {
                // The **handoff** stop: this process is going away, and whatever starts next is the
                // one that brings the session back, so the auto snapshot must survive the teardown
                // (`ADR-0166`). A user's `Reset runtime` is the other call and does clear it.
                let _ = app.stop_runtime_for_handoff().await;
            }
        }
    }
    let _ = std::fs::remove_file(paths.daemon_file());
    Ok(())
}

async fn shutdown_signal() {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{SignalKind, signal};
        if let Ok(mut term) = signal(SignalKind::terminate()) {
            tokio::select! {_ = tokio::signal::ctrl_c()=>{}, _ = term.recv()=>{}};
            return;
        }
    }
    // Windows: Ctrl+C is the only console event this daemon can receive, and the windowless
    // binary has no console to receive one on. A handler that could not be installed is therefore
    // **not** a shutdown request — reading the error as one would make the service exit the moment
    // it started, which is a far worse failure than ignoring it. Nothing else ends this future:
    // `service stop` terminates the task, and that path never reaches this function.
    if tokio::signal::ctrl_c().await.is_err() {
        std::future::pending::<()>().await;
    }
}

fn load_or_create_token(paths: &AppPaths) -> Result<String> {
    let path = paths.token_file();
    if path.exists() {
        return Ok(std::fs::read_to_string(path)?.trim().to_string());
    }
    let token = hex::encode(rand::random::<[u8; 32]>());
    let mut f = std::fs::OpenOptions::new()
        .create_new(true)
        .write(true)
        .open(path)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        f.set_permissions(std::fs::Permissions::from_mode(0o600))?;
    }
    f.write_all(token.as_bytes())?;
    f.sync_all()?;
    Ok(token)
}

fn write_discovery(paths: &AppPaths, instance_id: InstanceId, addr: SocketAddr) -> Result<()> {
    let proc = ProcessIdentity::current().map_err(anyhow::Error::msg)?;
    let d = Discovery {
        schema: 1,
        instance_id,
        addr: addr.to_string(),
        api_major: 1,
        pid: proc.pid,
        process_start_id: proc.start_id,
    };
    let path = paths.daemon_file();
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, serde_json::to_vec_pretty(&d)?)?;
    std::fs::rename(tmp, path)?;
    Ok(())
}

fn install_root() -> PathBuf {
    std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(Path::to_path_buf))
        .unwrap_or_else(|| PathBuf::from("."))
}
