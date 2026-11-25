//! Materialising a strategy's assets into the engine's working directory (handbook §12.2, §14.3).
//!
//! A compiled configuration refers to its hostlists, ipsets and fake payloads **by file name** — the
//! compiler emits [`neko_domain::AssetRef::name`] verbatim, because that is the only spelling
//! `nfqws` and `winws` accept. The bytes themselves live in the content-addressed store at
//! `<catalog>/assets/<hex(sha256)>`, which no engine will ever look at. Something has to bridge the
//! two, and this module is that bridge: it copies each referenced asset into the engine's run
//! directory under the name the configuration refers to.
//!
//! # Why this is not the importer's job
//!
//! `neko_import::zapret::assets` owns the store — it decides what a valid asset is and where the
//! bytes live. It cannot own *this*, because the runtime may not depend on the importer (handbook
//! §3.1) and because staging for the engine is a different question from staging into the catalog:
//! the store is durable and content-addressed, the run directory is derived state that exists so a
//! privileged process can open a file by a name a strategy author chose. The two share exactly two
//! facts, and both live on [`neko_domain::AssetRef`] — [`neko_domain::AssetRef::store_file_name`]
//! for the digest spelling and [`neko_domain::AssetRef::has_safe_name`] for the traversal rule.
//!
//! # The directory is written, not cleared
//!
//! Every referenced asset is copied over whatever is at its destination, and nothing else in the run
//! directory is touched. Clearing it first would be tidier but wrong: materialisation runs *before*
//! the engine is restarted, so at that moment the previous engine may still be running, and deleting
//! files under a live process is a race this code does not need to take. A leftover file from an
//! earlier strategy is never opened, because the engine only opens the names its own configuration
//! lists.
//!
//! # Every referenced asset must exist, or the activation fails
//!
//! A missing asset is [`ErrorCode::ZapretAssetMissing`] — the §9.6 code for exactly this — and not a
//! reason to carry on without it. The strategy says it needs those bytes; running it without them
//! would produce an engine that is up and not doing what the user asked, which is the silent
//! degradation the handbook forbids in as many words.

use neko_domain::{
    AssetRef, ErrorCode, FakePayload, FakePayloads, FilterSet, Nfqws2BlobSource, PublicError,
    Technique, ZapretStrategySpec,
};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    fs,
    io::ErrorKind,
    path::{Path, PathBuf},
};

/// One asset as it now exists in the run directory.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MaterialisedAsset {
    /// The name the compiled configuration refers to, and the file name in the run directory.
    pub name: String,
    /// The digest the bytes were verified against.
    pub sha256: [u8; 32],
    /// Size in bytes of what was written.
    pub bytes: u64,
}

/// What [`materialise`] produced.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MaterialisedAssets {
    files: Vec<MaterialisedAsset>,
}

impl MaterialisedAssets {
    /// One entry per distinct asset, in the order the strategy references them.
    #[must_use]
    pub fn files(&self) -> &[MaterialisedAsset] {
        &self.files
    }

    /// How many assets were written.
    #[must_use]
    pub fn len(&self) -> usize {
        self.files.len()
    }

    /// `true` when the strategy references no assets at all, which is the common case: most of the
    /// pinned corpus is pure flag work and needs no files.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.files.is_empty()
    }

    /// The run directory entries as `(name, digest)` pairs, for a caller that wants to log or diff
    /// them without walking the struct.
    #[must_use]
    pub fn names(&self) -> Vec<&str> {
        self.files.iter().map(|file| file.name.as_str()).collect()
    }
}

/// Every distinct asset `spec` references, in first-seen order.
///
/// "Every" is load-bearing and is why this is a single function rather than a scan at each call
/// site: an `AssetRef` can hide in four filter fields, in seven fake-payload lists, and behind
/// `seqovl_pattern` on two techniques. Missing one means the engine starts and then fails to open a
/// file, which is a failure mode that only shows up on a live host with a live strategy.
///
/// # Why the zapret2 program is walked too
///
/// A zapret2 strategy keeps its blobs and its per-profile filters under `spec.nfqws2`, **not** under
/// `spec.payloads`/`spec.profiles`, which are the zapret (nfqws1) shapes. Walking only the z1 fields
/// therefore returned just `spec.hostlists` for a z2 spec: for the vendored pack that is 4 files
/// out of 53, and every exported bundle named `ipset-dns.txt`, `netrogat.txt`, `ipset-exclude.txt`,
/// `list-exclude.txt` and 49 blob payloads it did not contain. zapret2's own loader treats a missing
/// hostlist as fatal (`nfqws.c`: `LoadAllHostLists()` → `exit_clean(1)`), so all 19 vendored
/// strategies would have refused to start inside the container while the export reported success.
/// The z2 arm is not a second source of truth — `Nfqws2Profile::filter` *is* the z1 `FilterSet`, so
/// the same four fields are read through the same code.
///
/// References are deduplicated by `(name, digest)`: the same asset named from two profiles is one
/// file. Two references that share a name but *not* a digest are both returned — [`materialise`] is
/// what refuses them, because only it knows they cannot both be satisfied.
#[must_use]
pub fn referenced_assets(spec: &ZapretStrategySpec) -> Vec<&AssetRef> {
    let mut all: Vec<&AssetRef> = Vec::new();
    all.extend(spec.hostlists.iter());
    all.extend(spec.payloads.iter());
    for profile in &spec.profiles {
        collect_filter_assets(&profile.filter, &mut all);
        for op in &profile.ops {
            collect_op_assets(op, &mut all);
        }
    }
    // The zapret2 arm: blobs first, so a blob's name is seen before the filter that may exclude by
    // the same file — order is presentation only, but stable order keeps a diff of two exports of the
    // same strategy empty.
    if let Some(program) = spec.nfqws2.as_ref() {
        for blob in &program.blobs {
            if let Nfqws2BlobSource::Asset { asset } = &blob.source {
                all.push(asset);
            }
        }
        // A strategy-owned Lua module is an asset like any other: the compiler emits
        // `--lua-init=@/zapret/<file>` and the engine opens it from the working directory this module
        // populates. Omitting it here would produce an argv naming a file that is never written — and
        // `nfqws2` treats a module it cannot load as "no such function", so the engine would start
        // and desynchronise nothing.
        for module in &program.lua {
            all.push(&module.asset);
        }
        for profile in &program.profiles {
            collect_filter_assets(&profile.filter, &mut all);
        }
    }

    let mut seen: Vec<(&str, [u8; 32])> = Vec::new();
    let mut unique: Vec<&AssetRef> = Vec::new();
    for asset in all {
        let key = (asset.name.as_str(), asset.sha256);
        if seen.contains(&key) {
            continue;
        }
        seen.push(key);
        unique.push(asset);
    }
    unique
}

/// Collect the four filter fields that name a file. Shared by the zapret and zapret2 walks because
/// `Nfqws2Profile::filter` is this very type.
fn collect_filter_assets<'a>(filter: &'a FilterSet, out: &mut Vec<&'a AssetRef>) {
    out.extend(filter.hostlist.iter());
    out.extend(filter.hostlist_exclude.iter());
    out.extend(filter.ipset.iter());
    out.extend(filter.ipset_exclude.iter());
}

/// Collect the assets one technique references. Only [`Technique::Fake`], the two sequence-overlap
/// techniques and [`Technique::FakedSplit`]'s pattern can carry a file reference; every other
/// variant is a knob.
///
/// `FakedSplit`'s pattern belongs here for the same reason the fakes do: `nfqws` reads
/// `--dpi-desync-fakedsplit-pattern` through `load_file_or_exit` (`nfq/nfqws.c:2930`), so a file
/// spelling has to be staged under the name the argv will carry. It was missing from this walk,
/// which is why the strategy could be compiled and still not start.
fn collect_op_assets<'a>(op: &'a Technique, out: &mut Vec<&'a AssetRef>) {
    match op {
        Technique::Fake { fake, .. } => collect_fake_assets(fake, out),
        Technique::FakedSplit { pattern, .. } => collect_payload_assets(pattern.iter(), out),
        Technique::Multisplit { seqovl_pattern, .. }
        | Technique::Multidisorder { seqovl_pattern, .. } => {
            out.extend(seqovl_pattern.iter());
        }
        _ => {}
    }
}

/// The file-shaped payloads of an iterator of [`FakePayload`].
fn collect_payload_assets<'a>(
    payloads: impl Iterator<Item = &'a FakePayload>,
    out: &mut Vec<&'a AssetRef>,
) {
    for payload in payloads {
        if let FakePayload::Asset { asset } = payload {
            out.push(asset);
        }
    }
}

/// Collect the assets in the seven fake-payload lists. [`FakePayload::BuiltIn`] and
/// [`FakePayload::Literal`] carry no file, so only [`FakePayload::Asset`] contributes.
fn collect_fake_assets<'a>(fake: &'a FakePayloads, out: &mut Vec<&'a AssetRef>) {
    for list in [
        &fake.tls,
        &fake.http,
        &fake.quic,
        &fake.discord,
        &fake.stun,
        &fake.unknown,
        &fake.unknown_udp,
    ] {
        collect_payload_assets(list.iter(), out);
    }
}

/// Copy every asset in `assets` from `assets_dir` into `run_dir`, under its own name.
///
/// `assets_dir` is the content-addressed store root — `AppPaths::zapret_assets_dir()` in production,
/// a temporary directory in a test. `run_dir` is created if it does not exist, which is what makes
/// the engine's working directory exist before it is launched.
///
/// The list comes from [`CompiledZapretConfig::assets`](crate::zapret::CompiledZapretConfig::assets)
/// rather than from the spec, so what is written is derived from the configuration that is about to
/// run instead of from the strategy it was compiled from. The two agree because the compiler builds
/// the list with [`referenced_assets`]; taking it from the compiler is what makes the engine's
/// rollback path — which re-starts the *previous* configuration — stage the previous assets without
/// knowing anything about strategies.
///
/// # Errors
///
/// * [`ErrorCode::ZapretAssetMissing`] when a referenced asset has no bytes in the store.
/// * [`ErrorCode::InvalidArgument`] when an asset name is not a plain file name (handbook §23), when
///   two different assets claim the same name, or when the bytes in the store do not hash to the
///   digest that addresses them.
/// * [`ErrorCode::IoError`] when the run directory or a destination file cannot be written.
pub fn materialise(
    assets: &[AssetRef],
    assets_dir: &Path,
    run_dir: &Path,
) -> Result<MaterialisedAssets, PublicError> {
    let wanted: Vec<&AssetRef> = assets.iter().collect();
    check_names(&wanted)?;

    fs::create_dir_all(run_dir).map_err(|error| {
        PublicError::new(
            ErrorCode::IoError,
            "cannot create the zapret engine run directory",
        )
        .detail(format!("{}: {error}", run_dir.display()))
    })?;

    let mut files = Vec::with_capacity(wanted.len());
    for asset in wanted {
        let source = assets_dir.join(asset.store_file_name());
        let bytes = read_verified(asset, &source)?;
        let bytes_len = size_of(bytes.len())?;
        let destination = run_dir.join(&asset.name);
        fs::write(&destination, &bytes).map_err(|error| {
            PublicError::new(ErrorCode::IoError, "cannot write a strategy asset")
                .detail(format!("{}: {error}", destination.display()))
        })?;
        files.push(MaterialisedAsset {
            name: asset.name.clone(),
            sha256: asset.sha256,
            bytes: bytes_len,
        });
    }
    Ok(MaterialisedAssets { files })
}

/// Refuse an unsafe name, and refuse two different assets that share one.
///
/// The second check is not pedantry: the compiled configuration refers to assets *by name*, so if
/// two different digests both answer to `list.txt`, the engine opens whichever was written last for
/// both of them. That is a strategy silently running something other than what it says, and no later
/// layer can detect it.
fn check_names(wanted: &[&AssetRef]) -> Result<(), PublicError> {
    let mut by_name: BTreeMap<&str, &[u8; 32]> = BTreeMap::new();
    for asset in wanted {
        if !asset.has_safe_name() {
            return Err(PublicError::new(
                ErrorCode::InvalidArgument,
                format!("asset name {:?} is not a plain file name", asset.name),
            )
            .detail("handbook §23: an asset name comes from an untrusted .bat or link"));
        }
        // `is_some_and` rather than a nested `if let`: the question is one question — "was this name
        // already taken by *different* bytes?" — and asking it in one expression keeps the
        // identical-digest case (the same asset named twice, which is fine) from reading as an
        // exception to a rule.
        let taken = by_name.insert(asset.name.as_str(), &asset.sha256);
        if taken.is_some_and(|existing| existing != &asset.sha256) {
            return Err(PublicError::new(
                ErrorCode::InvalidArgument,
                format!("two different assets are both named {:?}", asset.name),
            )
            .detail(
                "the compiled configuration refers to assets by name, so both cannot be satisfied",
            ));
        }
    }
    Ok(())
}

/// Read an asset's bytes, refusing a missing file and a digest mismatch.
///
/// The digest check is what keeps a corrupted store from reaching a process that runs as root. It is
/// one extra pass over a file that is at most a few kilobytes for the pinned corpus, and the store
/// path *is* the digest, so a mismatch means the store itself is wrong.
fn read_verified(asset: &AssetRef, source: &Path) -> Result<Vec<u8>, PublicError> {
    let bytes = fs::read(source).map_err(|error| {
        let missing = error.kind() == ErrorKind::NotFound;
        let code = if missing {
            ErrorCode::ZapretAssetMissing
        } else {
            ErrorCode::IoError
        };
        PublicError::new(
            code,
            format!("strategy asset {:?} is unavailable", asset.name),
        )
        .detail(format!("{}: {error}", source.display()))
    })?;
    let found: [u8; 32] = Sha256::digest(&bytes).into();
    if found != asset.sha256 {
        return Err(PublicError::new(
            ErrorCode::ZapretAssetMissing,
            format!("strategy asset {:?} does not match its digest", asset.name),
        )
        .detail(format!(
            "{} holds {} but is addressed as {}",
            source.display(),
            hex::encode(found),
            hex::encode(asset.sha256)
        )));
    }
    Ok(bytes)
}

/// `len` as a `u64`, which cannot fail on any supported target but is not a cast the workspace
/// lints allow to be written silently.
fn size_of(len: usize) -> Result<u64, PublicError> {
    u64::try_from(len)
        .map_err(|_| PublicError::new(ErrorCode::Internal, "asset length does not fit in u64"))
}

/// The path an asset will be written to. Exposed so a caller can name the destination in a log or a
/// diagnostic without repeating the join.
#[must_use]
pub fn destination(run_dir: &Path, asset: &AssetRef) -> PathBuf {
    run_dir.join(&asset.name)
}

#[cfg(test)]
mod tests;
