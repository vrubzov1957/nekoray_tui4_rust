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
        let uid = current_uid()?;
        let target = format!("gui/{uid}/app.nekotui.nekotuid");
        // Captured, not inherited: `launchctl print` answers a job that is not loaded on **stderr**
        // (`Could not find service … in domain for user gui: 501`), and this poll runs on every status
        // refresh. Letting it through wrote that sentence into the TUI's alternate screen and scrolled
        // the frame apart — the reported "the interface breaks after `d`".
        let s = run_quiet_at("/bin/launchctl", &["print", &target]);
        return Ok(if s.is_ok_and(|v| v.status.success()) {
            ServiceStatus::Running
        } else {
            ServiceStatus::InstalledStopped
        });
    }
    #[cfg(windows)]
    {
        let output = run_quiet_at(
            "C:\\Windows\\System32\\schtasks.exe",
            &["/Query", "/TN", "NekoTUI\\nekotuid"],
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
            std::fs::create_dir_all(parent).map_err(io)?;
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
            std::fs::create_dir_all(parent).map_err(io)?;
        }
        let escaped = xml_escape(&exe.to_string_lossy());
        let body = format!(
            "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n<plist version=\"1.0\"><dict><key>Label</key><string>app.nekotui.nekotuid</string><key>ProgramArguments</key><array><string>{escaped}</string><string>run</string></array><key>RunAtLoad</key><true/><key>KeepAlive</key><dict><key>SuccessfulExit</key><false/></dict></dict></plist>\n"
        );
        atomic_write(&path, body.as_bytes())?;
        return Ok(());
    }
    #[cfg(windows)]
    {
        let task = format!("\"{}\" run", exe.display());
        command(
            "C:\\Windows\\System32\\schtasks.exe",
            &[
                "/Create",
                "/F",
                "/SC",
                "ONLOGON",
                "/RL",
                "LIMITED",
                "/TN",
                "NekoTUI\\nekotuid",
                "/TR",
                &task,
            ],
        )?;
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
            std::fs::remove_file(path).map_err(io)?;
        }
        let _ = command("/usr/bin/systemctl", &["--user", "daemon-reload"]);
        return Ok(());
    }
    #[cfg(target_os = "macos")]
    {
        let path = mac_plist_path()?;
        if path.exists() {
            std::fs::remove_file(path).map_err(io)?;
        }
        return Ok(());
    }
    #[cfg(windows)]
    {
        let _ = command(
            "C:\\Windows\\System32\\schtasks.exe",
            &["/Delete", "/F", "/TN", "NekoTUI\\nekotuid"],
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
        return command(
            "/bin/launchctl",
            &["kickstart", "-k", &format!("{domain}/app.nekotui.nekotuid")],
        );
    }
    #[cfg(windows)]
    {
        return command(
            "C:\\Windows\\System32\\schtasks.exe",
            &["/Run", "/TN", "NekoTUI\\nekotuid"],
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
        let uid = current_uid()?;
        let domain = format!("gui/{uid}");
        let plist = mac_plist_path()?;
        let path = plist.to_string_lossy().into_owned();
        // `kill` only terminates the current process and KeepAlive may immediately relaunch it.
        // `bootout` removes the job from the current GUI domain while leaving the plist installed,
        // which is the temporary-engine contract: stopped now, still eligible at the next login.
        return command("/bin/launchctl", &["bootout", &domain, &path]);
    }
    #[cfg(windows)]
    {
        return command(
            "C:\\Windows\\System32\\schtasks.exe",
            &["/End", "/TN", "NekoTUI\\nekotuid"],
        );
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
        let _ = enabled;
        return Ok(()); /* LaunchAgent RunAtLoad is the user-login autostart contract. */
    }
    #[cfg(windows)]
    {
        // Task Scheduler ONLOGON registration itself is autostart; disable/enable preserves exact task identity.
        return command(
            "C:\\Windows\\System32\\schtasks.exe",
            &[
                if enabled { "/Enable" } else { "/Disable" },
                "/TN",
                "NekoTUI\\nekotuid",
            ],
        );
    }
    #[allow(unreachable_code)]
    Err(PublicError::new(
        ErrorCode::UnsupportedEnvironment,
        "service manager unavailable",
    ))
}

pub fn snapshot() -> Result<ServiceSnapshot, PublicError> {
    let expected = default_daemon_exe().ok();
    let status = status()?;
    let installed = status != ServiceStatus::NotInstalled;
    let running = status == ServiceStatus::Running;
    Ok(ServiceSnapshot {
        supported: cfg!(any(target_os = "linux", target_os = "macos", windows)),
        installed,
        running,
        autostart: installed && autostart_enabled(),
        program: installed_program(),
        expected_program: expected.map(|p| p.to_string_lossy().into_owned()),
        message: None,
    })
}

pub fn perform(action: ServiceAction) -> Result<ServiceSnapshot, PublicError> {
    match action {
        ServiceAction::Install => {
            let exe = default_daemon_exe()?;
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

pub const DAEMON_EXE_ENV: &str = "NEKOTUI_DAEMON_EXE";

pub fn default_daemon_exe() -> Result<PathBuf, PublicError> {
    let current = std::env::current_exe().map_err(io)?;
    let configured = std::env::var_os(DAEMON_EXE_ENV);
    resolve_daemon_exe(&current, configured.as_deref())
}

fn resolve_daemon_exe(current: &Path, configured: Option<&OsStr>) -> Result<PathBuf, PublicError> {
    if let Some(configured) = configured {
        let configured = PathBuf::from(configured);
        let candidate = if configured.is_absolute() {
            configured
        } else {
            std::env::current_dir().map_err(io)?.join(configured)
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
    #[cfg(windows)]
    {
        return run_quiet_at(
            "C:\\Windows\\System32\\schtasks.exe",
            &["/Query", "/TN", "NekoTUI\\nekotuid", "/XML"],
        )
        .is_ok_and(|o| {
            o.status.success()
                && String::from_utf8_lossy(&o.stdout).contains("<Enabled>true</Enabled>")
        });
    }
    #[allow(unreachable_code)]
    false
}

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
        return Some(
            raw.replace("&quot;", "\"")
                .replace("&apos;", "'")
                .replace("&gt;", ">")
                .replace("&lt;", "<")
                .replace("&amp;", "&"),
        );
    }
    #[cfg(windows)]
    {
        return default_daemon_exe()
            .ok()
            .map(|p| p.to_string_lossy().into_owned());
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
    std::fs::write(&tmp, data).map_err(io)?;
    std::fs::rename(tmp, path).map_err(io)
}
#[cfg(target_os = "linux")]
fn systemd_escape_path(path: &Path) -> String {
    path.to_string_lossy()
        .replace('\\', "\\\\")
        .replace(' ', "\\x20")
}
/// Escape a string for the plist XML — the only service definition written as XML.
#[cfg(target_os = "macos")]
fn xml_escape(v: &str) -> String {
    v.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&apos;")
}
fn io(e: std::io::Error) -> PublicError {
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
}
