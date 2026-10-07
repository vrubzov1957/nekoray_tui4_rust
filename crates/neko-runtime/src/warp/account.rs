//! The WARP account file: the one place a WARP secret is ever stored (handbook W4, §8.3, §13.4,
//! rules §22.11–§22.12; `ADR-0078` decisions 1, 5, 7).
//!
//! # The file is usque's, not ours
//!
//! [`WarpAccount`] exists here so that this product can *write* the file; `usque socks -c` is the
//! reader. The field names, their order of meaning and — crucially — their encodings are therefore
//! `usque`'s wire format, measured from the pinned v4.2.1 source (`config/config.go`), and not a
//! model of it. Two consequences are load-bearing:
//!
//! * The private key is **SEC1** DER in standard base64, because that is what
//!   `x509.MarshalECPrivateKey` produces. A PKCS#8 encoding of the same scalar parses as a different
//!   object and yields a tunnel that never comes up.
//! * There is **no `license` field**, because upstream does not write one. A WARP+ key arrives as the
//!   `--jwt` argument of a single request, is never persisted by the client, and the handbook keeps it
//!   out of the UI; persisting it here would invent a storage location for a secret nothing reads.
//!
//! # Where it is, and what backs it up
//!
//! Under [`neko_platform::AppPaths::warp_data_dir`], mode `0600`, written atomically. It is **not** in
//! `SQLite`, **not** in a backup and **not** in an export — which is why
//! [`WarpPhase::Absent`](neko_domain::WarpPhase::Absent) is derived from the file's existence and never
//! from a stored flag. A machine restored from a backup has a `registered_at` row and no account, and
//! saying "registered" there would be a lie the user discovers when nothing connects.
//!
//! # Why `Debug` is written by hand
//!
//! [`SecretString`] redacts its own contents, so a derived `Debug` would technically be safe — until
//! someone adds a field to this struct and the derived impl starts printing it. Writing the impl out
//! means the safe shape has to be maintained deliberately, and a new field cannot leak by being added
//! to a `#[derive]`. The two secrets print as [`REDACTED_ACCOUNT_FIELD`] and the eight non-secret
//! fields print under their names, so a reader can still tell *which* account is loaded.

use base64::Engine as _;
use neko_domain::{ErrorCode, PublicError, SecretString};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// The HTTP/2 endpoint `usque` falls back to when `endpoint_h2_v4` is absent.
///
/// Read out of the pinned client's source (`config/endpoints.go`,
/// `DefaultEndpointH2V4 = "162.159.198.2"`), not from memory and not invented: the value is written
/// into a file the engine reads back, and a guessed address is a tunnel that connects to nothing while
/// reporting no error. `endpoint_h2_v6` is the empty string there, and an empty value makes
/// `usque --http2 --ipv6` fail loudly, which is the intended outcome on a host without `IPv6` to the tunnel.
pub const DEFAULT_ENDPOINT_H2_V4: &str = "162.159.198.2";
/// See [`DEFAULT_ENDPOINT_H2_V4`]; upstream's `DefaultEndpointH2V6`.
pub const DEFAULT_ENDPOINT_H2_V6: &str = "";

/// What a removed secret prints as, in this module's own output.
const REDACTED_ACCOUNT_FIELD: &str = "<redacted>";

/// A registered Cloudflare WARP device.
///
/// Ten fields, matching `config.Config` in `usque` v4.2.1 exactly (`ADR-0078` decision 1). Two of
/// them are secrets and are wrapped in [`SecretString`]; the other eight are what a diagnostic may
/// show.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WarpAccount {
    /// `private_key` — the MASQUE signing key, SEC1 DER in standard base64. A secret.
    #[serde(rename = "private_key")]
    pub private_key: SecretString,
    /// `id` — the device identifier. Not a secret: it is a name the API and `doctor` both display.
    #[serde(rename = "id")]
    pub device_id: String,
    /// `access_token` — the device token. A secret.
    #[serde(rename = "access_token")]
    pub access_token: SecretString,
    /// `endpoint_pub_key` — the PEM the endpoint is pinned against. Public by definition.
    #[serde(rename = "endpoint_pub_key")]
    pub endpoint_pub_key: String,
    /// `endpoint_v4` — the address used for the HTTP/3 (QUIC) transport.
    #[serde(rename = "endpoint_v4")]
    pub endpoint_v4: String,
    /// `endpoint_v6` — the `IPv6` counterpart of `endpoint_v4`; empty on a host that cannot use it.
    #[serde(rename = "endpoint_v6")]
    pub endpoint_v6: String,
    /// `endpoint_h2_v4` — the address used for the HTTP/2 (TCP) transport.
    #[serde(rename = "endpoint_h2_v4")]
    pub endpoint_h2_v4: String,
    /// `endpoint_h2_v6` — the `IPv6` counterpart of `endpoint_h2_v4`.
    #[serde(rename = "endpoint_h2_v6")]
    pub endpoint_h2_v6: String,
    /// `ipv4` — the address assigned to this device inside the tunnel.
    #[serde(rename = "ipv4")]
    pub ipv4: String,
    /// `ipv6` — the `IPv6` address assigned inside the tunnel.
    #[serde(rename = "ipv6")]
    pub ipv6: String,
    /// When this product wrote the file, in Unix milliseconds.
    ///
    /// Not part of usque's file: Go's decoder ignores unknown fields, and `private_key` etc. are what
    /// it reads. The field earns its place because the *product* has to answer "when was this
    /// registered" without a database round trip and without inferring it from a file's mtime, which a
    /// restore rewrites.
    #[serde(default)]
    pub created_at_ms: i64,
}

impl std::fmt::Debug for WarpAccount {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("WarpAccount")
            .field("device_id", &self.device_id)
            .field("access_token", &REDACTED_ACCOUNT_FIELD)
            .field("private_key", &REDACTED_ACCOUNT_FIELD)
            .field("endpoint_pub_key", &self.endpoint_pub_key)
            .field("endpoint_v4", &self.endpoint_v4)
            .field("endpoint_v6", &self.endpoint_v6)
            .field("endpoint_h2_v4", &self.endpoint_h2_v4)
            .field("endpoint_h2_v6", &self.endpoint_h2_v6)
            .field("ipv4", &self.ipv4)
            .field("ipv6", &self.ipv6)
            .field("created_at_ms", &self.created_at_ms)
            .finish()
    }
}

impl std::fmt::Display for WarpAccount {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // `Display` is what a `{}` in a log statement reaches for, so it is the second half of the same
        // guarantee: a summary, never a value.
        write!(f, "warp device {} ({})", self.device_id, self.ipv4)
    }
}

impl WarpAccount {
    /// Whether this account is usable: the identifiers the engine needs are present and the endpoint
    /// it will dial is an address.
    ///
    /// A separate method rather than a check inside `load`, because the two callers want different
    /// things from a bad file. `load` **refuses** to return an account it cannot vouch for — a
    /// half-written file must not become `Idle` — while `doctor` wants to *report* it as corrupt
    /// without the refusal erasing the file, per handbook §11.3.
    #[must_use]
    pub fn is_usable(&self) -> bool {
        !self.device_id.trim().is_empty()
            && !self.access_token.expose().is_empty()
            && !self.private_key.expose().is_empty()
            && !self.endpoint_pub_key.trim().is_empty()
            && self.endpoint_v4.parse::<std::net::IpAddr>().is_ok()
            && self.endpoint_h2_v4.parse::<std::net::IpAddr>().is_ok()
    }

    /// Why the account is unusable, in a sentence, or `None` when it is fine.
    ///
    /// Reported one problem at a time and in the order the engine would hit them, so the message is
    /// about the first thing that is actually wrong rather than a list.
    #[must_use]
    pub fn unusable_because(&self) -> Option<&'static str> {
        if self.device_id.trim().is_empty() {
            return Some("the account has no device id");
        }
        if self.access_token.expose().is_empty() {
            return Some("the account has no access token");
        }
        if self.private_key.expose().is_empty() {
            return Some("the account has no private key");
        }
        if self.endpoint_pub_key.trim().is_empty() {
            return Some("the account has no endpoint public key");
        }
        if self.endpoint_v4.parse::<std::net::IpAddr>().is_err() {
            return Some("the account's endpoint_v4 is not an IP address");
        }
        if self.endpoint_h2_v4.parse::<std::net::IpAddr>().is_err() {
            return Some("the account's endpoint_h2_v4 is not an IP address");
        }
        None
    }
}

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
    pub fn load(&self) -> Result<WarpAccount, PublicError> {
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
        let account: WarpAccount = serde_json::from_str(&text).map_err(|error| {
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
    pub fn store(&self, account: &WarpAccount) -> Result<(), PublicError> {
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
        set_private_dir(parent)?;
        let body = serde_json::to_string_pretty(account).map_err(|error| {
            PublicError::new(ErrorCode::Internal, "cannot serialise the WARP account")
                .detail(error.to_string())
        })?;
        let temporary = self
            .path
            .with_extension(format!("tmp.{}", std::process::id()));
        write_private(&temporary, body.as_bytes())?;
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

/// Write `body` to `path` with mode `0600`, creating the file if needed.
///
/// The mode is set through the open options rather than by a follow-up `set_permissions`, because the
/// window between "created" and "chmod" is a window in which the file exists at the process umask —
/// which is `0644` on most systems, and readable by every account on the machine for as long as it
/// takes.
pub(super) fn write_private(path: &Path, body: &[u8]) -> Result<(), PublicError> {
    use std::io::Write as _;
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        options.mode(0o600);
    }
    let mut file = options.open(path).map_err(|error| {
        PublicError::new(ErrorCode::IoError, "cannot write the WARP account file")
            .detail(format!("{}: {error}", path.display()))
    })?;
    file.write_all(body).map_err(|error| {
        PublicError::new(ErrorCode::IoError, "cannot write the WARP account file")
            .detail(format!("{}: {error}", path.display()))
    })?;
    file.sync_all().map_err(|error| {
        PublicError::new(ErrorCode::IoError, "cannot flush the WARP account file")
            .detail(format!("{}: {error}", path.display()))
    })
}

/// Make `dir` owner-only on unix, and a no-op elsewhere.
///
/// Windows has no `0700`, and the handbook says so rather than pretending: `std::fs::Permissions` on
/// Windows carries only a read-only bit, so the file lands in the user profile with the profile's own
/// ACL and `doctor` reports that sentence instead of `0600` (§13.4).
///
/// `pub(super)` because the sidecar's runtime directory needs the same treatment: `config.json`,
/// `run.pid` and `usque.log` live beside it and all three hold or describe a secret.
pub(super) fn set_private_dir(dir: &Path) -> Result<(), PublicError> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700)).map_err(|error| {
            PublicError::new(
                ErrorCode::IoError,
                "cannot restrict the WARP account directory",
            )
            .detail(format!("{}: {error}", dir.display()))
        })?;
    }
    #[cfg(not(unix))]
    let _ = dir;
    Ok(())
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
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn sample() -> WarpAccount {
        WarpAccount {
            private_key: SecretString::new("c2VjMS1kZXItaWFsLWJ5dGVz"),
            device_id: "8f3d0b12-0000-4000-8000-000000000001".to_owned(),
            access_token: SecretString::new("dG9rZW4tdmFsdWUtdGhhdC1pcy1zZWNyZXQ"),
            endpoint_pub_key:
                "-----BEGIN PUBLIC KEY-----\nMIIBIjANBg...\n-----END PUBLIC KEY-----\n".to_owned(),
            endpoint_v4: "162.159.192.1".to_owned(),
            endpoint_v6: String::new(),
            endpoint_h2_v4: DEFAULT_ENDPOINT_H2_V4.to_owned(),
            endpoint_h2_v6: DEFAULT_ENDPOINT_H2_V6.to_owned(),
            ipv4: "172.16.0.2".to_owned(),
            ipv6: "2606:4700:110:8a1b:c0f8:1c2d:3e4f:5a6b".to_owned(),
            created_at_ms: 1_700_000_000_000,
        }
    }

    /// A temporary directory that removes itself, so the mode assertions below test the file and not
    /// somebody's umask.
    fn scratch(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "nekotui-warp-account-{tag}-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("scratch directory");
        dir
    }

    #[test]
    fn the_file_is_written_with_usques_field_names_and_nothing_else() {
        // A field this product invents is a field the engine's decoder has to survive, and one it
        // recognises as a secret is a secret in a file we did not mean to write. So the JSON keys are
        // asserted exactly rather than spot-checked.
        let json = serde_json::to_value(sample()).expect("serialize");
        let mut keys: Vec<&str> = json
            .as_object()
            .expect("object")
            .keys()
            .map(String::as_str)
            .collect();
        keys.sort_unstable();
        assert_eq!(
            keys,
            [
                "access_token",
                "created_at_ms",
                "endpoint_h2_v4",
                "endpoint_h2_v6",
                "endpoint_pub_key",
                "endpoint_v4",
                "endpoint_v6",
                "id",
                "ipv4",
                "ipv6",
                "private_key",
            ]
        );
        // The three names usque itself spells, and the two it must NOT find.
        assert!(json.get("id").is_some());
        assert!(
            json.get("token").is_none(),
            "the device token field is `access_token`"
        );
        assert!(
            json.get("license").is_none(),
            "upstream persists no licence (`ADR-0078`)"
        );
    }

    #[test]
    fn a_written_account_reads_back_identically() {
        let dir = scratch("round-trip");
        let store = AccountStore::new(dir.join("warp").join("account.json"));
        let account = sample();
        store.store(&account).expect("store");
        assert_eq!(store.load().expect("load"), account);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_account_file_is_owner_only_on_unix() {
        let dir = scratch("mode");
        let path = dir.join("warp").join("account.json");
        let store = AccountStore::new(&path);
        store.store(&sample()).expect("store");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let mode = std::fs::metadata(&path)
                .expect("metadata")
                .permissions()
                .mode()
                & 0o777;
            assert_eq!(mode, 0o600, "the file holds a device token");
            let dir_mode = std::fs::metadata(path.parent().expect("parent"))
                .expect("metadata")
                .permissions()
                .mode()
                & 0o777;
            assert_eq!(dir_mode, 0o700, "the directory is owner-only too");
        }
        #[cfg(not(unix))]
        {
            // Windows expresses none of this; handbook §13.4 requires `doctor` to say so out loud
            // rather than claim `0600`. The assertion here is that the file was still written.
            assert!(path.is_file());
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_re_store_leaves_no_temporary_file_behind() {
        let dir = scratch("atomic");
        let path = dir.join("warp").join("account.json");
        let store = AccountStore::new(&path);
        store.store(&sample()).expect("store");
        store.store(&sample()).expect("store again");
        let leftovers: Vec<String> = std::fs::read_dir(path.parent().expect("parent"))
            .expect("read dir")
            .filter_map(std::result::Result::ok)
            .map(|entry| entry.file_name().to_string_lossy().into_owned())
            .filter(|name| name != "account.json")
            .collect();
        assert!(
            leftovers.is_empty(),
            "the temporary file outlived the rename: {leftovers:?}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn neither_debug_nor_display_can_print_a_secret() {
        // The test handbook §22.12 and §15.2 both call mandatory: a `Debug` that could print a token is
        // one `tracing::debug!("{account:?}")` away from a support bundle containing it.
        let account = sample();
        for rendered in [format!("{account:?}"), format!("{account:#?}")] {
            for secret in [account.private_key.expose(), account.access_token.expose()] {
                assert!(
                    !rendered.contains(secret),
                    "{secret} survived formatting:\n{rendered}"
                );
            }
            // Both secrets are named and blanked, so a reader can tell the account loaded rather than
            // seeing two suspiciously absent fields.
            assert!(rendered.contains(REDACTED_ACCOUNT_FIELD));
            // The non-secret half is still there, because a redactor that prints nothing is useless in
            // a diagnostic: knowing *which* device is loaded is the point.
            assert!(rendered.contains(&account.device_id));
            assert!(rendered.contains(&account.ipv4));
        }
        // `Display` is a one-line summary, so it names neither the secrets nor their placeholders — it
        // is what a bare `{}` in a log statement reaches for.
        assert_eq!(
            format!("{account}"),
            format!("warp device {} ({})", account.device_id, account.ipv4)
        );
        for secret in [account.private_key.expose(), account.access_token.expose()] {
            assert!(!format!("{account}").contains(secret));
        }
    }

    #[test]
    fn a_corrupt_file_is_reported_and_left_alone() {
        let dir = scratch("corrupt");
        let path = dir.join("warp").join("account.json");
        std::fs::create_dir_all(path.parent().expect("parent")).expect("dir");
        std::fs::write(&path, b"{ this is not json").expect("write");
        let store = AccountStore::new(&path);

        let error = store.load().expect_err("a corrupt file must not load");
        assert_eq!(error.code, ErrorCode::ParseFailed);
        assert!(
            std::fs::read_to_string(&path)
                .expect("read back")
                .contains("not json"),
            "the only copy of a real registration must survive a failed read"
        );

        // A file that parses but describes nothing is equally unusable, and is named field by field.
        std::fs::write(&path, br#"{"id":"","access_token":"","private_key":""}"#).expect("write");
        let error = store.load().expect_err("an empty account must not load");
        assert_eq!(error.code, ErrorCode::ParseFailed);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_missing_file_is_not_registered_rather_than_broken() {
        let dir = scratch("missing");
        let store = AccountStore::new(dir.join("warp").join("account.json"));
        assert!(!store.exists());
        let error = store.load().expect_err("nothing to load");
        assert_eq!(error.code, ErrorCode::NotFound);
        assert!(
            !store.remove().expect("remove"),
            "there was nothing to remove"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn each_missing_requirement_is_named_on_its_own() {
        // `doctor` reports the first thing wrong, so the reasons have to be distinguishable — one
        // "the account is invalid" for six different repairs would send the user looking in the wrong
        // place every time.
        /// One requirement a usable account has, and the mutation that removes it.
        type Broken = (&'static str, fn(&mut WarpAccount), &'static str);

        let cases: [Broken; 6] = [
            (
                "device id",
                |a| a.device_id.clear(),
                "the account has no device id",
            ),
            (
                "access token",
                |a| a.access_token = SecretString::new(""),
                "the account has no access token",
            ),
            (
                "private key",
                |a| a.private_key = SecretString::new(""),
                "the account has no private key",
            ),
            (
                "endpoint key",
                |a| a.endpoint_pub_key.clear(),
                "the account has no endpoint public key",
            ),
            (
                "endpoint_v4",
                |a| a.endpoint_v4 = "not-an-address".to_owned(),
                "the account's endpoint_v4 is not an IP address",
            ),
            (
                "endpoint_h2_v4",
                |a| a.endpoint_h2_v4 = String::new(),
                "the account's endpoint_h2_v4 is not an IP address",
            ),
        ];
        for (label, break_it, expected) in cases {
            let mut account = sample();
            assert!(
                account.is_usable(),
                "{label}: the sample itself must be usable"
            );
            break_it(&mut account);
            assert!(
                !account.is_usable(),
                "{label}: a broken account must not be usable"
            );
            assert_eq!(
                account.unusable_because(),
                Some(expected),
                "{label}: the reason must name the field to fix"
            );
        }
    }

    #[test]
    fn the_http2_endpoint_default_is_the_clients_own_value() {
        // Asserted as a literal so a change here is a deliberate one: this string is written into a
        // file `usque` reads back, and a wrong address is a tunnel that connects to nothing without
        // saying so.
        assert_eq!(DEFAULT_ENDPOINT_H2_V4, "162.159.198.2");
        assert_eq!(DEFAULT_ENDPOINT_H2_V6, "");
        assert!(
            DEFAULT_ENDPOINT_H2_V4.parse::<std::net::IpAddr>().is_ok(),
            "the fallback endpoint must be an address"
        );
    }

    #[test]
    fn base64_round_trips_and_names_its_own_failure() {
        let encoded = base64_encode(b"\x00\x01\x02hello");
        assert_eq!(encoded, "AAECaGVsbG8=");
        assert_eq!(
            base64_decode(&encoded).expect("decode"),
            b"\x00\x01\x02hello"
        );
        let error = base64_decode("not base64 at all!!").expect_err("garbage");
        assert_eq!(error.code, ErrorCode::ParseFailed);
    }
}
