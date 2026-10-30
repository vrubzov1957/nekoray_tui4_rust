use neko_domain::{ErrorCode, PublicError, RuntimeSlot};
use neko_platform::{AppPaths, ProcessIdentity, ProcessInstance};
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
    /// Rows whose recorded process was still running **as itself** and was stopped.
    pub stopped: usize,
    /// Rows whose process was already gone when recovery ran: the pid was free, or it now names a
    /// different process. Nothing of ours was left to stop, which is itself the recovery.
    pub already_gone: usize,
    /// Rows recovery refused to act on, with the reason in [`Self::warnings`]. A quarantined row
    /// never blocks startup — it is the row that is retired, not the process.
    pub quarantined: usize,
    pub stale_files_removed: usize,
    /// Every refusal, in the order recovery met it, as one sentence naming the slot, the pid and the
    /// consequence. Callers log these; nothing here is an error.
    pub warnings: Vec<String>,
}

impl RuntimeRecoveryReport {
    /// Record something recovery left undone, without failing the caller.
    fn defer(&mut self, warning: String) {
        self.warnings.push(warning);
    }

    /// Record a row recovery could not act on: the process was not touched, and the row is retired.
    fn quarantine(&mut self, warning: String) {
        self.quarantined = self.quarantined.saturating_add(1);
        self.warnings.push(warning);
    }

    /// Reap a journalled config this installation wrote, or say why it could not.
    fn reap_config(&mut self, slot: RuntimeSlot, path: &Path) {
        match std::fs::remove_file(path) {
            Ok(()) => self.stale_files_removed = self.stale_files_removed.saturating_add(1),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => self.defer(format!(
                "runtime journal config for {slot:?} could not be removed ({}): {error}",
                path.display()
            )),
        }
    }
}

/// What the journal row's pid turned out to name.
///
/// Three answers and not two, because a pid is a number and a process is a lifetime: *the process we
/// recorded*, *a different process that now holds the same number*, and *something is there but the
/// platform will not say when it started*. Only the first authorizes a signal.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum JournalledProcess {
    /// The recorded process, still running.
    Owned,
    /// The pid was recycled: the engine this installation started has exited.
    Reused,
    /// A process holds the pid, but its creation time could not be read, so it cannot be proven
    /// either way.
    Unverifiable,
}

/// Read the row's pid as one of the three answers.
///
/// The identity comparison is the *whole* safety rule for the kill path, so it lives in one place and
/// is asserted on its own. `Reused` and `Unverifiable` differ in the action they authorize, not in
/// their arithmetic: a real creation time that differs is proof, and a placeholder is the absence of
/// proof.
fn journalled_process(observed: &ProcessInstance, expected_start: &str) -> JournalledProcess {
    if observed.start_id == expected_start {
        JournalledProcess::Owned
    } else if observed.identity_is_verifiable() {
        JournalledProcess::Reused
    } else {
        JournalledProcess::Unverifiable
    }
}

/// Recover process slots left in the durable journal by a crashed backend.
///
/// # Two questions, not one
///
/// A journalled row is a claim about two different things, and they have different answers:
///
/// * **May this process be signalled?** Only when the recorded pid's process-start identity matches
///   the recorded one exactly. A journal row alone never authorizes a kill, and that rule is
///   unchanged — it is the reason no branch below touches a process it cannot prove it started.
/// * **May the next start proceed?** Always. An engine that is *already gone* is the ordinary result
///   of a crash, not a foreign owner, and a person must be able to open the interface precisely when
///   the machine is in a state they need to fix. So a row recovery will not act on is **retired with
///   a named reason** ([`RuntimeRecoveryReport::warnings`]) instead of failing startup.
///
/// # Why a recycled pid is not foreign ownership
///
/// After a power cut the pid an engine had is routinely handed to an unrelated process — the number
/// is the first thing an operating system recycles. The old code read that as `RuntimeForeign` and
/// refused to start, so every later start failed the same way (the row is only cleared on success):
/// one recycled number bricked the application until somebody edited the database. A different
/// process holding the number is in fact the *strongest* evidence that our engine exited, and the
/// case where a kill is most forbidden. `ADR-0162` removed the same class of dead end from the
/// Windows arm; this one was the other half, and this function owns it now.
///
/// # Why an unreadable identity is also not fatal
///
/// Windows reports `pid:<n>` for a process whose creation time this user may not query — typically an
/// engine the TUN helper started elevated. That is *"I cannot tell"*, so the process is left running
/// (never signalled) and the row is retired; if it really is a live engine it will keep its ports, and
/// the next start reports the holder when it cannot bind. A refusal to kill is a safe outcome; a
/// refusal to start is a dead end, and the two used to be the same line of code.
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
        let slot = record.slot;

        // Asked first, and for the raw-tier slot only: where the plane has a control protocol, that
        // protocol *is* the way to take it down, and the pid path below must not be reached for it.
        if let Some(stopped) = stop_raw_tier(record).await? {
            if stopped {
                report.stopped = report.stopped.saturating_add(1);
            }
            continue;
        }

        // The recorded config path decides **what may be deleted**, and nothing about the process.
        // A row written under an older `NEKOTUI_HOME` names a live engine of ours and a file outside
        // this installation's root: stopping it is still authorized by the identity, removing the
        // file is not. Conflating the two used to make that row a startup failure as well.
        let config_path = record.config_path.as_deref();
        let owned_config = config_path.filter(|path| owned_runtime_path(&paths.runtime_dir, path));
        if let Some(path) = config_path
            && owned_config.is_none()
        {
            report.defer(format!(
                "runtime journal for {slot:?} names a config outside the runtime root ({}); recovery left it alone",
                path.display()
            ));
        }

        let Some(pid) = record.pid else {
            if let Some(path) = owned_config {
                report.reap_config(slot, path);
            }
            continue;
        };
        let Some(expected_start) = record.process_start_id.as_deref() else {
            // A row from a build that did not stamp identities. It cannot authorize a kill — and it
            // cannot outlive this start either, which is the difference `ADR-0174` makes.
            report.quarantine(format!(
                "runtime journal PID {pid} for {slot:?} has no process-start identity, so a pid alone cannot say whether it is the engine this installation started; the process was left alone"
            ));
            continue;
        };
        match ProcessIdentity::inspect(pid) {
            // Gone between the crash and here: nothing to stop, and the config is ours to delete.
            Ok(None) => {
                report.already_gone = report.already_gone.saturating_add(1);
                if let Some(path) = owned_config {
                    report.reap_config(slot, path);
                }
            }
            // The platform's own query failed. That is not proof of death, so it is not proof that
            // a kill is safe: leave the process alone and retire the row with the reason.
            Err(error) => report.quarantine(format!(
                "runtime journal PID {pid} for {slot:?} could not be identified ({}); the process was left alone",
                error.message
            )),
            Ok(Some(process)) => match journalled_process(&process, expected_start) {
                JournalledProcess::Owned => {
                    match stop_exact_process(pid, expected_start, record.privileged).await {
                        Ok(()) => {
                            report.stopped = report.stopped.saturating_add(1);
                            if let Some(path) = owned_config {
                                report.reap_config(slot, path);
                            }
                        }
                        // Verified as ours and still not stopped (an elevated engine a standard user
                        // may not end, a process that ignored the terminator). The row is retired
                        // with the pid in the log rather than becoming a permanent startup failure.
                        Err(error) => report.quarantine(format!(
                            "runtime journal PID {pid} for {slot:?} is the engine this installation started but could not be stopped ({}{}); it may still hold its ports, and the next start will name the holder if it cannot bind",
                            error.message,
                            error
                                .detail
                                .as_deref()
                                .map_or(String::new(), |detail| format!(": {detail}"))
                        )),
                    }
                }
                JournalledProcess::Reused => {
                    report.already_gone = report.already_gone.saturating_add(1);
                    report.defer(format!(
                        "runtime journal PID {pid} for {slot:?} now names a different process (recorded {}, found {}), so the engine this installation started is gone; nothing was signalled",
                        expected_start, process.start_id
                    ));
                    if let Some(path) = owned_config {
                        report.reap_config(slot, path);
                    }
                }
                JournalledProcess::Unverifiable => report.quarantine(format!(
                    "runtime journal PID {pid} for {slot:?} is alive but its creation time cannot be read, so it cannot be proven to be this installation's engine; it was left running and the row was dropped"
                )),
            },
        }
    }
    match cleanup_stale_runtime_files(paths) {
        Ok(removed) => {
            report.stale_files_removed = report.stale_files_removed.saturating_add(removed);
        }
        Err(error) => report.defer(format!(
            "stale runtime files were not cleaned: {}",
            error.message
        )),
    }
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

fn owned_runtime_path(runtime_root: &Path, path: &Path) -> bool {
    path.is_absolute() && path.starts_with(runtime_root)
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
            // The number changed owner between the journal read and the kill. Nothing is signalled;
            // the caller retires the row and says so (`ADR-0174`).
            return Err(PublicError::new(
                ErrorCode::RuntimeForeign,
                format!("runtime recovery PID {pid} now names a different process"),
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

    fn scratch_paths(label: &str) -> (AppPaths, PathBuf) {
        let root =
            std::env::temp_dir().join(format!("nekotui-recovery-{label}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let paths = AppPaths {
            config_dir: root.join("config"),
            data_dir: root.join("data"),
            state_dir: root.join("state"),
            runtime_dir: root.join("runtime"),
            log_dir: root.join("logs"),
        };
        std::fs::create_dir_all(&paths.runtime_dir).expect("create the runtime directory");
        (paths, root)
    }

    fn observed(start_id: &str) -> ProcessInstance {
        ProcessInstance {
            pid: 5008,
            start_id: start_id.to_owned(),
        }
    }

    /// The whole safety rule of the kill path, in one table. A real creation time that differs is
    /// **proof** the recorded process exited; the placeholder is the **absence** of proof; and the
    /// two authorize different actions.
    #[test]
    fn an_identity_is_owned_recycled_or_unreadable() {
        assert_eq!(
            journalled_process(&observed("start:1792748721"), "start:1792748721"),
            JournalledProcess::Owned
        );
        assert_eq!(
            journalled_process(&observed("start:1792758999"), "start:1792748721"),
            JournalledProcess::Reused
        );
        assert_eq!(
            journalled_process(&observed("pid:5008"), "start:1792748721"),
            JournalledProcess::Unverifiable
        );
    }

    /// **The reported power-cut failure.** The journalled pid was recycled by an unrelated process,
    /// and the old code answered `RuntimeForeign`, which — because the row is only cleared on
    /// success — made every later start fail with the same message. Now the row is retired and the
    /// process holding the number is left alone; the holder here is **this test process**, so the
    /// assertion that it is still running is the test continuing to run.
    #[tokio::test]
    async fn a_recycled_pid_is_retired_and_its_holder_is_never_signalled() {
        let (paths, root) = scratch_paths("recycled");
        let mut row = record(RuntimeSlot::Primary);
        row.pid = Some(std::process::id());
        // A real creation time, and not the one this process has: the arithmetic of a recycle.
        row.process_start_id = Some("start:0".to_owned());
        row.privileged = false;
        let report = recover_runtime_journal(&paths, &[row])
            .await
            .expect("a recycled pid is not a startup failure");
        assert_eq!(report.inspected, 1);
        assert_eq!(
            report.stopped, 0,
            "a different process may never be signalled"
        );
        assert_eq!(report.already_gone, 1);
        assert_eq!(report.quarantined, 0);
        assert!(
            report
                .warnings
                .iter()
                .any(|warning| warning.contains("now names a different process")),
            "the reason must survive in the report: {:?}",
            report.warnings
        );
        let _ = std::fs::remove_dir_all(root);
    }

    /// A row from a build that stamped no identity cannot authorize a kill, and cannot outlive the
    /// start either: it is quarantined with its pid in the report.
    #[tokio::test]
    async fn a_row_without_an_identity_is_quarantined_not_fatal() {
        let (paths, root) = scratch_paths("no-identity");
        let mut row = record(RuntimeSlot::Tun);
        row.pid = Some(std::process::id());
        row.process_start_id = None;
        row.privileged = false;
        let report = recover_runtime_journal(&paths, &[row])
            .await
            .expect("a doubtful row is retired, not fatal");
        assert_eq!(report.stopped, 0);
        assert_eq!(report.quarantined, 1);
        assert!(
            report
                .warnings
                .iter()
                .any(|warning| warning.contains("has no process-start identity")),
            "{:?}",
            report.warnings
        );
        let _ = std::fs::remove_dir_all(root);
    }

    /// The config path authorizes a **delete**, not a kill: a row written under another
    /// `NEKOTUI_HOME` names a file this installation must not remove — and used to fail startup.
    #[tokio::test]
    async fn a_config_outside_the_runtime_root_is_left_alone() {
        let (paths, root) = scratch_paths("foreign-config");
        let outside = root.join("outside.json");
        std::fs::write(&outside, b"{}").expect("write the foreign config");
        let mut row = record(RuntimeSlot::Aux);
        row.pid = None;
        row.config_path = Some(outside.clone());
        row.privileged = false;
        let report = recover_runtime_journal(&paths, &[row])
            .await
            .expect("a foreign path is not a startup failure");
        assert!(outside.is_file(), "a file outside the root was deleted");
        assert_eq!(report.stale_files_removed, 0);
        assert!(
            report
                .warnings
                .iter()
                .any(|warning| warning.contains("outside the runtime root")),
            "{:?}",
            report.warnings
        );
        let _ = std::fs::remove_dir_all(root);
    }

    /// A row with no pid is a slot that never got as far as a process: its own config is reaped.
    #[tokio::test]
    async fn an_owned_config_of_a_slot_without_a_pid_is_reaped() {
        let (paths, root) = scratch_paths("reap");
        let config = paths.runtime_dir.join("candidate-primary-7.json");
        std::fs::write(&config, b"{}").expect("write the journalled config");
        let mut row = record(RuntimeSlot::Primary);
        row.pid = None;
        row.config_path = Some(config.clone());
        row.privileged = false;
        let report = recover_runtime_journal(&paths, &[row])
            .await
            .expect("no process, nothing to fail");
        assert!(!config.exists(), "the owned config is stale and must go");
        assert_eq!(report.stale_files_removed, 1);
        assert!(report.warnings.is_empty(), "{:?}", report.warnings);
        let _ = std::fs::remove_dir_all(root);
    }
}
