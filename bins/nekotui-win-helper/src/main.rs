use anyhow::{Context, Result};
use clap::Parser;
use std::path::PathBuf;
#[derive(Debug, Parser)]
#[command(name = "nekotui-win-helper", hide = true)]
struct Args {
    #[arg(long)]
    tun_supervisor: bool,
    #[arg(long)]
    config: PathBuf,
    #[arg(long)]
    sing_box: PathBuf,
}
fn main() -> Result<()> {
    let args = Args::parse();
    if !cfg!(windows) {
        return Err(anyhow::anyhow!(
            "Windows TUN helper can run only on Windows"
        ));
    }
    if !args.tun_supervisor {
        return Err(anyhow::anyhow!("only --tun-supervisor mode is accepted"));
    }
    let paths = neko_platform::AppPaths::resolve().map_err(anyhow::Error::msg)?;
    let config = args.config.canonicalize().context("canonicalize config")?;
    let runtime = paths
        .runtime_dir
        .canonicalize()
        .context("canonicalize runtime root")?;
    if !config.starts_with(&runtime) {
        return Err(anyhow::anyhow!("config path is outside owned runtime root"));
    }
    let status = std::process::Command::new(&args.sing_box)
        .arg("run")
        .arg("-c")
        .arg(&config)
        .status()
        .context("start TUN sing-box")?;
    if !status.success() {
        return Err(anyhow::anyhow!("TUN sing-box exited with {status}"));
    }
    Ok(())
}
