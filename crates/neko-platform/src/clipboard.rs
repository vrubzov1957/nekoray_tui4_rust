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
        if let Some(file_url) = read_macos_file_url() {
            return Ok(file_url);
        }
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

#[cfg(target_os = "macos")]
fn read_macos_file_url() -> Option<String> {
    // Finder exposes a copied file as an NSURL flavor while `pbpaste` commonly returns only
    // the human-readable filename. Query AppKit directly with a fixed script and fall back to
    // plain text on any helper/parse failure. No clipboard content is interpolated into code.
    let output = std::process::Command::new("/usr/bin/osascript")
        .args([
            "-e",
            r#"use framework "AppKit""#,
            "-e",
            "use scripting additions",
            "-e",
            "set pasteboard to current application's NSPasteboard's generalPasteboard()",
            "-e",
            "set urls to pasteboard's readObjectsForClasses:{current application's NSURL} options:(missing value)",
            "-e",
            "if urls is missing value or (urls's |count|()) = 0 then return \"\"",
            "-e",
            "set sourceURL to urls's objectAtIndex:0",
            "-e",
            "set pathURL to sourceURL's filePathURL()",
            "-e",
            "if pathURL is missing value then return \"\"",
            "-e",
            "return (pathURL's absoluteString()) as text",
        ])
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let text = String::from_utf8(output.stdout).ok()?;
    normalize_clipboard_file_url(&text)
}

#[cfg(any(target_os = "macos", test))]
fn normalize_clipboard_file_url(value: &str) -> Option<String> {
    let value = value.trim();
    value
        .get(..7)
        .filter(|prefix| prefix.eq_ignore_ascii_case("file://"))
        .map(|_| value.to_owned())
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

#[cfg(test)]
mod tests {
    use super::normalize_clipboard_file_url;

    #[test]
    fn clipboard_file_url_accepts_only_file_scheme() {
        assert_eq!(
            normalize_clipboard_file_url("  file:///Users/test/My%20Sub.txt\n").as_deref(),
            Some("file:///Users/test/My%20Sub.txt")
        );
        assert_eq!(
            normalize_clipboard_file_url("FILE:///Users/test/sub.txt").as_deref(),
            Some("FILE:///Users/test/sub.txt")
        );
        assert!(normalize_clipboard_file_url("https://example.com/sub.txt").is_none());
        assert!(normalize_clipboard_file_url("sub.txt").is_none());
    }
}
