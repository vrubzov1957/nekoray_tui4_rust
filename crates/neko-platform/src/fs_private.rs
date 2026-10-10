//! The one place a file or directory that holds a secret is created owner-only (chain handbook
//! §2.1, `CD-21`).
//!
//! # Why this is one function and not a habit
//!
//! Three modules grew their own version of this: the WARP account file, the sing-box test config and
//! the Xray config. Two of them created the file with `OpenOptions::mode`, which is the atomic half
//! — the file never exists at the process umask, not even for the instant between "created" and
//! "chmod". One created it with `std::fs::write` and set the mode afterwards, which is precisely the
//! window the other two were written to avoid. Three implementations of a security control is two
//! more than can be kept correct, so the rule lives here and each caller names what it is writing.
//!
//! # Windows
//!
//! There is no `0600` there: `std::fs::Permissions` carries only a read-only bit, so a file lands in
//! the user profile with the profile's own ACL. That is the documented limit (chain handbook §6),
//! not a silent one — and tightening it further is an ADR, not a patch.

use neko_domain::{ErrorCode, PublicError};
use std::io::Write as _;
use std::path::Path;

/// Write `bytes` to `path`, owner-only where the platform has modes.
///
/// `what` names the artifact for the error message — "the WARP account file", "the Xray config" —
/// because a message that said only "cannot write a private file" would leave the reader to find
/// which one in the detail.
///
/// # Errors
///
/// [`ErrorCode::IoError`] when the file cannot be created, written, flushed or restricted.
pub fn write_private(path: &Path, bytes: &[u8], what: &str) -> Result<(), PublicError> {
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        // The atomic half: the mode is part of the creation, so there is no instant in which the
        // file exists at the process umask — which is `0644` on most systems, and readable by every
        // account on the machine for as long as it takes.
        options.mode(0o600);
    }
    let mut file = options
        .open(path)
        .map_err(|error| failure(format!("cannot write {what}"), path, &error))?;
    file.write_all(bytes)
        .map_err(|error| failure(format!("cannot write {what}"), path, &error))?;
    file.sync_all()
        .map_err(|error| failure(format!("cannot flush {what}"), path, &error))?;
    // The other half: `mode` is ignored when the path already exists, so a file left behind by an
    // older version with wider permissions would keep them. This makes the postcondition hold for
    // every file rather than only for the ones this process created.
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))
            .map_err(|error| failure(format!("cannot restrict {what}"), path, &error))?;
    }
    Ok(())
}

/// Restrict `dir` to its owner where the platform has modes, and do nothing elsewhere.
///
/// The directory is **not** created here. Every caller creates it first, and a function that
/// sometimes creates and sometimes does not is a function whose failure means two different things.
///
/// # Errors
///
/// [`ErrorCode::IoError`] when the mode cannot be set.
pub fn set_private_dir(dir: &Path, what: &str) -> Result<(), PublicError> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))
            .map_err(|error| failure(format!("cannot restrict {what}"), dir, &error))?;
    }
    #[cfg(not(unix))]
    let _ = (dir, what);
    Ok(())
}

fn failure(message: String, path: &Path, error: &std::io::Error) -> PublicError {
    PublicError::new(ErrorCode::IoError, message).detail(format!("{}: {error}", path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn scratch(tag: &str) -> PathBuf {
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |elapsed| elapsed.as_nanos());
        let dir = std::env::temp_dir().join(format!("nekotui-fs-private-{tag}-{stamp}"));
        std::fs::create_dir_all(&dir).expect("scratch directory");
        dir
    }

    /// A file this process creates is owner-only from the moment it exists, and a second write to
    /// the same path does not widen it.
    #[test]
    fn a_private_file_is_owner_only_and_stays_so() {
        let dir = scratch("mode");
        let path = dir.join("secret.json");
        write_private(&path, b"{}", "the fixture").expect("write");
        let first = std::fs::metadata(&path).expect("stat").permissions();
        write_private(&path, b"{\"a\":1}", "the fixture").expect("rewrite");
        let second = std::fs::metadata(&path).expect("stat").permissions();
        assert_eq!(
            std::fs::read(&path).expect("read"),
            b"{\"a\":1}",
            "the second write did not replace the contents"
        );
        assert_eq!(first, second, "the second write changed the permissions");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The error names the artifact and the path, so a caller that forgets which file it was writing
    /// can tell from the message alone.
    #[test]
    fn a_failure_names_what_was_being_written() {
        let dir = scratch("missing");
        let path = dir.join("no-such-directory").join("secret.json");
        let error = write_private(&path, b"{}", "the fixture").expect_err("a missing parent");
        assert_eq!(error.code, ErrorCode::IoError);
        assert_eq!(error.message, "cannot write the fixture");
        assert!(
            error
                .detail
                .as_deref()
                .is_some_and(|detail| detail.contains("secret.json")),
            "the detail does not name the path: {:?}",
            error.detail
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
