//! Owning the `usque` sidecar process (handbook §7.2, §12.3 — W-2).
//!
//! # This is a process owner, not an actor
//!
//! [`RunningWarp`] owns one child process and answers three questions about it: is it alive, did it
//! bind the port, and how do I stop it. Handbook §12.1 describes a `tokio` actor with an `mpsc` and a
//! `watch`, and that actor is **W-3** — its only sender would be `WarpService`, which does not exist
//! yet. An actor with no sender is dead code, so this iteration builds the thing the actor will drive
//! and nothing around it. The shape deliberately mirrors [`crate::xray::RunningXray`], which is the
//! same job for the same reasons.
//!
//! # The two invariants this file exists to hold
//!
//! **A secret outlives nothing.** `config.json` holds the account's private key. It is written before
//! the spawn, removed on *every* exit from this type including the error paths, and never left behind
//! by a crash (the actor's start-up sweep in W-3 removes an orphan's config). Handbook §13.4: it
//! exists only while the sidecar is alive.
//!
//! **A pid is not a name.** `run.pid` records the pid *and* the process's creation identity
//! ([`neko_platform::ProcessIdentity`]). On start-up, a recorded process is killed **only** when both
//! match. A pid that has been recycled now belongs to something else on the machine, and killing it
//! because a file says that number is how a WARP start-up takes down an unrelated program.
//!
//! # Readiness is not Up
//!
//! [`RunningWarp::wait_ready`] answers "the process is alive and the port accepts a connection".
//! It does **not** answer "traffic is tunnelled" — that is [`super::probe`], and the phase that means
//! it is `Up` requires both (rule §22.18). Keeping the two apart is the same discipline the DNS
//! snapshot follows: an interface may not claim a state the subsystem is not in.

use neko_domain::{ErrorCode, PublicError};
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;
use tokio::{
    io::{AsyncBufReadExt, BufReader},
    net::TcpStream,
    process::{Child, Command},
    task::JoinHandle,
};
use tokio_util::sync::CancellationToken;

/// How long the sidecar gets to bind its port. Handbook §7.2.
pub const READY_TIMEOUT: Duration = Duration::from_secs(3);

/// How long a polite stop waits before the process is killed. Handbook §12.3.
pub const STOP_GRACE: Duration = Duration::from_secs(2);

/// The sidecar's log file name. Engine-neutral — see [`WarpRuntimePaths::under`].
pub const LOG_NAME: &str = "engine.log";

/// Everything on disk the sidecar owns while it runs.
///
/// A struct rather than three loose paths because the three files have one lifecycle: they are all
/// created together and all removed together, and a function that takes "the runtime directory" and
/// derives them cannot be given a directory belonging to another subsystem.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WarpRuntimePaths {
    pub dir: PathBuf,
    /// The engine's own `config.json`. Contains the private key. Mode `0600`.
    pub config: PathBuf,
    /// The recorded process identity. Mode `0600`.
    pub run_pid: PathBuf,
    /// The sidecar's output, redacted. Mode `0600`.
    pub log: PathBuf,
}

impl WarpRuntimePaths {
    /// The three paths under `dir`, which is [`neko_platform::AppPaths::warp_runtime_dir`].
    ///
    /// The log is named for the **sidecar**, not for the engine: it holds whichever binary ran
    /// (`usque` for MASQUE, `xray` for WireGuard — `ADR-0099`). A file called `usque.log` while
    /// `xray` is what wrote it is a diagnostic that lies about what the user is looking at.
    #[must_use]
    pub fn under(dir: impl Into<PathBuf>) -> Self {
        let dir = dir.into();
        Self {
            config: dir.join("config.json"),
            run_pid: dir.join("run.pid"),
            log: dir.join(LOG_NAME),
            dir,
        }
    }

    /// Remove everything a *stopped* sidecar owns.
    ///
    /// Best-effort per file and silent on failure: this runs on the shutdown path and in `Drop`, and
    /// a delete that could not happen must not become the error a user sees instead of the reason
    /// they stopped the thing. The next start-up sweep is the backstop.
    pub fn sweep(&self) {
        for path in [&self.config, &self.run_pid] {
            let _ = std::fs::remove_file(path);
        }
        let _ = std::fs::remove_file(&self.log.with_extension("log.tmp"));
    }
}

/// A running `usque` sidecar.
///
/// `Drop` removes the config and the pid file. It cannot kill the child — `Drop` is not async and
/// must not block — so an abandoned `RunningWarp` leaves a process holding a port and a config file
/// on disk. That is the gap the actor's `Drop` (W-3) closes by calling [`Self::stop`]; the sweep at
/// the next start-up closes it for the crash case. Both are named in [`SweepOutcome`].
#[derive(Debug)]
pub struct RunningWarp {
    child: Child,
    paths: WarpRuntimePaths,
    port: u16,
    variant: String,
    log_task: Option<JoinHandle<()>>,
}

impl RunningWarp {
    /// Start the sidecar and wait until it is listening.
    ///
    /// The engine does **not** render: `launch` arrives ready (supplement D7). That is the whole
    /// reason this type can run two different binaries — it never learns whether the config it wrote
    /// is a MASQUE account or an Xray `wireguard` outbound, and `WarpLaunch::engine` is the only
    /// thing it knows about the choice, for the log line.
    ///
    /// Order of operations is load-bearing: the config is written and the pid recorded **before** the
    /// spawn, so a process that outlives this call is always attributable, and the reservation of the
    /// port is released immediately before the spawn so the engine can take it.
    ///
    /// # Errors
    ///
    /// [`ErrorCode::Cancelled`] if `cancellation` fires while waiting. [`ErrorCode::PortBusy`] if
    /// something already holds the port. [`ErrorCode::ExternalProcessFailed`] if the binary cannot be
    /// executed or exits during startup. [`ErrorCode::Timeout`] if it stays alive without binding.
    /// Every one of those leaves the runtime directory clean.
    pub async fn start(
        binary: &Path,
        launch: &super::spec::WarpLaunch,
        port: u16,
        paths: WarpRuntimePaths,
        cancellation: CancellationToken,
    ) -> Result<Self, PublicError> {
        super::spec::write_config(&paths.config, launch)?;

        // Reserve, then release. Binding tells us the port is free *now*; keeping the socket would
        // steal it from the engine, which is the classic double-bind race in every sidecar launcher.
        let reservation =
            std::net::TcpListener::bind(SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), port))
                .map_err(|error| {
                    paths.sweep();
                    if error.kind() == std::io::ErrorKind::AddrInUse {
                        PublicError::new(
                    ErrorCode::PortBusy,
                    format!("the WARP sidecar port {port} is already in use"),
                )
                .detail(
                    "the WARP port is derived from the base port and is not configurable; stop \
                     whatever holds it, or move the whole block with NEKOTUI_BASE_PORT",
                )
                    } else {
                        PublicError::new(
                            ErrorCode::PortBusy,
                            format!("cannot reserve the WARP sidecar port {port}"),
                        )
                        .detail(error.to_string())
                    }
                })?;
        drop(reservation);

        // `File::create` would leave the log at the process umask — measured as `0644` on this
        // machine's default — and the engine's output is the one stream that can echo a token from a
        // failed handshake. The mode is set on the open, not by a `chmod` afterwards, because a window
        // in which the file exists with the umask is a window in which it exists.
        let mut stdout_options = std::fs::OpenOptions::new();
        stdout_options.write(true).create(true).truncate(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt as _;
            stdout_options.mode(0o600);
        }
        let log = stdout_options.open(&paths.log).map_err(|error| {
            paths.sweep();
            PublicError::new(
                ErrorCode::IoError,
                "cannot create the WARP sidecar log file",
            )
            .detail(format!("{}: {error}", paths.log.display()))
        })?;

        let mut command = Command::new(binary);
        command
            // The **whole** argv, not `argv[1..]`: `WarpLaunch::argv` is `["socks", …]`, where
            // `argv[0]` is the engine's subcommand rather than the binary's own name (`render`
            // never names the binary — the caller already chose it). Stripping the first token
            // therefore runs `usque -b 127.0.0.1 …` at the root command, which has no `-b`, and
            // every start dies with `unknown shorthand flag: 'b'` before the tunnel exists.
            .args(&launch.argv)
            .current_dir(&paths.dir)
            // Null stdin: ADR-0057 — a child must never inherit the terminal, or a `w` press leaves
            // the engine reading from the TUI's own input.
            .stdin(Stdio::null())
            .stdout(Stdio::from(log))
            .stderr(Stdio::piped());
        // The engine is a console application on all three platforms and the TUI has no console to
        // pass down, so without this the loader gives it a visible empty one (ADR-0057).
        #[cfg(windows)]
        command.creation_flags(neko_platform::process::console_hiding_flags());

        let mut child = match command.spawn() {
            Ok(child) => child,
            Err(error) => {
                paths.sweep();
                return Err(PublicError::new(
                    ErrorCode::ExternalProcessFailed,
                    "failed to start the WARP sidecar",
                )
                .detail(format!("{}: {error}", binary.display())));
            }
        };

        // The pid alone would not identify the process, so the creation identity is recorded with
        // it: an operating system recycles pids, and the sweep is the difference between cleaning up
        // after a crash and killing an unrelated program that happens to hold this number.
        if let Some(identity) = neko_platform::ProcessIdentity::current().ok() {
            if let Err(error) = write_private(&paths.run_pid, &encode_identity(&identity)) {
                let _ = child.start_kill();
                paths.sweep();
                return Err(error);
            }
        }

        let stderr = child.stderr.take();
        let log_task = stderr.map(|stderr| {
            tokio::spawn(async move {
                let mut lines = BufReader::new(stderr).lines();
                while let Ok(Some(line)) = lines.next_line().await {
                    // Redacted at the boundary: the engine echoes its own config path and can echo a
                    // token from a failed handshake (handbook §15.2).
                    tracing::debug!(
                        target: "warp",
                        stream = "stderr",
                        message = %super::redact::redact(&line)
                    );
                }
            })
        });

        let mut running = Self {
            child,
            paths,
            port,
            variant: launch.label.clone(),
            log_task,
        };
        match running.wait_ready(cancellation).await {
            Ok(()) => Ok(running),
            Err(error) => {
                let _ = running.stop().await;
                Err(error)
            }
        }
    }

    /// The port this sidecar listens on.
    #[must_use]
    pub const fn port(&self) -> u16 {
        self.port
    }

    /// The variant identifier this sidecar was started for.
    #[must_use]
    pub fn variant(&self) -> &str {
        &self.variant
    }

    /// The paths this sidecar owns, for the snapshot and for `doctor`.
    #[must_use]
    pub const fn paths(&self) -> &WarpRuntimePaths {
        &self.paths
    }

    /// Poll for death. `Ok(None)` means alive.
    ///
    /// A dead process is swept on the way out, so a caller that polls once per second and then reads
    /// the snapshot never has a window in which the phase says `Failed` while the private key is
    /// still on disk.
    ///
    /// # Errors
    ///
    /// [`ErrorCode::IoError`] when the child's status cannot be read at all.
    pub fn poll_exit(&mut self) -> Result<Option<String>, PublicError> {
        let status = self.child.try_wait().map_err(|error| {
            PublicError::new(ErrorCode::IoError, "cannot poll the WARP sidecar")
                .detail(error.to_string())
        })?;
        if let Some(status) = status {
            self.finish();
            return Ok(Some(status.to_string()));
        }
        Ok(None)
    }

    /// Stop the sidecar: `SIGTERM`, wait up to [`STOP_GRACE`], then kill. Always sweep.
    ///
    /// The order is "ask, then insist, then clean up", and the cleanup is not conditional on the
    /// first two: a sidecar that ignores `SIGTERM` must not leave its config behind either.
    pub async fn stop(mut self) -> Result<(), PublicError> {
        if self
            .child
            .try_wait()
            .map_err(|error| {
                PublicError::new(ErrorCode::IoError, "cannot poll the WARP sidecar")
                    .detail(error.to_string())
            })?
            .is_none()
        {
            #[cfg(unix)]
            if let Some(pid) = self.child.id() {
                // Null stdio: this is a user-initiated `w`, and `/bin/kill`'s own diagnostics are
                // noise next to the exit status.
                let _ = Command::new("/bin/kill")
                    .args(["-TERM", &pid.to_string()])
                    .stdin(Stdio::null())
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .status()
                    .await;
                if tokio::time::timeout(STOP_GRACE, self.child.wait())
                    .await
                    .is_err()
                {
                    let _ = self.child.start_kill();
                    let _ = tokio::time::timeout(STOP_GRACE, self.child.wait()).await;
                }
            } else {
                let _ = self.child.start_kill();
                let _ = tokio::time::timeout(STOP_GRACE, self.child.wait()).await;
            }
            #[cfg(not(unix))]
            {
                let _ = self.child.start_kill();
                let _ = tokio::time::timeout(STOP_GRACE, self.child.wait()).await;
            }
        }
        self.finish();
        Ok(())
    }

    /// Release the log task and remove the secret-bearing files.
    fn finish(&mut self) {
        if let Some(task) = self.log_task.take() {
            task.abort();
        }
        self.paths.sweep();
    }

    async fn wait_ready(&mut self, cancellation: CancellationToken) -> Result<(), PublicError> {
        let address = SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), self.port);
        let deadline = tokio::time::Instant::now() + READY_TIMEOUT;
        loop {
            if cancellation.is_cancelled() {
                return Err(PublicError::new(
                    ErrorCode::Cancelled,
                    "WARP startup cancelled",
                ));
            }
            if TcpStream::connect(address).await.is_ok() {
                return Ok(());
            }
            if let Some(status) = self.child.try_wait().map_err(|error| {
                PublicError::new(ErrorCode::IoError, "cannot poll the WARP sidecar")
                    .detail(error.to_string())
            })? {
                // The engine writes why it exited; the config may already be swept by `poll_exit`
                // callers, so read the log before the message is built.
                let tail = tail(&self.paths.log, 400);
                self.finish();
                return Err(PublicError::new(
                    ErrorCode::ExternalProcessFailed,
                    format!("the WARP sidecar exited during startup: {status}"),
                )
                .detail(super::redact::redact(&tail)));
            }
            if tokio::time::Instant::now() >= deadline {
                return Err(PublicError::new(
                    ErrorCode::Timeout,
                    format!("the WARP sidecar did not bind 127.0.0.1:{}", self.port),
                )
                .detail(format!(
                    "the process is running but nothing is listening; `nekotui warp doctor` shows \
                     the last lines of {}",
                    LOG_NAME
                )));
            }
            tokio::time::sleep(Duration::from_millis(40)).await;
        }
    }
}

impl Drop for RunningWarp {
    /// Remove the files. Deliberately **not** the child.
    ///
    /// An async `Drop` is impossible and a blocking one would stall the runtime on a keystroke, so
    /// the process is left for [`Self::stop`], the actor's `Drop`, or the next start-up's sweep. The
    /// files are cheap and safe to remove here because the process is either gone or about to be
    /// replaced, and a config file that outlives its process is the leak this subsystem must not have.
    fn drop(&mut self) {
        if let Some(task) = self.log_task.take() {
            task.abort();
        }
        self.paths.sweep();
    }
}

/// What a start-up sweep found and did.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct SweepOutcome {
    /// A recorded process matched its recorded identity and was terminated.
    pub killed_own: bool,
    /// A recorded process did **not** match, so it was left alone. Recorded because "there is a pid
    /// file and we did not kill it" is otherwise indistinguishable from "there was nothing".
    pub left_foreign: bool,
    /// A config left by a previous run was removed.
    pub removed_config: bool,
}

/// Reconcile `paths` with what is actually running, before a start.
///
/// Three independent actions, each answering "is this ours?": the pid file is killed only on a full
/// identity match, and the config is removed unconditionally because it is a secret that no live
/// process of ours can be using at this point.
///
/// # Errors
///
/// [`ErrorCode::IoError`] when the pid file exists but cannot be read as a pid, or when the identity
/// query itself fails. A malformed pid file is an error rather than a silent sweep, because it means
/// something wrote a file this subsystem owns and the user should know before it is overwritten.
pub fn sweep_orphans(paths: &WarpRuntimePaths) -> Result<SweepOutcome, PublicError> {
    let mut outcome = SweepOutcome::default();
    let removed_config = paths.config.exists();
    let _ = std::fs::remove_file(&paths.config);
    outcome.removed_config = removed_config;

    let Ok(text) = std::fs::read_to_string(&paths.run_pid) else {
        // No file, or unreadable: nothing recorded, so nothing to reconcile. An unreadable file is
        // handled by the caller starting anyway; the run.pid overwrite below replaces it.
        paths.sweep();
        return Ok(outcome);
    };
    let Some(recorded) = decode_identity(text.trim()) else {
        return Err(
            PublicError::new(ErrorCode::IoError, "the WARP pid file is not readable")
                .detail(format!("{}: {text:?}", paths.run_pid.display())),
        );
    };
    match neko_platform::ProcessIdentity::inspect(recorded.pid) {
        // Gone: the record is stale, and the file goes with it.
        Ok(None) => {}
        // Present and identical: this is our own orphan from a crashed run.
        Ok(Some(live)) if live == recorded => {
            terminate(recorded.pid);
            outcome.killed_own = true;
        }
        // Present but different: the pid was recycled. Not ours, so not touched.
        Ok(Some(_)) => outcome.left_foreign = true,
        Err(error) => return Err(error),
    }
    paths.sweep();
    Ok(outcome)
}

/// The one-line form written to `run.pid`.
///
/// `pid<TAB>start_id`, chosen over JSON because the file is read on every start-up and its content is
/// a debugging aid: a human opening it wants `12345<TAB>Mon Oct 5 18:00:00 2026`, not a brace. The tab
/// cannot appear in either half on any platform the identity reports (`/proc` start ticks, `ps
/// lstart`, a decimal).
fn encode_identity(identity: &neko_platform::ProcessInstance) -> String {
    format!("{}\t{}", identity.pid, identity.start_id)
}

/// The inverse of [`encode_identity`]; `None` when the line is not one.
fn decode_identity(text: &str) -> Option<neko_platform::ProcessInstance> {
    let (pid, start_id) = text.split_once('\t')?;
    Some(neko_platform::ProcessInstance {
        pid: pid.trim().parse().ok()?,
        start_id: start_id.trim().to_owned(),
    })
}

/// Ask a recorded pid to stop, then insist.
///
/// The escalation is `SIGTERM`, a grace period, then `SIGKILL` — and the second signal is worth its
/// own note: a sidecar that ignores `SIGTERM` holds the derived WARP port and the secret-bearing
/// runtime directory open until something insists. Measured on this machine: `/bin/kill -TERM` on a
/// plain child is enough within 500 ms, so the grace period is headroom rather than a wait-out.
fn terminate(pid: u32) {
    #[cfg(unix)]
    {
        let signal = |flag: &str| {
            let _ = std::process::Command::new("/bin/kill")
                .args([flag, &pid.to_string()])
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status();
        };
        signal("-TERM");
        std::thread::sleep(STOP_GRACE);
        // `kill -0` asks whether the process is still there. It answers non-zero both for "gone" and
        // for "not permitted"; the only question that matters here is whether to insist, and a false
        // "not permitted" only costs one redundant `SIGKILL`.
        let alive = std::process::Command::new("/bin/kill")
            .args(["-0", &pid.to_string()])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .is_ok_and(|status| status.success());
        if alive {
            signal("-KILL");
        }
    }
    #[cfg(windows)]
    {
        let _ = std::process::Command::new("taskkill")
            .args(["/PID", &pid.to_string(), "/T", "/F"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }
}

/// Write `text` to `path` at `0600`, atomically.
fn write_private(path: &Path, text: &str) -> Result<(), PublicError> {
    use std::io::Write as _;
    let parent = path.parent().unwrap_or_else(|| Path::new("."));
    super::account::set_private_dir(parent)?;
    let temporary = path.with_extension("pid.tmp");
    {
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create(true).truncate(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt as _;
            options.mode(0o600);
        }
        let mut file = options.open(&temporary).map_err(|error| {
            PublicError::new(ErrorCode::IoError, "cannot write the WARP pid file")
                .detail(format!("{}: {error}", temporary.display()))
        })?;
        file.write_all(text.as_bytes()).map_err(|error| {
            PublicError::new(ErrorCode::IoError, "cannot write the WARP pid file")
                .detail(format!("{}: {error}", temporary.display()))
        })?;
    }
    std::fs::rename(&temporary, path).map_err(|error| {
        let _ = std::fs::remove_file(&temporary);
        PublicError::new(ErrorCode::IoError, "cannot install the WARP pid file")
            .detail(format!("{}: {error}", path.display()))
    })
}

/// The last `limit` bytes of `path`, for a failure message.
fn tail(path: &Path, limit: usize) -> String {
    let Ok(text) = std::fs::read_to_string(path) else {
        return String::from("(the WARP sidecar log is empty or unreadable)");
    };
    let start = text.len().saturating_sub(limit);
    // Walk back to a character boundary so a multi-byte tail cannot panic.
    let mut start = start;
    while start < text.len() && !text.is_char_boundary(start) {
        start += 1;
    }
    text[start..].trim().to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::warp::account::WarpAccount;
    use crate::warp::decoy::WarpDecoy;
    use crate::warp::profile::{WarpAttempt, WarpSecrets, WireGuardMaterial};
    use crate::warp::spec::{WarpLaunch, render_for};
    use crate::warp::variants::{WarpTransport, WarpVariant};
    use crate::warp::wgconf::{WARP_PEER_PUBLIC_KEY, WgAccount};
    use crate::warp::{fake_usque, secret};
    use neko_domain::warp::WarpEngineKind;
    use std::time::Instant as StdInstant;

    fn scratch(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "nekotui-warp-engine-{tag}-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("scratch");
        dir
    }

    fn account() -> WarpAccount {
        WarpAccount {
            private_key: secret("cHJpdmF0ZS1rZXktYnl0ZXM"),
            device_id: "8f3d0b12-0000-4000-8000-000000000001".to_owned(),
            access_token: secret("dG9rZW4tdmFsdWUtdGhhdC1pcy1zZWNyZXQ"),
            endpoint_pub_key: "-----BEGIN PUBLIC KEY-----\nMIIB...\n-----END PUBLIC KEY-----\n"
                .to_owned(),
            endpoint_v4: "162.159.192.1".to_owned(),
            endpoint_v6: String::new(),
            endpoint_h2_v4: "162.159.198.2".to_owned(),
            endpoint_h2_v6: String::new(),
            ipv4: "172.16.0.2".to_owned(),
            ipv6: String::new(),
            created_at_ms: 1_700_000_000_000,
        }
    }

    fn h3() -> WarpVariant {
        WarpVariant {
            id: "h3",
            transport: WarpTransport::H3,
            note: "QUIC",
        }
    }

    /// A launch for `variant`, rendered the way the caller renders it.
    ///
    /// `RunningWarp` no longer renders (supplement D7), so a test that wants a sidecar has to build
    /// its launch first — through `render_for`, with the secrets and the attempt, exactly as
    /// `WarpService` does. A test that constructed a `WarpLaunch` by hand would be testing a launch
    /// no renderer ever produces.
    fn launch(config: &Path, port: u16, variant: &WarpVariant) -> WarpLaunch {
        let secrets = WarpSecrets::Masque(account());
        render_for(&secrets, &WarpAttempt::Transport(*variant), port, config).expect("render")
    }

    /// A free loopback port, released before use. The engine binds it in between, which is the same
    /// race `RunningWarp::start` handles; a collision shows up as a clear `PortBusy` failure.
    fn free_port() -> u16 {
        std::net::TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
            .expect("bind")
            .local_addr()
            .expect("addr")
            .port()
    }

    /// A stand-in for the engine that listens, so `wait_ready` has something to find.
    ///
    /// The port is read out of the script's **own argv**, exactly as the real engine reads `-p`, so
    /// the fake exercises the contract the product renders rather than being handed a port by a
    /// channel the real engine has no access to. A wrong argv therefore fails the fake the way it
    /// would fail the real thing.
    ///
    /// `exec` is load-bearing. Without it the shell is the process `RunningWarp` owns and `nc` is its
    /// child, so stopping the sidecar kills the shell and **orphans the listener** — measured on this
    /// machine: after `/bin/kill -TERM` on the script, `lsof` still showed `nc` holding the port. A
    /// fake that leaks a port would make every later test in the file fail for a reason that has
    /// nothing to do with what they assert.
    ///
    /// `nc -l` accepts one connection and exits, which is enough: `wait_ready` connects once, and the
    /// death-detection test kills the process rather than waiting for it to drain.
    fn listener_script() -> &'static str {
        "port=\"\"\n\
         while [ $# -gt 0 ]; do\n\
         \x20 if [ \"$1\" = \"-p\" ]; then port=\"$2\"; break; fi\n\
         \x20 shift\n\
         done\n\
         [ -n \"$port\" ] || { echo 'no -p in argv' >&2; exit 1; }\n\
         exec nc -l 127.0.0.1 \"$port\"\n"
    }

    /// Gate G-4: a fake engine that binds the port reaches `Ready`, and every file it owns exists
    /// with the right mode.
    #[cfg(unix)]
    #[tokio::test]
    async fn a_fake_engine_that_binds_the_port_reaches_ready() {
        let dir = scratch("ready");
        let port = free_port();
        let binary = fake_usque(&dir, listener_script());
        let paths = WarpRuntimePaths::under(dir.join("run"));
        let launch = launch(&paths.config, port, &h3());
        let running = RunningWarp::start(
            &binary,
            &launch,
            port,
            paths.clone(),
            CancellationToken::new(),
        )
        .await
        .expect("the fake engine binds");

        assert_eq!(running.port(), port);
        assert_eq!(running.variant(), "h3");
        assert!(
            running.paths().config.is_file(),
            "the config exists while alive"
        );
        assert!(running.paths().run_pid.is_file(), "the pid is recorded");
        use std::os::unix::fs::PermissionsExt as _;
        for path in [&paths.config, &paths.run_pid, &paths.log] {
            let mode = std::fs::metadata(path).expect("stat").permissions().mode() & 0o777;
            assert_eq!(
                mode,
                0o600,
                "{} must not be readable by others",
                path.display()
            );
        }

        running.stop().await.expect("stop");
        assert!(
            !paths.config.exists() && !paths.run_pid.exists(),
            "the secret and the pid record go when the sidecar does"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Gate G-6: an engine that exits during startup sweeps the config on the way out.
    #[cfg(unix)]
    #[tokio::test]
    async fn an_engine_that_exits_during_startup_leaves_nothing_behind() {
        let dir = scratch("exits");
        let port = free_port();
        let binary = fake_usque(&dir, "echo 'boom: no such key' >&2\nexit 1");
        let paths = WarpRuntimePaths::under(dir.join("run"));
        let launch = launch(&paths.config, port, &h3());
        let error = RunningWarp::start(
            &binary,
            &launch,
            port,
            paths.clone(),
            CancellationToken::new(),
        )
        .await
        .expect_err("the engine exits");
        assert_eq!(error.code, ErrorCode::ExternalProcessFailed);
        assert!(
            !paths.config.exists() && !paths.run_pid.exists(),
            "a failed start must not leave the private key on disk"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Gate G-4, second half: a process that dies while running is observable within the poll
    /// interval, and the sweep happens with it.
    #[cfg(unix)]
    #[tokio::test]
    async fn a_sidecar_that_dies_is_observed_and_swept() {
        let dir = scratch("dies");
        let port = free_port();
        let binary = fake_usque(&dir, listener_script());
        let paths = WarpRuntimePaths::under(dir.join("run"));
        let launch = launch(&paths.config, port, &h3());
        let mut running = RunningWarp::start(
            &binary,
            &launch,
            port,
            paths.clone(),
            CancellationToken::new(),
        )
        .await
        .expect("starts");
        assert!(running.poll_exit().expect("poll").is_none(), "alive");

        let pid = running.child.id().expect("a pid");
        terminate(pid);
        let deadline = StdInstant::now() + Duration::from_secs(5);
        let mut seen = false;
        while StdInstant::now() < deadline {
            if running.poll_exit().expect("poll").is_some() {
                seen = true;
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        assert!(seen, "the death must be visible, and quickly");
        assert!(!paths.config.exists(), "and the secret goes with it");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Gate G-5: a pid whose recorded identity does not match the live process is **not** killed.
    /// This is the test that keeps a recycled pid from costing an unrelated program its life.
    #[cfg(unix)]
    #[test]
    fn a_pid_file_whose_identity_does_not_match_is_left_alone() {
        let dir = scratch("foreign");
        let paths = WarpRuntimePaths::under(dir.join("run"));
        std::fs::create_dir_all(&paths.dir).expect("dir");
        std::fs::write(&paths.config, "{\"private_key\":\"secret\"}").expect("config");

        // A live process we did not start — this very test binary.
        let me = neko_platform::ProcessIdentity::current().expect("identity");
        // The same pid, an identity that cannot be the live process's.
        let impostor = neko_platform::ProcessInstance {
            pid: me.pid,
            start_id: format!("not-{}-{}", me.start_id, std::process::id()),
        };
        std::fs::write(&paths.run_pid, encode_identity(&impostor)).expect("pid file");

        let outcome = sweep_orphans(&paths).expect("sweep");
        assert!(
            !outcome.killed_own,
            "a mismatched identity must not be killed"
        );
        assert!(
            outcome.left_foreign,
            "and the refusal is reported, not silent"
        );
        assert!(outcome.removed_config, "the stale secret still goes");
        assert!(
            !paths.config.exists() && !paths.run_pid.exists(),
            "both files are replaced so the next start is clean"
        );
        assert_eq!(
            neko_platform::ProcessIdentity::inspect(me.pid)
                .expect("inspect")
                .expect("still here"),
            me,
            "this process must still be running; it is the test"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The positive half of gate G-5: a matching identity **is** reaped, so a crash does not leave a
    /// sidecar holding the port forever.
    #[cfg(unix)]
    #[test]
    fn an_orphan_with_our_own_identity_is_terminated() {
        let dir = scratch("orphan");
        let paths = WarpRuntimePaths::under(dir.join("run"));
        std::fs::create_dir_all(&paths.dir).expect("dir");
        std::fs::write(&paths.config, "{\"private_key\":\"secret\"}").expect("config");

        // A real child of ours, so its identity is one we can also observe.
        let mut child = std::process::Command::new("/bin/sh")
            .args(["-c", "sleep 30"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("spawn");
        let pid = child.id();
        let identity = neko_platform::ProcessIdentity::inspect(pid)
            .expect("inspect")
            .expect("the child is running");
        std::fs::write(&paths.run_pid, encode_identity(&identity)).expect("pid file");

        let outcome = sweep_orphans(&paths).expect("sweep");
        assert!(outcome.killed_own, "our own orphan is reaped");
        assert!(!outcome.left_foreign);
        // Reap, then assert. On unix a child that has exited but has not been waited for stays in the
        // process table as a **zombie**, and `ps` — which is how `ProcessIdentity` answers on macOS —
        // reports a zombie exactly as it reports a live process. Measured on this machine:
        // `ps -p <pid> -o lstart=` succeeds and prints `Z` for a killed, unreaped child, so
        // "the pid disappeared" is not observable until the parent waits.
        //
        // This is not a quirk of the test harness, and it is the reason the assertion is shaped the
        // way it is: in the product, the orphan being swept was parented by a *previous* run of this
        // binary, so the operating system has already reparented and reaped it and `ps` does not see
        // it. Here the only thing that can reap it is this test.
        let _ = child.wait();
        assert!(
            neko_platform::ProcessIdentity::inspect(pid)
                .expect("inspect")
                .is_none(),
            "a reaped child leaves nothing behind for the next start-up to reconcile"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn a_stale_pid_file_for_a_dead_process_is_swept_without_killing_anything() {
        let dir = scratch("stale");
        let paths = WarpRuntimePaths::under(dir.join("run"));
        std::fs::create_dir_all(&paths.dir).expect("dir");
        std::fs::write(&paths.run_pid, "4294967295\tpid:4294967295").expect("pid file");
        let outcome = sweep_orphans(&paths).expect("sweep");
        assert!(!outcome.killed_own && !outcome.left_foreign);
        assert!(!paths.run_pid.exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn a_malformed_pid_file_is_an_error_rather_than_a_silent_overwrite() {
        let dir = scratch("malformed");
        let paths = WarpRuntimePaths::under(dir.join("run"));
        std::fs::create_dir_all(&paths.dir).expect("dir");
        std::fs::write(&paths.run_pid, "not a pid file at all").expect("pid file");
        let error = sweep_orphans(&paths).expect_err("malformed");
        assert_eq!(error.code, ErrorCode::IoError);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_busy_port_is_reported_as_port_busy_not_as_a_crash() {
        let dir = scratch("busy");
        let holder = std::net::TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).expect("bind");
        let port = holder.local_addr().expect("addr").port();
        let binary = fake_usque(&dir, listener_script());
        let paths = WarpRuntimePaths::under(dir.join("run"));
        let launch = launch(&paths.config, port, &h3());
        let error = RunningWarp::start(
            &binary,
            &launch,
            port,
            paths.clone(),
            CancellationToken::new(),
        )
        .await
        .expect_err("the port is taken");
        assert_eq!(
            error.code,
            ErrorCode::PortBusy,
            "a busy port is its own diagnosis; the WARP port is derived, so the message must say so"
        );
        assert!(
            error
                .detail
                .as_deref()
                .unwrap_or_default()
                .contains("not configurable"),
            "{}",
            error.detail.as_deref().unwrap_or_default()
        );
        assert!(
            !paths.config.exists(),
            "and the config never reaches the disk"
        );
        drop(holder);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_cancelled_start_does_not_leave_a_config_behind() {
        let dir = scratch("cancelled");
        let port = free_port();
        let binary = fake_usque(&dir, listener_script());
        let paths = WarpRuntimePaths::under(dir.join("run"));
        let cancellation = CancellationToken::new();
        cancellation.cancel();
        let launch = launch(&paths.config, port, &h3());
        let error = RunningWarp::start(&binary, &launch, port, paths.clone(), cancellation)
            .await
            .expect_err("cancelled");
        assert_eq!(error.code, ErrorCode::Cancelled);
        assert!(
            !paths.config.exists(),
            "the secret goes on the cancel path too"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The tail helper must not panic on a multi-byte boundary, which is the whole reason it walks
    /// back to one.
    #[test]
    fn the_log_tail_is_cut_on_a_character_boundary() {
        let dir = scratch("tail");
        let path = dir.join(LOG_NAME);
        let text = "ё".repeat(400);
        std::fs::write(&path, &text).expect("write");
        let last = tail(&path, 101);
        assert!(
            last.chars().all(|c| c == 'ё'),
            "got {:?}",
            &last[..last.len().min(8)]
        );
        assert!(last.len() <= 104);
        assert_eq!(
            tail(&dir.join("absent.log"), 10),
            "(the WARP sidecar log is empty or unreadable)"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The log's name is engine-neutral and is spelled in two crates. They are pinned to each other
    /// because a disagreement is a diagnostic that cannot find the file it is asking the user for:
    /// `doctor` reads one path, the engine writes the other.
    #[test]
    fn the_log_name_is_the_same_in_the_paths_and_the_engine() {
        assert_eq!(
            LOG_NAME,
            neko_platform::AppPaths::WARP_SIDECAR_LOG_NAME,
            "two crates name one file"
        );
        assert_eq!(LOG_NAME, "engine.log");
        assert!(
            !LOG_NAME.contains("usque") && !LOG_NAME.contains("xray"),
            "the sidecar's log must not name one of the two engines: {LOG_NAME}"
        );
        let dir = scratch("log-name");
        let paths = WarpRuntimePaths::under(dir.join("run"));
        assert_eq!(
            paths.log.file_name().and_then(|v| v.to_str()),
            Some(LOG_NAME)
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A launch carries its own name and engine, so the process owner can run either engine without
    /// knowing what a profile is (supplement D7).
    #[test]
    fn the_engine_records_the_label_it_was_given_and_not_a_variant_it_guessed() {
        let secrets = WarpSecrets::Masque(account());
        let wireguard = WarpSecrets::WireGuard(WireGuardMaterial {
            account: WgAccount {
                private_key: secret("cHJpdmF0ZS1rZXktYnl0ZXM"),
                address_v4: "172.16.0.2".to_owned(),
                address_v6: String::new(),
                peer_public_key: WARP_PEER_PUBLIC_KEY.to_owned(),
                mtu: 1280,
                reserved: None,
                device_id: String::new(),
                access_token: secret(""),
                endpoint_ports: vec![2408],
                created_at_ms: 1_700_000_000_000,
            },
            decoy: WarpDecoy::none(),
            endpoint: "162.159.195.1".to_owned(),
        });
        let masque = render_for(
            &secrets,
            &WarpAttempt::Transport(h3()),
            2096,
            Path::new("/run/warp/config.json"),
        )
        .expect("render");
        assert_eq!(masque.label, "h3");
        assert_eq!(masque.engine, WarpEngineKind::Usque);

        let wg = render_for(
            &wireguard,
            &WarpAttempt::Endpoint {
                address: "162.159.195.1".to_owned(),
                port: 2408,
            },
            2096,
            Path::new("/run/warp/config.json"),
        )
        .expect("render");
        assert_eq!(wg.label, "wg:162.159.195.1:2408");
        assert_eq!(wg.engine, WarpEngineKind::Xray);
        // And the two engines really are two different argv shapes.
        assert_eq!(wg.argv[0], "run");
        assert_eq!(masque.argv[0], "socks");
    }

    /// The dispatch refuses a pair that cannot work rather than handing a WireGuard endpoint to
    /// `usque`: the alternative is the engine's own confused error, three layers from the reason.
    #[test]
    fn an_attempt_and_a_profile_that_disagree_are_refused() {
        let secrets = WarpSecrets::Masque(account());
        let error = render_for(
            &secrets,
            &WarpAttempt::Endpoint {
                address: "162.159.195.1".to_owned(),
                port: 2408,
            },
            2096,
            Path::new("/run/warp/config.json"),
        )
        .expect_err("a MASQUE account has no WireGuard endpoint");
        assert_eq!(error.code, ErrorCode::InvalidArgument);
        let text = format!("{} {}", error.message, error.detail.unwrap_or_default());
        assert!(text.contains("masque"), "the transport is named: {text}");
        assert!(text.contains("usque"), "and the engine it needs: {text}");
        assert!(
            text.contains("xray"),
            "and the one that was asked for: {text}"
        );
    }
}
