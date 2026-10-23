use neko_domain::{ErrorCode, PublicError, RuntimeSlot};
use neko_platform::{AppPaths, ProcessIdentity};
use std::path::{Path, PathBuf};
// Signal delivery, the grace period and the Windows terminator all need a child's stdio closed and
// a clock to wait on. The two platforms differ in the *signal* — `/bin/kill` against `taskkill` —
// and not in the contract around it.
#[cfg(any(unix, windows))]
use std::process::Stdio;
#[cfg(any(unix, windows))]
use std::time::Duration;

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
///
/// # The one plane that is not recovered by signalling a process
///
/// The raw tier is a process this installation started on Linux and a system `LaunchDaemon` on
/// macOS (ADR-0029), and the two need opposite treatment — see [`stop_raw_tier`]. The journal record
/// is what makes the difference observable at all: it is the only durable statement that a datapath
/// was live when the previous backend died.
pub async fn recover_runtime_journal(
    paths: &AppPaths,
    records: &[RuntimeJournalRecord],
) -> Result<RuntimeRecoveryReport, PublicError> {
    let mut report = RuntimeRecoveryReport::default();
    for record in records {
        report.inspected = report.inspected.saturating_add(1);

        // Asked first, and for the raw-tier slot only: where the plane has a control protocol, that
        // protocol *is* the way to take it down, and the pid path below must not be reached for it.
        if let Some(stopped) = stop_raw_tier(record).await? {
            if stopped {
                report.stopped = report.stopped.saturating_add(1);
            }
            continue;
        }

        let config_path = record.config_path.as_deref();
        if let Some(path) = config_path {
            ensure_owned_runtime_path(&paths.runtime_dir, path)?;
        }
        let Some(pid) = record.pid else {
            if let Some(path) = config_path
                && remove_owned_file(path)?
            {
                report.stale_files_removed = report.stale_files_removed.saturating_add(1);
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
                if let Some(path) = config_path
                    && remove_owned_file(path)?
                {
                    report.stale_files_removed = report.stale_files_removed.saturating_add(1);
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
                if let Some(path) = config_path
                    && remove_owned_file(path)?
                {
                    report.stale_files_removed = report.stale_files_removed.saturating_add(1);
                }
            }
        }
    }
    report.stale_files_removed = report
        .stale_files_removed
        .saturating_add(cleanup_stale_runtime_files(paths)?);
    Ok(report)
}

/// Take the raw tier down, or report that this platform's raw tier is recovered by its pid.
///
/// `Ok(Some(stopped))` means the plane was handled here and the caller must not touch the pid;
/// `Ok(None)` means the raw tier is a process this installation owns and the identity-checked pid
/// path below owns its recovery.
///
/// # Why this exists at all
///
/// Before the macOS engine became reachable, every journalled slot was a process this installation
/// had started, so "recover it" and "signal its pid" were the same sentence. `zapretd` breaks that
/// equivalence in both directions at once:
///
/// * **Signalling the daemon is wrong even when it works.** launchd restarts a `KeepAlive` job, and
///   the restarted daemon reloads the strategy its plist names, so a successful `kill` restores the
///   very datapath recovery was trying to remove — while reporting `stopped: 1`.
/// * **Signalling the daemon usually cannot work.** It runs as root, so the kill needs
///   `sudo -n /bin/kill`, which fails closed without a cached ticket and turns "you crashed with
///   zapret enabled" into "the application will not start".
///
/// The daemon's own `stop` command is the platform's primitive for this: it tears down the datapath
/// and leaves the job loaded, which is exactly what the next `Enable` wants to find.
///
/// # Errors
///
/// Whatever the control client reports, except "nothing is listening" — that is "there is no
/// datapath to take down", the same success `Disable` after a crash is.
#[cfg(any())] // DEPRECATED (ADR-0044): the macOS daemon path is off the tree.
async fn stop_raw_tier(record: &RuntimeJournalRecord) -> Result<Option<bool>, PublicError> {
    if record.slot != RuntimeSlot::Zapret {
        return Ok(None);
    }
    // §12.3's socket. Resolving the constants reads no file and needs no privilege; connecting is
    // what the socket's `0660 root:admin` mode allows an administrator without a prompt.
    let paths = neko_platform::zapret_daemon::ZapretSystemPaths::resolve()?;
    let client = crate::zapret::ZapretCtlClient::new(paths.socket_path);
    match client.stop().await {
        Ok(()) => Ok(Some(true)),
        // Nothing is listening: the daemon was never installed, or is gone. Either way there is no
        // datapath of ours left running, and the guard job — installed with the daemon — is what
        // flushes the pf anchor in the window before the daemon comes back.
        Err(error) if error.code == ErrorCode::ZapretEngineUnavailable => Ok(Some(false)),
        Err(error) => Err(error),
    }
}

/// The raw tier of a platform where it is a process this installation owns.
///
/// `None` for every record, including the raw-tier one: `nfqws` is started, journalled and killed by
/// this installation, so its recovery is the identity-checked pid path — the same one the other four
/// planes use.
///
/// # Errors
///
/// Never; the signature matches [`stop_raw_tier`]'s so the caller has one shape to handle.
#[allow(clippy::unused_async)]
async fn stop_raw_tier(_record: &RuntimeJournalRecord) -> Result<Option<bool>, PublicError> {
    Ok(None)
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
    // Null stdio on both branches: a recovery signal is sent from the runtime's own background
    // reconciliation, and `sudo -n /bin/kill` on an expired lease would otherwise write
    // `sudo: a password is required` into whatever terminal the process happens to hold — which in
    // embedded mode is the TUI's alternate screen. The status is the whole answer here.
    let status = if privileged {
        let mut command = privileged_kill_command(signal, &pid_text);
        command
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        command.status().await
    } else {
        tokio::process::Command::new("/bin/kill")
            .args([signal, &pid_text])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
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

/// Wait until the process is gone, or report that the pid now names something else.
///
/// Shared by both platforms because the question is the same one: after a termination request, is
/// the *recorded* process gone? A pid that has been reused by an unrelated process is not our
/// success, it is a foreign owner we must not report as recovered.
#[cfg(any(unix, windows))]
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

/// Stop a journalled engine on Windows, with the same identity contract as the Unix arm.
///
/// # Why this exists at all
///
/// It used to refuse:
///
/// ```text
/// live journalled PID 23376 requires the Windows authenticated helper/process-identity recovery
/// path; refusing an unsafe kill
/// ```
///
/// That refusal was the correct *safety* decision written as a dead end. Windows does not cascade
/// termination to children, so any daemon that dies without running its own shutdown — a closed
/// console, a crash, `schtasks /End` — leaves its engines running, holding their listening sockets
/// and their journal rows. The journal row then matches a live process, and startup failed closed
/// **forever**: `just run-package` could not even present the interface. The safety question and the
/// recovery question have to be answered in the same place, which is here.
///
/// # The identity question is asked twice, on purpose
///
/// `recover_runtime_journal` matched the recorded identity before calling this, and the match is
/// repeated immediately before the kill. On Unix a wrong target merely receives a signal it may
/// ignore, and the post-signal check catches a pid that changed owner in between. `taskkill /F` has
/// no such second chance — it ends whatever holds the number — so the cheap check happens on this
/// side of the decision.
#[cfg(windows)]
async fn stop_exact_process(
    pid: u32,
    expected_start: &str,
    privileged: bool,
) -> Result<(), PublicError> {
    match ProcessIdentity::inspect(pid)? {
        // Gone between the journal read and here: there is nothing left to stop, and the caller's
        // stale-file cleanup is all that remains.
        None => return Ok(()),
        Some(process) if process.start_id != expected_start => {
            return Err(PublicError::new(
                ErrorCode::RuntimeForeign,
                format!("runtime recovery PID {pid} was reused by a foreign process"),
            ));
        }
        Some(_) => {}
    }
    terminate_windows(pid, privileged).await?;
    if wait_gone_or_same(pid, expected_start, Duration::from_secs(3)).await? {
        return Ok(());
    }
    Err(PublicError::new(
        ErrorCode::RuntimeBusy,
        format!("managed runtime PID {pid} did not stop during recovery"),
    ))
}

/// End one verified process, and nothing else.
///
/// `taskkill /PID <pid> /F` without `/T`: the journalled row names one engine, so a tree kill would
/// be a wider action than the journal authorises. `%SystemRoot%` is used rather than a bare
/// `taskkill.exe` because a `PATH` entry earlier in the search order would run an arbitrary program
/// with this user's rights — the same reason the Unix arm names `/bin/kill` absolutely.
///
/// `privileged` does not change the mechanism: Windows has no non-interactive elevation equivalent
/// of `sudo -n`, so an engine started elevated by the TUN helper simply cannot be ended from a
/// standard user's session. That is reported as an authorization failure with a reason, never as a
/// silent success.
#[cfg(windows)]
async fn terminate_windows(pid: u32, privileged: bool) -> Result<(), PublicError> {
    let pid_text = pid.to_string();
    let mut command = tokio::process::Command::new(taskkill_exe());
    command
        .args(["/PID", &pid_text, "/F"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    // The daemon may have no console at all (`nekotuid-background`), in which case a console child
    // would be given a fresh, visible window.
    command.creation_flags(neko_platform::process::console_hiding_flags());
    let output = command.output().await.map_err(|error| {
        PublicError::new(
            ErrorCode::IoError,
            "runtime recovery could not run taskkill",
        )
        .detail(error.to_string())
    })?;
    if output.status.success() {
        return Ok(());
    }
    let stderr = String::from_utf8_lossy(&output.stderr).trim().to_owned();
    let stdout = String::from_utf8_lossy(&output.stdout).trim().to_owned();
    let detail = if stderr.is_empty() { stdout } else { stderr };
    if privileged {
        Err(PublicError::new(
            ErrorCode::PermissionDenied,
            "the verified runtime is elevated and cannot be stopped from this session; an administrator is required",
        )
        .detail(detail))
    } else {
        Err(PublicError::new(
            ErrorCode::ExternalProcessFailed,
            format!("runtime recovery could not stop PID {pid}"),
        )
        .detail(detail))
    }
}

/// `taskkill` from the system directory, never from `PATH`.
#[cfg(windows)]
fn taskkill_exe() -> std::ffi::OsString {
    std::env::var_os("SystemRoot").map_or_else(
        || std::ffi::OsString::from("taskkill.exe"),
        |root| {
            Path::new(&root)
                .join("System32")
                .join("taskkill.exe")
                .into()
        },
    )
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

#[cfg(test)]
mod tests {
    use super::*;

    fn record(slot: RuntimeSlot) -> RuntimeJournalRecord {
        RuntimeJournalRecord {
            slot,
            generation: 1,
            plan_hash: "plan".to_owned(),
            owner_instance_id: "instance".to_owned(),
            pid: Some(4242),
            process_start_id: Some("start".to_owned()),
            config_path: None,
            privileged: true,
            status: "running".to_owned(),
        }
    }

    /// The three planes that are always processes this installation owns.
    ///
    /// Only the macOS test below walks them — the other platforms stop their slots by pid — so the
    /// constant is gated with it.
    #[cfg(target_os = "macos")]
    const OWNED_PLANES: [RuntimeSlot; 3] =
        [RuntimeSlot::Primary, RuntimeSlot::Tun, RuntimeSlot::Aux];

    /// Only the raw-tier slot is routed through a control protocol, and only on the platform whose
    /// raw tier *has* one.
    ///
    /// This asserts the decision and deliberately not the request: taking the raw-tier branch would
    /// open a socket, and on a machine that has the daemon installed that means stopping a datapath
    /// the person running the suite may be relying on. The positive branch therefore belongs to the
    /// flag-gated integration test (§19), like every other live-engine path in this track.
    #[cfg(target_os = "macos")]
    #[tokio::test]
    async fn only_the_raw_tier_slot_is_routed_through_a_control_plane() {
        for slot in OWNED_PLANES {
            assert_eq!(
                stop_raw_tier(&record(slot))
                    .await
                    .expect("this arm does no I/O"),
                None,
                "{slot:?} is a process we started; the daemon knows nothing about it"
            );
        }
    }

    /// Where the raw tier is a child process, its recovery is the identity-checked pid path.
    #[cfg(not(target_os = "macos"))]
    #[tokio::test]
    async fn the_raw_tier_is_recovered_by_its_pid_where_it_is_a_process_we_own() {
        assert_eq!(
            stop_raw_tier(&record(RuntimeSlot::Zapret))
                .await
                .expect("this arm does no I/O"),
            None
        );
    }
}
