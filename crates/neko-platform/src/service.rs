use neko_domain::{ErrorCode, PublicError, ServiceAction, ServiceSnapshot};
use std::path::{Path, PathBuf};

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
        let s = std::process::Command::new("/usr/bin/systemctl")
            .args(["--user", "is-active", "nekotuid.service"])
            .status();
        return Ok(if s.is_ok_and(|v| v.success()) {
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
        let s = std::process::Command::new("/bin/launchctl")
            .args(["print", &target])
            .status();
        return Ok(if s.is_ok_and(|v| v.success()) {
            ServiceStatus::Running
        } else {
            ServiceStatus::InstalledStopped
        });
    }
    #[cfg(windows)]
    {
        let output = std::process::Command::new("C:\\Windows\\System32\\schtasks.exe")
            .args(["/Query", "/TN", "NekoTUI\\nekotuid"])
            .output();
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
        let target = format!("gui/{uid}/app.nekotui.nekotuid");
        return command("/bin/launchctl", &["kill", "SIGTERM", &target]);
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
        ServiceAction::Install => install(&default_daemon_exe()?)?,
        ServiceAction::Uninstall => uninstall()?,
        ServiceAction::Start => start()?,
        ServiceAction::Stop => stop()?,
        ServiceAction::EnableAutostart => set_autostart(true)?,
        ServiceAction::DisableAutostart => set_autostart(false)?,
    }
    snapshot()
}

pub fn default_daemon_exe() -> Result<PathBuf, PublicError> {
    let current = std::env::current_exe().map_err(io)?;
    let daemon_name = if cfg!(windows) {
        "nekotuid.exe"
    } else {
        "nekotuid"
    };
    if current
        .file_name()
        .is_some_and(|name| name == std::ffi::OsStr::new(daemon_name))
    {
        return Ok(current);
    }
    let sibling = current.with_file_name(daemon_name);
    if sibling.exists() {
        Ok(sibling)
    } else {
        Err(PublicError::new(
            ErrorCode::NotFound,
            "nekotuid executable is not next to the current executable",
        )
        .detail(sibling.to_string_lossy().into_owned()))
    }
}

fn autostart_enabled() -> bool {
    #[cfg(target_os = "linux")]
    {
        return std::process::Command::new("/usr/bin/systemctl")
            .args(["--user", "is-enabled", "nekotuid.service"])
            .status()
            .is_ok_and(|s| s.success());
    }
    #[cfg(target_os = "macos")]
    {
        return mac_plist_path().is_ok_and(|p| p.exists());
    }
    #[cfg(windows)]
    {
        return std::process::Command::new("C:\\Windows\\System32\\schtasks.exe")
            .args(["/Query", "/TN", "NekoTUI\\nekotuid", "/XML"])
            .output()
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
fn home() -> Result<PathBuf, PublicError> {
    directories::BaseDirs::new()
        .map(|v| v.home_dir().to_path_buf())
        .ok_or_else(|| PublicError::new(ErrorCode::IoError, "home directory unavailable"))
}
#[cfg(target_os = "macos")]
fn current_uid() -> Result<u32, PublicError> {
    let out = std::process::Command::new("/usr/bin/id")
        .arg("-u")
        .output()
        .map_err(io)?;
    String::from_utf8_lossy(&out.stdout)
        .trim()
        .parse()
        .map_err(|_| PublicError::new(ErrorCode::IoError, "cannot determine user id"))
}
fn command(bin: &str, args: &[&str]) -> Result<(), PublicError> {
    let status = std::process::Command::new(bin)
        .args(args)
        .status()
        .map_err(io)?;
    if status.success() {
        Ok(())
    } else {
        Err(PublicError::new(
            ErrorCode::ExternalProcessFailed,
            format!("{bin} command failed with {status}"),
        ))
    }
}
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
