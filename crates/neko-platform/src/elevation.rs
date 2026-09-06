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
    /// True only when the launched process itself is owned by the elevated user and must be
    /// terminated through the same privilege boundary. Capability-granted Linux TUN stays false.
    pub process_privileged: bool,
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
        // Preferred path: grant only the two TUN capabilities to a private TUN-only copy of the
        // resolved sing-box executable. Primary/AUX continue to execute the original binary with
        // no ambient file capabilities, preserving the handbook's privilege-plane separation.
        // The copy is stable across TUN config restarts, so authorization is requested only when
        // the copy is missing or the resolved sing-box executable changes.
        let tun_binary = prepare_linux_tun_capability_binary(binary, runtime_dir)?;
        if linux_tun_capabilities_ready(&tun_binary) || grant_linux_tun_capabilities(&tun_binary)? {
            return Ok(ElevatedCommand {
                program: tun_binary,
                args: vec!["run".into(), "-c".into(), config.display().to_string()],
                env: BTreeMap::new(),
                readiness_timeout_secs: 30,
                process_privileged: false,
            });
        }

        // Compatibility fallback for filesystems/minimal systems where file capabilities cannot
        // be persisted. Keep argv fixed and never interpolate through a shell.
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
                process_privileged: true,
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
                    process_privileged: true,
                });
            }
            return Err(PublicError::new(
                ErrorCode::TunAuthorizationRequired,
                "TUN needs one authorization to grant cap_net_admin/cap_net_raw to its private sing-box copy; install pkexec/libcap or run `sudo -v` for the compatibility path",
            ));
        }
        return Err(PublicError::new(
            ErrorCode::TunAuthorizationRequired,
            "TUN requires libcap+pkexec (preferred) or sudo",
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
            process_privileged: true,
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

#[cfg(target_os = "linux")]
fn prepare_linux_tun_capability_binary(
    source: &Path,
    runtime_dir: &Path,
) -> Result<PathBuf, PublicError> {
    use std::os::unix::fs::PermissionsExt;
    use std::time::UNIX_EPOCH;

    let source = std::fs::canonicalize(source).map_err(|error| {
        PublicError::new(
            ErrorCode::NotFound,
            "resolved sing-box binary cannot be canonicalized for TUN",
        )
        .detail(error.to_string())
    })?;
    let source_meta = source.metadata().map_err(|error| {
        PublicError::new(ErrorCode::IoError, "cannot stat sing-box binary for TUN")
            .detail(error.to_string())
    })?;
    if !source_meta.is_file() {
        return Err(PublicError::new(
            ErrorCode::InvalidArgument,
            "resolved sing-box TUN source is not a regular file",
        ));
    }

    let cap_dir = runtime_dir.join(".tun-capability");
    std::fs::create_dir_all(&cap_dir).map_err(|error| {
        PublicError::new(
            ErrorCode::IoError,
            "cannot create private TUN capability directory",
        )
        .detail(error.to_string())
    })?;
    std::fs::set_permissions(&cap_dir, std::fs::Permissions::from_mode(0o700)).map_err(
        |error| {
            PublicError::new(
                ErrorCode::IoError,
                "cannot secure private TUN capability directory",
            )
            .detail(error.to_string())
        },
    )?;

    let target = cap_dir.join("sing-box-tun");
    let stamp_path = cap_dir.join("source.stamp");
    let modified_ns = source_meta
        .modified()
        .ok()
        .and_then(|value| value.duration_since(UNIX_EPOCH).ok())
        .map_or(0, |value| value.as_nanos());
    let expected_stamp = format!(
        "{}\n{}\n{modified_ns}\n",
        source.display(),
        source_meta.len()
    );
    let current_stamp = std::fs::read_to_string(&stamp_path).unwrap_or_default();
    let target_matches = target.metadata().is_ok_and(|meta| {
        meta.is_file() && meta.len() == source_meta.len() && current_stamp == expected_stamp
    });
    if target_matches {
        return Ok(target);
    }

    let temp = cap_dir.join(format!("sing-box-tun.{}.tmp", std::process::id()));
    let _ = std::fs::remove_file(&temp);
    std::fs::copy(&source, &temp).map_err(|error| {
        PublicError::new(ErrorCode::IoError, "cannot prepare TUN-only sing-box copy")
            .detail(error.to_string())
    })?;
    std::fs::set_permissions(&temp, std::fs::Permissions::from_mode(0o700)).map_err(|error| {
        PublicError::new(ErrorCode::IoError, "cannot secure TUN-only sing-box copy")
            .detail(error.to_string())
    })?;
    std::fs::rename(&temp, &target).map_err(|error| {
        let _ = std::fs::remove_file(&temp);
        PublicError::new(ErrorCode::IoError, "cannot install TUN-only sing-box copy")
            .detail(error.to_string())
    })?;
    std::fs::write(&stamp_path, expected_stamp).map_err(|error| {
        PublicError::new(
            ErrorCode::IoError,
            "cannot record TUN sing-box source stamp",
        )
        .detail(error.to_string())
    })?;
    std::fs::set_permissions(&stamp_path, std::fs::Permissions::from_mode(0o600)).map_err(
        |error| {
            PublicError::new(
                ErrorCode::IoError,
                "cannot secure TUN sing-box source stamp",
            )
            .detail(error.to_string())
        },
    )?;
    Ok(target)
}

#[cfg(target_os = "linux")]
fn linux_tun_capabilities_ready(binary: &Path) -> bool {
    let Some(getcap) = linux_tool("getcap") else {
        return false;
    };
    let Ok(output) = std::process::Command::new(getcap).arg(binary).output() else {
        return false;
    };
    if !output.status.success() {
        return false;
    }
    let text = String::from_utf8_lossy(&output.stdout).to_ascii_lowercase();
    let flags = text
        .rsplit(|ch| ch == '=' || ch == '+')
        .next()
        .unwrap_or_default();
    text.contains("cap_net_admin")
        && text.contains("cap_net_raw")
        && flags.contains('e')
        && flags.contains('p')
}

#[cfg(target_os = "linux")]
fn grant_linux_tun_capabilities(binary: &Path) -> Result<bool, PublicError> {
    if linux_tun_capabilities_ready(binary) {
        return Ok(true);
    }
    let (Some(setcap), Some(pkexec), Some(_getcap)) = (
        linux_tool("setcap"),
        linux_tool("pkexec"),
        linux_tool("getcap"),
    ) else {
        return Ok(false);
    };
    let status = std::process::Command::new(pkexec)
        .arg(setcap)
        .arg("cap_net_admin,cap_net_raw=ep")
        .arg(binary)
        .status()
        .map_err(|error| {
            PublicError::new(
                ErrorCode::TunAuthorizationRequired,
                "failed to launch one-time TUN capability authorization",
            )
            .detail(error.to_string())
        })?;
    if status.success() {
        if linux_tun_capabilities_ready(binary) {
            return Ok(true);
        }
        return Ok(false);
    }
    if matches!(status.code(), Some(126) | Some(127)) {
        return Err(PublicError::new(
            ErrorCode::TunAuthorizationRequired,
            "TUN capability authorization was cancelled or could not be launched",
        ));
    }
    // Non-auth failures (for example an xattr-incompatible filesystem) deliberately fall back to
    // legacy per-launch elevation instead of making TUN unusable.
    Ok(false)
}

#[cfg(target_os = "linux")]
fn linux_tool(name: &str) -> Option<PathBuf> {
    use std::os::unix::fs::PermissionsExt;

    ["/usr/sbin", "/usr/bin", "/sbin", "/bin"]
        .into_iter()
        .map(|dir| PathBuf::from(dir).join(name))
        .find(|candidate| {
            candidate
                .metadata()
                .is_ok_and(|meta| meta.is_file() && meta.permissions().mode() & 0o111 != 0)
        })
}

#[cfg(target_os = "macos")]
fn start_macos_sudo_keepalive_once() {
    use std::sync::OnceLock;
    static STARTED: OnceLock<()> = OnceLock::new();
    STARTED.get_or_init(|| {
        let _ = std::thread::Builder::new()
            .name("nekotui-sudo-lease".into())
            .spawn(|| {
                loop {
                    std::thread::sleep(std::time::Duration::from_secs(60));
                    let _ = std::process::Command::new("/usr/bin/sudo")
                        .args(["-n", "-v"])
                        .status();
                }
            });
    });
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
        start_macos_sudo_keepalive_once();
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
        start_macos_sudo_keepalive_once();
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

#[cfg(all(test, target_os = "linux"))]
mod linux_tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn tun_capability_copy_is_separate_from_primary_binary_and_reused() {
        let root =
            std::env::temp_dir().join(format!("nekotui-tun-cap-copy-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let source = root.join("sing-box");
        std::fs::write(&source, b"fake-sing-box-v1").unwrap();
        std::fs::set_permissions(&source, std::fs::Permissions::from_mode(0o700)).unwrap();
        let runtime = root.join("runtime");
        std::fs::create_dir_all(&runtime).unwrap();

        let first = prepare_linux_tun_capability_binary(&source, &runtime).unwrap();
        let second = prepare_linux_tun_capability_binary(&source, &runtime).unwrap();
        assert_ne!(first, std::fs::canonicalize(&source).unwrap());
        assert_eq!(first, second);
        assert_eq!(std::fs::read(&first).unwrap(), b"fake-sing-box-v1");

        let _ = std::fs::remove_dir_all(&root);
    }
}
