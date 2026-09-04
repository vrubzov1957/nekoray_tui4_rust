use neko_domain::{ErrorCode, PublicError};
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
};

#[derive(Debug, Clone)]
pub struct ElevatedCommand {
    pub program: PathBuf,
    pub args: Vec<String>,
    pub env: BTreeMap<String, String>,
    pub readiness_timeout_secs: u64,
}

/// Builds the narrowly-scoped command used to start the privileged sing-box TUN sidecar.
/// It never accepts arbitrary user-controlled argv; callers only provide the already-resolved
/// sing-box binary and an owned config path.
pub fn tun_command(
    binary: &Path,
    config: &Path,
    runtime_dir: &Path,
) -> Result<ElevatedCommand, PublicError> {
    if !binary.is_absolute() || !config.is_absolute() {
        return Err(PublicError::new(
            ErrorCode::InvalidArgument,
            "TUN executable/config paths must be absolute",
        ));
    }
    if !config.starts_with(runtime_dir) {
        return Err(PublicError::new(
            ErrorCode::PermissionDenied,
            "TUN config is outside the owned runtime directory",
        ));
    }

    #[cfg(target_os = "linux")]
    {
        let pkexec = PathBuf::from("/usr/bin/pkexec");
        if pkexec.is_file() {
            return Ok(ElevatedCommand {
                program: pkexec,
                args: vec![
                    binary.display().to_string(),
                    "run".into(),
                    "-c".into(),
                    config.display().to_string(),
                ],
                env: BTreeMap::new(),
                readiness_timeout_secs: 30,
            });
        }
        let sudo = PathBuf::from("/usr/bin/sudo");
        if sudo.is_file() {
            let authorized = std::process::Command::new(&sudo)
                .args(["-n", "-v"])
                .status()
                .is_ok_and(|status| status.success());
            if authorized {
                return Ok(ElevatedCommand {
                    program: sudo,
                    args: vec![
                        "-n".into(),
                        "--".into(),
                        binary.display().to_string(),
                        "run".into(),
                        "-c".into(),
                        config.display().to_string(),
                    ],
                    env: BTreeMap::new(),
                    readiness_timeout_secs: 30,
                });
            }
            return Err(PublicError::new(
                ErrorCode::TunAuthorizationRequired,
                "TUN sudo fallback is not pre-authorized; run `sudo -v` in an interactive terminal and retry, or use a desktop Polkit agent",
            ));
        }
        return Err(PublicError::new(
            ErrorCode::TunAuthorizationRequired,
            "TUN requires /usr/bin/pkexec or /usr/bin/sudo",
        ));
    }

    #[cfg(target_os = "macos")]
    {
        let sudo = PathBuf::from("/usr/bin/sudo");
        if !sudo.is_file() {
            return Err(PublicError::new(
                ErrorCode::TunAuthorizationRequired,
                "TUN requires /usr/bin/sudo",
            ));
        }
        // Validation/prompt is done before spawning the sidecar. The helper is fixed text and is
        // stored below the private instance runtime directory; no user strings become shell text.
        authorize_macos_sudo(runtime_dir)?;
        return Ok(ElevatedCommand {
            program: sudo,
            args: vec![
                "-n".into(),
                "--".into(),
                binary.display().to_string(),
                "run".into(),
                "-c".into(),
                config.display().to_string(),
            ],
            env: BTreeMap::new(),
            readiness_timeout_secs: 30,
        });
    }

    #[cfg(windows)]
    {
        let _ = (binary, config, runtime_dir);
        return Err(PublicError::new(
            ErrorCode::TunAuthorizationRequired,
            "Windows TUN must be started by nekotui-win-helper through the per-session UAC boundary",
        ));
    }

    #[allow(unreachable_code)]
    Err(PublicError::new(
        ErrorCode::UnsupportedEnvironment,
        "TUN elevation is unsupported on this platform",
    ))
}

#[cfg(target_os = "macos")]
fn authorize_macos_sudo(runtime_dir: &Path) -> Result<(), PublicError> {
    use std::{fs, os::unix::fs::PermissionsExt, process::Command};
    let sudo = "/usr/bin/sudo";
    if Command::new(sudo)
        .args(["-n", "-v"])
        .status()
        .is_ok_and(|s| s.success())
    {
        return Ok(());
    }
    fs::create_dir_all(runtime_dir).map_err(io_error)?;
    fs::set_permissions(runtime_dir, fs::Permissions::from_mode(0o700)).map_err(io_error)?;
    let askpass = runtime_dir.join("nekotui-askpass");
    let script = "#!/bin/sh\nexec /usr/bin/osascript -e 'display dialog \"NekoTUI needs administrator authorization to start TUN\" default answer \"\" with hidden answer buttons {\"Cancel\",\"OK\"} default button \"OK\"' -e 'text returned of result'\n";
    fs::write(&askpass, script).map_err(io_error)?;
    fs::set_permissions(&askpass, fs::Permissions::from_mode(0o700)).map_err(io_error)?;
    let status = Command::new(sudo)
        .args(["-A", "-v"])
        .env("SUDO_ASKPASS", &askpass)
        .status()
        .map_err(io_error)?;
    let _ = fs::remove_file(&askpass);
    if status.success() {
        Ok(())
    } else {
        Err(PublicError::new(
            ErrorCode::TunAuthorizationRequired,
            "TUN authorization was cancelled or denied",
        ))
    }
}

#[cfg(target_os = "macos")]
fn io_error(err: std::io::Error) -> PublicError {
    PublicError::new(
        ErrorCode::IoError,
        "TUN authorization filesystem operation failed",
    )
    .detail(err.to_string())
}
