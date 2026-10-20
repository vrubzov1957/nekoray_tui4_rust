//! Where a profile's secrets live on disk: one `0600` file per catalogue row.
//!
//! # Why a file per profile, and not one per subsystem
//!
//! The legacy model had exactly one account file, because the subsystem registered exactly one
//! device (`ADR-0078` decision 1). The catalogue breaks that: two profiles are two registrations, and
//! a WireGuard one and a MASQUE one do not even share a key type. Keeping them in one file would mean
//! either overwriting the other's secrets or inventing a merge format for two unrelated shapes
//! (supplement C6/D4). A file named after the row's id is the whole of the mapping: the row is the
//! index, the file is the body, and neither is a secret (rule §22.11 — the secret is the file's
//! *contents*, and only there).
//!
//! # What this module is not
//!
//! It does not touch the database, and it must not learn how to: rule §22.14 draws the boundary
//! between the sidecar half of WARP and the catalogue, and this module is on the sidecar side. The
//! `warp_profiles` table carries the non-secret mirror of a profile — the draft the store layer
//! writes — and this store carries the half that must never be in it. The two are written by one
//! caller in one order, row first then file, so a crash between them leaves a row without a body,
//! which reads as an unusable profile rather than as a secret with no name.
//!
//! That paragraph used to spell the store crate's name to link the draft type, which made the static
//! verifier fail this rule — a guard that reads *text* cannot tell a `use` from a doc link, and the
//! cheap fix for a false positive is to weaken the guard, which is exactly the wrong trade. The name
//! is spelled out in prose instead, and the boundary stays as strict as it was written.
//!
//! # Atomicity and mode
//!
//! The same mechanics as [`super::account::AccountStore`], and deliberately the same helpers: a
//! temporary file **in the same directory** (so the rename is inside one filesystem), mode set through
//! the open options rather than a follow-up `chmod`, and the parent made owner-only. The failure modes
//! this avoids are the same ones, and having two spellings of them would be two chances to get one
//! wrong.

use std::path::{Path, PathBuf};

use neko_domain::{ErrorCode, PublicError};

use super::profile::WarpSecrets;
use neko_platform::fs_private;

/// The secrets files of the WARP catalogue, rooted at `<data_dir>/warp/profiles`.
#[derive(Debug, Clone)]
pub struct ProfileStore {
    dir: PathBuf,
}

impl ProfileStore {
    /// The store rooted at `dir`, which is expected to be
    /// [`neko_platform::AppPaths::warp_profiles_dir`].
    #[must_use]
    pub fn new(dir: impl Into<PathBuf>) -> Self {
        Self { dir: dir.into() }
    }

    /// The directory this store owns.
    #[must_use]
    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// The file one profile's secrets live in.
    #[must_use]
    pub fn path(&self, id: &str) -> PathBuf {
        self.dir.join(format!("{id}.json"))
    }

    /// Whether a profile has a secrets file, **without** reading it.
    #[must_use]
    pub fn exists(&self, id: &str) -> bool {
        self.path(id).is_file()
    }

    /// Read one profile's secrets.
    ///
    /// # Errors
    ///
    /// [`ErrorCode::NotFound`] when the id has no file — the ordinary answer for a row whose body a
    /// crash lost, not a failure to report. [`ErrorCode::IoError`] when the file cannot be read and
    /// [`ErrorCode::ParseFailed`] when it does not parse. The file is left exactly as it is in both
    /// latter cases: a corrupt profile body is more likely to be recoverable by hand than by
    /// overwriting it.
    pub fn load(&self, id: &str) -> Result<WarpSecrets, PublicError> {
        let path = self.path(id);
        let text = match std::fs::read_to_string(&path) {
            Ok(text) => text,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                return Err(PublicError::new(
                    ErrorCode::NotFound,
                    "no secrets file for this WARP profile",
                )
                .detail(path.display().to_string()));
            }
            Err(error) => {
                return Err(PublicError::new(
                    ErrorCode::IoError,
                    "cannot read the WARP profile's secrets",
                )
                .detail(format!("{}: {error}", path.display())));
            }
        };
        serde_json::from_str(&text).map_err(|error| {
            PublicError::new(
                ErrorCode::ParseFailed,
                "the WARP profile's secrets are not readable",
            )
            .detail(format!(
                "{}: {error}; remove the profile and add it again",
                path.display()
            ))
        })
    }

    /// Write one profile's secrets, atomically, mode `0600`, creating the directory at `0700`.
    ///
    /// # Errors
    ///
    /// [`ErrorCode::IoError`] with the failing path, for the same reason [`AccountStore::store`] is:
    /// the message names the directory that has to exist, not the file the user cannot see.
    pub fn store(&self, id: &str, secrets: &WarpSecrets) -> Result<(), PublicError> {
        std::fs::create_dir_all(&self.dir).map_err(|error| {
            PublicError::new(
                ErrorCode::IoError,
                "cannot create the WARP profiles directory",
            )
            .detail(format!("{}: {error}", self.dir.display()))
        })?;
        fs_private::set_private_dir(&self.dir, "the WARP profiles directory")?;
        let body = serde_json::to_string_pretty(secrets).map_err(|error| {
            PublicError::new(
                ErrorCode::Internal,
                "cannot serialise the WARP profile's secrets",
            )
            .detail(error.to_string())
        })?;
        // A per-run temporary name, so two writers of different profiles cannot collide and a killed
        // writer leaves a file whose name says whose it was.
        let path = self.path(id);
        let temporary = path.with_extension(format!(
            "tmp.{}.{}",
            std::process::id(),
            id.replace(|c: char| !c.is_ascii_alphanumeric(), "_")
        ));
        fs_private::write_private(&temporary, body.as_bytes(), "the WARP profile's secrets")?;
        match std::fs::rename(&temporary, &path) {
            Ok(()) => Ok(()),
            Err(error) => {
                let _ = std::fs::remove_file(&temporary);
                Err(PublicError::new(
                    ErrorCode::IoError,
                    "cannot write the WARP profile's secrets",
                )
                .detail(format!("{}: {error}", path.display())))
            }
        }
    }

    /// Remove one profile's secrets, reporting whether there was a file.
    ///
    /// # Errors
    ///
    /// [`ErrorCode::IoError`] when the file exists and cannot be removed, so a caller never reports
    /// `remove` for a secret that is still on disk.
    pub fn remove(&self, id: &str) -> Result<bool, PublicError> {
        match std::fs::remove_file(self.path(id)) {
            Ok(()) => Ok(true),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(false),
            Err(error) => Err(PublicError::new(
                ErrorCode::IoError,
                "cannot remove the WARP profile's secrets",
            )
            .detail(format!("{}: {error}", self.path(id).display()))),
        }
    }

    /// The ids that have a secrets file, sorted. The ids, never a secret.
    ///
    /// A sweep, not an authority: the catalogue is `warp_profiles`, and this is what lets a caller ask
    /// "which secrets files no longer have a row" without reading any of them.
    #[must_use]
    pub fn ids(&self) -> Vec<String> {
        let Ok(entries) = std::fs::read_dir(&self.dir) else {
            return Vec::new();
        };
        let mut ids: Vec<String> = entries
            .flatten()
            .filter_map(|entry| {
                let name = entry.file_name().to_string_lossy().into_owned();
                let id = name
                    .strip_suffix(".json")
                    .filter(|_| !name.contains(".tmp."))?
                    .to_owned();
                Some(id)
            })
            .collect();
        ids.sort_unstable();
        ids
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::warp::decoy::WarpDecoy;
    use crate::warp::profile::WireGuardMaterial;
    use crate::warp::wgconf::WARP_PEER_PUBLIC_KEY;
    use neko_domain::{SecretString, WgAccount};

    fn secrets() -> WarpSecrets {
        WarpSecrets::WireGuard(WireGuardMaterial {
            account: WgAccount {
                private_key: SecretString::new("cHJpdmF0ZS1rZXk="),
                address_v4: "172.16.0.2".to_owned(),
                address_v6: String::new(),
                peer_public_key: WARP_PEER_PUBLIC_KEY.to_owned(),
                mtu: 1280,
                reserved: Some(vec![1, 2, 3]),
                pre_shared_key: None,
                keepalive: None,
                device_id: "dev-1".to_owned(),
                access_token: SecretString::new("token"),
                endpoint_ports: vec![2408],
                created_at_ms: 1,
            },
            decoy: WarpDecoy::none(),
            endpoint: "162.159.195.1".to_owned(),
        })
    }

    fn scratch(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "neko-warp-profiles-{tag}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("clock")
                .as_nanos()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    #[test]
    fn a_profile_survives_a_write_and_a_read() {
        let dir = scratch("round-trip");
        let store = ProfileStore::new(&dir);
        let id = "01J0PROFILE";
        assert!(!store.exists(id));
        store.store(id, &secrets()).expect("store");
        assert!(store.exists(id));
        let back = store.load(id).expect("load");
        assert_eq!(back, secrets());
        assert_eq!(store.ids(), vec![id.to_owned()]);
        assert!(store.remove(id).expect("remove"));
        assert!(!store.remove(id).expect("remove again"), "idempotent");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_missing_profile_is_not_found_rather_than_a_failure() {
        let dir = scratch("missing");
        let store = ProfileStore::new(&dir);
        let error = store.load("nope").expect_err("no file");
        assert_eq!(error.code, ErrorCode::NotFound);
    }

    #[cfg(unix)]
    #[test]
    fn the_secrets_file_is_owner_only() {
        use std::os::unix::fs::PermissionsExt as _;
        let dir = scratch("mode");
        let store = ProfileStore::new(&dir);
        store.store("id", &secrets()).expect("store");
        let mode = std::fs::metadata(store.path("id"))
            .expect("metadata")
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(mode, 0o600, "a secrets file readable by others is a leak");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_sweep_lists_only_profile_ids() {
        let dir = scratch("sweep");
        let store = ProfileStore::new(&dir);
        store.store("alpha", &secrets()).expect("alpha");
        store.store("beta", &secrets()).expect("beta");
        // A leftover temporary from a killed writer is not a profile.
        std::fs::write(store.dir().join("gamma.json.tmp.123.dead"), b"{}").expect("temp");
        assert_eq!(store.ids(), vec!["alpha".to_owned(), "beta".to_owned()]);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
