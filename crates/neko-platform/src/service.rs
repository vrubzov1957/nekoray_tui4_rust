use crate::process::{run_quiet_at, stderr_text};
use neko_domain::{ErrorCode, PublicError, ServiceAction, ServiceSnapshot};
use std::{
    ffi::OsStr,
    path::{Path, PathBuf},
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ServiceStatus {
    InstalledStopped,
    Running,
    NotInstalled,
}

/// The one Windows task name every operation addresses.
///
/// A constant rather than six literals, because `install` writes the definition that `status`,
/// `start`, `stop`, `uninstall` and `set_autostart` later open. A drift between them would leave a
/// task that exists but cannot be found, started or removed.
///
/// `any(windows, test)` rather than `windows`: the task-XML builders below are pure strings, and
/// compiling them on every platform is what lets their tests — the only automated check of the
/// registration's shape — run wherever the tree is developed, not only on a Windows host.
#[cfg(any(windows, test))]
const WINDOWS_TASK: &str = "NekoTUI\\nekotuid";

/// The executable the Windows registration starts: the daemon built **without a console**.
///
/// A console-subsystem program started by Task Scheduler in an interactive session is given a
/// console window, and closing that window kills it with `STATUS_CONTROL_C_EXIT` while its engines
/// keep running (`ADR-0162`). The GUI-subsystem sibling has no console to be given, so the window
/// cannot exist. `nekotuid.exe` stays the CLI and the interactive `run`.
#[cfg(any(windows, test))]
const BACKGROUND_DAEMON_EXE: &str = "nekotuid-background.exe";

pub fn status() -> Result<ServiceStatus, PublicError> {
    #[cfg(target_os = "linux")]
    {
        let unit = linux_unit_path()?;
        if !unit.exists() {
            return Ok(ServiceStatus::NotInstalled);
        }
        let s = run_quiet_at(
            "/usr/bin/systemctl",
            &["--user", "is-active", "nekotuid.service"],
        );
        return Ok(if s.is_ok_and(|v| v.status.success()) {
            ServiceStatus::Running
        } else {
            ServiceStatus::InstalledStopped
        });
    }
    #[cfg(target_os = "macos")]
    {
        let plist = mac_plist_path()?;
        if !plist.exists() {
            return Ok(ServiceStatus::NotInstalled);
        }
        return Ok(if mac_job_loaded() {
            ServiceStatus::Running
        } else {
            ServiceStatus::InstalledStopped
        });
    }
    #[cfg(windows)]
    {
        let output = run_quiet_at(
            "C:\\Windows\\System32\\schtasks.exe",
            &["/Query", "/TN", WINDOWS_TASK],
        );
        return Ok(if output.is_ok_and(|o| o.status.success()) {
            ServiceStatus::InstalledStopped
        } else {
            ServiceStatus::NotInstalled
        });
    }
    #[allow(unreachable_code)]
    Ok(ServiceStatus::NotInstalled)
}

pub fn install(exe: &Path) -> Result<(), PublicError> {
    if !exe.is_absolute() {
        return Err(PublicError::new(
            ErrorCode::InvalidArgument,
            "daemon executable path must be absolute",
        ));
    }
    if !exe.is_file() {
        return Err(
            PublicError::new(ErrorCode::NotFound, "daemon executable does not exist")
                .detail(exe.to_string_lossy().into_owned()),
        );
    }
    #[cfg(target_os = "linux")]
    {
        let path = linux_unit_path()?;
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|error| io(&error))?;
        }
        let body = format!(
            "[Unit]\nDescription=NekoTUI user daemon\nAfter=network-online.target\n\n[Service]\nType=simple\nExecStart={} run\nRestart=on-failure\nRestartSec=2\n\n[Install]\nWantedBy=default.target\n",
            systemd_escape_path(exe)
        );
        atomic_write(&path, body.as_bytes())?;
        command("/usr/bin/systemctl", &["--user", "daemon-reload"])?;
        return Ok(());
    }
    #[cfg(target_os = "macos")]
    {
        let path = mac_plist_path()?;
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|error| io(&error))?;
        }
        let body = mac_plist_body(exe);
        atomic_write(&path, body.as_bytes())?;
        return Ok(());
    }
    #[cfg(windows)]
    {
        install_windows(exe)?;
        return Ok(());
    }
    #[allow(unreachable_code)]
    Err(PublicError::new(
        ErrorCode::UnsupportedEnvironment,
        "service manager unavailable",
    ))
}

pub fn uninstall() -> Result<(), PublicError> {
    if !matches!(status(), Ok(ServiceStatus::NotInstalled)) {
        // Disable the login/startup registration before removing the definition. On systemd this
        // also removes the wants symlink, avoiding a dangling autostart entry after uninstall.
        let _ = set_autostart(false);
    }
    let _ = stop();
    #[cfg(target_os = "linux")]
    {
        let path = linux_unit_path()?;
        if path.exists() {
            std::fs::remove_file(path).map_err(|error| io(&error))?;
        }
        let _ = command("/usr/bin/systemctl", &["--user", "daemon-reload"]);
        return Ok(());
    }
    #[cfg(target_os = "macos")]
    {
        let path = mac_plist_path()?;
        if path.exists() {
            std::fs::remove_file(path).map_err(|error| io(&error))?;
        }
        return Ok(());
    }
    #[cfg(windows)]
    {
        let _ = command(
            "C:\\Windows\\System32\\schtasks.exe",
            &["/Delete", "/F", "/TN", WINDOWS_TASK],
        );
        return Ok(());
    }
    #[allow(unreachable_code)]
    Ok(())
}

pub fn start() -> Result<(), PublicError> {
    #[cfg(target_os = "linux")]
    {
        return command(
            "/usr/bin/systemctl",
            &["--user", "start", "nekotuid.service"],
        );
    }
    #[cfg(target_os = "macos")]
    {
        let uid = current_uid()?;
        let domain = format!("gui/{uid}");
        let plist = mac_plist_path()?;
        let path = plist.to_string_lossy().into_owned();
        let _ = command("/bin/launchctl", &["bootout", &domain, &path]);
        command("/bin/launchctl", &["bootstrap", &domain, &path])?;
        return command("/bin/launchctl", &["kickstart", "-k", &mac_job_target(uid)]);
    }
    #[cfg(windows)]
    {
        // The temporary-engine switch disabled the task (`set_autostart(false)`), and `/Run`
        // **refuses a disabled task** — the second engine switch to the background failed with
        // `schtasks exit 1` on exactly that. Re-enabling here is the Windows spelling of what the
        // macOS arm above already does: `bootstrap` re-registers the job `stop`/`bootout` removed,
        // so "start the background daemon" means the same re-arm on both platforms.
        let _ = command(
            "C:\\Windows\\System32\\schtasks.exe",
            &windows_autostart_args(true),
        );
        return command(
            "C:\\Windows\\System32\\schtasks.exe",
            &["/Run", "/TN", WINDOWS_TASK],
        );
    }
    #[allow(unreachable_code)]
    Err(PublicError::new(
        ErrorCode::UnsupportedEnvironment,
        "service manager unavailable",
    ))
}

pub fn stop() -> Result<(), PublicError> {
    #[cfg(target_os = "linux")]
    {
        return command(
            "/usr/bin/systemctl",
            &["--user", "stop", "nekotuid.service"],
        );
    }
    #[cfg(target_os = "macos")]
    {
        let plist = mac_plist_path()?;
        // Nothing registered is nothing to stop. `DisableAutostart` removes the registration, so this
        // is the ordinary state of a service that was stopped and disarmed rather than an error, and
        // `uninstall` reaches here after having removed the file itself.
        if !plist.exists() {
            return Ok(());
        }
        let uid = current_uid()?;
        let domain = format!("gui/{uid}");
        let path = plist.to_string_lossy().into_owned();
        // `kill` only terminates the current process and KeepAlive may immediately relaunch it.
        // `bootout` removes the job from the current GUI domain while leaving the plist installed,
        // which is the temporary-engine contract: stopped now, still eligible at the next login.
        // "Eligible at the next login" is exactly what `DisableAutostart` exists to withdraw.
        let outcome = command("/bin/launchctl", &["bootout", &domain, &path]);
        // The postcondition is *the job is not loaded*, and `bootout` reports failure both when it
        // could not remove a live job and when there was no job to remove. Asking is what tells the
        // two apart — and stopping an already-stopped service is not a failure, which is what makes
        // this idempotent the way `systemctl --user stop` is.
        if mac_job_loaded() {
            return outcome;
        }
        return Ok(());
    }
    #[cfg(windows)]
    {
        // `/End` reports failure both when it could not end a running task and when there was
        // nothing to end (`ERROR: The task is not running`), and the second is exactly the state
        // `stop` is asked to reach — the same idempotence `systemctl --user stop` has. The daemon's
        // own discovery record tells the two apart: it is written when the daemon starts listening
        // and removed when it exits, and its pid/start pair is the identity check the rest of the
        // product already trusts.
        let outcome = command(
            "C:\\Windows\\System32\\schtasks.exe",
            &["/End", "/TN", WINDOWS_TASK],
        );
        if outcome.is_ok() || windows_daemon_record_is_live() {
            return outcome;
        }
        return Ok(());
    }
    #[allow(unreachable_code)]
    Err(PublicError::new(
        ErrorCode::UnsupportedEnvironment,
        "service manager unavailable",
    ))
}

pub fn set_autostart(enabled: bool) -> Result<(), PublicError> {
    #[cfg(target_os = "linux")]
    {
        return command(
            "/usr/bin/systemctl",
            &[
                "--user",
                if enabled { "enable" } else { "disable" },
                "nekotuid.service",
            ],
        );
    }
    #[cfg(target_os = "macos")]
    {
        let path = mac_plist_path()?;
        if enabled {
            // The plist **is** the registration on this platform, so enabling is installing it. That
            // is not a shortcut: disabling removes the file (below), so there is nothing to rewrite
            // and a rewrite would have to invent the executable path anyway. Reaching for the
            // resolved daemon is the same answer `ServiceAction::Install` gives, and a machine
            // without one gets a refusal with a reason rather than a plist pointing at nothing.
            return if path.exists() {
                Ok(())
            } else {
                install(&default_daemon_exe()?)
            };
        }
        // Disabling **removes the registration**, and that is the whole of the fix for a daemon that
        // came back after a reboot.
        //
        // A `LaunchAgent` is bootstrapped by launchd at every login because the file is in
        // `~/Library/LaunchAgents` — not because anything asked for it then. So `bootout`, which is
        // all `stop` does and all this used to do, stops the process *now* and leaves the next login
        // free to start it again: a user who switched the engine to Temporary found the background
        // daemon back after a reboot, and the TUI then preferred the daemon it found. There is no
        // "installed but not autostarting" key to write instead — `RunAtLoad` false still leaves the
        // job *loaded*, and a loaded job is what the status probe reports as running — so removing
        // the file is the only spelling of "it will not be back" that the platform honours.
        //
        // `bootout` first, so the running process goes with the registration rather than being
        // orphaned by it. Its failure is ignored here because `stop` is what reports that.
        let uid = current_uid()?;
        let domain = format!("gui/{uid}");
        let file = path.to_string_lossy().into_owned();
        let _ = command("/bin/launchctl", &["bootout", &domain, &file]);
        if path.exists() {
            std::fs::remove_file(&path).map_err(|error| io(&error))?;
        }
        return Ok(());
    }
    #[cfg(windows)]
    {
        // Task Scheduler ONLOGON registration itself is autostart; disable/enable preserves exact task identity.
        return command(
            "C:\\Windows\\System32\\schtasks.exe",
            &windows_autostart_args(enabled),
        );
    }
    #[allow(unreachable_code)]
    Err(PublicError::new(
        ErrorCode::UnsupportedEnvironment,
        "service manager unavailable",
    ))
}

/// The facts a snapshot needs beyond [`status`], plus the note a stale registration deserves.
#[derive(Debug, Default)]
struct ServiceFacts {
    autostart: bool,
    /// The program the registration actually starts, when the platform can be asked.
    program: Option<String>,
    /// A sentence for the interface when the registration is not what this build would write.
    message: Option<String>,
}

pub fn snapshot() -> Result<ServiceSnapshot, PublicError> {
    let expected = expected_program();
    let status = status()?;
    let installed = status != ServiceStatus::NotInstalled;
    let facts = service_facts(installed, expected.as_deref());
    Ok(ServiceSnapshot {
        supported: cfg!(any(target_os = "linux", target_os = "macos", windows)),
        installed,
        running: status == ServiceStatus::Running,
        autostart: facts.autostart,
        program: facts.program,
        expected_program: expected.map(|p| p.to_string_lossy().into_owned()),
        message: facts.message,
        // The policy is a *configuration* field, which this crate cannot see; the owner of the
        // runtime stamps the real answer (`neko_control::AppService::service_status`). `off` is what
        // an unstamped snapshot must read as — the placeholder can never claim a restore.
        restore_on_start: neko_domain::RestoreOnStart::Off,
    })
}

/// The program this build would register, or `None` when it cannot be resolved.
///
/// Windows has two daemons and the snapshot must name the one a service would start; the POSIX
/// platforms have one, and `program` there is whatever the unit or plist points at.
fn expected_program() -> Option<PathBuf> {
    #[cfg(windows)]
    {
        return default_service_program().ok();
    }
    #[allow(unreachable_code)]
    default_daemon_exe().ok()
}

pub fn perform(action: ServiceAction) -> Result<ServiceSnapshot, PublicError> {
    match action {
        ServiceAction::Install => {
            let exe = service_program()?;
            install(&exe)?;
            // "Install" is the persistent-service operation exposed by the TUI. It installs and
            // enables autostart, but deliberately does not start the daemon: starting it while an
            // embedded owner is live would violate the single-runtime-owner invariant.
            if let Err(error) = set_autostart(true) {
                let _ = uninstall();
                return Err(error);
            }
        }
        ServiceAction::Uninstall => uninstall()?,
        ServiceAction::Start => start()?,
        ServiceAction::Stop => stop()?,
        ServiceAction::EnableAutostart => set_autostart(true)?,
        ServiceAction::DisableAutostart => set_autostart(false)?,
    }
    snapshot()
}

/// The program an **install** registers.
///
/// On Windows that is the windowless daemon, not the CLI: the two are different executables and
/// only one of them can be started by Task Scheduler without being given a console window
/// (`ADR-0162`). Everywhere else the daemon is the daemon and the distinction does not exist.
fn service_program() -> Result<PathBuf, PublicError> {
    #[cfg(windows)]
    {
        return default_service_program();
    }
    #[allow(unreachable_code)]
    default_daemon_exe()
}

/// The windowless daemon beside the CLI, or a refusal that names what is missing.
///
/// `NEKOTUI_DAEMON_EXE` still wins when it is set: it is the explicit "use exactly this program"
/// contract (`ADR-0018`) that a development run and a packaging smoke rely on. A caller who points
/// it at the console binary gets a console daemon, which is a decision they made on purpose.
#[cfg(windows)]
fn default_service_program() -> Result<PathBuf, PublicError> {
    if std::env::var_os(DAEMON_EXE_ENV).is_some() {
        return default_daemon_exe();
    }
    let cli = default_daemon_exe()?;
    let background = cli.with_file_name(BACKGROUND_DAEMON_EXE);
    if background.is_file() {
        return Ok(background);
    }
    Err(PublicError::new(
        ErrorCode::NotFound,
        "the windowless daemon is missing from this installation; a service registered without it would be a console window that kills the backend when it is closed",
    )
    .detail(format!(
        "expected {BACKGROUND_DAEMON_EXE} beside {}; re-stage the bundle or reinstall",
        cli.display()
    )))
}

pub const DAEMON_EXE_ENV: &str = "NEKOTUI_DAEMON_EXE";

pub fn default_daemon_exe() -> Result<PathBuf, PublicError> {
    let current = std::env::current_exe().map_err(|error| io(&error))?;
    let configured = std::env::var_os(DAEMON_EXE_ENV);
    resolve_daemon_exe(&current, configured.as_deref())
}

fn resolve_daemon_exe(current: &Path, configured: Option<&OsStr>) -> Result<PathBuf, PublicError> {
    if let Some(configured) = configured {
        let configured = PathBuf::from(configured);
        let candidate = if configured.is_absolute() {
            configured
        } else {
            std::env::current_dir()
                .map_err(|error| io(&error))?
                .join(configured)
        };
        if candidate.is_file() {
            return Ok(candidate);
        }
        return Err(PublicError::new(
            ErrorCode::NotFound,
            format!("{DAEMON_EXE_ENV} does not point to a daemon executable"),
        )
        .detail(candidate.to_string_lossy().into_owned()));
    }

    let daemon_name = if cfg!(windows) {
        "nekotuid.exe"
    } else {
        "nekotuid"
    };
    if current
        .file_name()
        .is_some_and(|name| name == OsStr::new(daemon_name))
        && current.is_file()
    {
        return Ok(current.to_path_buf());
    }
    let sibling = current.with_file_name(daemon_name);
    if sibling.is_file() {
        Ok(sibling)
    } else {
        Err(PublicError::new(
            ErrorCode::NotFound,
            "nekotuid executable is unavailable; build the daemon or use the packaged launcher",
        )
        .detail(format!(
            "checked sibling {} and optional {DAEMON_EXE_ENV}",
            sibling.display()
        )))
    }
}

/// The POSIX half of [`snapshot`]: the unit or plist is the registration, so autostart and the
/// installed program are read from it directly.
#[cfg(not(windows))]
fn service_facts(installed: bool, _expected: Option<&Path>) -> ServiceFacts {
    ServiceFacts {
        autostart: installed && autostart_enabled(),
        program: installed_program(),
        message: None,
    }
}

/// The Windows half: **one** `schtasks /Query /XML` answers all three questions.
///
/// One call rather than three, because the snapshot is polled by the interface and every `schtasks`
/// invocation is a process start. The document carries the enabled flag, the command the task runs,
/// and therefore also whether the registration is the one this build would write — which is how a
/// task installed by an older build (pointing at the console daemon) becomes visible instead of
/// silently coming back at the next logon.
#[cfg(windows)]
fn service_facts(installed: bool, expected: Option<&Path>) -> ServiceFacts {
    let Some(xml) = query_windows_task_xml() else {
        return ServiceFacts::default();
    };
    let program = windows_task_command(&xml);
    let message = match (program.as_deref(), expected) {
        (Some(program), Some(expected)) if !same_program(program, expected) => Some(format!(
            "the registered task starts {program}, not the windowless daemon {}; install the service again to replace it",
            expected.display()
        )),
        _ => None,
    };
    ServiceFacts {
        autostart: installed && windows_task_xml_enabled(&xml),
        program,
        message,
    }
}

/// Whether two Windows paths name the same program.
///
/// Windows path comparison is case-insensitive, and the registered command is whatever the install
/// wrote while `expected` is re-resolved from the running executable — so a case difference is not
/// a different program.
#[cfg(any(windows, test))]
fn same_program(left: &str, right: &Path) -> bool {
    left.eq_ignore_ascii_case(&right.to_string_lossy())
}

/// The registered task's XML, or `None` when there is no task to ask about.
///
/// Named apart from [`windows_task_xml`], which *builds* the document: on Windows both exist, and
/// a single name for "write it" and "read it back" is how a caller ends up comparing the
/// registration against itself.
#[cfg(windows)]
fn query_windows_task_xml() -> Option<String> {
    let output = run_quiet_at(
        "C:\\Windows\\System32\\schtasks.exe",
        &["/Query", "/TN", WINDOWS_TASK, "/XML"],
    )
    .ok()?;
    output
        .status
        .success()
        .then(|| String::from_utf8_lossy(&output.stdout).into_owned())
}

/// The `<Command>` a registered task runs.
///
/// The read-back is the honest answer to "what does this service start", and it is what makes a
/// registration written by an older build observable: after `ADR-0162` an install points at the
/// windowless daemon, and a task still pointing at `nekotuid.exe` is a console window waiting to be
/// closed.
#[cfg(any(windows, test))]
fn windows_task_command(xml: &str) -> Option<String> {
    let start = xml.find("<Command>")? + "<Command>".len();
    let end = start + xml[start..].find("</Command>")?;
    Some(xml_unescape(xml[start..end].trim()))
}

/// The inverse of [`xml_escape`], for text read back out of a task document or a plist.
#[cfg(any(target_os = "macos", windows, test))]
fn xml_unescape(value: &str) -> String {
    // `&amp;` last: unescaping it first would turn `&amp;lt;` into `<` instead of `&lt;`.
    value
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&apos;", "'")
        .replace("&amp;", "&")
}

/// Whether the daemon this installation would have started is still alive.
///
/// Read from the daemon's own discovery record, which is the same fact the client uses to choose
/// between a remote daemon and an embedded runtime: a pid is not an identity, so the recorded
/// process-start id must match too.
///
/// `true` when the question cannot be answered — a caller about to conclude "there was nothing to
/// stop" must not do so because a directory lookup failed.
#[cfg(windows)]
fn windows_daemon_record_is_live() -> bool {
    #[derive(serde::Deserialize)]
    struct Record {
        pid: u32,
        process_start_id: String,
    }
    let Ok(paths) = crate::AppPaths::resolve() else {
        return true;
    };
    let Ok(bytes) = std::fs::read(paths.daemon_file()) else {
        return false;
    };
    let Ok(record) = serde_json::from_slice::<Record>(&bytes) else {
        return false;
    };
    crate::ProcessIdentity::inspect(record.pid)
        .is_ok_and(|found| found.is_some_and(|process| process.start_id == record.process_start_id))
}

/// Whether this platform's registration is armed at login.
///
/// Windows answers this from the task XML in [`service_facts`], which is why there is no arm here.
#[cfg(not(windows))]
fn autostart_enabled() -> bool {
    #[cfg(target_os = "linux")]
    {
        return run_quiet_at(
            "/usr/bin/systemctl",
            &["--user", "is-enabled", "nekotuid.service"],
        )
        .is_ok_and(|o| o.status.success());
    }
    #[cfg(target_os = "macos")]
    {
        return mac_plist_path().is_ok_and(|p| p.exists());
    }
    #[allow(unreachable_code)]
    false
}

/// Register the daemon from a user-scoped task definition.
///
/// `schtasks /SC ONLOGON` is the obvious spelling, and it is the one that fails on a normal
/// non-elevated Windows session: the keyword builds an **unscoped** logon trigger, which Task
/// Scheduler only lets an administrator create. The product's contract is the narrower task
/// (`ADR-0007`, handbook §12.6) — *this* user's logon, an `InteractiveToken` and a limited token —
/// and `schtasks` accepts exactly that when it arrives as XML. The XML also creates the `NekoTUI`
/// folder when it is absent, so no separate folder step is needed.
#[cfg(windows)]
fn install_windows(exe: &Path) -> Result<(), PublicError> {
    let user = current_user()?;
    let xml = windows_task_xml(&user, exe);
    let path = task_xml_path();
    std::fs::write(&path, utf16_with_bom(&xml)).map_err(|error| io(&error))?;
    let path_text = path.to_string_lossy().into_owned();
    let result = command(
        "C:\\Windows\\System32\\schtasks.exe",
        &["/Create", "/F", "/TN", WINDOWS_TASK, "/XML", &path_text],
    );
    let _ = std::fs::remove_file(&path);
    result
}

/// The `schtasks` arguments that withdraw or restore the task's autostart.
///
/// Enabling and disabling are **`/Change` operations**, not top-level verbs: `schtasks /Enable` and
/// `schtasks /Disable` do not exist and are rejected with "Invalid argument/option". The correct
/// form is `schtasks /Change /TN <name> /ENABLE|/DISABLE`. Pure, so the spelling is pinned without
/// touching the live Task Scheduler.
#[cfg(any(windows, test))]
fn windows_autostart_args(enabled: bool) -> [&'static str; 4] {
    [
        "/Change",
        "/TN",
        WINDOWS_TASK,
        if enabled { "/ENABLE" } else { "/DISABLE" },
    ]
}

/// Whether the task XML represents an enabled task.
///
/// `<Enabled>` is optional in the Task Scheduler schema and defaults to true; an enabled task is
/// written **without** the element, while a disabled one is written with
/// `<Enabled>false</Enabled>`. The old check looked for the literal `<Enabled>true</Enabled>`, so a
/// successfully enabled task read back as disarmed. The negative test is the schema's own default.
#[cfg(any(windows, test))]
fn windows_task_xml_enabled(xml: &str) -> bool {
    !xml.contains("<Enabled>false</Enabled>")
}

/// The identity Task Scheduler must scope the trigger and the principal to.
///
/// `USERDOMAIN\USERNAME` is the spelling `Register-ScheduledTask -AtLogOn -User` accepts without
/// elevation and the one the registered trigger echoes back. A local account has the machine name
/// as its domain; a domain account has the domain. When the domain is absent, a bare user name is
/// still a valid Task Scheduler identity, so the install does not depend on `USERDOMAIN` existing.
#[cfg(windows)]
fn current_user() -> Result<String, PublicError> {
    let user = std::env::var("USERNAME")
        .ok()
        .filter(|value| !value.trim().is_empty())
        .ok_or_else(|| {
            PublicError::new(
                ErrorCode::UnsupportedEnvironment,
                "the current Windows user is unavailable; USERNAME is not set",
            )
        })?;
    let domain = std::env::var("USERDOMAIN")
        .ok()
        .filter(|value| !value.trim().is_empty());
    Ok(match domain {
        Some(domain) => format!("{domain}\\{user}"),
        None => user,
    })
}

/// The task definition handed to `schtasks /Create /XML`.
///
/// Pure, so the user scope, the limited token, the exact daemon action and the XML escaping are
/// assertable without a Task Scheduler call. The task name is not in the document: `/TN` supplies
/// it, which is what lets the same builder be used for the folder the product names.
///
/// The action is the **windowless** daemon (`BACKGROUND_DAEMON_EXE`, resolved by the caller): a
/// console-subsystem action is given a console window by the interactive session, and closing that
/// window is what killed the backend (`ADR-0162`).
///
/// Element order inside `<Settings>` is the Task Scheduler schema's sequence, not a preference:
/// `RestartOnFailure` precedes `MultipleInstancesPolicy`, and `Enabled` is last. A document whose
/// elements are out of order is rejected by `schtasks /Create` rather than ignored.
#[cfg(any(windows, test))]
fn windows_task_xml(user: &str, exe: &Path) -> String {
    let user = xml_escape(user);
    let exe = xml_escape(&exe.to_string_lossy());
    format!(
        r#"<?xml version="1.0" encoding="UTF-16"?>
<Task version="1.2" xmlns="http://schemas.microsoft.com/windows/2004/02/mit/task">
  <RegistrationInfo>
    <Description>NekoTUI user daemon</Description>
  </RegistrationInfo>
  <Triggers>
    <LogonTrigger>
      <Enabled>true</Enabled>
      <UserId>{user}</UserId>
    </LogonTrigger>
  </Triggers>
  <Principals>
    <Principal id="Author">
      <UserId>{user}</UserId>
      <LogonType>InteractiveToken</LogonType>
      <RunLevel>LeastPrivilege</RunLevel>
    </Principal>
  </Principals>
  <Settings>
    <RestartOnFailure>
      <Interval>PT1M</Interval>
      <Count>3</Count>
    </RestartOnFailure>
    <MultipleInstancesPolicy>IgnoreNew</MultipleInstancesPolicy>
    <DisallowStartIfOnBatteries>false</DisallowStartIfOnBatteries>
    <StopIfGoingOnBatteries>false</StopIfGoingOnBatteries>
    <ExecutionTimeLimit>PT0S</ExecutionTimeLimit>
    <Enabled>true</Enabled>
  </Settings>
  <Actions Context="Author">
    <Exec>
      <Command>{exe}</Command>
      <Arguments>run</Arguments>
    </Exec>
  </Actions>
</Task>
"#
    )
}

/// A unique file in the user's temporary directory, removed after `schtasks` reads it.
///
/// The process id separates concurrent installations from different processes; the timestamp
/// separates two installations in one process. The XML path itself is passed as one argument, so a
/// `%TEMP%` with spaces is not a quoting problem.
#[cfg(windows)]
fn task_xml_path() -> PathBuf {
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |duration| duration.as_nanos());
    std::env::temp_dir().join(format!(
        "nekotui-service-{}-{stamp}.xml",
        std::process::id()
    ))
}

/// UTF-16LE with a BOM, the encoding `schtasks` expects for a task-XML document.
#[cfg(any(windows, test))]
fn utf16_with_bom(text: &str) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(2 + text.len() * 2);
    bytes.extend_from_slice(&[0xFF, 0xFE]);
    for unit in text.encode_utf16() {
        bytes.extend_from_slice(&unit.to_le_bytes());
    }
    bytes
}

/// What this platform's registration actually starts.
///
/// Windows reads it out of the task XML instead ([`windows_task_command`]), because there the
/// answer is a document rather than a file this crate wrote.
#[cfg(not(windows))]
fn installed_program() -> Option<String> {
    #[cfg(target_os = "linux")]
    {
        let text = std::fs::read_to_string(linux_unit_path().ok()?).ok()?;
        let line = text.lines().find(|line| line.starts_with("ExecStart="))?;
        return Some(
            line.trim_start_matches("ExecStart=")
                .trim_end_matches(" run")
                .replace("\\x20", " "),
        );
    }
    #[cfg(target_os = "macos")]
    {
        let text = std::fs::read_to_string(mac_plist_path().ok()?).ok()?;
        let marker = "<key>ProgramArguments</key><array><string>";
        let tail = text.split_once(marker)?.1;
        let raw = tail.split_once("</string>")?.0;
        return Some(xml_unescape(raw));
    }
    #[allow(unreachable_code)]
    None
}

#[cfg(target_os = "linux")]
fn linux_unit_path() -> Result<PathBuf, PublicError> {
    Ok(home()?.join(".config/systemd/user/nekotuid.service"))
}
#[cfg(target_os = "macos")]
fn mac_plist_path() -> Result<PathBuf, PublicError> {
    Ok(home()?.join("Library/LaunchAgents/app.nekotui.nekotuid.plist"))
}
/// The launchd job's label — the name `status`, `start`, `stop` and the plist itself all address.
///
/// A constant rather than four literals, because it is the one string that has to agree between the
/// file written to disk and every `launchctl` subcommand aimed at it: a drift would leave a job that
/// is written, listed as not running, and impossible to stop.
#[cfg(target_os = "macos")]
const MAC_LABEL: &str = "app.nekotui.nekotuid";
/// Whether the daemon's launchd job is loaded in this user's GUI domain.
///
/// Captured, not inherited: `launchctl print` answers a job that is not loaded on **stderr**
/// (`Could not find service … in domain for user gui: 501`), and the status poll runs on every status
/// refresh. Letting it through wrote that sentence into the TUI's alternate screen and scrolled the
/// frame apart — the reported "the interface breaks after `d`".
///
/// A helper rather than four lines in `status`, because `stop` asks the same question to tell "the
/// job is gone" from "the job would not go", and two spellings of the target string is how a rename
/// reaches one of them.
#[cfg(target_os = "macos")]
fn mac_job_loaded() -> bool {
    let Ok(uid) = current_uid() else {
        return false;
    };
    run_quiet_at("/bin/launchctl", &["print", &mac_job_target(uid)])
        .is_ok_and(|out| out.status.success())
}
/// The `gui/<uid>/<label>` target every `launchctl` subcommand here is aimed at.
#[cfg(target_os = "macos")]
fn mac_job_target(uid: u32) -> String {
    format!("gui/{uid}/{MAC_LABEL}")
}
/// The `LaunchAgent` definition written for `exe`.
///
/// A function rather than an inline `format!` because this string **is** the registration: its label
/// is what `status`, `stop` and `set_autostart` address, and its `ProgramArguments` are the daemon
/// the user gets at login. Extracted so both are assertable without a running `launchd`.
///
/// `RunAtLoad` is true and stays true, which is what makes the file's *existence* the definition of
/// autostart: the only writer that leaves a plist on disk is the one that means "start at login", and
/// the only way to say the opposite is to remove it.
#[cfg(target_os = "macos")]
fn mac_plist_body(exe: &Path) -> String {
    let escaped = xml_escape(&exe.to_string_lossy());
    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n<plist version=\"1.0\"><dict><key>Label</key><string>{MAC_LABEL}</string><key>ProgramArguments</key><array><string>{escaped}</string><string>run</string></array><key>RunAtLoad</key><true/><key>KeepAlive</key><dict><key>SuccessfulExit</key><false/></dict></dict></plist>\n"
    )
}
// Both unit and plist paths are resolved from the home directory, and neither is written on
// Windows — there the daemon is a scheduled task and its path comes from the caller.
#[cfg(any(target_os = "linux", target_os = "macos"))]
fn home() -> Result<PathBuf, PublicError> {
    directories::BaseDirs::new()
        .map(|v| v.home_dir().to_path_buf())
        .ok_or_else(|| PublicError::new(ErrorCode::IoError, "home directory unavailable"))
}
#[cfg(target_os = "macos")]
fn current_uid() -> Result<u32, PublicError> {
    let out = run_quiet_at("/usr/bin/id", &["-u"])?;
    String::from_utf8_lossy(&out.stdout)
        .trim()
        .parse()
        .map_err(|_| PublicError::new(ErrorCode::IoError, "cannot determine user id"))
}

/// Run a service-manager command, capturing both streams.
///
/// The child must not have this process's terminal: `launchctl` and `systemctl` narrate what they are
/// doing on **stderr**, and a `d` keystroke in the TUI reaches this function. Their sentence is not
/// dropped, it is *moved* — the trimmed stderr becomes the error's `detail`, which the caller renders in
/// the interface, so the user reads the same diagnosis in a place that does not destroy the frame.
fn command(bin: &str, args: &[&str]) -> Result<(), PublicError> {
    let output = run_quiet_at(bin, args)?;
    if output.status.success() {
        return Ok(());
    }
    let detail = stderr_text(&output);
    Err(PublicError::new(
        ErrorCode::ExternalProcessFailed,
        format!("{bin} command failed with {}", output.status),
    )
    .detail(if detail.is_empty() {
        String::from_utf8_lossy(&output.stdout).trim().to_owned()
    } else {
        detail
    }))
}
/// Write a file by way of a sibling temporary, so a reader never sees a half-written unit or plist.
///
/// Only the two POSIX platforms install a file this way; Windows writes its task definition
/// through `schtasks`, so the helper has no caller there.
#[cfg(any(target_os = "linux", target_os = "macos"))]
fn atomic_write(path: &Path, data: &[u8]) -> Result<(), PublicError> {
    let tmp = path.with_extension("tmp");
    std::fs::write(&tmp, data).map_err(|error| io(&error))?;
    std::fs::rename(tmp, path).map_err(|error| io(&error))
}
#[cfg(target_os = "linux")]
fn systemd_escape_path(path: &Path) -> String {
    path.to_string_lossy()
        .replace('\\', "\\\\")
        .replace(' ', "\\x20")
}
/// Escape text for a service-definition XML document.
///
/// The macOS plist and the Windows task definition are both XML, and a path with `&` must not
/// produce a document the platform refuses to parse. One escape table avoids two spellings of the
/// same rule drifting apart.
#[cfg(any(target_os = "macos", windows, test))]
fn xml_escape(v: &str) -> String {
    v.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&apos;")
}
fn io(e: &std::io::Error) -> PublicError {
    PublicError::new(ErrorCode::IoError, "service operation failed").detail(e.to_string())
}

#[cfg(test)]
mod service_path_tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temp_dir() -> PathBuf {
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("clock")
            .as_nanos();
        std::env::temp_dir().join(format!(
            "nekotui-service-path-{}-{stamp}",
            std::process::id()
        ))
    }

    #[test]
    fn explicit_daemon_launcher_wins_over_binary_sibling() {
        let root = temp_dir();
        std::fs::create_dir_all(&root).unwrap();
        let current = root.join(if cfg!(windows) {
            "nekotui.exe"
        } else {
            "nekotui"
        });
        let sibling = root.join(if cfg!(windows) {
            "nekotuid.exe"
        } else {
            "nekotuid"
        });
        let launcher = root.join(if cfg!(windows) {
            "stable-daemon.cmd"
        } else {
            "stable-daemon"
        });
        std::fs::write(&current, b"ui").unwrap();
        std::fs::write(&sibling, b"daemon").unwrap();
        std::fs::write(&launcher, b"launcher").unwrap();

        let resolved = resolve_daemon_exe(&current, Some(launcher.as_os_str())).unwrap();
        assert_eq!(resolved, launcher);
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn sibling_daemon_is_fallback_when_no_launcher_is_configured() {
        let root = temp_dir();
        std::fs::create_dir_all(&root).unwrap();
        let current = root.join(if cfg!(windows) {
            "nekotui.exe"
        } else {
            "nekotui"
        });
        let sibling = root.join(if cfg!(windows) {
            "nekotuid.exe"
        } else {
            "nekotuid"
        });
        std::fs::write(&current, b"ui").unwrap();
        std::fs::write(&sibling, b"daemon").unwrap();

        let resolved = resolve_daemon_exe(&current, None).unwrap();
        assert_eq!(resolved, sibling);
        let _ = std::fs::remove_dir_all(root);
    }

    /// The plist is the registration, so the two things a reader depends on are that its label is the
    /// one every `launchctl` subcommand addresses and that it says "start at login".
    ///
    /// That second half is why the engine switch can disarm autostart by **removing the file**: there
    /// is no `RunAtLoad` value that means "registered but never started", because a `LaunchAgent` is
    /// loaded at every login either way and a loaded job is what the status probe reports as running.
    #[cfg(target_os = "macos")]
    #[test]
    fn the_plist_names_the_job_every_other_function_addresses() {
        let body = mac_plist_body(Path::new("/Applications/NekoTUI/nekotuid"));
        assert!(
            body.contains(&format!("<key>Label</key><string>{MAC_LABEL}</string>")),
            "{body}"
        );
        assert!(
            body.contains("<string>/Applications/NekoTUI/nekotuid</string>"),
            "the daemon the user gets at login is the one that was installed: {body}"
        );
        assert!(body.contains("<string>run</string>"), "{body}");
        assert!(body.contains("<key>RunAtLoad</key><true/>"), "{body}");
        // The target `status`, `start` and `stop` aim at carries the same label, so a job written by
        // one and addressed by another cannot drift apart.
        assert!(
            mac_job_target(501).ends_with(MAC_LABEL),
            "{}",
            mac_job_target(501)
        );
        assert_eq!(mac_job_target(501), "gui/501/app.nekotui.nekotuid");
    }

    /// The label is escaped like any other XML text: a path with `&` in it must not produce a plist
    /// that `launchd` refuses to parse, which would read as "the service would not install".
    #[cfg(target_os = "macos")]
    #[test]
    fn a_daemon_path_is_escaped_into_the_plist() {
        let body = mac_plist_body(Path::new("/a & b/nekotuid"));
        assert!(
            body.contains("<string>/a &amp; b/nekotuid</string>"),
            "{body}"
        );
        assert!(!body.contains("/a & b/nekotuid"), "{body}");
    }

    /// A standard user may create a task whose logon trigger names that user; the keyword form
    /// (`/SC ONLOGON`) is the one Task Scheduler gates behind an administrator. The XML is the
    /// registration, so its scope, its token and its action are what the install must get right.
    ///
    /// The action is the **windowless** daemon. A console-subsystem action is given a console
    /// window by the interactive session, and closing that window killed the backend — the reported
    /// defect this iteration exists for (`ADR-0162`).
    #[test]
    fn the_windows_task_is_scoped_to_one_user_and_one_limited_token() {
        let xml = windows_task_xml(
            "WORKGROUP\\alice",
            Path::new(r"C:\Program Files\NekoTUI\nekotuid-background.exe"),
        );
        assert!(xml.contains("<LogonTrigger>"), "{xml}");
        assert!(
            xml.contains("<UserId>WORKGROUP\\alice</UserId>"),
            "the trigger and the principal must name the same user: {xml}"
        );
        assert!(
            xml.contains("<LogonType>InteractiveToken</LogonType>"),
            "{xml}"
        );
        assert!(xml.contains("<RunLevel>LeastPrivilege</RunLevel>"), "{xml}");
        assert!(
            xml.contains("<Command>C:\\Program Files\\NekoTUI\\nekotuid-background.exe</Command>"),
            "the installed daemon, not a shell around it: {xml}"
        );
        assert!(xml.contains("<Arguments>run</Arguments>"), "{xml}");
        assert!(
            xml.contains("<MultipleInstancesPolicy>IgnoreNew</MultipleInstancesPolicy>"),
            "{xml}"
        );
        assert!(
            xml.contains("<ExecutionTimeLimit>PT0S</ExecutionTimeLimit>"),
            "{xml}"
        );
        assert!(
            !xml.contains("ONLOGON"),
            "the keyword form is exactly what needs elevation: {xml}"
        );
        assert_eq!(BACKGROUND_DAEMON_EXE, "nekotuid-background.exe");
    }

    /// A path or account name containing `&` must still produce a parseable task document; otherwise
    /// the install failure would move from "access denied" to "the task XML is invalid".
    #[test]
    fn the_windows_task_escapes_the_user_and_the_daemon_path() {
        let xml = windows_task_xml(
            r"DOMAIN\a&b",
            Path::new(r"C:\Tools & More\nekotuid-background.exe"),
        );
        assert!(xml.contains(r"<UserId>DOMAIN\a&amp;b</UserId>"), "{xml}");
        assert!(
            xml.contains(r"<Command>C:\Tools &amp; More\nekotuid-background.exe</Command>"),
            "{xml}"
        );
        assert!(!xml.contains("a&b"), "{xml}");
        assert!(!xml.contains("Tools & More"), "{xml}");
    }

    /// The restart policy is bounded, and it sits where the schema puts it.
    ///
    /// `RestartOnFailure` precedes `MultipleInstancesPolicy` in the Task Scheduler sequence; a
    /// document with its settings out of order is rejected by `schtasks /Create` rather than
    /// ignored, so the order is asserted instead of assumed. Three attempts around a daemon that no
    /// longer owns a window cannot reproduce the original symptom, and a `/End` from `service stop`
    /// is not a failure, so it does not restart.
    #[test]
    fn the_windows_task_restarts_a_crashed_daemon_a_bounded_number_of_times() {
        let xml = windows_task_xml(
            "HOST\\alice",
            Path::new(r"C:\NekoTUI\nekotuid-background.exe"),
        );
        assert!(xml.contains("<RestartOnFailure>"), "{xml}");
        assert!(xml.contains("<Interval>PT1M</Interval>"), "{xml}");
        assert!(xml.contains("<Count>3</Count>"), "{xml}");
        let restart = xml.find("<RestartOnFailure>").expect("asserted above");
        let instances = xml
            .find("<MultipleInstancesPolicy>")
            .expect("the policy is part of the document");
        assert!(
            restart < instances,
            "the schema order is RestartOnFailure then MultipleInstancesPolicy: {xml}"
        );
    }

    /// The registered command is read back out of the document, which is what makes a task written
    /// by an older build — pointing at the console daemon — visible instead of silently starting a
    /// closable window at the next logon.
    #[test]
    fn the_registered_command_is_read_back_out_of_the_task_document() {
        let xml = windows_task_xml(
            "HOST\\alice",
            Path::new(r"C:\Tools & More\nekotuid-background.exe"),
        );
        assert_eq!(
            windows_task_command(&xml).as_deref(),
            Some(r"C:\Tools & More\nekotuid-background.exe"),
            "the escape table has to round-trip, or the comparison reports a false mismatch"
        );
        assert_eq!(windows_task_command("<Task/>"), None);
    }

    /// A registration written by an older build names the console binary; the comparison that
    /// notices must not be fooled by the case of a Windows path.
    #[test]
    fn a_registration_is_compared_case_insensitively() {
        let expected = Path::new(r"C:\NekoTUI\nekotuid-background.exe");
        assert!(same_program(
            r"C:\NekoTUI\nekotuid-background.exe",
            expected
        ));
        assert!(same_program(
            r"c:\nekotui\NEKOTUID-BACKGROUND.EXE",
            expected
        ));
        assert!(!same_program(r"C:\NekoTUI\nekotuid.exe", expected));
    }

    /// Enabling and disabling are `/Change` operations. The first version of this code used
    /// `/Enable` / `/Disable` as top-level verbs; Task Scheduler rejects those, and `perform(Install)`
    /// then uninstalled the task it had just created, which looked like a second install failure.
    #[test]
    fn the_windows_autostart_uses_the_change_verb() {
        assert_eq!(
            windows_autostart_args(true),
            ["/Change", "/TN", WINDOWS_TASK, "/ENABLE"]
        );
        assert_eq!(
            windows_autostart_args(false),
            ["/Change", "/TN", WINDOWS_TASK, "/DISABLE"]
        );
    }

    /// `<Enabled>` is optional and defaults to true. A live `schtasks /Query /XML` for an enabled
    /// task omits it, so "contains `<Enabled>true</Enabled>`" is not the question to ask.
    #[test]
    fn a_windows_task_without_an_enabled_element_reads_as_enabled() {
        assert!(windows_task_xml_enabled("<Task><Settings/></Task>"));
        assert!(windows_task_xml_enabled(
            "<Settings><Enabled>true</Enabled></Settings>"
        ));
        assert!(!windows_task_xml_enabled(
            "<Settings><Enabled>false</Enabled></Settings>"
        ));
    }

    /// `schtasks` requires a UTF-16 task document. The BOM is part of that contract, not an
    /// implementation detail: a UTF-8 file with a UTF-16 declaration is rejected before the trigger
    /// is ever examined.
    #[test]
    fn the_windows_task_file_is_utf16_with_a_bom() {
        let bytes = utf16_with_bom("<Task/>");
        assert_eq!(&bytes[..2], &[0xFF, 0xFE]);
        assert_eq!(
            bytes.len(),
            2 + "<Task/>".encode_utf16().count() * 2,
            "one UTF-16 code unit per character, plus the BOM"
        );
        assert_eq!(&bytes[2..6], &[b'<', 0, b'T', 0]);
    }
}
