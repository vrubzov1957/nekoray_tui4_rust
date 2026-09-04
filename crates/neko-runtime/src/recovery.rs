use neko_domain::{ErrorCode, PublicError, RuntimeSlot};
use neko_platform::{AppPaths, ProcessIdentity};
use std::{
    path::{Path, PathBuf},
    time::Duration,
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RuntimeJournalRecord {
    pub slot: RuntimeSlot,
    pub generation: u64,
    pub plan_hash: String,
    pub owner_instance_id: String,
    pub pid: Option<u32>,
    pub process_start_id: Option<String>,
    pub config_path: Option<PathBuf>,
    pub privileged: bool,
    pub status: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RuntimeRecoveryReport {
    pub inspected: usize,
    pub stopped: usize,
    pub stale_files_removed: usize,
    pub warnings: Vec<String>,
}

/// Recover process slots left in the durable journal by a crashed backend.
///
/// A journal entry is never enough to authorize a kill by itself. The recorded config path must
/// be inside the current installation's private runtime root, and the PID's process-start identity
/// must exactly match the recorded identity. A mismatch is treated as foreign ownership and startup
/// fails closed rather than risking termination of an unrelated process.
pub async fn recover_runtime_journal(
    paths: &AppPaths,
    records: &[RuntimeJournalRecord],
) -> Result<RuntimeRecoveryReport, PublicError> {
    let mut report = RuntimeRecoveryReport::default();
    for record in records {
        report.inspected = report.inspected.saturating_add(1);
        let config_path = record.config_path.as_deref();
        if let Some(path) = config_path {
            ensure_owned_runtime_path(&paths.runtime_dir, path)?;
        }
        let Some(pid) = record.pid else {
            if let Some(path) = config_path {
                if remove_owned_file(path)? {
                    report.stale_files_removed = report.stale_files_removed.saturating_add(1);
                }
            }
            continue;
        };
        let Some(expected_start) = record.process_start_id.as_deref() else {
            return Err(PublicError::new(
                ErrorCode::RuntimeForeign,
                format!(
                    "runtime journal for {:?} has PID {pid} but no process-start identity; refusing recovery kill",
                    record.slot
                ),
            ));
        };
        match ProcessIdentity::inspect(pid)? {
            None => {
                if let Some(path) = config_path {
                    if remove_owned_file(path)? {
                        report.stale_files_removed = report.stale_files_removed.saturating_add(1);
                    }
                }
            }
            Some(process) if process.start_id != expected_start => {
                return Err(PublicError::new(
                    ErrorCode::RuntimeForeign,
                    format!(
                        "runtime journal PID {pid} for {:?} was reused by a foreign process",
                        record.slot
                    ),
                ));
            }
            Some(_) => {
                stop_exact_process(pid, expected_start, record.privileged).await?;
                report.stopped = report.stopped.saturating_add(1);
                if let Some(path) = config_path {
                    if remove_owned_file(path)? {
                        report.stale_files_removed = report.stale_files_removed.saturating_add(1);
                    }
                }
            }
        }
    }
    report.stale_files_removed = report
        .stale_files_removed
        .saturating_add(cleanup_stale_runtime_files(paths)?);
    Ok(report)
}

pub fn cleanup_stale_runtime_files(paths: &AppPaths) -> Result<usize, PublicError> {
    let mut removed = 0usize;
    if !paths.runtime_dir.exists() {
        return Ok(0);
    }
    for entry in std::fs::read_dir(&paths.runtime_dir).map_err(io_error)? {
        let path = entry.map_err(io_error)?.path();
        let file_name = path
            .file_name()
            .and_then(|value| value.to_str())
            .unwrap_or_default();
        let temporary = path.extension().is_some_and(|ext| ext == "tmp")
            || file_name == "nekotui-askpass"
            || file_name.starts_with("candidate-");
        if temporary && path.is_file() && remove_owned_file(&path)? {
            removed = removed.saturating_add(1);
        }
    }
    Ok(removed)
}

fn ensure_owned_runtime_path(runtime_root: &Path, path: &Path) -> Result<(), PublicError> {
    if !path.is_absolute() || !path.starts_with(runtime_root) {
        return Err(PublicError::new(
            ErrorCode::RuntimeForeign,
            format!(
                "journalled runtime config is outside owned runtime root: {}",
                path.display()
            ),
        ));
    }
    Ok(())
}

fn remove_owned_file(path: &Path) -> Result<bool, PublicError> {
    match std::fs::remove_file(path) {
        Ok(()) => Ok(true),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(io_error(error)),
    }
}

#[cfg(unix)]
async fn stop_exact_process(
    pid: u32,
    expected_start: &str,
    privileged: bool,
) -> Result<(), PublicError> {
    send_signal(pid, "-TERM", privileged).await?;
    if wait_gone_or_same(pid, expected_start, Duration::from_secs(3)).await? {
        return Ok(());
    }
    send_signal(pid, "-KILL", privileged).await?;
    if wait_gone_or_same(pid, expected_start, Duration::from_secs(2)).await? {
        return Ok(());
    }
    Err(PublicError::new(
        ErrorCode::RuntimeBusy,
        format!("managed runtime PID {pid} did not stop during recovery"),
    ))
}

#[cfg(unix)]
async fn send_signal(pid: u32, signal: &str, privileged: bool) -> Result<(), PublicError> {
    let pid_text = pid.to_string();
    let status = if privileged {
        privileged_kill_command(signal, &pid_text).status().await
    } else {
        tokio::process::Command::new("/bin/kill")
            .args([signal, &pid_text])
            .status()
            .await
    }
    .map_err(|error| {
        PublicError::new(ErrorCode::IoError, "runtime recovery signal failed")
            .detail(error.to_string())
    })?;
    if status.success() {
        Ok(())
    } else if privileged {
        Err(PublicError::new(
            ErrorCode::PermissionDenied,
            "privileged runtime recovery could not signal the verified owned process; authorization may be required",
        ))
    } else {
        Err(PublicError::new(
            ErrorCode::ExternalProcessFailed,
            format!("runtime recovery signal {signal} failed for PID {pid}"),
        ))
    }
}

#[cfg(target_os = "linux")]
fn privileged_kill_command(signal: &str, pid: &str) -> tokio::process::Command {
    // Prefer the same short-lived Polkit elevation family as Linux TUN start. If pkexec
    // is unavailable, fail closed to a non-interactive sudo ticket instead of waiting
    // for credentials from a background daemon.
    if std::path::Path::new("/usr/bin/pkexec").is_file() {
        let mut command = tokio::process::Command::new("/usr/bin/pkexec");
        command.args(["/bin/kill", signal, pid]);
        command
    } else {
        let mut command = tokio::process::Command::new("/usr/bin/sudo");
        command.args(["-n", "/bin/kill", signal, pid]);
        command
    }
}

#[cfg(target_os = "macos")]
fn privileged_kill_command(signal: &str, pid: &str) -> tokio::process::Command {
    let mut command = tokio::process::Command::new("/usr/bin/sudo");
    command.args(["-n", "/bin/kill", signal, pid]);
    command
}

#[cfg(all(unix, not(any(target_os = "linux", target_os = "macos"))))]
fn privileged_kill_command(signal: &str, pid: &str) -> tokio::process::Command {
    let mut command = tokio::process::Command::new("/usr/bin/sudo");
    command.args(["-n", "/bin/kill", signal, pid]);
    command
}

#[cfg(unix)]
async fn wait_gone_or_same(
    pid: u32,
    expected_start: &str,
    timeout: Duration,
) -> Result<bool, PublicError> {
    let deadline = tokio::time::Instant::now() + timeout;
    loop {
        match ProcessIdentity::inspect(pid)? {
            None => return Ok(true),
            Some(process) if process.start_id != expected_start => {
                return Err(PublicError::new(
                    ErrorCode::RuntimeForeign,
                    "managed runtime PID identity changed during recovery",
                ));
            }
            Some(_) => {}
        }
        if tokio::time::Instant::now() >= deadline {
            return Ok(false);
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

#[cfg(windows)]
async fn stop_exact_process(
    pid: u32,
    _expected_start: &str,
    _privileged: bool,
) -> Result<(), PublicError> {
    Err(PublicError::new(
        ErrorCode::RuntimeForeign,
        format!(
            "live journalled PID {pid} requires the Windows authenticated helper/process-identity recovery path; refusing an unsafe kill"
        ),
    ))
}

#[cfg(not(any(unix, windows)))]
async fn stop_exact_process(
    _pid: u32,
    _expected_start: &str,
    _privileged: bool,
) -> Result<(), PublicError> {
    Err(PublicError::new(
        ErrorCode::UnsupportedEnvironment,
        "runtime recovery is unsupported on this platform",
    ))
}

fn io_error(error: std::io::Error) -> PublicError {
    PublicError::new(
        ErrorCode::IoError,
        "runtime recovery filesystem operation failed",
    )
    .detail(error.to_string())
}
