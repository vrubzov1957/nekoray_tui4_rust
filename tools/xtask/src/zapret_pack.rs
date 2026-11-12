//! `xtask zapret-pack` / `zapret-pack-check`: build the vendored strategy pack (handbook §10, §21.1).
//!
//! # What this command is for
//!
//! `neko-import` owns the pack **format** and the eight gates; this module owns the *inputs* — where
//! the preset text and the asset bytes come from on this machine — and the two artifacts the
//! handbook asks for: a reproducible `packaging/zapret-pack/flowseal/pack-v1.jsonl.deflate`, and a check that
//! rebuilding it changes nothing.
//!
//! The split is deliberate. A gate is a rule that must hold every time, so it lives in a library with
//! unit tests; a checkout layout is a fact about one maintainer's disk, so it lives in the build tool
//! where it can be changed without touching a tested contract.
//!
//! # The inputs, and why there are three
//!
//! | Input | Flag | Default | What it is |
//! |---|---|---|---|
//! | curated allowlist | — | `packaging/zapret-pack/flowseal/curated.toml` | the data a curator edits |
//! | presets | `--presets-dir` | `fixtures/zapret2/presets` | `<dir>/<source>/<name>.txt` |
//! | assets | `--assets-dir` | `fixtures/zapret2/assets` | `<dir>/bin/` and `<dir>/lists/` |
//!
//! The defaults are the **committed fixture corpus**, so `cargo run -p xtask -- zapret-pack` builds
//! the shipped pack offline and byte-for-byte, which is what makes the pack reproducible in the sense
//! §22.7 means (`xtask zapret-pack-check` is the CI form of the same statement). A maintainer
//! re-vendoring from a fresh upstream checkout overrides all three.
//!
//! `--zapret2-fakes DIR` adds zapret2's pinned `files/fake/` as a second blob search path, which
//! §10.2 names as the fallback after `<assets-dir>/bin/`. It is separate from `--assets-dir` because
//! that directory is *ours* (a fixture corpus with a committed digest table) while `files/fake/`
//! belongs to a fetched engine release and moves when the zapret2 pin moves.
//!
//! # Failures are the point
//!
//! A strategy whose assets do not resolve is **not** an error: G6 excludes it and the build prints
//! the table of what was missing, naming every file (§10.3). Every other gate failure exits non-zero
//! with the preset and the line. An allowlisted preset the source does not contain is a **build
//! failure** (G8): silently shipping eighteen of nineteen curated strategies is the failure mode the
//! allowlist exists to prevent.

use anyhow::{Context, Result};
use neko_domain::{AssetKind, AssetRef, ErrorCode, PublicError};
use neko_import::zapret::assets::{describe, digest, is_safe_name};
use neko_import::zapret::pack::{
    self, CuratedPack, LuaIndex, LuaModuleKind, PACK_FORMAT, Pack, PackBuild, PresetStore,
};
use serde::Deserialize;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// Default location of the curated allowlist.
pub(crate) const CURATED_PATH: &str = "packaging/zapret-pack/flowseal/curated.toml";

/// Default location of the built pack. The binary embeds this exact file (`neko_control::zapret`).
pub(crate) const PACK_PATH: &str = "packaging/zapret-pack/flowseal/pack-v1.jsonl.deflate";

/// Default preset corpus, `fixtures/zapret2/presets/<source>/<name>.txt`.
pub(crate) const PRESETS_DIR: &str = "fixtures/zapret2/presets";

/// Default asset corpus, `fixtures/zapret2/assets/{bin,lists}/`.
pub(crate) const ASSETS_DIR: &str = "fixtures/zapret2/assets";

/// Default location of the golden IR: `<dir>/<slug>.json`, one file per packed strategy.
///
/// The handbook's Z2-3 pass criterion is «10 фикстур-пресетов → IR JSON → argv» (§5), and the two
/// halves belong to different iterations: the parser produces the IR, and the compiler (Z2-4) turns an
/// IR file into an argv. Committing the IR here is what makes the second half reproducible from the
/// repository alone — and it is a *derived* artifact like the pack, so `zapret-pack-check` verifies it
/// against a fresh build rather than trusting it.
pub(crate) const IR_DIR: &str = "fixtures/zapret2/ir";

/// The committed Lua index the compiler and the pack builder share (handbook §2.1 Z9).
pub(crate) const LUA_INDEX_PATH: &str = "packaging/zapret-pack/lua-index.txt";

/// The pinned engine manifest, read for the version the pack header records.
pub(crate) const ZAPRET2_MANIFEST: &str = "upstream/zapret2.toml";

/// The strategy-source pin: where the presets, blobs and lists came from.
///
/// A separate manifest from [`ZAPRET2_MANIFEST`] because the two answer different questions and move
/// on different schedules: this one names a corpus of text, that one a binary and its Lua.
#[derive(Debug, Deserialize)]
struct StrategySource {
    repository: String,
    revision: String,
    license: String,
    /// Path, in **our** repository, of the licence text the pack claims.
    license_file: String,
    /// SHA-256 of that file. See the manifest's comment for why it is ours and not upstream's.
    license_sha256: String,
}

/// What `xtask zapret-pack` needs to know.
#[derive(Debug, Clone)]
pub(crate) struct PackOptions {
    pub(crate) curated: PathBuf,
    pub(crate) presets_dir: PathBuf,
    pub(crate) assets_dir: PathBuf,
    pub(crate) zapret2_fakes: Option<PathBuf>,
    pub(crate) source_manifest: PathBuf,
    pub(crate) lua_index: PathBuf,
    pub(crate) zapret2_manifest: PathBuf,
    /// Where the golden IR files are written ([`IR_DIR`]) or checked against.
    pub(crate) ir_dir: PathBuf,
}

impl Default for PackOptions {
    fn default() -> Self {
        Self {
            curated: PathBuf::from(CURATED_PATH),
            presets_dir: PathBuf::from(PRESETS_DIR),
            assets_dir: PathBuf::from(ASSETS_DIR),
            zapret2_fakes: None,
            source_manifest: PathBuf::from("upstream/flowseal-z2.toml"),
            lua_index: PathBuf::from(LUA_INDEX_PATH),
            zapret2_manifest: PathBuf::from(ZAPRET2_MANIFEST),
            ir_dir: PathBuf::from(IR_DIR),
        }
    }
}

/// Build the pack and return everything the caller needs to report on it.
///
/// # Errors
///
/// Any I/O failure, a `curated.toml` that cannot parse or does not build, a licence whose digest
/// disagrees with `upstream/flowseal-z2.toml`, and every gate the pack builder refuses
/// (G1–G5, G7, G8). G6 exclusions are **not** errors and are returned in [`PackBuild::exclusions`].
pub(crate) fn build(options: &PackOptions) -> Result<PackBuild> {
    // The licence check comes first and is deliberately fatal: the pack records `source.license` as a
    // fact, and a build that cannot show the text it is asserting should not produce the assertion.
    verify_license(&options.source_manifest)?;

    let curated: CuratedPack = toml::from_str(
        &std::fs::read_to_string(&options.curated)
            .with_context(|| format!("read {}", options.curated.display()))?,
    )
    .with_context(|| format!("parse {}", options.curated.display()))?;

    let index = LuaIndexFile::load(&options.lua_index, &options.zapret2_manifest)?;
    let mut presets = FixturePresets::new(options.presets_dir.clone());
    let mut assets = SourceAssets::new(&options.assets_dir, options.zapret2_fakes.as_deref());

    // `PublicError`'s `Display` prints the message; the `detail` is where the pack builder puts the
    // line number, the gate and the file that failed, which is the whole reason a refusal is useful.
    // A build tool must show it, so the conversion is explicit rather than delegated to `?`.
    pack::build(&curated, &mut presets, &mut assets, &index).map_err(|error| {
        let detail = error.detail.clone().unwrap_or_default();
        if detail.is_empty() {
            anyhow::anyhow!("{:?}: {}", error.code, error.message)
        } else {
            anyhow::anyhow!("{:?}: {}: {detail}", error.code, error.message)
        }
    })
}

/// Write a built pack to `out`, creating parent directories.
///
/// # Errors
///
/// [`ErrorCode::IoError`] when the file or its directory cannot be written.
pub(crate) fn write(build: &PackBuild, out: &Path) -> Result<()> {
    if let Some(parent) = out.parent() {
        std::fs::create_dir_all(parent).with_context(|| format!("create {}", parent.display()))?;
    }
    std::fs::write(out, &build.bytes).with_context(|| format!("write {}", out.display()))?;
    Ok(())
}

/// Rebuild the pack in memory and compare it with the committed artifact.
///
/// This is the reproducibility statement §22.7 asks for, in the form a CI job can run: not «the build
/// is deterministic by inspection», but «this machine, from these inputs, produced the committed
/// bytes». A difference is reported as the first differing offset plus the two sizes, because «the
/// pack changed» without a size is not actionable.
///
/// The golden IR is checked in the same pass and for the same reason: it is derived from the same
/// build, so a stale one is a lie about what the pack holds. Doing both here rather than in two
/// commands keeps «the artifacts match their inputs» one statement.
///
/// # Errors
///
/// Every error [`build`] returns, plus a mismatch against the committed file or against any golden IR
/// file.
pub(crate) fn check(options: &PackOptions, committed: &Path) -> Result<()> {
    let built = build(options)?;
    let existing = std::fs::read(committed)
        .with_context(|| format!("read the committed pack {}", committed.display()))?;
    check_ir(&built, &options.ir_dir)?;
    if existing == built.bytes {
        println!(
            "{} is up to date ({}, {} bytes)",
            committed.display(),
            built.summary(),
            existing.len()
        );
        return Ok(());
    }
    let first = existing
        .iter()
        .zip(built.bytes.iter())
        .position(|(left, right)| left != right);
    anyhow::bail!(
        "{} differs from a fresh build of {} ({}: committed {} bytes, rebuilt {} bytes{}); \
         re-run 'cargo run -p xtask -- zapret-pack' and commit the result",
        committed.display(),
        options.curated.display(),
        match first {
            Some(offset) => format!("first difference at byte {offset}"),
            None => "prefix matches".to_owned(),
        },
        existing.len(),
        built.bytes.len(),
        if first.is_none() && existing.len() < built.bytes.len() {
            ", the committed pack is a prefix of the rebuild"
        } else {
            ""
        }
    );
}

/// Write one golden IR file per packed strategy, `dir/<slug>.json`.
///
/// # Errors
///
/// [`ErrorCode::IoError`]-shaped anyhow errors when the directory or a file cannot be written, and a
/// serialization failure (which would be a bug in the IR's own `Serialize`).
pub(crate) fn write_ir(build: &PackBuild, dir: &Path) -> Result<()> {
    std::fs::create_dir_all(dir).with_context(|| format!("create {}", dir.display()))?;
    for strategy in &build.strategies {
        let path = dir.join(format!("{}.json", strategy.slug));
        std::fs::write(&path, ir_json(&strategy.spec)?)
            .with_context(|| format!("write {}", path.display()))?;
    }
    Ok(())
}

/// The exact bytes of one golden IR file, including its trailing newline.
///
/// A function of its own so that the writer and the checker cannot disagree about the formatting —
/// the check would otherwise be a comparison against whatever `serde_json` happened to emit, which is
/// how a golden file starts drifting.
fn ir_json(spec: &neko_domain::ZapretStrategySpec) -> Result<String> {
    Ok(format!(
        "{}\n",
        serde_json::to_string_pretty(spec).context("serialize the golden IR")?
    ))
}

/// Compare the committed golden IR with the build, in both directions.
///
/// A missing file means a strategy was added without regenerating; an extra one means a strategy was
/// removed and its golden was left behind, which is worse — a compiler golden that compiles a
/// strategy the pack no longer ships proves nothing about what ships.
fn check_ir(build: &PackBuild, dir: &Path) -> Result<()> {
    let mut stale: Vec<String> = Vec::new();
    for strategy in &build.strategies {
        let path = dir.join(format!("{}.json", strategy.slug));
        let expected = ir_json(&strategy.spec)?;
        match std::fs::read_to_string(&path) {
            Ok(found) if found == expected => {}
            Ok(_) => stale.push(format!("{} differs", path.display())),
            Err(error) => stale.push(format!("{} cannot be read: {error}", path.display())),
        }
    }
    let wanted: std::collections::BTreeSet<String> = build
        .strategies
        .iter()
        .map(|strategy| format!("{}.json", strategy.slug))
        .collect();
    if let Ok(entries) = std::fs::read_dir(dir) {
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            let is_json = Path::new(&name)
                .extension()
                .is_some_and(|extension| extension.eq_ignore_ascii_case("json"));
            if !is_json || wanted.contains(&name) {
                continue;
            }
            stale.push(format!(
                "{} is not a strategy this build ships",
                entry.path().display()
            ));
        }
    }
    anyhow::ensure!(
        stale.is_empty(),
        "the golden IR in {} does not match this build ({}); re-run 'cargo run -p xtask -- \
         zapret-pack' and commit the result",
        dir.display(),
        stale.join("; ")
    );
    println!(
        "{} is up to date ({} files)",
        dir.display(),
        build.strategies.len()
    );
    Ok(())
}

/// Print the pack's decoded JSON Lines, for reviewing a diff in review.
///
/// Deflated JSONL is a build artifact, and a reviewer cannot read a `git diff` of a deflate stream.
/// This prints the same three record kinds the format defines, one per line, in the artifact's order —
/// so a changed strategy shows up as a changed line rather than as `Binary files differ`.
///
/// # Errors
///
/// The decode errors [`Pack::decode`] reports.
pub(crate) fn dump(bytes: &[u8]) -> Result<()> {
    let decoded = Pack::decode(bytes).map_err(anyhow::Error::msg)?;
    println!(
        "pack {} format {} lua {} compat {}",
        decoded.header.id,
        decoded.header.format,
        decoded.header.lua.version,
        decoded.header.lua.compat
    );
    for asset in &decoded.assets {
        println!(
            "asset {} {} {} {} bytes",
            asset.name,
            asset.kind,
            asset.sha256,
            // The bytes are deliberately not printed: the digest is what identifies the asset, and a
            // base64 dump of a fixture list would bury the strategies it belongs to.
            base64_len(&asset.b64)
        );
    }
    for strategy in &decoded.strategies {
        println!(
            "strategy {} name={:?} sort={} label={} engine={:?} profiles={}",
            strategy.slug,
            strategy.name,
            strategy.sort,
            strategy.label,
            strategy.spec.engine,
            strategy
                .spec
                .nfqws2
                .as_ref()
                .map_or(0, |program| program.profiles.len())
        );
    }
    println!(
        "{} strategies, {} assets, format {PACK_FORMAT}",
        decoded.strategies.len(),
        decoded.assets.len()
    );
    Ok(())
}

/// The byte length a base64 payload encodes, from its length alone.
fn base64_len(encoded: &str) -> usize {
    let padding = encoded
        .chars()
        .rev()
        .take_while(|character| *character == '=')
        .count();
    (encoded.len() / 4) * 3 - padding
}

// =============================================================================================
// The Lua index
// =============================================================================================

/// The committed Lua index, read as [`LuaIndex`].
///
/// The file, not `neko_runtime::zapret::lua_index::LuaIndex::embedded()`, and the difference is
/// intentional: the pack builder must be able to run in a checkout that has never built the runtime,
/// and the file is the *source* the runtime embeds. Reading it here means a stale embedded copy
/// cannot make the pack disagree with `xtask zapret-lua-index`, which writes the same file.
struct LuaIndexFile {
    compat: u32,
    version: String,
    /// `function -> module`; absence is the absence the index is supposed to prove.
    functions: BTreeMap<String, LuaModuleKind>,
}

impl LuaIndexFile {
    /// Read `index_path`, taking the engine version from `zapret2_manifest`.
    fn load(index_path: &Path, zapret2_manifest: &Path) -> Result<Self> {
        let text = std::fs::read_to_string(index_path).with_context(|| {
            format!(
                "read {}; run 'cargo run -p xtask -- zapret-lua-index' first",
                index_path.display()
            )
        })?;
        let mut compat: Option<u32> = None;
        let mut functions = BTreeMap::new();
        for (number, raw) in text.lines().enumerate() {
            let line = raw.trim_end();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            if let Some(value) = line.strip_prefix("lua_compat=") {
                compat = Some(value.trim().parse().with_context(|| {
                    format!("{}:{value} is not a number", index_path.display())
                })?);
                continue;
            }
            let Some((function, module)) = line.split_once('\t') else {
                anyhow::bail!(
                    "{}:{}: {line:?} is neither `lua_compat=` nor `<function>\\t<module>`",
                    index_path.display(),
                    number + 1
                );
            };
            let kind = match module {
                // The two debug modules the compiler refuses (§9.2 rule 4). Recognising them here
                // rather than refusing the line is what lets G2 say *why* a strategy is rejected
                // instead of reporting an unknown function.
                "tests" | "pcap" => LuaModuleKind::Debug,
                _ => LuaModuleKind::Runtime,
            };
            functions.insert(function.to_owned(), kind);
        }
        let compat = compat
            .with_context(|| format!("{} has no `lua_compat=` line", index_path.display()))?;
        let manifest: crate::Manifest = toml::from_str(
            &std::fs::read_to_string(zapret2_manifest)
                .with_context(|| format!("read {}", zapret2_manifest.display()))?,
        )?;
        Ok(Self {
            compat,
            version: manifest.version,
            functions,
        })
    }
}

impl LuaIndex for LuaIndexFile {
    fn module_of(&self, function: &str) -> Option<LuaModuleKind> {
        self.functions.get(function).copied()
    }

    fn compat_ver(&self) -> u32 {
        self.compat
    }

    fn lua_version(&self) -> String {
        self.version.clone()
    }
}

// =============================================================================================
// The preset store
// =============================================================================================

/// Presets read from `<dir>/<source>/<name>.txt`.
///
/// The one-level-per-source layout is `ADR-0081` decision 2, and the reason is that a source token is
/// not decoration: a second lineage (or the same lineage read from a second repository) has to be
/// able to sit beside the first without a rename, because a rename changes every slug and therefore
/// every stored strategy's identity (§10.5):
struct FixturePresets {
    root: PathBuf,
}

impl FixturePresets {
    fn new(root: PathBuf) -> Self {
        Self { root }
    }
}

impl PresetStore for FixturePresets {
    fn read_preset(&mut self, source: &str, name: &str) -> Result<String, PublicError> {
        let path = self.root.join(source).join(format!("{name}.txt"));
        std::fs::read_to_string(&path).map_err(|error| {
            PublicError::new(
                ErrorCode::InvalidArgument,
                format!("preset {name:?} is not in the pinned {source} corpus"),
            )
            .detail(format!("{}: {error}", path.display()))
        })
    }
}

// =============================================================================================
// The asset resolver
// =============================================================================================

/// Assets read from a directory tree, without materialising anything.
///
/// `CatalogAssets` in `neko-import` is the runtime resolver and writes each asset into the
/// content-addressed store as it finds it. This one does not, and the difference matters: a gate pass
/// that mutates a user's catalog while merely *asking* whether a file exists would make the pack
/// builder a write operation, and it would also make G6's answer depend on what a previous run had
/// happened to write.
///
/// Search order follows §10.2: for a payload, `<assets-dir>/bin/` then the optional zapret2
/// `files/fake/`; for a list, `<assets-dir>/lists/` only — a list may never be reached through the
/// engine's blob directory, because a hostlist and a fake-payload template are different kinds of
/// file that happen to share a `.txt`/`.bin` habit.
struct SourceAssets {
    bin: Vec<PathBuf>,
    lists: Vec<PathBuf>,
}

impl SourceAssets {
    /// Collect the search paths in resolution order (§10.2).
    ///
    /// Nothing is checked here — a directory that does not exist simply matches nothing on the first
    /// miss — so this cannot fail and does not pretend to.
    fn new(assets_dir: &Path, zapret2_fakes: Option<&Path>) -> Self {
        let mut bin = vec![assets_dir.join("bin")];
        if let Some(fakes) = zapret2_fakes {
            bin.push(fakes.to_path_buf());
        }
        let lists = vec![assets_dir.join("lists")];
        Self { bin, lists }
    }

    /// Read `name` from `dirs`, first hit wins.
    fn find(dirs: &[PathBuf], name: &str) -> Result<Vec<u8>, PublicError> {
        if !is_safe_name(name) {
            return Err(PublicError::new(
                ErrorCode::InvalidArgument,
                format!("asset name {name:?} is not a plain file name"),
            ));
        }
        for dir in dirs {
            let candidate = dir.join(name);
            if candidate.is_file() {
                return std::fs::read(&candidate).map_err(|error| {
                    PublicError::new(ErrorCode::IoError, format!("could not read asset {name:?}"))
                        .detail(format!("{}: {error}", candidate.display()))
                });
            }
        }
        Err(PublicError::new(
            ErrorCode::ZapretAssetMissing,
            format!("asset {name:?} was not found"),
        ))
    }
}

impl neko_import::zapret::assets::AssetResolver for SourceAssets {
    fn resolve_asset(&mut self, kind: AssetKind, name: &str) -> Result<AssetRef, PublicError> {
        let dirs = match kind {
            AssetKind::Payload => &self.bin,
            AssetKind::Hostlist | AssetKind::Ipset => &self.lists,
        };
        let bytes = Self::find(dirs, name)?;
        describe(&bytes, name)
    }

    fn read_asset(&mut self, name: &str) -> Result<Vec<u8>, PublicError> {
        // Read raw: the pack carries bytes, and which directory they came from is a resolution
        // detail that `resolve_asset` has already decided. Searching both keeps this call total for
        // anything `resolve_asset` accepted, including a zapret2 fake-payload blob.
        match Self::find(&self.bin, name) {
            Ok(bytes) => Ok(bytes),
            Err(first) => match Self::find(&self.lists, name) {
                Ok(bytes) => Ok(bytes),
                Err(_) => Err(first),
            },
        }
    }
}

/// Confirm that the licence text the pack asserts exists and is the one the pin names.
///
/// §10.6 makes the pack builder refuse when the source has no licence file. This upstream has none —
/// see `upstream/flowseal-z2.toml` for the measurement — so the refusal is enforced
/// against the committed copy: a pack that claims MIT must be able to show the MIT text it is
/// claiming, and a silent edit of that text is a change of what we ship.
fn verify_license(source_manifest: &Path) -> Result<()> {
    let source: StrategySource = toml::from_str(
        &std::fs::read_to_string(source_manifest)
            .with_context(|| format!("read {}", source_manifest.display()))?,
    )
    .with_context(|| format!("parse {}", source_manifest.display()))?;
    let bytes = std::fs::read(&source.license_file)
        .with_context(|| format!("read the licence text {}", source.license_file))?;
    let actual = hex::encode(digest(&bytes));
    anyhow::ensure!(
        actual.eq_ignore_ascii_case(&source.license_sha256),
        "{} is {} but {} pins {}; the pack asserts license = {:?} for {}, and that claim must \
         name the exact text we ship",
        source.license_file,
        actual,
        source_manifest.display(),
        source.license_sha256,
        source.license,
        source.repository
    );
    Ok(())
}

/// The source pin, for the report `zapret-pack` prints.
///
/// # Errors
///
/// A manifest that cannot be read or parsed.
pub(crate) fn source_pin(source_manifest: &Path) -> Result<(String, String)> {
    let source: StrategySource = toml::from_str(
        &std::fs::read_to_string(source_manifest)
            .with_context(|| format!("read {}", source_manifest.display()))?,
    )?;
    Ok((source.repository, source.revision))
}
