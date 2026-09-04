use neko_domain::{ErrorCode, PublicError};
use std::path::Path;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ServiceStatus {
    InstalledStopped,
    Running,
    NotInstalled,
}

pub fn status() -> Result<ServiceStatus, PublicError> {
    #[cfg(target_os = "linux")]
    {
        let s = std::process::Command::new("systemctl")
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
        return Ok(ServiceStatus::InstalledStopped);
    }
    #[cfg(windows)]
    {
        return Ok(ServiceStatus::InstalledStopped);
    }
    #[allow(unreachable_code)]
    Ok(ServiceStatus::NotInstalled)
}

pub fn install(exe: &Path) -> Result<(), PublicError> {
    #[cfg(target_os = "linux")]
    {
        let home = directories::BaseDirs::new()
            .ok_or_else(|| PublicError::new(ErrorCode::IoError, "home directory unavailable"))?;
        let dir = home.home_dir().join(".config/systemd/user");
        std::fs::create_dir_all(&dir).map_err(io)?;
        let body = format!(
            "[Unit]\nDescription=NekoTUI user daemon\nAfter=network-online.target\n\n[Service]\nType=simple\nExecStart={} run\nRestart=on-failure\nRestartSec=2\n\n[Install]\nWantedBy=default.target\n",
            exe.display()
        );
        std::fs::write(dir.join("nekotuid.service"), body).map_err(io)?;
        return Ok(());
    }
    #[cfg(target_os = "macos")]
    {
        let home = directories::BaseDirs::new()
            .ok_or_else(|| PublicError::new(ErrorCode::IoError, "home directory unavailable"))?;
        let dir = home.home_dir().join("Library/LaunchAgents");
        std::fs::create_dir_all(&dir).map_err(io)?;
        let body = format!(
            "<?xml version=\"1.0\" encoding=\"UTF-8\"?><!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\"><plist version=\"1.0\"><dict><key>Label</key><string>app.nekotui.nekotuid</string><key>ProgramArguments</key><array><string>{}</string><string>run</string></array><key>RunAtLoad</key><true/><key>KeepAlive</key><true/></dict></plist>",
            exe.display()
        );
        std::fs::write(dir.join("app.nekotui.nekotuid.plist"), body).map_err(io)?;
        return Ok(());
    }
    #[cfg(windows)]
    {
        let _ = exe;
        return Err(PublicError::new(
            ErrorCode::UnsupportedEnvironment,
            "Task Scheduler installation is packaged through install.ps1",
        ));
    }
    #[allow(unreachable_code)]
    Err(PublicError::new(
        ErrorCode::UnsupportedEnvironment,
        "service manager unavailable",
    ))
}
fn io(e: std::io::Error) -> PublicError {
    PublicError::new(ErrorCode::IoError, "service configuration failed").detail(e.to_string())
}
