use neko_domain::{ErrorCode, PublicError};

pub fn read_text() -> Result<String, PublicError> {
    #[cfg(target_os = "linux")]
    {
        let (bin, args): (&str, &[&str]) = if std::env::var_os("WAYLAND_DISPLAY").is_some() {
            ("wl-paste", &["--no-newline"])
        } else {
            ("xclip", &["-selection", "clipboard", "-o"])
        };
        return run_capture(bin, args);
    }
    #[cfg(target_os = "macos")]
    {
        return run_capture("/usr/bin/pbpaste", &[]);
    }
    #[cfg(windows)]
    {
        return Err(PublicError::new(
            ErrorCode::ClipboardBackendUnavailable,
            "Windows clipboard adapter is unavailable in this CLI-only bootstrap build",
        ));
    }
    #[allow(unreachable_code)]
    Err(PublicError::new(
        ErrorCode::ClipboardBackendUnavailable,
        "clipboard backend unavailable",
    ))
}

fn run_capture(bin: &str, args: &[&str]) -> Result<String, PublicError> {
    let output = std::process::Command::new(bin)
        .args(args)
        .output()
        .map_err(|_| {
            PublicError::new(
                ErrorCode::ClipboardBackendUnavailable,
                format!("clipboard helper {bin} is not installed"),
            )
        })?;
    if !output.status.success() {
        return Err(PublicError::new(
            ErrorCode::ClipboardBackendUnavailable,
            format!("clipboard helper {bin} failed"),
        ));
    }
    String::from_utf8(output.stdout).map_err(|e| {
        PublicError::new(
            ErrorCode::ClipboardBackendUnavailable,
            "clipboard is not UTF-8 text",
        )
        .detail(e.to_string())
    })
}
