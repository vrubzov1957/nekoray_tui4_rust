//! The supervisor's end of the Windows TUN helper session.
//!
//! # What this module is
//!
//! On Windows, a TUN interface cannot be created by this process: it needs administrator rights, and
//! this process is deliberately unprivileged (`ADR-0009`). So the TUN slot is run by a separate
//! process, `nekotui-win-helper.exe`, which the user authorizes once per session through the UAC
//! dialog. This module owns the unprivileged half of that conversation.
//!
//! # The order of operations, and why each step is where it is
//!
//! 1. **Create the pipe first.** The helper is launched with the pipe's name on its command line, so
//!    the pipe must exist before the launch — otherwise the helper can connect to nothing, and the
//!    race would be intermittent rather than absent.
//! 2. **Write the token file.** Beside the config, under the runtime root, where the helper reads it.
//!    Not on the command line: `wmic process get commandline` shows an elevated process's arguments to
//!    every session on the machine (`neko_platform::tun_helper_ipc`'s module docs).
//! 3. **Launch elevated, on a blocking thread.** The elevator call is synchronous Win32. The
//!    *outcome* the caller waits on is not the launch's return value but the pipe: the helper dying
//!    is observable as EOF the instant it happens, which is earlier than any launcher could report.
//! 4. **Handshake.** `hello{token}` out, `accepted{token}` in. A pipe that connects but never
//!    completes this is not our helper — it could be another session's process, which is exactly
//!    what the token is for.
//! 5. **Wait for `ready{pid}`.** That pid is the **sing-box** process's, not the helper's: it is what
//!    the runtime journal records, because sing-box is the process whose death means the datapath
//!    died, and it is the process start identity the other platforms' `ProcessIdentity` checks
//!    compare against.
//!
//! # One task owns the pipe
//!
//! tokio's `NamedPipeServer` cannot be split into halves the way `TcpStream` can, and two tasks
//! reading from one pipe would interleave messages. So after the handshake the pipe is moved into a
//! single reader task, and the supervisor sends `Stop` **to that task** rather than writing to the
//! pipe itself. The task is the only thing that touches the pipe after that, which removes the
//! question of who sequences the writes.
//!
//! # Why sing-box's output is a file, not a pipe message
//!
//! sing-box logs are verbose and can contain anything, and the pipe's default security descriptor
//! may let another session on the same machine read it. So the helper redirects sing-box to a log
//! file beside the config, and [`HelperSession::log_path`] is what the supervisor's log task tails —
//! the same shape as the other platforms' stdout/stderr capture, and the same redaction.

use neko_domain::{ErrorCode, PublicError};
use neko_platform::{TunHelperMessage, token_path_for, tun_helper_ipc};
use std::path::{Path, PathBuf};
use std::time::Duration;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::windows::named_pipe::{NamedPipeServer, ServerOptions},
    sync::{mpsc, oneshot},
};

/// How long the supervisor waits for the helper to connect and complete the token handshake.
///
/// This window begins *before* the UAC dialog is answered — the launch is asynchronous, so the
/// dialog is what the clock is mostly measuring. It is deliberately generous for that reason: a user
/// reading the prompt is not a fault. It is a bound, not an expectation.
pub const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(120);

/// How long the supervisor waits for `ready{pid}` after the handshake.
///
/// This window covers the helper spawning sing-box and sing-box binding the TUN device, which is
/// where the real work is. It matches the 30 s the other platforms give a privileged TUN start
/// (`readiness_timeout_secs`), so a slow machine behaves the same way everywhere.
pub const READY_TIMEOUT: Duration = Duration::from_secs(30);

/// How long the supervisor waits for the helper to confirm it stopped sing-box.
///
/// The helper kills the child and answers `stopped`. Three seconds is the same grace the Unix stop
/// path allows between `TERM` and `KILL`.
pub const STOP_TIMEOUT: Duration = Duration::from_secs(3);

/// A supervisor-side handle to one running helper session.
///
/// Owns the launch thread, the token file and the reader task. Dropping it does not stop the helper
/// — that is [`Self::stop`]'s job, because "the handle went out of scope" is not a statement about
/// the datapath, and an elevated sing-box must never be left running by a scope exit.
#[derive(Debug)]
pub struct HelperSession {
    /// Commands sent to the task that owns the pipe: `Stop`, or `Shutdown` when the slot is being
    /// torn down.
    commands: mpsc::Sender<PipeCommand>,
    /// Events decoded by the reader task, in arrival order.
    events: mpsc::Receiver<TunHelperMessage>,
    /// The reader task. Aborted by [`Self::abort_reader`].
    reader: Option<tokio::task::JoinHandle<()>>,
    /// The elevated-launch thread.
    launch: Option<tokio::task::JoinHandle<Result<(), PublicError>>>,
    /// The sing-box log file the helper writes; the supervisor tails it.
    log_path: PathBuf,
    /// The session token file, removed when the session ends.
    token_path: PathBuf,
    /// Whether the helper ever connected to the pipe.
    ///
    /// Recorded because the two failure paths differ in what they may do: a `Stop` is only writable
    /// once a client is attached — a pipe server with no client absorbs writes into a wait rather
    /// than failing — so the cleanup after a failed start must know which side of the connect it is
    /// on. Set by [`Self::handshake_and_await_ready`] and never cleared: once a helper has connected,
    /// a later write is well-formed even if the helper has since died (it fails promptly with a
    /// broken pipe instead of waiting).
    connected: bool,
    /// The sing-box pid reported by the helper's `ready`, and its start identity. This is what the
    /// runtime journal records — see the module docs for why it is not the helper's pid.
    pub pid: u32,
    pub start_id: String,
}

/// A message from the supervisor to the pipe-owning task.
#[derive(Debug)]
enum PipeCommand {
    /// Write `Stop` to the helper.
    Stop,
}

impl HelperSession {
    /// Open a session: create the pipe and token, launch the helper elevated, handshake, and wait for
    /// `ready`.
    ///
    /// # Errors
    ///
    /// [`ErrorCode::TunAuthorizationRequired`] when the user dismisses the UAC dialog.
    /// [`ErrorCode::Timeout`] when the handshake or readiness window elapses, in which case the
    /// helper (if any) is asked to stop before the error is returned, so a timed-out start cannot
    /// leave an elevated process behind.
    /// [`ErrorCode::ExternalProcessFailed`] when the helper reports an error or dies before
    /// signalling readiness.
    pub async fn start(config: &Path, runtime_dir: &Path) -> Result<Self, PublicError> {
        let name = tun_helper_ipc::pipe_name(&tun_helper_ipc::random_pipe_suffix());
        let token = tun_helper_ipc::random_token();
        let token_path = token_path_for(config);
        tracing::info!(target: "nekoray_diag", %name, config = %config.display(), "helper start: writing token and creating the pipe");
        std::fs::write(&token_path, token.as_bytes()).map_err(|error| io(&token_path, &error))?;

        // The pipe must exist before the helper is told its name, so that the helper's very first
        // connect cannot race a pipe that is not there yet. `first_pipe_instance` makes that
        // exclusive, so a squatter cannot have created ours first.
        let mut pipe = ServerOptions::new()
            .first_pipe_instance(true)
            .create(&name)
            .map_err(|error| pipe_error("the TUN helper pipe could not be created", &error))?;

        let elevated =
            neko_platform::elevation::windows_tun_helper_command(config, runtime_dir, &name)?;
        tracing::info!(
            target: "nekoray_diag",
            program = %elevated.program.display(),
            args = ?elevated.args,
            "helper start: launching elevated (this is where the UAC prompt appears)"
        );
        let program = elevated.program;
        let args = elevated.args;
        // The launch is blocking Win32, so it runs on its own thread. The result is reported so that
        // a launch failure (a declined prompt, a missing helper) arrives as *that* error rather than
        // as a handshake timeout, but the pipe remains the source of truth about liveness.
        let (launch_tx, launch_rx) = oneshot::channel::<Result<(), PublicError>>();
        let launch: tokio::task::JoinHandle<Result<(), PublicError>> =
            tokio::task::spawn_blocking(move || {
                let result = tun_helper_ipc::run_elevated_blocking(&program, &args);
                let _ = launch_tx.send(result.clone());
                result
            });

        // From here the pipe is owned by this function until the reader task takes it, so every
        // early return must clean up the token file it wrote.
        let mut session = Self {
            commands: mpsc::channel(4).0,
            events: mpsc::channel(16).1,
            reader: None,
            launch: Some(launch),
            log_path: helper_log_path(config),
            token_path,
            connected: false,
            pid: 0,
            start_id: String::new(),
        };

        let ready = match session
            .handshake_and_await_ready(&mut pipe, &token, launch_rx)
            .await
        {
            Ok(ready) => ready,
            Err(error) => {
                // A start that failed must not leave an elevated process supervising a datapath
                // nobody is tracking. Best-effort: the helper may already be gone, and the original
                // error is the one worth reporting.
                //
                // The write is bounded by [`STOP_TIMEOUT`] and is skipped entirely when the helper
                // never connected. Both matter, and the second one is why this is not a bare
                // `request_stop`: a `NamedPipeServer` that has no client **queues** its writes until
                // one arrives (`ERROR_PIPE_LISTENING` becomes `Poll::Pending`), so writing a `Stop`
                // to a pipe nobody connected blocks forever — and with it the whole plane switch,
                // which is exactly the stall this fixed.
                if session.connected {
                    let _ = tokio::time::timeout(STOP_TIMEOUT, request_stop(&mut pipe)).await;
                }
                session.cleanup();
                return Err(error);
            }
        };
        session.pid = ready.0;
        session.start_id = ready.1;
        session.spawn_pipe_task(pipe);
        Ok(session)
    }

    /// Connect, exchange the token, and wait for `ready`.
    async fn handshake_and_await_ready(
        &mut self,
        pipe: &mut NamedPipeServer,
        token: &str,
        launch_rx: oneshot::Receiver<Result<(), PublicError>>,
    ) -> Result<(u32, String), PublicError> {
        // The connect and the launch share a deadline, and the two answer *different* questions:
        // the launch answers "was the helper started at all?" and the connect answers "has it
        // reached our pipe yet?".
        //
        // The distinction is load-bearing, and getting it wrong is what hung the plane switch: the
        // launch is `ShellExecuteW(runas)` (`neko_platform::tun_helper_ipc::run_elevated_blocking`),
        // which returns the moment the elevated process has been *created* — it does not wait for
        // it. So a successful launch resolves almost immediately after the UAC prompt is answered,
        // while the helper still has to start up, read the token file and dial the pipe. Treating
        // "the launcher returned success" as "the helper exited" therefore raced the helper's own
        // startup and lost nearly every time.
        //
        // Only a launch **failure** is decisive: a declined prompt or a missing helper can never
        // produce a connect, so waiting out the full window for one would be a stall with a known
        // answer. A success is merely permission to keep waiting — the connect still owns the
        // deadline.
        //
        // The select lives in its own scope so that the borrowed `connect` future is dropped before
        // the pipe is used again below: `pipe.connect()` takes `&self`, and holding it past this
        // point would make the subsequent `&mut` reads impossible for the borrow checker — and,
        // more to the point, would leave two things waiting on one pipe.
        {
            // The prompt window, and the shorter budget the connect is held to once the prompt has
            // been answered. The connect is raced against *both* by re-arming its own timeout.
            let mut deadline = tokio::time::Instant::now() + HANDSHAKE_TIMEOUT;
            tokio::pin!(launch_rx);
            let mut launch_succeeded = false;
            loop {
                let connect = tokio::time::timeout_at(deadline, pipe.connect());
                tokio::pin!(connect);
                tokio::select! {
                    result = &mut connect => {
                        match result {
                            Ok(Ok(())) => {}
                            Ok(Err(error)) => {
                                return Err(pipe_error("the TUN helper did not connect to its pipe", &error));
                            }
                            Err(_) => {
                                return Err(PublicError::new(
                                    ErrorCode::Timeout,
                                    "the TUN helper did not connect within the authorization window",
                                ));
                            }
                        }
                        // A client is attached from here on, so the cleanup path may write to the
                        // pipe. Set before any later early return so it is never stale.
                        self.connected = true;
                        tracing::info!(target: "nekoray_diag", "the helper connected to the pipe");
                        break;
                    }
                    launched = &mut launch_rx, if !launch_succeeded => {
                        tracing::info!(target: "nekoray_diag", result = ?launched, "the launcher answered");
                        match classify_launch(&launched) {
                            // Decisive: the helper was refused or could not be started, so no
                            // connect can be coming. Report *that* rather than the timeout it would
                            // otherwise become.
                            LaunchOutcome::Failed => {
                                let Ok(Err(error)) = launched else {
                                    unreachable!("classified Failed with a non-failure payload");
                                };
                                return Err(error);
                            }
                            // Not decisive: the prompt was answered and the process exists. The
                            // connect is re-armed below under a budget that reflects that — the
                            // helper's own startup is all that remains, and it cannot legitimately
                            // take the rest of the prompt window.
                            LaunchOutcome::KeepWaiting { succeeded: true } => {
                                launch_succeeded = true;
                                deadline = deadline.min(tokio::time::Instant::now() + READY_TIMEOUT);
                            }
                            // The launcher thread panicked or was aborted without reporting. Not a
                            // statement about the helper, so keep the prompt window and wait.
                            LaunchOutcome::KeepWaiting { succeeded: false } => launch_succeeded = true,
                        }
                    }
                }
            }
        }

        // The supervisor speaks first, so a hostile connector learns nothing until it has proved it
        // holds this session's token.
        //
        // Bounded by [`READY_TIMEOUT`], not the connect window: the helper is already attached, so
        // its own startup is what remains and it is the same budget the readiness wait below uses.
        // Without a bound, a connector that opened the pipe and then went silent — a delayed helper,
        // or one wedged before its `Accepted` — would hold the plane switch open forever, which is
        // the failure mode this whole function exists to avoid.
        let hello = async {
            write_message(
                pipe,
                &TunHelperMessage::Hello {
                    token: token.to_owned(),
                },
            )
            .await?;
            read_message(pipe).await
        };
        match tokio::time::timeout(READY_TIMEOUT, hello).await {
            Err(_) => {
                return Err(PublicError::new(
                    ErrorCode::Timeout,
                    "the TUN helper did not answer its handshake in time",
                ));
            }
            Ok(Err(error)) => return Err(error),
            Ok(Ok(Some(TunHelperMessage::Accepted { token: got }))) if got == token => {}
            Ok(Ok(Some(TunHelperMessage::Accepted { .. }))) => {
                return Err(PublicError::new(
                    ErrorCode::RuntimeForeign,
                    "the TUN helper pipe was claimed by a process that does not hold this session's token",
                ));
            }
            Ok(Ok(Some(TunHelperMessage::Error { phase, message }))) => {
                return Err(helper_failed(&phase, &message));
            }
            Ok(Ok(Some(other))) => {
                return Err(PublicError::new(
                    ErrorCode::ExternalProcessFailed,
                    "the TUN helper sent an unexpected handshake message",
                )
                .detail(format!("{other:?}")));
            }
            Ok(Ok(None)) => {
                return Err(PublicError::new(
                    ErrorCode::ExternalProcessFailed,
                    "the TUN helper closed the pipe during its handshake",
                ));
            }
        }

        // Now the helper spawns sing-box and reports its pid.
        match tokio::time::timeout(READY_TIMEOUT, read_message(pipe)).await {
            Err(_) => Err(PublicError::new(
                ErrorCode::Timeout,
                "the TUN helper did not report a ready sing-box in time",
            )),
            Ok(Err(error)) => Err(error),
            Ok(Ok(None)) => Err(PublicError::new(
                ErrorCode::ExternalProcessFailed,
                "the TUN helper closed the pipe before reporting readiness",
            )),
            Ok(Ok(Some(TunHelperMessage::Ready { pid, start_id }))) => Ok((pid, start_id)),
            Ok(Ok(Some(TunHelperMessage::Error { phase, message }))) => {
                Err(helper_failed(&phase, &message))
            }
            Ok(Ok(Some(TunHelperMessage::Exited { code }))) => Err(PublicError::new(
                ErrorCode::ExternalProcessFailed,
                "the TUN sidecar exited during startup",
            )
            .detail(format!("exit code: {code:?}"))),
            Ok(Ok(Some(other))) => Err(PublicError::new(
                ErrorCode::ExternalProcessFailed,
                "the TUN helper sent an unexpected readiness message",
            )
            .detail(format!("{other:?}"))),
        }
    }

    /// Move the connected pipe into the task that reads it for the rest of the session.
    fn spawn_pipe_task(&mut self, pipe: NamedPipeServer) {
        let (command_tx, command_rx) = mpsc::channel(4);
        let (event_tx, event_rx) = mpsc::channel(16);
        self.commands = command_tx;
        self.events = event_rx;
        self.reader = Some(tokio::spawn(async move {
            let mut pipe = pipe;
            let mut commands = command_rx;
            loop {
                tokio::select! {
                    command = commands.recv() => {
                        match command {
                            Some(PipeCommand::Stop) => {
                                if write_message(&mut pipe, &TunHelperMessage::Stop).await.is_err() {
                                    break;
                                }
                            }
                            // The supervisor dropped its handle: the pipe is closed before the task
                            // exits, which is what tells the helper to stop the child.
                            None => break,
                        }
                    }
                    message = read_message(&mut pipe) => {
                        match message {
                            Ok(Some(message)) => {
                                let terminal = matches!(message, TunHelperMessage::Stopped { .. });
                                if event_tx.send(message).await.is_err() || terminal {
                                    break;
                                }
                            }
                            // EOF or an unreadable frame: the helper is gone.
                            Ok(None) | Err(_) => break,
                        }
                    }
                }
            }
        }));
    }

    /// Ask the helper to stop and wait briefly for its confirmation.
    ///
    /// Best-effort by design: the caller is already tearing the slot down, and the helper's own
    /// EOF-grace path covers the case where this message never arrives (the helper notices the
    /// supervisor is gone and stops sing-box by itself).
    pub async fn stop(&mut self) {
        let deadline = tokio::time::Instant::now() + STOP_TIMEOUT;
        if self.commands.send(PipeCommand::Stop).await.is_err() {
            // The pipe task is already gone, so the helper is gone too.
            self.cleanup();
            return;
        }
        loop {
            match tokio::time::timeout_at(deadline, self.events.recv()).await {
                // `Stopped` is the answer, and `None` means the reader task ended without one — the
                // helper is gone either way. A different event (a late `Exited`, say) is not the
                // confirmation this loop is waiting for, so it keeps waiting.
                Ok(Some(TunHelperMessage::Stopped { .. }) | None) | Err(_) => break,
                Ok(Some(_)) => {}
            }
        }
        self.cleanup();
    }

    /// Poll for a terminal event without blocking.
    ///
    /// Mirrors `Child::try_wait`: `Some(status)` once the slot is known to be over, `None` while it
    /// is still running. EOF on the pipe is terminal — the helper is gone, and with it the datapath.
    pub fn try_poll_exit(&mut self) -> Option<String> {
        loop {
            match self.events.try_recv() {
                Ok(TunHelperMessage::Exited { code }) => {
                    return Some(format!("sing-box exited with code {code:?}"));
                }
                Ok(TunHelperMessage::Error { phase, message }) => {
                    return Some(format!("the TUN helper failed during {phase}: {message}"));
                }
                Ok(TunHelperMessage::Stopped { code }) => {
                    return Some(format!("the TUN helper stopped sing-box ({code:?})"));
                }
                // A handshake or readiness message arriving here is stale, not terminal: keep
                // draining until something that names an end arrives.
                Ok(_) => {}
                Err(mpsc::error::TryRecvError::Empty) => {
                    // No message is queued; the reader task ending without one means the pipe closed,
                    // so nothing is left to report the exit.
                    if self
                        .reader
                        .as_ref()
                        .is_some_and(tokio::task::JoinHandle::is_finished)
                    {
                        return Some("the TUN helper closed its pipe".to_owned());
                    }
                    return None;
                }
                Err(mpsc::error::TryRecvError::Disconnected) => {
                    return Some("the TUN helper closed its pipe".to_owned());
                }
            }
        }
    }

    /// The log file the helper writes sing-box's output to.
    #[must_use]
    pub fn log_path(&self) -> &Path {
        &self.log_path
    }

    /// Remove the session's token file. Idempotent.
    pub fn cleanup(&self) {
        let _ = std::fs::remove_file(&self.token_path);
    }

    /// Stop the reader and launcher tasks. Called from the slot's `finish`.
    ///
    /// Dropping the command sender (by aborting the reader) closes the pipe, which is itself the
    /// signal the helper treats as "the supervisor is gone".
    pub fn abort_tasks(&mut self) {
        if let Some(reader) = self.reader.take() {
            reader.abort();
        }
        if let Some(launch) = self.launch.take() {
            launch.abort();
        }
    }
}

/// The `tun-N.json` -> `tun-N.helper.log` sibling the helper writes sing-box output into.
///
/// A distinct suffix from the config's `.json`, and from `.token` and `.log`, so that no two of the
/// four files a TUN session owns can shadow one another under `with_extension`.
#[must_use]
pub fn helper_log_path(config: &Path) -> PathBuf {
    config.with_extension("helper.log")
}

/// Write `Stop` directly on the pipe, for the paths that still own it (a failed start).
///
/// The caller must have established that a client is attached ([`HelperSession::connected`]):
/// a `NamedPipeServer` with no client does not fail a write, it *waits* — `ERROR_PIPE_LISTENING`
/// surfaces as `Poll::Pending` — so calling this on an unconnected pipe is a hang, which is why the
/// failed-start path guards it with a timeout as well.
async fn request_stop(pipe: &mut NamedPipeServer) -> Result<(), PublicError> {
    write_message(pipe, &TunHelperMessage::Stop).await
}

/// What a resolved launch result means for the wait that follows it.
///
/// Extracted so the classification is testable without Win32: it is the single decision the
/// plane-switch hang turned on, and getting it wrong is silent — the symptom is a stall, not an
/// error, so no other test would have caught it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LaunchOutcome {
    /// The helper was refused or could not be started. No connect can follow, so stop waiting.
    Failed,
    /// The helper process exists (or its launcher gave no verdict). The connect is still expected,
    /// so keep waiting — under the shortened budget when the prompt is known to be answered.
    KeepWaiting {
        /// Whether the launch reported success, as opposed to the launcher going silent. Only a
        /// reported success proves the prompt was answered, which is what licenses shortening the
        /// connect window to the readiness budget.
        succeeded: bool,
    },
}

/// Classify one [`tokio::select!`] arm resolution of the launch receiver.
///
/// See [`LaunchOutcome`]. `Err` from the receiver is a dropped/panicked sender, not a statement
/// about the helper, so it keeps waiting — failing a helper that did start because its launcher
/// stayed silent would be the wrong trade.
fn classify_launch(
    launched: &Result<Result<(), PublicError>, tokio::sync::oneshot::error::RecvError>,
) -> LaunchOutcome {
    match launched {
        Ok(Err(_)) => LaunchOutcome::Failed,
        Ok(Ok(())) => LaunchOutcome::KeepWaiting { succeeded: true },
        Err(_) => LaunchOutcome::KeepWaiting { succeeded: false },
    }
}

fn helper_failed(phase: &str, message: &str) -> PublicError {
    PublicError::new(
        ErrorCode::ExternalProcessFailed,
        format!("the TUN helper failed during {phase}"),
    )
    .detail(message.to_owned())
}

async fn read_message(pipe: &mut NamedPipeServer) -> Result<Option<TunHelperMessage>, PublicError> {
    let mut length = [0u8; 4];
    if let Err(error) = pipe.read_exact(&mut length).await {
        if error.kind() == std::io::ErrorKind::UnexpectedEof {
            return Ok(None);
        }
        return Err(pipe_error("the TUN helper pipe could not be read", &error));
    }
    let length = usize::try_from(u32::from_le_bytes(length)).unwrap_or(usize::MAX);
    if length == 0 || length > tun_helper_ipc::MAX_FRAME_BYTES + 1 {
        return Err(PublicError::new(
            ErrorCode::InvalidArgument,
            "the TUN helper sent a frame of an impossible length",
        ));
    }
    let mut frame = vec![0u8; length];
    if let Err(error) = pipe.read_exact(&mut frame).await {
        if error.kind() == std::io::ErrorKind::UnexpectedEof {
            return Ok(None);
        }
        return Err(pipe_error("the TUN helper pipe could not be read", &error));
    }
    tun_helper_ipc::decode(&frame).map(Some)
}

async fn write_message(
    pipe: &mut NamedPipeServer,
    message: &TunHelperMessage,
) -> Result<(), PublicError> {
    let frame = message.encode()?;
    let length = u32::try_from(frame.len()).map_err(|_| {
        PublicError::new(
            ErrorCode::Internal,
            "the TUN helper frame does not fit its length prefix",
        )
    })?;
    pipe.write_all(&length.to_le_bytes())
        .await
        .map_err(|error| pipe_error("the TUN helper pipe could not be written", &error))?;
    pipe.write_all(&frame)
        .await
        .map_err(|error| pipe_error("the TUN helper pipe could not be written", &error))?;
    pipe.flush()
        .await
        .map_err(|error| pipe_error("the TUN helper pipe could not be flushed", &error))
}

fn pipe_error(message: &str, error: &std::io::Error) -> PublicError {
    PublicError::new(ErrorCode::IoError, message).detail(error.to_string())
}

fn io(path: &Path, error: &std::io::Error) -> PublicError {
    PublicError::new(
        ErrorCode::IoError,
        format!(
            "the TUN helper token file at {} could not be written",
            path.display()
        ),
    )
    .detail(error.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The helper log is a distinct sibling of the config, so it cannot collide with the config, the
    /// token or the runtime's own `.log` name.
    #[test]
    fn the_helper_log_is_a_distinct_sibling_of_the_config() {
        let config = Path::new(r"C:\rt\tun\tun-1.json");
        let log = helper_log_path(config);
        assert!(log.ends_with("tun-1.helper.log"), "{log:?}");
        assert_ne!(log, token_path_for(config));
        assert_ne!(log, config.with_extension("log"));
    }

    /// A *successful* launch must not be read as "the helper exited".
    ///
    /// This is the regression the plane-switch hang was: `ShellExecuteW(runas)` returns as soon as
    /// the elevated process exists, so the launch resolves long before the helper has dialled the
    /// pipe. Treating that as failure aborted a session that was starting correctly, and the failure
    /// path then blocked writing `Stop` to a pipe with no client — a permanent in-flight switch.
    #[test]
    fn a_successful_launch_keeps_waiting_for_the_connect() {
        let launched: Result<Result<(), PublicError>, _> = Ok(Ok(()));
        assert_eq!(
            classify_launch(&launched),
            LaunchOutcome::KeepWaiting { succeeded: true }
        );
    }

    /// A *failed* launch is decisive: a declined prompt can never produce a connect, so waiting out
    /// the window for one would only turn a clear sentence into a timeout.
    #[test]
    fn a_failed_launch_stops_the_wait() {
        let launched: Result<Result<(), PublicError>, _> = Ok(Err(PublicError::new(
            ErrorCode::TunAuthorizationRequired,
            "declined",
        )));
        assert_eq!(classify_launch(&launched), LaunchOutcome::Failed);
    }

    /// A launcher that went silent is not a verdict on the helper, so the connect is still awaited —
    /// under the full prompt window, since no success was reported to license shortening it.
    #[test]
    fn a_silent_launcher_keeps_waiting_under_the_prompt_window() {
        let (tx, rx) = tokio::sync::oneshot::channel::<Result<(), PublicError>>();
        drop(tx);
        let launched = rx.blocking_recv();
        assert_eq!(
            classify_launch(&launched),
            LaunchOutcome::KeepWaiting { succeeded: false }
        );
    }
}
