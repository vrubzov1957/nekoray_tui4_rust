use neko_domain::{ErrorCode, PublicError};
use std::io::Write;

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
            "Windows direct Win32 clipboard adapter is not built in this bootstrap target yet",
        ));
    }
    #[allow(unreachable_code)]
    Err(PublicError::new(
        ErrorCode::ClipboardBackendUnavailable,
        "clipboard backend unavailable",
    ))
}

pub fn write_text(text: &str) -> Result<(), PublicError> {
    #[cfg(target_os = "linux")]
    {
        let (bin, args): (&str, &[&str]) = if std::env::var_os("WAYLAND_DISPLAY").is_some() {
            ("wl-copy", &[])
        } else {
            ("xclip", &["-selection", "clipboard", "-i"])
        };
        return run_input(bin, args, text);
    }
    #[cfg(target_os = "macos")]
    {
        return run_input("/usr/bin/pbcopy", &[], text);
    }
    #[cfg(windows)]
    {
        let _ = text;
        return Err(PublicError::new(
            ErrorCode::ClipboardBackendUnavailable,
            "Windows direct Win32 clipboard adapter is not built in this bootstrap target yet",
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
fn run_input(bin: &str, args: &[&str], text: &str) -> Result<(), PublicError> {
    let mut child = std::process::Command::new(bin)
        .args(args)
        .stdin(std::process::Stdio::piped())
        .spawn()
        .map_err(|_| {
            PublicError::new(
                ErrorCode::ClipboardBackendUnavailable,
                format!("clipboard helper {bin} is not installed"),
            )
        })?;
    child
        .stdin
        .as_mut()
        .ok_or_else(|| {
            PublicError::new(
                ErrorCode::ClipboardBackendUnavailable,
                "clipboard helper stdin unavailable",
            )
        })?
        .write_all(text.as_bytes())
        .map_err(|e| {
            PublicError::new(
                ErrorCode::ClipboardBackendUnavailable,
                "clipboard write failed",
            )
            .detail(e.to_string())
        })?;
    let status = child.wait().map_err(|e| {
        PublicError::new(
            ErrorCode::ClipboardBackendUnavailable,
            "clipboard helper wait failed",
        )
        .detail(e.to_string())
    })?;
    if !status.success() {
        return Err(PublicError::new(
            ErrorCode::ClipboardBackendUnavailable,
            format!("clipboard helper {bin} failed"),
        ));
    }
    Ok(())
}
