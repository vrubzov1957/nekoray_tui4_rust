//! The WARP account **file**: the one place a WARP secret is ever stored on disk (handbook W4, §8.3,
//! §13.4, rules §22.11–§22.12; `ADR-0078` decisions 1, 5, 7).
//!
//! # The wire shape is the registration's, not a model of it
//!
//! The field names, their order of meaning and — crucially — their encodings are the wire format the
//! Cloudflare client used when the registration was measured (`ADR-0078`), and not a model of it. A
//! MASQUE node no longer runs through a client that reads this file: since `ADR-0203` the Xray sidecar
//! renders the account, and `ADR-0207` removed the last engine that consumed it. What remains here is
//! the **legacy** single-account file that the iteration-39 fold reads once and deletes.
//! Two consequences of the wire shape are load-bearing:
//!
//! * The private key is **SEC1** DER in standard base64, because that is what
//!   `x509.MarshalECPrivateKey` produces. A PKCS#8 encoding of the same scalar parses as a different
//!   object and yields a tunnel that never comes up.
//! * There is **no `license` field**, because upstream does not write one. A WARP+ key arrives as the
//!   `--jwt` argument of a single request, is never persisted by the client, and the handbook keeps it
//!   out of the UI; persisting it here would invent a storage location for a secret nothing reads.
//!
//! # The type is the domain's; this module is the file around it
//!
//! [`MasqueAccount`] lives in `neko_domain` because a node's `spec_json` embeds it (`ADR-0117`), and
//! iteration 39's cleanup deleted the field-for-field copy this module used to keep — the two drifted
//! the moment either gained a field, and a secret type is the worst place to discover that. What
//! remains here is what is genuinely this layer's: the path, the mode, the atomic write, and the two
//! fallback endpoint constants the client shipped.
//!
//! # Where it is, and what backs it up
//!
//! Under [`neko_platform::AppPaths::warp_data_dir`], mode `0600`, written atomically. It is **not** in
//! `SQLite`, **not** in a backup and **not** in an export. It is read by exactly one thing now: the
//! iteration-39 fold, which turns the registration into a self-contained node row and then deletes the
//! file. A machine restored from a backup has the rows and no account file — which is the truth, since
//! the credentials are inside `spec_json` by then.

use base64::Engine as _;
use neko_domain::{ErrorCode, MasqueAccount, PublicError};
use neko_platform::fs_private;
use std::path::{Path, PathBuf};

/// The HTTP/2 endpoint the client falls back to when `endpoint_h2_v4` is absent.
///
/// Read out of the pinned client's source (`config/endpoints.go`,
/// `DefaultEndpointH2V4 = "162.159.198.2"`), not from memory and not invented: the value is written
/// into a file the engine reads back, and a guessed address is a tunnel that connects to nothing while
/// reporting no error. `endpoint_h2_v6` is the empty string there, and an empty value makes
/// an H2 `ipv6` attempt fail loudly, which is the intended outcome on a host without `IPv6` to the tunnel.
pub const DEFAULT_ENDPOINT_H2_V4: &str = "162.159.198.2";
/// See [`DEFAULT_ENDPOINT_H2_V4`]; upstream's `DefaultEndpointH2V6`.
pub const DEFAULT_ENDPOINT_H2_V6: &str = "";

/// Where the account lives, as a pair of paths the rest of the subsystem can reason about.
///
/// A small type rather than two free functions over paths so that "load" and "store" cannot be given
/// mismatched directories, and so the mode of the file is stated once where it is set.
#[derive(Debug, Clone)]
pub struct AccountStore {
    path: PathBuf,
}

impl AccountStore {
    /// The store for `path`, which is expected to be [`neko_platform::AppPaths::warp_account_file`].
    #[must_use]
    pub fn new(path: impl Into<PathBuf>) -> Self {
        Self { path: path.into() }
    }

    /// The file this store owns.
    #[must_use]
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Whether an account file exists, **without** reading it.
    ///
    /// This is the cheap half of the `Absent` test the header button needs on every redraw: the
    /// expensive half is [`Self::load`], and a status refresh must not parse a file to decide whether
    /// one is there.
    #[must_use]
    pub fn exists(&self) -> bool {
        self.path.is_file()
    }

    /// Read the account.
    ///
    /// # Errors
    ///
    /// [`ErrorCode::NotFound`] when there is no file — the ordinary "not registered" answer, not a
    /// failure to report. [`ErrorCode::IoError`] when the file cannot be read, and
    /// [`ErrorCode::ParseFailed`] when it does not parse or does not describe a usable account. In
    /// both of the latter two the file is **left exactly as it is**: overwriting a corrupt account
    /// would destroy the only copy of a registration that took a round trip to a third party to make
    /// (handbook §11.3).
    pub fn load(&self) -> Result<MasqueAccount, PublicError> {
        let text = match std::fs::read_to_string(&self.path) {
            Ok(text) => text,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                return Err(
                    PublicError::new(ErrorCode::NotFound, "no WARP account is registered")
                        .detail(self.path.display().to_string()),
                );
            }
            Err(error) => {
                return Err(PublicError::new(
                    ErrorCode::IoError,
                    "cannot read the WARP account file",
                )
                .detail(format!("{}: {error}", self.path.display())));
            }
        };
        let account: MasqueAccount = serde_json::from_str(&text).map_err(|error| {
            PublicError::new(
                ErrorCode::ParseFailed,
                "the WARP account file is not readable",
            )
            .detail(format!(
                "{}: {error}; run `nekotui warp setup` again or delete the file",
                self.path.display()
            ))
        })?;
        if let Some(reason) = account.unusable_because() {
            return Err(PublicError::new(
                ErrorCode::ParseFailed,
                "the WARP account file describes no usable device",
            )
            .detail(format!("{}: {reason}", self.path.display())));
        }
        Ok(account)
    }

    /// Write the account, atomically, with mode `0600`, creating the directory at `0700`.
    ///
    /// Atomic rather than "open and write" because a half-written account is worse than none: it would
    /// read as present and be unusable, and the user would have to register a second device to find
    /// out. The temporary file is created **in the same directory**, so the `rename` is within one
    /// filesystem and therefore atomic — a temporary file in the system temp directory is not, and that
    /// mistake is the usual one.
    ///
    /// # Errors
    ///
    /// [`ErrorCode::IoError`] with the failing path, so the message names the directory that needs to
    /// exist rather than the file the user cannot see.
    pub fn store(&self, account: &MasqueAccount) -> Result<(), PublicError> {
        let parent = self.path.parent().ok_or_else(|| {
            PublicError::new(
                ErrorCode::InvalidArgument,
                "the WARP account path has no directory",
            )
            .detail(self.path.display().to_string())
        })?;
        std::fs::create_dir_all(parent).map_err(|error| {
            PublicError::new(
                ErrorCode::IoError,
                "cannot create the WARP account directory",
            )
            .detail(format!("{}: {error}", parent.display()))
        })?;
        fs_private::set_private_dir(parent, "the WARP account directory")?;
        let body = serde_json::to_string_pretty(account).map_err(|error| {
            PublicError::new(ErrorCode::Internal, "cannot serialise the WARP account")
                .detail(error.to_string())
        })?;
        let temporary = self
            .path
            .with_extension(format!("tmp.{}", std::process::id()));
        fs_private::write_private(&temporary, body.as_bytes(), "the WARP account file")?;
        match std::fs::rename(&temporary, &self.path) {
            Ok(()) => Ok(()),
            Err(error) => {
                let _ = std::fs::remove_file(&temporary);
                Err(
                    PublicError::new(ErrorCode::IoError, "cannot write the WARP account file")
                        .detail(format!("{}: {error}", self.path.display())),
                )
            }
        }
    }

    /// Remove the account file, reporting whether there was one.
    ///
    /// # Errors
    ///
    /// [`ErrorCode::IoError`] when the file exists and cannot be removed. `forget` must not report
    /// success for a registration that is still on disk, because the next launch would read it back
    /// and claim the account is registered.
    pub fn remove(&self) -> Result<bool, PublicError> {
        match std::fs::remove_file(&self.path) {
            Ok(()) => Ok(true),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(false),
            Err(error) => Err(PublicError::new(
                ErrorCode::IoError,
                "cannot remove the WARP account file",
            )
            .detail(format!("{}: {error}", self.path.display()))),
        }
    }
}

/// Standard base64 of `bytes`, which is the encoding every field of the account file uses.
#[must_use]
pub fn base64_encode(bytes: &[u8]) -> String {
    base64::engine::general_purpose::STANDARD.encode(bytes)
}

/// Decode standard base64, reporting a length-and-charset failure as the file's own error.
///
/// A separate function rather than an inline call so that the account loader and the registration
/// client classify a malformed key the same way: "this file is not what it says to be", never a bare
/// `InvalidLength` that a user would read as a bug report.
pub fn base64_decode(text: &str) -> Result<Vec<u8>, PublicError> {
    base64::engine::general_purpose::STANDARD
        .decode(text)
        .map_err(|error| {
            PublicError::new(ErrorCode::ParseFailed, "a WARP key is not valid base64")
                .detail(error.to_string())
        })
}

#[cfg(test)]
mod tests;
