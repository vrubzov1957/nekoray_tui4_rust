//! The windowless daemon: what the Windows service registration starts.
//!
//! # Why this binary exists
//!
//! Task Scheduler launches a task's action in the logged-on user's interactive session. A
//! *console*-subsystem program started there is given a console window, and closing that window
//! delivers `CTRL_CLOSE_EVENT` to the process group: the daemon exits with
//! `STATUS_CONTROL_C_EXIT` (`0xC000013A`) while the engines it started keep running and keep their
//! listening sockets. That was the reported defect — the "service" was a closable terminal, and the
//! orphaned engine then blocked every later start.
//!
//! A **GUI**-subsystem executable is never given a console, so there is no window to close. This
//! crate is that executable: same daemon body (`nekotuid::run_daemon`), no console.
//!
//! The console binary `nekotuid` still exists and still runs the daemon in a terminal — for
//! `just dev --daemon`, for the macOS/Linux service definitions, and for anyone reading a panic.
//! Only the Windows registration points here (`ADR-0162`).
//!
//! Nothing is printed: a windowless process has no stdout, and the file log under the platform's
//! log directory is where a person reads what happened.

// The whole point of the binary. `cfg_attr` rather than a bare attribute so the other two platforms
// build the same source: there, this line does nothing and the binary behaves like `nekotuid run`.
#![cfg_attr(windows, windows_subsystem = "windows")]

use anyhow::Result;
use clap::Parser;
use nekotuid::{Announce, DEFAULT_ADDR, run_daemon};
use std::net::SocketAddr;

#[derive(Debug, Parser)]
#[command(name = "nekotuid-background", version)]
struct Cli {
    /// Accepted for symmetry with `nekotuid run`, which is the spelling the macOS and Linux unit
    /// definitions use; the task definition passes `run` too, so both entry points take the same
    /// argument list.
    #[arg(value_name = "COMMAND")]
    command: Option<String>,
    #[arg(long, default_value = DEFAULT_ADDR)]
    addr: SocketAddr,
}

#[tokio::main]
async fn main() -> Result<()> {
    let cli = Cli::parse();
    if let Some(command) = cli.command.as_deref()
        && command != "run"
    {
        return Err(anyhow::anyhow!(
            "unknown command {command:?}: this binary only runs the daemon"
        ));
    }
    let result = run_daemon(cli.addr, Announce::LogOnly).await;
    // A windowless process that fails to start says nothing on a console that does not exist, so
    // the last line of the file log is the whole diagnosis. `run_daemon` has already initialised
    // logging by the time anything here can fail, except for the failure to initialise it.
    if let Err(error) = &result {
        tracing::error!(%error, "daemon exited with an error");
    }
    result
}
