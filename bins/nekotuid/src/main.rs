use anyhow::{Context, Result};
use clap::{Parser, Subcommand};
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

#[derive(Debug, Parser)]
#[command(name = "nekotuid", version)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}
#[derive(Debug, Subcommand)]
enum Command {
    Run {
        #[arg(long, default_value = "127.0.0.1:47310")]
        addr: SocketAddr,
    },
    Service {
        #[command(subcommand)]
        action: ServiceAction,
    },
}
#[derive(Debug, Subcommand)]
enum ServiceAction {
    Status,
    Install,
    Uninstall,
    Start,
    Stop,
    Autostart { value: String },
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

#[tokio::main]
async fn main() -> Result<()> {
    let cli = Cli::parse();
    match cli.command {
        Command::Run { addr } => run(addr).await,
        Command::Service { action } => service(action),
    }
}
async fn run(addr: SocketAddr) -> Result<()> {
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
    let instance = InstanceId::new();
    let _owner =
        OwnerLock::acquire(&paths, OwnerKind::Daemon, instance).map_err(anyhow::Error::msg)?;
    let db = DbHandle::open(paths.db_file()).map_err(anyhow::Error::msg)?;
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
    println!("nekotuid listening on http://{actual}");
    let server = ApiServer::serve_listener(app.clone(), token, listener);
    tokio::select! {
        result = server => result.map_err(anyhow::Error::msg)?,
        () = shutdown_signal() => { let _ = app.stop_runtime().await; }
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
    let _ = tokio::signal::ctrl_c().await;
}
fn service(action: ServiceAction) -> Result<()> {
    match action {
        ServiceAction::Status => println!(
            "{:?}",
            neko_platform::service::status().map_err(anyhow::Error::msg)?
        ),
        ServiceAction::Install => {
            neko_platform::service::perform(neko_domain::ServiceAction::Install)
                .map_err(anyhow::Error::msg)?;
            println!("service definition installed with autostart enabled");
        }
        ServiceAction::Uninstall => {
            neko_platform::service::uninstall().map_err(anyhow::Error::msg)?;
            println!("service definition removed");
        }
        ServiceAction::Start => {
            neko_platform::service::start().map_err(anyhow::Error::msg)?;
            println!("service start requested");
        }
        ServiceAction::Stop => {
            neko_platform::service::stop().map_err(anyhow::Error::msg)?;
            println!("service stop requested");
        }
        ServiceAction::Autostart { value } => {
            let enabled = match value.as_str() {
                "on" => true,
                "off" => false,
                _ => return Err(anyhow::anyhow!("autostart expects on|off")),
            };
            neko_platform::service::set_autostart(enabled).map_err(anyhow::Error::msg)?;
            println!("autostart {}", if enabled { "enabled" } else { "disabled" });
        }
    }
    Ok(())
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
