use anyhow::{Context, Result};
use clap::{Parser, Subcommand};
use neko_api::{Client, RemoteClient};
use neko_control::{AppService, AppServiceConfig};
use neko_domain::{BackendMode, InstanceId, RuntimeOwner};
use neko_platform::{AppConfig, AppPaths, OwnerLock, ProcessIdentity, owner_lock::OwnerKind};
use neko_runtime::{RuntimeManager, SingBoxResolver};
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
    #[arg(long, conflicts_with = "remote")]
    embedded: bool,
    #[arg(long, conflicts_with = "embedded")]
    remote: bool,
    #[arg(long)]
    no_effects: bool,
    #[arg(long)]
    safe: bool,
    #[command(subcommand)]
    command: Option<Command>,
}
#[derive(Debug, Subcommand)]
enum Command {
    Doctor {
        #[arg(long)]
        bundle: Option<PathBuf>,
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
    init_tracing();
    let paths = AppPaths::resolve().map_err(anyhow::Error::msg)?;
    paths.ensure().map_err(anyhow::Error::msg)?;
    match cli.command {
        Some(Command::Doctor { bundle }) => return doctor(&paths, bundle).await,
        Some(Command::Migrate { from, dry_run }) => return migrate(&paths, &from, dry_run).await,
        Some(Command::Update { check: _ }) => {
            println!(
                "update manifest client is packaged in xtask/release flow; this bootstrap does not mutate installations"
            );
            return Ok(());
        }
        None => {}
    }
    let mut cfg = AppConfig::load_or_create(&paths).map_err(anyhow::Error::msg)?;
    if cli.no_effects || cli.safe {
        cfg.effects = neko_platform::EffectsMode::Off;
    }
    let (_owner, client) = if cli.remote {
        (None, Client::Remote(require_remote(&paths).await?))
    } else if cli.embedded {
        let (owner, client) = embedded(&paths, cfg).await?;
        (Some(owner), client)
    } else {
        match try_remote(&paths).await? {
            Some(remote) => (None, Client::Remote(remote)),
            None => {
                let (owner, client) = embedded(&paths, cfg).await?;
                (Some(owner), client)
            }
        }
    };
    neko_tui::run(client).await.map_err(anyhow::Error::msg)?;
    Ok(())
}

async fn embedded(paths: &AppPaths, cfg: AppConfig) -> Result<(OwnerLock, Client)> {
    let instance = InstanceId::new();
    let owner =
        OwnerLock::acquire(paths, OwnerKind::EmbeddedTui, instance).map_err(anyhow::Error::msg)?;
    let db = DbHandle::open(paths.db_file()).map_err(anyhow::Error::msg)?;
    let resolver = SingBoxResolver {
        install_root: install_root(),
        release_mode: false,
    };
    let sing = resolver
        .resolve(&cfg)
        .map_err(anyhow::Error::msg)
        .context("sing-box is required; run `just sing-box`")?;
    let runtime = RuntimeManager::spawn(
        paths.clone(),
        sing.clone(),
        RuntimeOwner::EmbeddedTui,
        cfg.socks_port,
        cfg.controller_port,
        cfg.linux_tun_auto_redirect,
    );
    let app = AppService::new(
        AppServiceConfig {
            mode: BackendMode::Embedded,
            app_version: env!("CARGO_PKG_VERSION").into(),
            sing_box_version: Some(sing.version),
            instance_id: instance,
            paths: paths.clone(),
            app_config: cfg,
        },
        db,
        runtime,
    )
    .await
    .map_err(anyhow::Error::msg)?;
    Ok((owner, Client::Embedded(app)))
}
async fn try_remote(paths: &AppPaths) -> Result<Option<RemoteClient>> {
    let record = match read_daemon(paths) {
        Ok(v) => v,
        Err(_) => return Ok(None),
    };
    if record.schema != 1 || record.api_major != 1 {
        return Err(anyhow::anyhow!("daemon API is incompatible"));
    }
    let token = std::fs::read_to_string(paths.token_file()).context("read daemon token")?;
    let remote = RemoteClient::new(format!("http://{}", record.addr), token.trim().to_string())
        .map_err(anyhow::Error::msg)?;
    match tokio::time::timeout(
        Duration::from_millis(750),
        Client::Remote(remote.clone()).info(),
    )
    .await
    {
        Ok(Ok(info)) if info.api_major == 1 => Ok(Some(remote)),
        _ => {
            if ProcessIdentity::inspect(record.pid)
                .map_err(anyhow::Error::msg)?
                .is_some_and(|p| p.start_id == record.process_start_id)
            {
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
        .and_then(|p| p.parent().map(Path::to_path_buf))
        .unwrap_or_else(|| PathBuf::from("."))
}
fn init_tracing() {
    let filter = std::env::var("NEKOTUI_LOG").unwrap_or_else(|_| "info".into());
    let _ = tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_target(false)
        .try_init();
}
async fn doctor(paths: &AppPaths, bundle: Option<PathBuf>) -> Result<()> {
    let cfg = AppConfig::load_or_create(paths).map_err(anyhow::Error::msg)?;
    let db = DbHandle::open(paths.db_file()).map_err(anyhow::Error::msg)?;
    let groups = db.list_groups().await.map_err(anyhow::Error::msg)?;
    let current = db.current_group().await.map_err(anyhow::Error::msg)?;
    println!(
        "nekotui doctor\nversion: {}\nplatform: {}\nconfig: OK ({})\ndb: OK ({} groups)\ncurrent_group: {:?}\nowner_lock: {}\ndaemon_discovery: {}\nsing-box configured: {}",
        env!("CARGO_PKG_VERSION"),
        std::env::consts::OS,
        paths.config_file().display(),
        groups.len(),
        current,
        paths.owner_file().exists(),
        paths.daemon_file().exists(),
        cfg.sing_box_path
            .as_deref()
            .unwrap_or("bundled/dev override")
    );
    if let Some(path) = bundle {
        std::fs::write(
            &path,
            format!(
                "NekoTUI diagnostic summary\nversion={}\nplatform={}\ngroups={}\n",
                env!("CARGO_PKG_VERSION"),
                std::env::consts::OS,
                groups.len()
            ),
        )
        .with_context(|| format!("write {}", path.display()))?;
        println!("diagnostic summary written: {}", path.display());
    }
    Ok(())
}
async fn migrate(_paths: &AppPaths, from: &Path, dry_run: bool) -> Result<()> {
    if !from.exists() {
        return Err(anyhow::anyhow!(
            "migration source does not exist: {}",
            from.display()
        ));
    }
    println!("legacy migration source detected: {}", from.display());
    println!(
        "dry_run={dry_run}. Automated legacy Go schema conversion is intentionally blocked until provenance/schema fixtures are supplied; source was not modified."
    );
    Ok(())
}
