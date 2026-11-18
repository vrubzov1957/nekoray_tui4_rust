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
#[allow(deprecated)]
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
// The daemon resolves the deprecated `usque` engine for the TUN process list only; MASQUE runs on
// Xray (`ADR-0203`), and this call is removed with the resolver next release.
#[allow(deprecated)]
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
    // The record the previous build wrote is now a second, older truth about where this API is. It
    // cannot name a live process: this one holds the owner lock, and a daemon takes that lock before
    // it advertises itself. Removing it means the client's compatibility read (`nekotui`'s discovery
    // lookup) cannot prefer a stale record over the one just written (`ADR-0202`).
    let _ = std::fs::remove_file(paths.legacy_daemon_file());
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

/// The token every client must present, creating one only when this installation has no usable one.
///
/// Four states, each a separate decision:
///
/// * **A non-empty file** is used as it is. A token is generated once and then only read, so a
///   restart must not rotate it — every client of the running daemon reads this exact value.
/// * **An empty (or blank) file** is replaced. That is a torn write or a person's edit, and an empty
///   bearer token authenticates nobody: there is no client to keep working, and refusing to start
///   would leave an installation that cannot be repaired from inside the product.
/// * **No file, but one in the pre-iteration-73 location** is adopted and the old copy removed
///   (`ADR-0202`). This is the upgrade path: a TUI built before the move pairs with the same daemon,
///   and the first daemon started by this build keeps the value the previous one used, so an upgrade
///   does not lock anybody out.
/// * **Anything else** mints 256 bits from the CSPRNG.
///
/// The write goes through a temporary file in the same directory. The token is read by other
/// processes, and a reader that saw a half-written file would present a prefix and be refused.
fn load_or_create_token(paths: &AppPaths) -> Result<String> {
    if let Some(token) = read_token(&paths.token_file())? {
        return Ok(token);
    }
    let legacy = paths.legacy_token_file();
    if let Some(token) = read_token(&legacy)? {
        write_token(&paths.token_file(), &token)?;
        // A credential has one home; a leftover copy is a second place to look and a second place to
        // leak from. Best-effort, because the value is already stored safely: a failed tidy-up is not
        // a reason to refuse a start.
        let _ = std::fs::remove_file(&legacy);
        tracing::info!(
            from = %legacy.display(),
            "adopted the daemon token from the pre-migration location"
        );
        return Ok(token);
    }
    let token = hex::encode(rand::random::<[u8; 32]>());
    write_token(&paths.token_file(), &token)?;
    Ok(token)
}

/// The token in `path`, or `None` when there is no usable one.
///
/// A missing file and an empty or whitespace-only file are the same answer, because they are the same
/// fact for authentication: there is nothing a client could present. The caller decides what that
/// means — "mint one" for the daemon, "this daemon cannot be authenticated" for a client. Any other
/// I/O error is returned, because "the question could not be answered" is not "there is no token".
fn read_token(path: &Path) -> Result<Option<String>> {
    match std::fs::read_to_string(path) {
        Ok(text) if !text.trim().is_empty() => Ok(Some(text.trim().to_owned())),
        Ok(_) => Ok(None),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error).with_context(|| format!("read {}", path.display())),
    }
}

/// Write `token` into `path`, owner-only, through a temporary file in the same directory.
fn write_token(path: &Path, token: &str) -> Result<()> {
    let temporary = path.with_extension("token.tmp");
    let mut file = std::fs::OpenOptions::new()
        .create(true)
        .truncate(true)
        .write(true)
        .open(&temporary)
        .with_context(|| format!("create {}", temporary.display()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        file.set_permissions(std::fs::Permissions::from_mode(0o600))?;
    }
    file.write_all(token.as_bytes())?;
    file.sync_all()?;
    drop(file);
    install_file(&temporary, path)
}

/// Move a fully written `temporary` file onto `path`.
///
/// `fs::rename` replaces an existing file on Unix and refuses to on Windows, where the file that
/// exists is exactly the kind this code writes over: a stale `daemon.json` from a daemon that was
/// killed, or the empty `daemon.token` a torn write left. There is one daemon per installation
/// (`OwnerLock`), so clearing the destination first has no competing writer.
fn install_file(temporary: &Path, path: &Path) -> Result<()> {
    if path.exists() {
        std::fs::remove_file(path).with_context(|| format!("replace {}", path.display()))?;
    }
    std::fs::rename(temporary, path).with_context(|| format!("install {}", path.display()))?;
    Ok(())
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
    install_file(&tmp, &path)
}

fn install_root() -> PathBuf {
    std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(Path::to_path_buf))
        .unwrap_or_else(|| PathBuf::from("."))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch_paths(label: &str) -> (AppPaths, PathBuf) {
        let root =
            std::env::temp_dir().join(format!("nekotuid-token-{label}-{}", std::process::id()));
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

    /// A first start has nothing to adopt and nothing to keep, so it mints 256 bits.
    #[test]
    fn a_first_start_mints_a_token_where_every_client_looks_for_it() {
        let (paths, root) = scratch_paths("mint");
        let token = load_or_create_token(&paths).expect("mint a token");
        assert_eq!(token.len(), 64, "32 bytes, hex: {token}");
        assert_eq!(
            std::fs::read_to_string(paths.token_file()).expect("read"),
            token
        );
        assert!(!paths.legacy_token_file().exists());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(paths.token_file())
                .expect("stat")
                .permissions()
                .mode()
                & 0o777;
            assert_eq!(
                mode, 0o600,
                "the bearer token must not be group/world readable"
            );
        }
        let _ = std::fs::remove_dir_all(root);
    }

    /// A restart must not rotate the credential out from under the clients of the same installation.
    #[test]
    fn a_restart_keeps_the_token_it_found() {
        let (paths, root) = scratch_paths("stable");
        let first = load_or_create_token(&paths).expect("mint");
        let second = load_or_create_token(&paths).expect("read");
        assert_eq!(first, second);
        let _ = std::fs::remove_dir_all(root);
    }

    /// The upgrade path (`ADR-0202`): the value the previous daemon used is adopted, not replaced.
    #[test]
    fn an_upgrade_adopts_the_token_from_the_pre_migration_location() {
        let (paths, root) = scratch_paths("adopt");
        let previous = "ab".repeat(32);
        std::fs::write(paths.legacy_token_file(), &previous).expect("write the legacy token");
        let adopted = load_or_create_token(&paths).expect("adopt");
        assert_eq!(adopted, previous);
        assert_eq!(
            std::fs::read_to_string(paths.token_file()).expect("read the adopted copy"),
            previous
        );
        assert!(
            !paths.legacy_token_file().exists(),
            "a credential has one location"
        );
        let _ = std::fs::remove_dir_all(root);
    }

    /// An empty file authenticates nobody, so nothing is preserved by refusing to start over it.
    #[test]
    fn an_empty_token_file_is_replaced_rather_than_served() {
        let (paths, root) = scratch_paths("empty");
        std::fs::write(paths.token_file(), b"  \n").expect("write a blank token");
        let token = load_or_create_token(&paths).expect("mint over the blank file");
        assert_eq!(token.len(), 64, "32 bytes, hex: {token}");
        assert_eq!(
            std::fs::read_to_string(paths.token_file()).expect("read"),
            token
        );
        assert!(!paths.token_file().with_extension("token.tmp").exists());
        let _ = std::fs::remove_dir_all(root);
    }

    /// A discovery record left by a killed daemon is the file that exists on the next start — on
    /// every platform, including the one where `rename` refuses to replace it.
    #[test]
    fn a_stale_discovery_record_is_replaced() {
        let (paths, root) = scratch_paths("discovery");
        std::fs::write(paths.daemon_file(), b"{\"schema\":1}").expect("leave a stale record");
        let addr: SocketAddr = "127.0.0.1:47310".parse().expect("addr");
        write_discovery(&paths, InstanceId::new(), addr).expect("write over it");
        let text = std::fs::read_to_string(paths.daemon_file()).expect("read");
        assert!(text.contains("47310"), "{text}");
        let _ = std::fs::remove_dir_all(root);
    }
}
