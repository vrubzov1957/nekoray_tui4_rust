//! The console entry point: the CLI a person types.
//!
//! The daemon body lives in the crate's library, because the Windows service registration starts
//! the *windowless* sibling (`nekotuid-background`) instead of this binary (`ADR-0162`). `run` here
//! is the same daemon, in this terminal, which is what `just dev --daemon` and a developer reading
//! a panic both need.

use anyhow::Result;
use clap::{Parser, Subcommand};
use nekotuid::{Announce, DEFAULT_ADDR, run_daemon};
use std::net::SocketAddr;

#[derive(Debug, Parser)]
#[command(name = "nekotuid", version)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Debug, Subcommand)]
enum Command {
    /// Run the daemon in this terminal (the service starts `nekotuid-background` instead).
    Run {
        #[arg(long, default_value = DEFAULT_ADDR)]
        addr: SocketAddr,
    },
    /// Install, start, stop or inspect the per-user service registration.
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

#[tokio::main]
async fn main() -> Result<()> {
    let cli = Cli::parse();
    match cli.command {
        Command::Run { addr } => run_daemon(addr, Announce::Stdout).await,
        Command::Service { action } => service(action),
    }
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
