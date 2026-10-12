use crate::{
    plan::SlotPlan,
    recovery::RuntimeJournalRecord,
    runtime_log::{RuntimeLogLine, RuntimeLogStream},
    singbox::validate_config,
};
use neko_domain::{ErrorCode, InstanceId, PublicError, RuntimeSlot};
use neko_platform::{ProcessIdentity, elevation};
use std::{
    path::{Path, PathBuf},
    process::Stdio,
    time::Duration,
};
use tokio::{
    io::{AsyncBufReadExt, BufReader},
    net::TcpStream,
    process::{Child, Command},
    sync::broadcast,
    task::JoinHandle,
};

pub async fn prevalidate_slot(
    binary: &Path,
    dir: &Path,
    plan: &SlotPlan,
) -> Result<(), PublicError> {
    std::fs::create_dir_all(dir).map_err(io)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700)).map_err(io)?;
    }
    let path = dir
        .join(format!("candidate-{:?}-{}.json", plan.slot, plan.generation).to_ascii_lowercase());
    let bytes = serde_json::to_vec_pretty(&plan.config).map_err(|e| {
        PublicError::new(ErrorCode::Internal, "runtime config serialization failed")
            .detail(e.to_string())
    })?;
    std::fs::write(&path, bytes).map_err(io)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).map_err(io)?;
    }
    let result = validate_config(binary, &path).await;
    let _ = std::fs::remove_file(&path);
    result
}

#[derive(Debug)]
pub struct RunningSlot {
    pub slot: RuntimeSlot,
    pub pid: u32,
    pub hash: String,
    pub plan: SlotPlan,
    process: SlotProcess,
    log_task: Option<JoinHandle<()>>,
    privilege_refresh_task: Option<JoinHandle<()>>,
    config_path: PathBuf,
    privileged: bool,
    process_start_id: Option<String>,
}

/// How this slot's process is owned, which decides how it is observed and stopped.
///
/// The two variants are not a stylistic split: they answer "can this process be signalled directly?"
/// differently. A [`Self::Direct`] child is a process this user owns, so `try_wait`/`start_kill` are
/// the whole story (and that is what every platform but Windows uses, plus the non-TUN planes on
/// Windows). A [`Self::Helper`] slot is an *elevated* sing-box reached only through
/// `nekotui-win-helper.exe` over a named pipe: this user cannot signal it, so liveness comes from
/// the pipe and shutdown is a message (`ADR-0009`).
#[derive(Debug)]
enum SlotProcess {
    /// Boxed because a `tokio::process::Child` is a few hundred bytes and the helper variant is a
    /// pointer: without the box every slot — including the common `Direct` ones — would carry the
    /// union of both, which is exactly the kind of size the enum exists not to have.
    Direct(Box<Child>),
    #[cfg(windows)]
    Helper(Box<crate::tun_helper::HelperSession>),
}

impl RunningSlot {
    pub async fn start(
        binary: &Path,
        dir: &Path,
        plan: &SlotPlan,
        log_tx: &broadcast::Sender<RuntimeLogLine>,
    ) -> Result<Self, PublicError> {
        let config_path = write_slot_config(dir, plan)?;

        // Validation always uses the exact unprivileged resolved binary before a live slot is stopped.
        validate_config(binary, &config_path).await?;

        // The Windows TUN plane is not a child of this process: it is an elevated sidecar reached
        // over a named pipe, and it needs a different set of verbs for every lifecycle operation.
        // The branch is taken before any `tokio::process::Command` is built so that there is exactly
        // one place where the two shapes diverge.
        #[cfg(windows)]
        if plan.privileged {
            return start_windows_helper(dir, &config_path, plan, log_tx).await;
        }

        start_direct(binary, dir, &config_path, plan, log_tx).await
    }

    pub fn poll_exit(&mut self) -> Result<Option<String>, PublicError> {
        match self.process {
            SlotProcess::Direct(ref mut child) => match child.try_wait().map_err(io)? {
                Some(status) => {
                    self.finish();
                    Ok(Some(status.to_string()))
                }
                None => Ok(None),
            },
            #[cfg(windows)]
            SlotProcess::Helper(ref mut helper) => match helper.try_poll_exit() {
                Some(status) => {
                    self.finish();
                    Ok(Some(status))
                }
                None => Ok(None),
            },
        }
    }

    #[must_use]
    pub fn journal_record(&self, instance_id: InstanceId) -> RuntimeJournalRecord {
        RuntimeJournalRecord {
            slot: self.slot,
            generation: self.plan.generation,
            plan_hash: self.hash.clone(),
            owner_instance_id: instance_id.to_string(),
            pid: Some(self.pid),
            process_start_id: self.process_start_id.clone(),
            config_path: Some(self.config_path.clone()),
            privileged: self.privileged,
            status: "running".into(),
        }
    }

    pub async fn stop(mut self) -> Result<(), PublicError> {
        // On Windows the TUN plane is an elevated sidecar this user cannot signal, so "stop" is a
        // message over the pipe rather than a signal. Asking is the *only* correct verb: a
        // `start_kill` here would target a handle this process does not hold, and there is no
        // `TerminateProcess` fallback that is not a privilege violation. See `ADR-0009`.
        #[cfg(windows)]
        if let SlotProcess::Helper(ref mut helper) = self.process {
            if let Some(expected) = self.process_start_id.as_deref()
                && let Some(current) = ProcessIdentity::inspect(self.pid)?
                && current.start_id != expected
            {
                // The pid was recycled between readiness and shutdown: the thing we journalled is
                // not the thing running, so nothing may be stopped through it.
                return Err(PublicError::new(
                    ErrorCode::RuntimeForeign,
                    "refusing to stop a reused/foreign runtime PID",
                ));
            }
            helper.stop().await;
            self.finish();
            return Ok(());
        }

        // Child::start_kill is the portable hard fallback. On Unix, try TERM first without a shell.
        //
        // On Unix the `Helper` variant does not exist ([`SlotProcess`] is `#[cfg(windows)]` for it),
        // so this is a plain binding rather than a `let … else` with an `unreachable!()` in the else.
        // That is not a style preference: a `let` with a *refutable* pattern is a compile error, so a
        // future Unix variant stops the build here. The `let … else` form would have compiled and
        // turned the same discovery into a panic on a machine nobody is watching — the opposite of
        // what the else clause was there to say.
        #[cfg(unix)]
        {
            let SlotProcess::Direct(child) = &mut self.process;
            if let Some(expected) = self.process_start_id.as_deref() {
                match ProcessIdentity::inspect(self.pid)? {
                    Some(current) if current.start_id == expected => {}
                    Some(_) => {
                        return Err(PublicError::new(
                            ErrorCode::RuntimeForeign,
                            "refusing to stop a reused/foreign runtime PID",
                        ));
                    }
                    None => {
                        self.finish();
                        return Ok(());
                    }
                }
            }
            let pid = self.pid.to_string();
            let mut command = term_command(self.privileged, &pid);
            // `kill` is a question with a status for an answer, and its diagnostics must not reach the
            // terminal the TUI is drawing on: a privileged `sudo -n /bin/kill` on an expired lease
            // answers on stderr. Same rule as `neko_platform::process::run_quiet`, applied to the async
            // `tokio::process` side where that helper (which is synchronous) cannot be used.
            command
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null());
            let _ = command.status().await;
            if tokio::time::timeout(Duration::from_secs(3), child.wait())
                .await
                .is_ok()
            {
                self.finish();
                return Ok(());
            }
        }
        // A `match` rather than an `if let`, for the reason the Unix block above gives in reverse: on
        // Unix `SlotProcess` has exactly one variant, so `if let` would be an irrefutable pattern with
        // no else branch — and a second variant would then be silently skipped here instead of failing
        // to compile. The arm is written out so that neither platform can grow a variant unnoticed.
        match &mut self.process {
            SlotProcess::Direct(child) => {
                let _ = child.start_kill();
                let _ = tokio::time::timeout(Duration::from_secs(2), child.wait()).await;
            }
            // Unreachable on Windows by construction — a `Helper` slot returned above — and absent on
            // Unix, where the variant does not exist at all.
            #[cfg(windows)]
            SlotProcess::Helper(_) => {}
        }
        self.finish();
        Ok(())
    }

    fn finish(&mut self) {
        if let Some(task) = self.log_task.take() {
            task.abort();
        }
        if let Some(task) = self.privilege_refresh_task.take() {
            task.abort();
        }
        match &mut self.process {
            SlotProcess::Direct(child) => {
                // The child is already gone on every path that reaches here, but a slot dropped
                // without an explicit stop must not leave the token file behind.
                let _ = child;
            }
            #[cfg(windows)]
            SlotProcess::Helper(helper) => {
                helper.abort_tasks();
                helper.cleanup();
            }
        }
        let _ = std::fs::remove_file(&self.config_path);
    }
}

/// Write a slot's compiled config into its runtime directory, atomically.
///
/// Atomic because the helper and the readiness probe both read this file: a partial write observed
/// by either is a config error that has nothing to do with the config. The permissions are the same
/// `0700`/`0600` pair the rest of the runtime uses, and on Windows the inheritance of the profile
/// directory's ACL is what restricts it (there is no `chmod` bit to set).
fn write_slot_config(dir: &Path, plan: &SlotPlan) -> Result<PathBuf, PublicError> {
    std::fs::create_dir_all(dir).map_err(io)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700)).map_err(io)?;
    }
    let name = format!("{:?}-{}.json", plan.slot, plan.generation).to_ascii_lowercase();
    let config_path = dir.join(name);
    let temp_path = config_path.with_extension("json.tmp");
    let bytes = serde_json::to_vec_pretty(&plan.config).map_err(|e| {
        PublicError::new(ErrorCode::Internal, "runtime config serialization failed")
            .detail(e.to_string())
    })?;
    std::fs::write(&temp_path, bytes).map_err(io)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&temp_path, std::fs::Permissions::from_mode(0o600)).map_err(io)?;
    }
    std::fs::rename(&temp_path, &config_path).map_err(io)?;
    Ok(config_path)
}

/// Start a slot as an ordinary child process of this one.
///
/// This is every plane on macOS and Linux and the non-TUN planes on Windows. The privileged branch
/// still exists here for the Unix platforms, where a privileged TUN is an ordinary child of `sudo`
/// or a capability-granted copy and *can* be signalled.
async fn start_direct(
    binary: &Path,
    dir: &Path,
    config_path: &Path,
    plan: &SlotPlan,
    log_tx: &broadcast::Sender<RuntimeLogLine>,
) -> Result<RunningSlot, PublicError> {
    let (mut command, readiness_timeout, process_privileged) = if plan.privileged {
        let elevated = elevation::tun_command(binary, config_path, dir)?;
        let process_privileged = elevated.process_privileged;
        let mut command = Command::new(elevated.program);
        command.args(elevated.args);
        for (key, value) in elevated.env {
            command.env(key, value);
        }
        // After the elevation's own variables, so the strip cannot be undone by them: the privileged
        // branch is the same engine and takes the same rule (iteration 52, `ADR-0143`).
        crate::engine_env::without_proxy_environment(&mut command);
        (
            command,
            Duration::from_secs(elevated.readiness_timeout_secs),
            process_privileged,
        )
    } else {
        let mut command = Command::new(binary);
        command.arg("run").arg("-c").arg(config_path);
        // Every plane is started from a defined environment: the plan decides where a slot dials,
        // and a proxy variable the user set for something else must not be able to move it
        // (iteration 52, `ADR-0143`).
        crate::engine_env::without_proxy_environment(&mut command);
        (command, Duration::from_secs(10), false)
    };
    command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    // On Windows the TUI has no console to hand down, so a console child would get a fresh, visible
    // one; the flag is a no-op on every other platform (see `neko_platform::process`). The async
    // command type re-exports `CommandExt`, so no import is needed here.
    #[cfg(windows)]
    command.creation_flags(neko_platform::process::console_hiding_flags());
    let mut child = match command.spawn() {
        Ok(child) => child,
        Err(error) => {
            let _ = std::fs::remove_file(config_path);
            return Err(PublicError::new(
                if plan.privileged {
                    ErrorCode::TunAuthorizationRequired
                } else {
                    ErrorCode::ExternalProcessFailed
                },
                "failed to start sing-box slot",
            )
            .detail(error.to_string()));
        }
    };
    let pid = child.id().ok_or_else(|| {
        PublicError::new(
            ErrorCode::ExternalProcessFailed,
            "sing-box PID is unavailable",
        )
    })?;
    let process_start_id = ProcessIdentity::inspect(pid)
        .ok()
        .flatten()
        .map(|process| process.start_id);

    let stdout = child.stdout.take();
    let stderr = child.stderr.take();
    let slot = plan.slot;
    let stdout_log_tx = log_tx.clone();
    let stderr_log_tx = log_tx.clone();
    // Drain both pipes concurrently. Reading stdout to EOF before stderr can deadlock a noisy
    // sing-box process when the other OS pipe fills while the process is still alive. Runtime
    // lines are also sent through the bounded public-log bridge; tracing remains the file-log
    // destination and must never write over the alternate-screen TUI.
    let log_task = Some(tokio::spawn(async move {
        let stdout_loop = async move {
            if let Some(stream) = stdout {
                let mut lines = BufReader::new(stream).lines();
                while let Ok(Some(line)) = lines.next_line().await {
                    let message = redact(&line);
                    tracing::info!(target:"sing_box", stream="stdout", message=%message);
                    let _ = stdout_log_tx.send(RuntimeLogLine {
                        slot,
                        stream: RuntimeLogStream::Stdout,
                        message,
                    });
                }
            }
        };
        let stderr_loop = async move {
            if let Some(stream) = stderr {
                let mut lines = BufReader::new(stream).lines();
                while let Ok(Some(line)) = lines.next_line().await {
                    let message = redact(&line);
                    tracing::info!(target:"sing_box", stream="stderr", message=%message);
                    let _ = stderr_log_tx.send(RuntimeLogLine {
                        slot,
                        stream: RuntimeLogStream::Stderr,
                        message,
                    });
                }
            }
        };
        tokio::join!(stdout_loop, stderr_loop);
    }));

    let deadline = tokio::time::Instant::now() + readiness_timeout;
    if plan.expected_listeners.is_empty() {
        // A slot with no probeable listener (currently TUN) still receives a bounded liveness
        // grace period. Do not accidentally wait the full 30-second privileged readiness budget.
        let alive_until = (tokio::time::Instant::now() + Duration::from_millis(500)).min(deadline);
        loop {
            if let Some(status) = child.try_wait().map_err(io)? {
                let _ = std::fs::remove_file(config_path);
                return Err(PublicError::new(
                    ErrorCode::ExternalProcessFailed,
                    format!("sing-box exited during startup: {status}"),
                ));
            }
            if tokio::time::Instant::now() >= alive_until {
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    } else {
        for listener in &plan.expected_listeners {
            loop {
                if TcpStream::connect(listener).await.is_ok() {
                    break;
                }
                if tokio::time::Instant::now() >= deadline {
                    let _ = child.start_kill();
                    let _ = child.wait().await;
                    let _ = std::fs::remove_file(config_path);
                    return Err(PublicError::new(
                        ErrorCode::Timeout,
                        format!("sing-box did not bind {listener}"),
                    ));
                }
                if let Some(status) = child.try_wait().map_err(io)? {
                    let _ = std::fs::remove_file(config_path);
                    return Err(PublicError::new(
                        ErrorCode::ExternalProcessFailed,
                        format!("sing-box exited during startup: {status}"),
                    ));
                }
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
        }
    }
    let privilege_refresh_task = spawn_privilege_refresh(process_privileged);
    Ok(RunningSlot {
        slot: plan.slot,
        pid,
        hash: plan.semantic_hash.clone(),
        plan: plan.clone(),
        process: SlotProcess::Direct(Box::new(child)),
        log_task,
        privilege_refresh_task,
        config_path: config_path.to_path_buf(),
        privileged: process_privileged,
        process_start_id,
    })
}

/// Start the Windows TUN plane: an elevated `nekotui-win-helper.exe` supervising sing-box.
///
/// The differences from [`start_direct`] are all consequences of the privilege boundary:
///
/// * the pid that gets journalled is **sing-box's**, taken from the helper's `ready` message, not
///   the helper's own — sing-box is the process whose death ends the datapath, and the helper is
///   only the thing holding the door open;
/// * liveness is read from the pipe, so there is no `try_wait`;
/// * logging is a *file* the helper writes, tailed here, because a pipe message and the log fire
///   hose do not belong on one channel (the module docs in `crate::tun_helper` argue this);
/// * readiness has already been established by the helper's `ready` (it observed sing-box survive
///   its own startup grace), so the supervisor only has to confirm the listener answers.
#[cfg(windows)]
async fn start_windows_helper(
    dir: &Path,
    config_path: &Path,
    plan: &SlotPlan,
    log_tx: &broadcast::Sender<RuntimeLogLine>,
) -> Result<RunningSlot, PublicError> {
    let mut helper = match crate::tun_helper::HelperSession::start(config_path, dir).await {
        Ok(helper) => helper,
        Err(error) => {
            let _ = std::fs::remove_file(config_path);
            return Err(error);
        }
    };
    let pid = helper.pid;
    let start_id = helper.start_id.clone();
    tracing::info!(target: "nekoray_diag", pid, %start_id, "the TUN helper session is ready; probing listeners");

    let log_task = Some(spawn_helper_log_tail(
        helper.log_path().to_path_buf(),
        plan.slot,
        log_tx.clone(),
    ));

    // The helper has already watched sing-box come up. What remains is the same listener probe
    // `start_direct` runs, under the same budget, so a slot that reports ready but never binds is
    // caught here rather than published to the UI as a working TUN.
    let deadline = tokio::time::Instant::now() + Duration::from_secs(30);
    for listener in &plan.expected_listeners {
        loop {
            if TcpStream::connect(listener).await.is_ok() {
                break;
            }
            if tokio::time::Instant::now() >= deadline {
                helper.stop().await;
                helper.abort_tasks();
                let _ = std::fs::remove_file(config_path);
                return Err(PublicError::new(
                    ErrorCode::Timeout,
                    format!("sing-box did not bind {listener}"),
                ));
            }
            if let Some(status) = helper.try_poll_exit() {
                helper.stop().await;
                helper.abort_tasks();
                let _ = std::fs::remove_file(config_path);
                return Err(PublicError::new(
                    ErrorCode::ExternalProcessFailed,
                    format!("sing-box exited during startup: {status}"),
                ));
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }

    Ok(RunningSlot {
        slot: plan.slot,
        pid,
        hash: plan.semantic_hash.clone(),
        plan: plan.clone(),
        process: SlotProcess::Helper(Box::new(helper)),
        log_task,
        privilege_refresh_task: spawn_privilege_refresh(true),
        config_path: config_path.to_path_buf(),
        // The journal must record `true`: the process it names is elevated and cannot be stopped by
        // ordinary means, which is precisely what recovery needs to know.
        privileged: true,
        process_start_id: Some(start_id),
    })
}

/// Tail the helper's sing-box log file into the runtime log channel.
///
/// The same shape as `start_direct`'s stdout/stderr drain, and for the same reason: this is the one
/// path by which sing-box's own diagnostics reach the UI. The file is read incrementally (a growing
/// offset rather than a re-read), so a long-running TUN does not re-emit its whole history every
/// second, and the offset is reset when the helper truncates the file for a new session.
#[cfg(windows)]
fn spawn_helper_log_tail(
    path: PathBuf,
    slot: RuntimeSlot,
    log_tx: broadcast::Sender<RuntimeLogLine>,
) -> JoinHandle<()> {
    tokio::spawn(async move {
        use tokio::io::AsyncSeekExt;
        let mut offset = 0u64;
        loop {
            // The file appears only once the helper has spawned sing-box; a missing file is the
            // normal state for the first fraction of a second, so absence is not an error here.
            if let Ok(mut file) = tokio::fs::File::open(&path).await {
                let length = file.metadata().await.map_or(0, |meta| meta.len());
                if length < offset {
                    // A new session truncated the file: start again from the top.
                    offset = 0;
                }
                if length > offset && file.seek(std::io::SeekFrom::Start(offset)).await.is_ok() {
                    let mut reader = BufReader::new(file);
                    loop {
                        let mut line = String::new();
                        let Ok(read) = reader.read_line(&mut line).await else {
                            break;
                        };
                        if read == 0 {
                            break;
                        }
                        offset = offset.saturating_add(u64::try_from(read).unwrap_or(0));
                        let message = redact(line.trim_end());
                        if message.is_empty() {
                            continue;
                        }
                        tracing::info!(target:"sing_box", stream="helper-log", message=%message);
                        let _ = log_tx.send(RuntimeLogLine {
                            slot,
                            stream: RuntimeLogStream::Stdout,
                            message,
                        });
                    }
                }
            }
            tokio::time::sleep(Duration::from_millis(500)).await;
        }
    })
}

#[cfg(target_os = "linux")]
fn term_command(privileged: bool, pid: &str) -> Command {
    if !privileged {
        let mut command = Command::new("/bin/kill");
        command.args(["-TERM", pid]);
        return command;
    }
    if std::path::Path::new("/usr/bin/pkexec").is_file() {
        let mut command = Command::new("/usr/bin/pkexec");
        command.args(["/bin/kill", "-TERM", pid]);
        command
    } else {
        let mut command = Command::new("/usr/bin/sudo");
        command.args(["-n", "/bin/kill", "-TERM", pid]);
        command
    }
}

#[cfg(target_os = "macos")]
fn term_command(privileged: bool, pid: &str) -> Command {
    let mut command = if privileged {
        Command::new("/usr/bin/sudo")
    } else {
        Command::new("/bin/kill")
    };
    if privileged {
        command.args(["-n", "/bin/kill", "-TERM", pid]);
    } else {
        command.args(["-TERM", pid]);
    }
    command
}

#[cfg(all(unix, not(any(target_os = "linux", target_os = "macos"))))]
fn term_command(privileged: bool, pid: &str) -> Command {
    let mut command = if privileged {
        Command::new("/usr/bin/sudo")
    } else {
        Command::new("/bin/kill")
    };
    if privileged {
        command.args(["-n", "/bin/kill", "-TERM", pid]);
    } else {
        command.args(["-TERM", pid]);
    }
    command
}

fn spawn_privilege_refresh(_process_privileged: bool) -> Option<JoinHandle<()>> {
    // macOS authorization refresh is intentionally controller-session scoped in neko-platform,
    // not tied to a particular TUN child. Linux capability-based TUN needs no keepalive.
    None
}

fn io(err: std::io::Error) -> PublicError {
    PublicError::new(
        ErrorCode::IoError,
        "runtime filesystem/process operation failed",
    )
    .detail(err.to_string())
}

fn redact(line: &str) -> String {
    let lower = line.to_ascii_lowercase();
    if ["password", "authorization", "uuid", "private_key", "token"]
        .iter()
        .any(|needle| lower.contains(needle))
    {
        "[sing-box redacted sensitive line]".into()
    } else {
        line.chars().take(800).collect()
    }
}
