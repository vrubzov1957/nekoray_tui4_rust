#![allow(clippy::doc_markdown)]

//! The Proton account **file**: the one place a Proton secret is stored on disk.
//!
//! # One file, mode `0600`
//!
//! A Proton guest account is one account per installation, and every node made from it shares one
//! WireGuard private key (research doc §7.3). Keeping the seed, the tokens and the certificate in one
//! owner-only file is the same contract as the WARP account file: the database stores node specs, but
//! it never stores the token that can mint new ones.
//!
//! # The tokens are not printed
//!
//! [`ProtonAccountFile`] has a hand-written `Debug` that redacts every secret, and [`ProtonAccountFile::summary`]
//! is the only shape a status or a log may carry. A certificate is public but carries an identity, so
//! only its mode and expiry leave this module.

use base64::Engine as _;
use neko_domain::{ErrorCode, ProtonAccountSummary, PublicError, SecretString};
use neko_platform::fs_private;
use std::path::{Path, PathBuf};

use super::keys::ProtonKeys;

/// The persisted Proton account, wire-shaped so an older file keeps parsing.
#[derive(Clone, serde::Serialize, serde::Deserialize)]
pub struct ProtonAccountFile {
    /// The 32-byte seed, base64. Everything else is derived from it.
    pub seed: String,
    pub access_token: SecretString,
    pub refresh_token: SecretString,
    pub uid: String,
    #[serde(default)]
    pub user_id: String,
    /// The PEM certificate Proton issued, or empty before the certificate step.
    #[serde(default)]
    pub certificate: String,
    #[serde(default)]
    pub serial: String,
    /// `persistent` or `session`.
    #[serde(default)]
    pub mode: String,
    #[serde(default)]
    pub expires_at: Option<i64>,
    #[serde(default)]
    pub refresh_at: Option<i64>,
    #[serde(default)]
    pub device_name: String,
    /// The plan as `/vpn/v2` last answered it.
    #[serde(default = "free_plan")]
    pub plan: String,
    #[serde(default)]
    pub max_connect: u32,
    /// `None` is unlimited (the current Proton Free plan).
    #[serde(default)]
    pub data_limit: Option<u64>,
    #[serde(default)]
    pub created_at_ms: i64,
}

fn free_plan() -> String {
    "free".to_owned()
}

impl ProtonAccountFile {
    /// The key material this account must use.
    ///
    /// # Errors
    ///
    /// [`ErrorCode::ParseFailed`] when the stored seed is not 32 bytes of base64 — a file that cannot
    /// produce the key the certificate was issued for.
    pub fn keys(&self) -> Result<ProtonKeys, PublicError> {
        let seed = ProtonKeys::seed_bytes(&self.seed).map_err(|reason| {
            PublicError::new(
                ErrorCode::ParseFailed,
                "the Proton account file carries no usable seed",
            )
            .detail(reason)
        })?;
        Ok(ProtonKeys::from_seed(&seed))
    }

    /// The non-secret view the panel, the name formatter and `doctor` share.
    #[must_use]
    pub fn summary(&self) -> ProtonAccountSummary {
        ProtonAccountSummary {
            plan: self.plan.clone(),
            max_connect: self.max_connect,
            data_limit: self.data_limit,
            cert_mode: self.mode.clone(),
            cert_expires_at: self.expires_at,
            refresh_at: self.refresh_at,
            device_name: self.device_name.clone(),
        }
    }

    /// Whether the certificate has to be reissued before the next node is made.
    ///
    /// `RefreshTime` is the API's own answer and is preferred; an older file without one falls back
    /// to the expiry. An absent certificate always needs one.
    #[must_use]
    pub fn needs_certificate(&self, now: i64) -> bool {
        if self.certificate.trim().is_empty() {
            return true;
        }
        match (self.refresh_at, self.expires_at) {
            (Some(refresh_at), _) => now >= refresh_at,
            (None, Some(expires_at)) => now >= expires_at,
            (None, None) => true,
        }
    }

    /// The base64 seed, for a test or a re-derivation. Not a status field.
    #[must_use]
    pub fn seed_base64(&self) -> &str {
        &self.seed
    }
}

impl std::fmt::Debug for ProtonAccountFile {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ProtonAccountFile")
            .field("seed", &"<redacted>")
            .field("access_token", &"<redacted>")
            .field("refresh_token", &"<redacted>")
            .field("uid", &self.uid)
            .field("user_id", &self.user_id)
            .field("certificate", &"<redacted>")
            .field("serial", &"<redacted>")
            .field("mode", &self.mode)
            .field("expires_at", &self.expires_at)
            .field("refresh_at", &self.refresh_at)
            .field("device_name", &self.device_name)
            .field("plan", &self.plan)
            .field("max_connect", &self.max_connect)
            .field("data_limit", &self.data_limit)
            .field("created_at_ms", &self.created_at_ms)
            .finish()
    }
}

/// The account file at [`neko_platform::AppPaths::proton_account_file`].
#[derive(Debug)]
pub struct ProtonAccountStore {
    path: PathBuf,
}

impl ProtonAccountStore {
    #[must_use]
    pub fn new(path: impl Into<PathBuf>) -> Self {
        Self { path: path.into() }
    }

    #[must_use]
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Whether a file exists, without reading it (the cheap half a status refresh needs).
    #[must_use]
    pub fn exists(&self) -> bool {
        self.path.is_file()
    }

    /// Read the account.
    ///
    /// # Errors
    ///
    /// [`ErrorCode::NotFound`] when there is none, [`ErrorCode::IoError`] when it cannot be read and
    /// [`ErrorCode::ParseFailed`] when it does not parse. The file is left untouched in the latter
    /// two cases, as for WARP: it is the only copy of a guest account that took a round trip to make.
    pub fn load(&self) -> Result<ProtonAccountFile, PublicError> {
        let text = match std::fs::read_to_string(&self.path) {
            Ok(text) => text,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                return Err(PublicError::new(
                    ErrorCode::NotFound,
                    "no Proton account is registered",
                )
                .detail(self.path.display().to_string()));
            }
            Err(error) => {
                return Err(PublicError::new(
                    ErrorCode::IoError,
                    "cannot read the Proton account file",
                )
                .detail(format!("{}: {error}", self.path.display())));
            }
        };
        serde_json::from_str(&text).map_err(|error| {
            PublicError::new(
                ErrorCode::ParseFailed,
                "the Proton account file is not readable",
            )
            .detail(format!(
                "{}: {error}; create the account again from the Proton source",
                self.path.display()
            ))
        })
    }

    /// Write the account atomically at mode `0600`, creating the directory at `0700`.
    ///
    /// # Errors
    ///
    /// [`ErrorCode::IoError`] naming the path that failed.
    pub fn store(&self, account: &ProtonAccountFile) -> Result<(), PublicError> {
        let parent = self.path.parent().ok_or_else(|| {
            PublicError::new(
                ErrorCode::InvalidArgument,
                "the Proton account path has no directory",
            )
            .detail(self.path.display().to_string())
        })?;
        std::fs::create_dir_all(parent).map_err(|error| {
            PublicError::new(
                ErrorCode::IoError,
                "cannot create the Proton account directory",
            )
            .detail(format!("{}: {error}", parent.display()))
        })?;
        fs_private::set_private_dir(parent, "the Proton account directory")?;
        let body = serde_json::to_string_pretty(account).map_err(|error| {
            PublicError::new(ErrorCode::Internal, "cannot serialise the Proton account")
                .detail(error.to_string())
        })?;
        let temporary = self
            .path
            .with_extension(format!("tmp.{}", std::process::id()));
        fs_private::write_private(&temporary, body.as_bytes(), "the Proton account file")?;
        match std::fs::rename(&temporary, &self.path) {
            Ok(()) => Ok(()),
            Err(error) => {
                let _ = std::fs::remove_file(&temporary);
                Err(
                    PublicError::new(ErrorCode::IoError, "cannot write the Proton account file")
                        .detail(format!("{}: {error}", self.path.display())),
                )
            }
        }
    }

    /// Remove the account, reporting whether there was one.
    ///
    /// # Errors
    ///
    /// [`ErrorCode::IoError`] when the file exists and cannot be removed.
    pub fn remove(&self) -> Result<bool, PublicError> {
        match std::fs::remove_file(&self.path) {
            Ok(()) => Ok(true),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(false),
            Err(error) => Err(PublicError::new(
                ErrorCode::IoError,
                "cannot remove the Proton account file",
            )
            .detail(format!("{}: {error}", self.path.display()))),
        }
    }
}

/// Standard base64, the encoding every field of the account file uses.
#[must_use]
pub fn encode(bytes: &[u8]) -> String {
    base64::engine::general_purpose::STANDARD.encode(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn account() -> ProtonAccountFile {
        ProtonAccountFile {
            seed: encode(&[7u8; 32]),
            access_token: SecretString::new("token"),
            refresh_token: SecretString::new("refresh"),
            uid: "uid".into(),
            user_id: "user".into(),
            certificate: "PEM".into(),
            serial: "serial".into(),
            mode: "persistent".into(),
            expires_at: Some(1_800_000_000),
            refresh_at: Some(1_790_000_000),
            device_name: "nekotui-test".into(),
            plan: "free".into(),
            max_connect: 2,
            data_limit: None,
            created_at_ms: 1,
        }
    }

    #[test]
    fn the_debug_prints_no_secret() {
        let text = format!("{:?}", account());
        assert!(!text.contains("\"token\""), "{text}");
        assert!(!text.contains("\"refresh\""), "{text}");
        assert!(!text.contains(&encode(&[7u8; 32])), "{text}");
        assert!(text.contains("max_connect: 2"), "{text}");
    }

    #[test]
    fn a_certificate_is_reissued_at_the_apis_refresh_time() {
        let mut account = account();
        assert!(!account.needs_certificate(1_700_000_000));
        assert!(account.needs_certificate(1_790_000_000));
        account.refresh_at = None;
        assert!(!account.needs_certificate(1_700_000_000));
        assert!(account.needs_certificate(1_800_000_000));
        account.certificate.clear();
        assert!(account.needs_certificate(0));
    }

    #[test]
    fn the_account_round_trips_through_a_private_file() {
        let dir =
            std::env::temp_dir().join(format!("nekotui-proton-account-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let store = ProtonAccountStore::new(dir.join("account.json"));
        let account = account();
        store.store(&account).expect("store");
        let back = store.load().expect("load");
        assert_eq!(back.seed, account.seed);
        assert_eq!(back.max_connect, 2);
        assert!(store.remove().expect("remove"));
        assert!(!store.exists());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
