//! Content-addressed storage for the hostlists, ipsets and fake-payload templates a zapret
//! strategy references (handbook §14.3, §23).
//!
//! A strategy never carries asset bytes. It carries an [`AssetRef`], whose `sha256` addresses the
//! bytes at `<catalog_dir>/assets/<hex(sha256)>`. The asset's original file name is display and
//! argv/TOML metadata only: it is **never** used to build a filesystem path, because it arrives
//! from an untrusted `.bat` file or `zapret://` link and a name such as `../../etc/passwd` must not
//! be able to escape the catalog (handbook §23, "Asset materialization"). [`is_safe_name`] is the
//! single place that rule is enforced; every resolver below funnels through it.
//!
//! # Deviation from the handbook signature
//!
//! §14.3 sketches `materialize` as returning `AssetRef` directly. It is declared here as
//! `Result<AssetRef, PublicError>`: the function writes to the filesystem, and this workspace
//! forbids both panicking and silently swallowing an I/O failure, so the only honest signature is
//! a fallible one. The behaviour §14.3 specifies — content addressing, idempotent re-materialize —
//! is unchanged.

use neko_domain::{AssetKind, AssetRef, ErrorCode, PublicError};
use sha2::{Digest, Sha256};
use std::{
    collections::HashMap,
    fs::{self, File},
    io::{BufReader, Read, Write},
    path::{Path, PathBuf},
};

/// Largest asset the store will accept or hash, in bytes.
///
/// The pinned Flowseal payload blobs are 100 B – 1.4 `KiB` and its list files are under 2 `KiB`, so this
/// bound is three orders of magnitude above anything the golden sources produce. It exists to stop
/// a hostile `zapret://` link or a mis-pointed folder import from turning into an out-of-memory
/// read (handbook §23).
pub const MAX_ASSET_BYTES: usize = 64 * 1024 * 1024;

/// Directory, relative to the catalog root, that materialized assets live in.
const ASSETS_DIR: &str = "assets";

/// `true` when `name` is a plain file name that cannot escape a directory when joined onto one.
///
/// The rule itself lives in `neko_domain::zapret` beside [`AssetRef`], because two crates apply it —
/// this one when staging an asset into the catalog, `neko-runtime` when materialising one for the
/// engine to open — and a second copy would be free to drift from the first. It is re-exported here
/// so that every resolver in this module keeps funnelling through one name, and so that callers of
/// this module do not have to know where it moved.
pub use neko_domain::zapret::is_safe_asset_name as is_safe_name;

/// SHA-256 of `bytes`.
#[must_use]
pub fn digest(bytes: &[u8]) -> [u8; 32] {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    hasher.finalize().into()
}

/// Filesystem location of `asset` inside `catalog_dir`.
///
/// Derived from the digest alone, so it is a pure function of trusted data. The digest spelling
/// comes from [`AssetRef::store_file_name`] rather than being formatted here, so this path and
/// `neko-platform`'s `AppPaths::zapret_asset_path` cannot disagree about the file name.
#[must_use]
pub fn asset_path(catalog_dir: &Path, asset: &AssetRef) -> PathBuf {
    catalog_dir.join(ASSETS_DIR).join(asset.store_file_name())
}

/// Build the [`AssetRef`] for `bytes`, without touching the filesystem.
///
/// # Errors
///
/// Returns [`ErrorCode::InvalidArgument`] when `name` is not a safe file name, and
/// [`ErrorCode::InvalidArgument`] when `bytes` exceeds [`MAX_ASSET_BYTES`].
pub fn describe(bytes: &[u8], name: &str) -> Result<AssetRef, PublicError> {
    if !is_safe_name(name) {
        return Err(PublicError::new(
            ErrorCode::InvalidArgument,
            format!("asset name {name:?} is not a plain file name"),
        ));
    }
    if bytes.len() > MAX_ASSET_BYTES {
        return Err(PublicError::new(
            ErrorCode::InvalidArgument,
            format!(
                "asset {name:?} is {} bytes, above the {MAX_ASSET_BYTES} byte limit",
                bytes.len()
            ),
        ));
    }
    Ok(AssetRef {
        sha256: digest(bytes),
        name: name.to_owned(),
        size: size_of(bytes.len())?,
    })
}

/// Write `bytes` into the content-addressed store and return their reference.
///
/// Idempotent: when a file already sits at the digest's path and hashes correctly, nothing is
/// written. A file at that path whose content does **not** hash to the digest is treated as
/// corruption and replaced, because the path is defined by the digest.
///
/// # Errors
///
/// Returns [`ErrorCode::InvalidArgument`] for an unsafe `name` or an oversized `bytes`, and
/// [`ErrorCode::IoError`] when the store directory cannot be created or written.
pub fn materialize(catalog_dir: &Path, bytes: &[u8], name: &str) -> Result<AssetRef, PublicError> {
    let asset = describe(bytes, name)?;
    let target = asset_path(catalog_dir, &asset);
    if fs::metadata(&target).is_ok_and(|metadata| metadata.is_file())
        && hash_file(&target).is_ok_and(|found| found == asset.sha256)
    {
        return Ok(asset);
    }
    let parent = target
        .parent()
        .ok_or_else(|| PublicError::new(ErrorCode::Internal, "asset path has no parent"))?;
    fs::create_dir_all(parent).map_err(|error| io_error("create the asset directory", &error))?;
    // Write beside the target and rename, so a reader never observes a half-written asset.
    let staging = parent.join(format!(
        ".{}.{}.tmp",
        hex::encode(asset.sha256),
        std::process::id()
    ));
    let write_result = (|| -> std::io::Result<()> {
        let mut file = File::create(&staging)?;
        file.write_all(bytes)?;
        file.sync_all()
    })();
    if let Err(error) = write_result {
        let _ = fs::remove_file(&staging);
        return Err(io_error("write the asset", &error));
    }
    fs::rename(&staging, &target).map_err(|error| {
        let _ = fs::remove_file(&staging);
        io_error("publish the asset", &error)
    })?;
    Ok(asset)
}

/// Path to `asset` inside `catalog_dir`, or [`ErrorCode::ZapretAssetMissing`] when it is not there.
///
/// # Errors
///
/// Returns [`ErrorCode::ZapretAssetMissing`] when no regular file exists at the digest's path.
pub fn resolve(catalog_dir: &Path, asset: &AssetRef) -> Result<PathBuf, PublicError> {
    let path = asset_path(catalog_dir, asset);
    if fs::metadata(&path).is_ok_and(|metadata| metadata.is_file()) {
        Ok(path)
    } else {
        Err(missing(asset))
    }
}

/// Re-read `asset` from disk and confirm it still hashes to its own digest.
///
/// The compiler calls this immediately before every `Enable`, not only at import time: an asset
/// can be truncated, replaced or tampered with between the two (handbook §14.3).
///
/// # Errors
///
/// Returns [`ErrorCode::ZapretAssetMissing`] when the file is absent, when its length disagrees
/// with [`AssetRef::size`], or when its content hashes to a different digest. All three mean the
/// same thing for a content-addressed store: the bytes that were referenced are not on disk.
/// Returns [`ErrorCode::IoError`] when the file exists but cannot be read.
pub fn verify(catalog_dir: &Path, asset: &AssetRef) -> Result<(), PublicError> {
    let path = resolve(catalog_dir, asset)?;
    let metadata = fs::metadata(&path).map_err(|error| io_error("stat the asset", &error))?;
    if metadata.len() != asset.size {
        return Err(missing(asset).detail(format!(
            "size on disk is {} bytes, the reference says {}",
            metadata.len(),
            asset.size
        )));
    }
    let found = hash_file(&path)?;
    if found == asset.sha256 {
        Ok(())
    } else {
        Err(missing(asset).detail(format!(
            "digest on disk is {}, the reference says {}",
            hex::encode(found),
            hex::encode(asset.sha256)
        )))
    }
}

/// Supplies an [`AssetRef`] for a file name a `.bat` or `zapret://` payload refers to.
///
/// Kept as a trait so that conversion is testable without a filesystem, and so the `zapret://`
/// import path — where the bytes arrive out of band, in the companion `*.assets.json` — can reuse
/// the converter unchanged.
pub trait AssetResolver {
    /// Resolve `name` (a bare file name) as an asset of `kind`.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorCode::ZapretAssetMissing`] when the bytes are not available, or
    /// [`ErrorCode::InvalidArgument`] when `name` is not a safe file name.
    fn resolve_asset(&mut self, kind: AssetKind, name: &str) -> Result<AssetRef, PublicError>;

    /// The bytes of `name`, or an error that says why they are not available.
    ///
    /// [`resolve_asset`](Self::resolve_asset) hands back the *address* of the bytes; the pack builder
    /// needs the bytes themselves, because a pack carries them inline. The two calls are deliberately
    /// separate rather than one returning a pair: the runtime path only ever needs the address, and
    /// making it read the file would put an I/O in the middle of the compiler's pure contract.
    ///
    /// # Errors
    ///
    /// [`ErrorCode::ZapretAssetMissing`] when the bytes are not available, or
    /// [`ErrorCode::InvalidArgument`] when `name` is not a safe file name.
    fn read_asset(&mut self, name: &str) -> Result<Vec<u8>, PublicError>;
}

/// Resolver over an in-memory name → bytes table.
///
/// Used by the tests, by the `zapret://` import path (bytes come from the companion file), and by
/// folder import. Nothing is written to disk: [`describe`] already produces the complete
/// [`AssetRef`], and materialization is a separate, explicit step.
#[derive(Debug, Clone, Default)]
pub struct InMemoryAssets {
    table: HashMap<String, Vec<u8>>,
}

impl InMemoryAssets {
    /// Empty table.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Add `bytes` under `name`.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorCode::InvalidArgument`] when `name` is not a safe file name.
    pub fn insert(&mut self, name: &str, bytes: Vec<u8>) -> Result<(), PublicError> {
        if !is_safe_name(name) {
            return Err(PublicError::new(
                ErrorCode::InvalidArgument,
                format!("asset name {name:?} is not a plain file name"),
            ));
        }
        self.table.insert(name.to_owned(), bytes);
        Ok(())
    }

    /// Read every regular file in `dir` into the table, keyed by file name.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorCode::IoError`] when `dir` cannot be read, and
    /// [`ErrorCode::InvalidArgument`] when a file in it has a name that cannot be an asset name.
    pub fn from_directory(dir: &Path) -> Result<Self, PublicError> {
        let mut table = Self::new();
        let entries =
            fs::read_dir(dir).map_err(|error| io_error("read the asset directory", &error))?;
        for entry in entries {
            let entry = entry.map_err(|error| io_error("read an asset entry", &error))?;
            if !entry.file_type().is_ok_and(|kind| kind.is_file()) {
                continue;
            }
            let name = entry.file_name().to_string_lossy().into_owned();
            let bytes =
                fs::read(entry.path()).map_err(|error| io_error("read an asset file", &error))?;
            table.insert(&name, bytes)?;
        }
        Ok(table)
    }

    /// Number of assets in the table.
    #[must_use]
    pub fn len(&self) -> usize {
        self.table.len()
    }

    /// `true` when the table holds no assets.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.table.is_empty()
    }
}

impl AssetResolver for InMemoryAssets {
    fn resolve_asset(&mut self, _kind: AssetKind, name: &str) -> Result<AssetRef, PublicError> {
        let Some(bytes) = self.table.get(name) else {
            return Err(PublicError::new(
                ErrorCode::ZapretAssetMissing,
                format!("asset {name:?} is not available"),
            ));
        };
        describe(bytes, name)
    }

    fn read_asset(&mut self, name: &str) -> Result<Vec<u8>, PublicError> {
        self.table.get(name).cloned().ok_or_else(|| {
            PublicError::new(
                ErrorCode::ZapretAssetMissing,
                format!("asset {name:?} is not available"),
            )
        })
    }
}

/// Resolver over a directory search path that materializes what it finds into the catalog.
///
/// `search_dirs` are tried in order and the first match wins. The Flowseal release layout maps onto
/// this as `[<root>/lists, <root>/bin]`; `catalog_dir` is where the digest-named copies are written.
#[derive(Debug, Clone)]
pub struct CatalogAssets {
    catalog_dir: PathBuf,
    search_dirs: Vec<PathBuf>,
}

impl CatalogAssets {
    /// Build a resolver writing into `catalog_dir` and reading from `search_dirs`.
    #[must_use]
    pub fn new(catalog_dir: PathBuf, search_dirs: Vec<PathBuf>) -> Self {
        Self {
            catalog_dir,
            search_dirs,
        }
    }

    /// Where materialized assets are written.
    #[must_use]
    pub fn catalog_dir(&self) -> &Path {
        &self.catalog_dir
    }
}

impl AssetResolver for CatalogAssets {
    fn resolve_asset(&mut self, _kind: AssetKind, name: &str) -> Result<AssetRef, PublicError> {
        if !is_safe_name(name) {
            return Err(PublicError::new(
                ErrorCode::InvalidArgument,
                format!("asset name {name:?} is not a plain file name"),
            ));
        }
        for dir in &self.search_dirs {
            let candidate = dir.join(name);
            if fs::metadata(&candidate).is_ok_and(|metadata| metadata.is_file()) {
                let bytes = fs::read(&candidate)
                    .map_err(|error| io_error("read a source asset", &error))?;
                return materialize(&self.catalog_dir, &bytes, name);
            }
        }
        Err(PublicError::new(
            ErrorCode::ZapretAssetMissing,
            format!("asset {name:?} was not found in the configured search path"),
        ))
    }

    fn read_asset(&mut self, name: &str) -> Result<Vec<u8>, PublicError> {
        if !is_safe_name(name) {
            return Err(PublicError::new(
                ErrorCode::InvalidArgument,
                format!("asset name {name:?} is not a plain file name"),
            ));
        }
        for dir in &self.search_dirs {
            let candidate = dir.join(name);
            if fs::metadata(&candidate).is_ok_and(|metadata| metadata.is_file()) {
                return fs::read(&candidate)
                    .map_err(|error| io_error("read a source asset", &error));
            }
        }
        Err(PublicError::new(
            ErrorCode::ZapretAssetMissing,
            format!("asset {name:?} was not found in the configured search path"),
        ))
    }
}

/// [`ErrorCode::ZapretAssetMissing`] with a message that names the asset.
fn missing(asset: &AssetRef) -> PublicError {
    PublicError::new(
        ErrorCode::ZapretAssetMissing,
        format!(
            "asset {:?} ({}) is not materialised",
            asset.name,
            hex::encode(asset.sha256)
        ),
    )
}

fn io_error(action: &str, error: &std::io::Error) -> PublicError {
    PublicError::new(ErrorCode::IoError, format!("could not {action}: {error}"))
}

fn size_of(len: usize) -> Result<u64, PublicError> {
    u64::try_from(len)
        .map_err(|_| PublicError::new(ErrorCode::Internal, "asset length does not fit in u64"))
}

fn hash_file(path: &Path) -> Result<[u8; 32], PublicError> {
    let file = File::open(path).map_err(|error| io_error("open the asset", &error))?;
    let mut reader = BufReader::new(file);
    let mut hasher = Sha256::new();
    let mut buffer = vec![0u8; 64 * 1024];
    loop {
        let read = reader
            .read(&mut buffer)
            .map_err(|error| io_error("read the asset", &error))?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
    }
    Ok(hasher.finalize().into())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "nekotui-zapret-assets-{}-{}-{tag}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |elapsed| elapsed.as_nanos())
        ));
        fs::create_dir_all(&dir).expect("scratch dir");
        dir
    }

    #[test]
    fn unsafe_names_are_rejected() {
        for name in [
            "",
            ".",
            "..",
            "../escape.txt",
            "a/b.txt",
            "a\\b.txt",
            "C:\\evil.txt",
            "/etc/passwd",
            ".hidden",
            "nul\0byte",
        ] {
            assert!(!is_safe_name(name), "{name:?} must be rejected");
        }
        for name in [
            "list-general.txt",
            "stun2.bin",
            "a.b.c",
            "list-general-user.txt",
        ] {
            assert!(is_safe_name(name), "{name:?} must be accepted");
        }
    }

    #[test]
    fn materialize_is_content_addressed_and_idempotent() {
        let root = scratch("materialize");
        let first = materialize(&root, b"payload", "stun2.bin").expect("first");
        assert_eq!(first.size, 7);
        assert_eq!(first.sha256, digest(b"payload"));
        assert_eq!(
            asset_path(&root, &first),
            root.join("assets").join(hex::encode(digest(b"payload")))
        );

        let second = materialize(&root, b"payload", "stun2.bin").expect("second");
        assert_eq!(first, second);
        assert_eq!(
            fs::read(asset_path(&root, &first)).expect("read"),
            b"payload"
        );
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn materialize_replaces_a_corrupted_file_at_the_digest_path() {
        let root = scratch("repair");
        let asset = describe(b"real bytes", "stun2.bin").expect("describe");
        let path = asset_path(&root, &asset);
        fs::create_dir_all(path.parent().expect("parent")).expect("mkdir");
        fs::write(&path, b"tampered").expect("write");

        let repaired = materialize(&root, b"real bytes", "stun2.bin").expect("repair");
        assert_eq!(repaired, asset);
        assert_eq!(fs::read(&path).expect("read"), b"real bytes");
        verify(&root, &asset).expect("verify after repair");
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn resolve_and_verify_fail_closed_on_absent_truncated_and_tampered_assets() {
        let root = scratch("verify");
        let asset = describe(b"real bytes", "stun2.bin").expect("describe");
        let absent = resolve(&root, &asset).expect_err("absent");
        assert_eq!(absent.code, ErrorCode::ZapretAssetMissing);

        let path = asset_path(&root, &asset);
        fs::create_dir_all(path.parent().expect("parent")).expect("mkdir");

        fs::write(&path, b"real byte").expect("truncate");
        let truncated = verify(&root, &asset).expect_err("truncated");
        assert_eq!(truncated.code, ErrorCode::ZapretAssetMissing);
        assert!(
            truncated
                .detail
                .is_some_and(|detail| detail.contains("size on disk"))
        );

        fs::write(&path, b"fake bytes").expect("tamper");
        let tampered = verify(&root, &asset).expect_err("tampered");
        assert_eq!(tampered.code, ErrorCode::ZapretAssetMissing);
        assert!(
            tampered
                .detail
                .is_some_and(|detail| detail.contains("digest on disk"))
        );

        materialize(&root, b"real bytes", "stun2.bin").expect("heal");
        verify(&root, &asset).expect("verified after healing");
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn in_memory_resolver_hashes_the_supplied_bytes() {
        let mut assets = InMemoryAssets::new();
        assets
            .insert("list-general.txt", b"example.com\n".to_vec())
            .expect("insert");
        let asset = assets
            .resolve_asset(AssetKind::Hostlist, "list-general.txt")
            .expect("resolve");
        assert_eq!(asset.sha256, digest(b"example.com\n"));
        assert_eq!(asset.name, "list-general.txt");

        let error = assets
            .resolve_asset(AssetKind::Hostlist, "list-missing.txt")
            .expect_err("missing");
        assert_eq!(error.code, ErrorCode::ZapretAssetMissing);
    }

    #[test]
    fn catalog_resolver_reads_the_search_path_and_materializes_into_the_catalog() {
        let source = scratch("search");
        let catalog = scratch("catalog");
        fs::write(source.join("stun2.bin"), b"blob").expect("write");
        let mut assets = CatalogAssets::new(catalog.clone(), vec![source.clone()]);

        let asset = assets
            .resolve_asset(AssetKind::Payload, "stun2.bin")
            .expect("resolve");
        assert_eq!(
            fs::read(asset_path(&catalog, &asset)).expect("read"),
            b"blob"
        );
        verify(&catalog, &asset).expect("verify");

        let error = assets
            .resolve_asset(AssetKind::Payload, "nope.bin")
            .expect_err("missing");
        assert_eq!(error.code, ErrorCode::ZapretAssetMissing);

        let traversal = assets
            .resolve_asset(AssetKind::Payload, "../stun2.bin")
            .expect_err("traversal");
        assert_eq!(traversal.code, ErrorCode::InvalidArgument);

        let _ = fs::remove_dir_all(&source);
        let _ = fs::remove_dir_all(&catalog);
    }

    #[test]
    fn oversized_assets_are_refused() {
        let error = describe(&vec![0u8; MAX_ASSET_BYTES + 1], "huge.bin").expect_err("oversized");
        assert_eq!(error.code, ErrorCode::InvalidArgument);
    }
}
