use neko_domain::{ErrorCode, PublicError};
// `Format` supplies `is_format_avail`, which the Windows backend uses to tell a copied file from
// copied text before opening the clipboard for reading.
#[cfg(windows)]
use clipboard_win::Format;
// `write_all` is how the helper-process backends feed their stdin; the Windows backend copies
// through its own API and never touches `Write`.
#[cfg(any(target_os = "linux", target_os = "macos"))]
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
        return windows_read_text();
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
        return clipboard_win::set_clipboard_string(text)
            .map_err(|error| windows_clipboard_error("text write", error));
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

// Windows: a copied file lands on `CF_HDROP` (Explorer, Total Commander, the shell — they do not
// synthesize `CF_UNICODETEXT` for it), everything else on `CF_UNICODETEXT`. One open with retries
// guards the file-then-text decision so the two reads cannot race a concurrent clipboard owner.
#[cfg(windows)]
fn windows_read_text() -> Result<String, PublicError> {
    let _clipboard = clipboard_win::Clipboard::new_attempts(10)
        .map_err(|error| windows_clipboard_error("open", error))?;
    if clipboard_win::formats::FileList.is_format_avail() {
        let files: Vec<String> = clipboard_win::get(clipboard_win::formats::FileList)
            .map_err(|error| windows_clipboard_error("file list read", error))?;
        if let Some(path) = files.into_iter().find(|path| !path.is_empty()) {
            return Ok(windows_file_url(&path));
        }
    }
    if clipboard_win::formats::Unicode.is_format_avail() {
        return clipboard_win::get(clipboard_win::formats::Unicode)
            .map_err(|error| windows_clipboard_error("text read", error));
    }
    // Nothing text-shaped (empty clipboard, an image, …) pastes as nothing — the same answer the
    // macOS backend gives when `pbpaste` returns an empty string.
    Ok(String::new())
}

#[cfg(windows)]
fn windows_clipboard_error(operation: &str, error: clipboard_win::ErrorCode) -> PublicError {
    PublicError::new(
        ErrorCode::ClipboardBackendUnavailable,
        format!("Windows clipboard {operation} failed"),
    )
    .detail(error.to_string())
}

// The paste contract the importers already implement: a percent-encoded `file://` URL, exactly what
// the macOS backend returns from `NSURL` (`normalize_clipboard_file_url`). Consumers turn it back
// into a native path with `url::Url::to_file_path` — `transfer::import_path` for the JSON backup
// import and `load_import_source` for a pasted subscription file — so the encoding here and their
// decoding are two halves of one contract.
#[cfg(any(target_os = "windows", test))]
fn windows_file_url(path: &str) -> String {
    let unified = path.replace('\\', "/");
    if let Some(remainder) = unified.strip_prefix("//") {
        // UNC `\\server\share\file` keeps its server as the URL authority: `file://server/...`.
        return format!("file://{}", encode_file_url_path(remainder));
    }
    let absolute = if unified.starts_with('/') {
        unified
    } else {
        format!("/{unified}")
    };
    format!("file://{}", encode_file_url_path(&absolute))
}

// RFC 3986 unreserved characters plus `/` and `:` stay verbatim — the drive colon must survive for
// `to_file_path` — while everything else (space, `#`, `?`, `%`, non-ASCII) becomes UTF-8 percent
// escapes, encoded byte by byte so multi-byte characters decode back to the original path.
#[cfg(any(target_os = "windows", test))]
fn encode_file_url_path(path: &str) -> String {
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    let mut encoded = String::with_capacity(path.len());
    for byte in path.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' | b'/' | b':' => {
                encoded.push(char::from(byte));
            }
            _ => {
                encoded.push('%');
                encoded.push(char::from(HEX[usize::from(byte >> 4)]));
                encoded.push(char::from(HEX[usize::from(byte & 0x0F)]));
            }
        }
    }
    encoded
}

// The helper-process backends below are the Linux and macOS clipboard; Windows reads and writes
// the clipboard through its own APIs, so without the gate these two are dead code there.
#[cfg(any(target_os = "linux", target_os = "macos"))]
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
#[cfg(any(target_os = "linux", target_os = "macos"))]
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
    use super::windows_file_url;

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

    #[test]
    fn windows_file_url_keeps_the_drive_path_readable() {
        assert_eq!(
            windows_file_url(r"C:\Users\test\sub.txt"),
            "file:///C:/Users/test/sub.txt"
        );
        assert_eq!(
            windows_file_url(r"c:\dir\file with space.txt"),
            "file:///c:/dir/file%20with%20space.txt"
        );
    }

    #[test]
    fn windows_file_url_escapes_what_url_parsing_would_misread() {
        assert_eq!(
            windows_file_url(r"C:\Temp\backup #1?%.json"),
            "file:///C:/Temp/backup%20%231%3F%25.json"
        );
        // Non-ASCII becomes UTF-8 percent escapes, never raw multi-byte text.
        let url = windows_file_url(r"C:\Users\Иван\подписка.txt");
        assert!(url.is_ascii(), "URL must stay pure ASCII: {url}");
        assert!(url.contains("%D0%98"), "И must be percent-encoded: {url}");
    }

    #[test]
    fn windows_unc_path_keeps_its_server_as_authority() {
        assert_eq!(
            windows_file_url(r"\\server\share\file.txt"),
            "file://server/share/file.txt"
        );
    }

    /// Every Windows path becomes a URL the importers can parse, and **on Windows** it converts back
    /// to the path it came from.
    ///
    /// The round trip is asserted only on Windows, and that split is the honest one rather than a way
    /// to make the test pass: `Url::to_file_path` is *defined* per platform. It reads `C:\…` as a
    /// drive path on Windows and as an ordinary absolute POSIX path everywhere else, which is exactly
    /// why the same URL yields `/C:/…` on macOS. Asserting the round trip off Windows would be
    /// asserting that macOS is Windows.
    ///
    /// What *is* platform-independent is the half this module owns: the encoding never produces a URL
    /// the importers cannot parse at all, and that half runs everywhere — including the two paths
    /// below (`100% cool.json`, the unicode one) that no other test in this module feeds through
    /// `Url::parse`.
    #[test]
    fn windows_file_url_round_trips_through_the_importer_parser() {
        for path in [
            r"C:\Users\test\sub.txt",
            r"C:\Temp\NekoTUI Backup #1.json",
            r"C:\Users\Иван\подписка.txt",
            r"C:\Temp\100% cool.json",
            r"\\server\share\folder\sub.txt",
        ] {
            let url = url::Url::parse(&windows_file_url(path)).expect("file URL parses");
            assert_eq!(
                url.scheme(),
                "file",
                "the scheme is the half the importers rely on: {path}"
            );
            #[cfg(windows)]
            {
                assert_eq!(
                    url.to_file_path().expect("file URL converts to a path"),
                    std::path::PathBuf::from(path),
                    "round trip must preserve {path}"
                );
            }
        }
    }

    #[cfg(windows)]
    mod live {
        use super::super::{read_text, windows_file_url, write_text};
        use std::sync::{Mutex, MutexGuard};

        // The clipboard is one global resource: parallel test threads opening and emptying it
        // concurrently corrupt the heap mid-read (observed as STATUS_HEAP_CORRUPTION). Each live
        // test holds this lock for its whole body; a poisoned lock must not cascade a failure from
        // one test into the next, so the panic payload is unwrapped rather than propagated.
        static CLIPBOARD: Mutex<()> = Mutex::new(());

        fn lock() -> MutexGuard<'static, ()> {
            CLIPBOARD
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
        }

        #[test]
        #[ignore = "overwrites the real clipboard"]
        fn windows_text_round_trips_write_to_read() {
            let _guard = lock();
            let previous = read_text().unwrap_or_default();
            // ASCII source, Cyrillic on the clipboard: the probe must survive UTF-16 in and out.
            let probe = "nekotui probe \u{0418}\u{0432}\u{0430}\u{043D} 42";
            write_text(probe).expect("clipboard write");
            assert_eq!(read_text().expect("clipboard read"), probe);
            let _ = write_text(&previous);
        }

        #[test]
        #[ignore = "overwrites the real clipboard"]
        fn a_copied_file_pastes_as_its_file_url() {
            use clipboard_win::Setter;

            let _guard = lock();
            let previous = read_text().unwrap_or_default();
            let probe = std::env::temp_dir().join("nekotui-clipboard-probe.txt");
            std::fs::write(&probe, "probe").expect("probe file");
            let probe_path = probe.to_string_lossy().into_owned();

            // CF_HDROP on the clipboard, exactly as Explorer's Ctrl+C leaves it. The guard must be
            // released before reading: `read_text` opens the clipboard itself, and only one
            // process (let alone one holder at a time) may hold it open.
            {
                let _guard =
                    clipboard_win::Clipboard::new_attempts(10).expect("open clipboard for write");
                clipboard_win::formats::FileList
                    .write_clipboard(&[probe_path.as_str()])
                    .expect("CF_HDROP write");
            }

            let pasted = read_text().expect("clipboard read");
            assert_eq!(
                pasted,
                windows_file_url(&probe_path),
                "copied file must paste as its file URL"
            );

            let _ = write_text(&previous);
            let _ = std::fs::remove_file(&probe);
        }
    }
}
