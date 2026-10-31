use crate::AppPaths;
use neko_domain::{ErrorCode, PublicError};
use std::{
    fs::OpenOptions,
    io::Write,
    path::{Path, PathBuf},
};

const MAX_BACKUP_BYTES: u64 = 64 * 1024 * 1024;

#[derive(Debug, Clone)]
pub struct JsonImportSource {
    pub label: String,
    pub contents: String,
}

/// Save an explicit secret-bearing configuration backup with owner-only permissions.
pub fn save_private_json_export(contents: &str) -> Result<PathBuf, PublicError> {
    let paths = AppPaths::resolve()?;
    let downloads =
        directories::UserDirs::new().and_then(|dirs| dirs.download_dir().map(Path::to_path_buf));
    let fallback = downloads.is_none();
    let base = downloads.unwrap_or_else(|| paths.data_dir.join("exports"));
    std::fs::create_dir_all(&base).map_err(|error| io_error(&error))?;
    if fallback {
        crate::paths::set_private_dir(&base)?;
    }

    let stamp = unix_ms();
    for suffix in 0..1000u16 {
        let name = if suffix == 0 {
            format!("nekotui-export-{stamp}.json")
        } else {
            format!("nekotui-export-{stamp}-{suffix}.json")
        };
        let path = base.join(name);
        match create_private_file(&path) {
            Ok(mut file) => {
                file.write_all(contents.as_bytes())
                    .map_err(|error| io_error(&error))?;
                file.sync_all().map_err(|error| io_error(&error))?;
                return Ok(path);
            }
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(io_error(&error)),
        }
    }
    Err(PublicError::new(
        ErrorCode::IoError,
        "could not allocate a unique JSON export filename",
    ))
}

/// Interpret clipboard text as either a complete JSON backup or a path/`file://` URL to one.
pub fn read_json_import_source(raw: &str) -> Result<JsonImportSource, PublicError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(PublicError::new(
            ErrorCode::InvalidArgument,
            "clipboard is empty; copy a .json file path or the backup JSON first",
        ));
    }
    if trimmed.starts_with('{') {
        if u64::try_from(trimmed.len()).unwrap_or(u64::MAX) > MAX_BACKUP_BYTES {
            return Err(too_large_error());
        }
        return Ok(JsonImportSource {
            label: "clipboard JSON".into(),
            contents: trimmed.to_owned(),
        });
    }

    let path = import_path(trimmed)?;
    if path
        .extension()
        .and_then(|value| value.to_str())
        .is_none_or(|extension| !extension.eq_ignore_ascii_case("json"))
    {
        return Err(PublicError::new(
            ErrorCode::InvalidArgument,
            "full configuration import requires a .json file",
        ));
    }
    let metadata = std::fs::metadata(&path).map_err(|error| io_error(&error))?;
    if !metadata.is_file() {
        return Err(PublicError::new(
            ErrorCode::InvalidArgument,
            "JSON import source is not a regular file",
        ));
    }
    if metadata.len() > MAX_BACKUP_BYTES {
        return Err(too_large_error());
    }
    let contents = std::fs::read_to_string(&path).map_err(|error| {
        PublicError::new(
            ErrorCode::ParseFailed,
            "configuration backup must be UTF-8 JSON",
        )
        .detail(error.to_string())
    })?;
    Ok(JsonImportSource {
        label: path.display().to_string(),
        contents,
    })
}

fn import_path(raw: &str) -> Result<PathBuf, PublicError> {
    let raw = raw.trim_matches(|character| character == '"' || character == '\'');
    if raw
        .get(..7)
        .is_some_and(|prefix| prefix.eq_ignore_ascii_case("file://"))
    {
        let url = url::Url::parse(raw).map_err(|error| {
            PublicError::new(ErrorCode::InvalidArgument, "invalid file:// JSON path")
                .detail(error.to_string())
        })?;
        return url.to_file_path().map_err(|()| {
            PublicError::new(
                ErrorCode::InvalidArgument,
                "file:// JSON path is not valid on this platform",
            )
        });
    }
    Ok(PathBuf::from(raw))
}

#[cfg(unix)]
fn create_private_file(path: &Path) -> Result<std::fs::File, std::io::Error> {
    use std::os::unix::fs::OpenOptionsExt;
    OpenOptions::new()
        .write(true)
        .create_new(true)
        // Set the secret-bearing mode at creation time rather than opening a wider file and
        // tightening it afterwards.
        .mode(0o600)
        .open(path)
}

#[cfg(not(unix))]
fn create_private_file(path: &Path) -> Result<std::fs::File, std::io::Error> {
    OpenOptions::new().write(true).create_new(true).open(path)
}

fn too_large_error() -> PublicError {
    PublicError::new(
        ErrorCode::InvalidArgument,
        "configuration backup exceeds the 64 MiB safety limit",
    )
}

fn unix_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |value| {
            i64::try_from(value.as_millis()).unwrap_or(i64::MAX)
        })
}

fn io_error(error: &std::io::Error) -> PublicError {
    PublicError::new(
        ErrorCode::IoError,
        "JSON transfer filesystem operation failed",
    )
    .detail(error.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clipboard_json_is_accepted_without_touching_filesystem() {
        let source = read_json_import_source("  {\"schema_version\":1}  ").expect("source");
        assert_eq!(source.label, "clipboard JSON");
        assert_eq!(source.contents, "{\"schema_version\":1}");
    }

    #[test]
    fn file_url_decodes_percent_encoded_path() {
        // The same clipboard entry has to name a real path on the host it is pasted into:
        // `/tmp/…` is absolute on Unix, while Windows needs a drive, and `url::Url::to_file_path`
        // refuses a URL it cannot represent instead of inventing a drive letter for it.
        #[cfg(not(windows))]
        let url = "file:///tmp/NekoTUI%20Backup.json";
        #[cfg(windows)]
        let url = "file:///C:/Temp/NekoTUI%20Backup.json";
        let path = import_path(url).expect("file URL");
        assert!(path.ends_with("NekoTUI Backup.json"));
    }

    #[cfg(windows)]
    #[test]
    fn a_windows_file_url_keeps_its_drive_letter() {
        let path = import_path("file:///D:/NekoTUI%20Backups/backup.json").expect("file URL");
        assert_eq!(path, PathBuf::from(r"D:\NekoTUI Backups\backup.json"));
    }

    #[cfg(windows)]
    #[test]
    fn a_file_url_with_no_windows_path_is_reported_rather_than_rewritten() {
        let error = import_path("file:///tmp/NekoTUI%20Backup.json").expect_err("no Windows path");
        assert_eq!(
            error.message,
            "file:// JSON path is not valid on this platform"
        );
    }
}
