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
    child: Child,
    log_task: Option<JoinHandle<()>>,
    privilege_refresh_task: Option<JoinHandle<()>>,
    config_path: PathBuf,
    privileged: bool,
    process_start_id: Option<String>,
}

impl RunningSlot {
    pub async fn start(
        binary: &Path,
        dir: &Path,
        plan: &SlotPlan,
        log_tx: &broadcast::Sender<RuntimeLogLine>,
    ) -> Result<Self, PublicError> {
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
            std::fs::set_permissions(&temp_path, std::fs::Permissions::from_mode(0o600))
                .map_err(io)?;
        }
        std::fs::rename(&temp_path, &config_path).map_err(io)?;

        // Validation always uses the exact unprivileged resolved binary before a live slot is stopped.
        validate_config(binary, &config_path).await?;
        let (mut command, readiness_timeout) = if plan.privileged {
            let elevated = elevation::tun_command(binary, &config_path, dir)?;
            let mut command = Command::new(elevated.program);
            command.args(elevated.args);
            for (key, value) in elevated.env {
                command.env(key, value);
            }
            (
                command,
                Duration::from_secs(elevated.readiness_timeout_secs),
            )
        } else {
            let mut command = Command::new(binary);
            command.arg("run").arg("-c").arg(&config_path);
            (command, Duration::from_secs(10))
        };
        command
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let mut child = match command.spawn() {
            Ok(child) => child,
            Err(error) => {
                let _ = std::fs::remove_file(&config_path);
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
                        tracing::info!(target:"sing-box", stream="stdout", message=%message);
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
                        tracing::info!(target:"sing-box", stream="stderr", message=%message);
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
            let alive_until =
                (tokio::time::Instant::now() + Duration::from_millis(500)).min(deadline);
            loop {
                if let Some(status) = child.try_wait().map_err(io)? {
                    let _ = std::fs::remove_file(&config_path);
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
                        let _ = std::fs::remove_file(&config_path);
                        return Err(PublicError::new(
                            ErrorCode::Timeout,
                            format!("sing-box did not bind {listener}"),
                        ));
                    }
                    if let Some(status) = child.try_wait().map_err(io)? {
                        let _ = std::fs::remove_file(&config_path);
                        return Err(PublicError::new(
                            ErrorCode::ExternalProcessFailed,
                            format!("sing-box exited during startup: {status}"),
                        ));
                    }
                    tokio::time::sleep(Duration::from_millis(50)).await;
                }
            }
        }
        let privilege_refresh_task = spawn_privilege_refresh(plan.privileged);
        Ok(Self {
            slot: plan.slot,
            pid,
            hash: plan.semantic_hash.clone(),
            plan: plan.clone(),
            child,
            log_task,
            privilege_refresh_task,
            config_path,
            privileged: plan.privileged,
            process_start_id,
        })
    }

    pub fn poll_exit(&mut self) -> Result<Option<String>, PublicError> {
        match self.child.try_wait().map_err(io)? {
            Some(status) => {
                self.finish();
                Ok(Some(status.to_string()))
            }
            None => Ok(None),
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
        // Child::start_kill is the portable hard fallback. On Unix, try TERM first without a shell.
        #[cfg(unix)]
        {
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
            let _ = command.status().await;
            if tokio::time::timeout(Duration::from_secs(3), self.child.wait())
                .await
                .is_ok()
            {
                self.finish();
                return Ok(());
            }
        }
        let _ = self.child.start_kill();
        let _ = tokio::time::timeout(Duration::from_secs(2), self.child.wait()).await;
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
        let _ = std::fs::remove_file(&self.config_path);
    }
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

#[cfg(target_os = "macos")]
fn spawn_privilege_refresh(privileged: bool) -> Option<JoinHandle<()>> {
    if !privileged {
        return None;
    }
    Some(tokio::spawn(async move {
        let mut interval = tokio::time::interval(Duration::from_secs(60));
        interval.tick().await;
        loop {
            interval.tick().await;
            match Command::new("/usr/bin/sudo")
                .args(["-n", "-v"])
                .status()
                .await
            {
                Ok(status) if status.success() => {}
                Ok(status) => {
                    tracing::warn!(target:"nekotui::tun", %status, "macOS TUN sudo ticket refresh failed")
                }
                Err(error) => {
                    tracing::warn!(target:"nekotui::tun", %error, "macOS TUN sudo ticket refresh could not run")
                }
            }
        }
    }))
}

#[cfg(not(target_os = "macos"))]
fn spawn_privilege_refresh(_privileged: bool) -> Option<JoinHandle<()>> {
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
