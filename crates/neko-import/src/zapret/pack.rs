//! The strategy pack: format, the eight gates, and the reproducible builder (handbook §10.3–§10.4).
//!
//! # Why an artifact and not a download
//!
//! The user never talks to `ZapretGUI` or to Flowseal. The maintainer runs `xtask zapret-pack` once, over
//! a pinned upstream checkout plus an assets directory, and commits the result; the pack is embedded in
//! the binary (`include_bytes!`) and installed from there (`nekotui zapret pack install`). So installing
//! strategies needs no network, no upstream format knowledge and no Docker — which matters most on the
//! machine where the network has already failed (handbook §2.1 Z5).
//!
//! # The format
//!
//! Deflate over JSON Lines, one object per line, fields in a fixed order so the artifact is
//! byte-reproducible (§10.4, §22.7):
//!
//! ```text
//! {"pack":"zapret-pack","format":1,"id":"2026.10.6","source":{…},"lua":{…}}
//! {"t":"asset","sha256":"…","kind":"hostlist","name":"youtube.txt","b64":"…"}
//! {"t":"strategy","slug":"flowseal-z2-general-alt","name":"…","sort":1010,"label":"stable","spec":{…}}
//! ```
//!
//! Lines are sorted (assets by `(sha256, kind, name)`, strategies by `slug`), never in input order: an
//! iteration order that depends on a directory listing is how a build becomes unreproducible without
//! anybody editing anything.
//!
//! # Gates
//!
//! | Gate | Condition | Reaction |
//! |---|---|---|
//! | G1 syntax | allowlist flags, V1–V6 | refuse with the line |
//! | G2 functions | every `--lua-desync` name is in the pinned index and not a debug module | refuse |
//! | G3 direction | no `--wf-*-in` (one port set for both directions), no `circular` | refuse |
//! | G4 window | non-empty; ≤ 10 000 ports per transport | refuse |
//! | G5 names | slug unique, upstream name non-empty | refuse |
//! | G6 assets | every reachable asset resolves; each ≤ 1 `MiB` | **exclude the strategy** |
//! | G7 size | the deflated pack ≤ 8 `MiB` | refuse the build |
//! | G8 allowlist | every `curated.toml` entry exists in the source and passes G1–G6 | refuse the build |
//!
//! G6 is the only gate that excludes rather than refuses, and the difference is the point: a missing
//! upstream asset is not a defect in our code, and refusing the build over it would mean a pack that
//! cannot be built at all. The build prints the exclusion table instead (`ADR-0081` decision 4).

use crate::zapret::assets::AssetResolver;
use crate::zapret::z2preset::{self, PresetError, PresetSource};
use flate2::{Compression, read::DeflateDecoder, write::DeflateEncoder};
use neko_domain::{AssetKind, ErrorCode, PublicError, StrategyProvenance, ZapretStrategySpec};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::io::{Read, Write};

/// Pack format version. A reader refuses anything else (§10.4).
pub const PACK_FORMAT: u32 = 1;

/// The header's `pack` field.
pub const PACK_NAME: &str = "zapret-pack";

/// Largest single asset the pack may carry (G6).
pub const MAX_PACK_ASSET_BYTES: usize = 1024 * 1024;

/// Largest deflated pack (G7). Raising it is an ADR (§10.3).
pub const MAX_PACK_DEFLATED_BYTES: usize = 8 * 1024 * 1024;

/// Largest port count of one half of the capture window (G4).
///
/// The number is a ceiling on NFQUEUE work in the container, not a stylistic limit: the widest window
/// the corpus declares is `80,443,2053,2083,2087,2096,8443` plus UDP `443,19294-19344,50000-50100`, and
/// the «game filter» presets that widen it to `1024-65535` are deferred (§3.2, §22.10).
pub const MAX_WINDOW_PORTS: usize = 10_000;

// ---------------------------------------------------------------------------------------------
// The Lua index, as this crate sees it
// ---------------------------------------------------------------------------------------------

/// Which module a Lua function lives in, from the pack builder's point of view.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LuaModuleKind {
    /// A module a strategy may use.
    Runtime,
    /// `zapret-tests.lua` / `zapret-pcap.lua` — a strategy may not depend on it (§9.2 rule 4).
    Debug,
}

/// The pinned-Lua function index, passed in rather than read (handbook §4.2).
///
/// `neko-runtime::zapret::lua_index::LuaIndex` is the production implementation; this crate must not
/// depend on it, so the builder takes the trait. A missing index is not a default: a caller that has
/// none cannot build a pack, because G2 would have nothing to check against.
pub trait LuaIndex {
    /// The module defining `function`, or `None` when the pinned Lua has no such function.
    fn module_of(&self, function: &str) -> Option<LuaModuleKind>;
    /// `lua_compat_ver` of the Lua the index was built from (the pack header records it).
    fn compat_ver(&self) -> u32;
    /// `lua_compat_ver` as the pack header should spell it (`"v1.0.5.2"`-style version is separate).
    fn lua_version(&self) -> String {
        String::new()
    }
}

// ---------------------------------------------------------------------------------------------
// Inputs
// ---------------------------------------------------------------------------------------------

/// Where a source's presets come from, and what the pack says about it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PackSource {
    /// `"https://github.com/Flowseal/zapret-discord-youtube"`, the reference the Flowseal pack names.
    pub repo: String,
    /// The pinned revision the presets were read from.
    pub commit: String,
    /// The upstream licence, copied from the pinned tree rather than recalled (§10.6).
    pub license: String,
}

/// One `[[strategy]]` table of `curated.toml` (§10.3).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CuratedEntry {
    /// The vendor token (`"flowseal"`).
    pub source: String,
    /// The engine label inside the slug (`"z2"`).
    pub engine: String,
    /// The upstream preset name, verbatim — the key into the source tree.
    pub name: String,
    /// The slug, which **must** equal `PresetSource::slug()` for this entry (checked, not trusted).
    pub slug: String,
    /// `sort_order` inside the pack's band (§2.1 Z4).
    pub sort: i64,
    /// A short label for the list (`"stable"`, `"experimental"`).
    pub label: String,
    /// A **strategy-owned Lua module**, as the asset file name in `--assets-dir` (`"stallaware.lua"`).
    ///
    /// Absent for every preset whose desyncs are all defined by the pinned Lua, which is every
    /// Flowseal and `ZapretGUI` preset in the corpus. Present when the strategy brings its own
    /// functions — the `--lua-desync` names the pinned index does not know — because the alternative
    /// is a strategy that cannot be expressed at all: the compiler refuses an unresolvable name.
    ///
    /// Only the **file** is named here. The module's name is the file stem and its exported functions
    /// are read out of the bytes by [`lua_functions`], so there is one source of truth for what the
    /// module defines — the module. A hand-written list of function names in this file would be a
    /// second one, and it would drift the first time somebody renamed a function.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lua: Option<String>,
    /// A display name of the curator's choosing, instead of `"<upstream name> [<source>]"`.
    ///
    /// Set only where the derived name is **ambiguous**: seventeen upstream names ship twice, once per
    /// engine, and a bare name cannot address one of them (`nekotui zapret test` refuses with
    /// `names 2 strategies`). The pack carries it because the row's `name` is what a user types, and
    /// the pack is what writes that row — a rename applied at install time would need an idempotency
    /// rule, and would recompute a suffix from a name that already carries one.
    ///
    /// It does **not** feed `slug`: the slug is the reconciliation key (`ADR-0081`), so a cosmetic
    /// rename must not orphan the row a previous install wrote.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub display: Option<String>,
}

/// Everything `curated.toml` holds.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CuratedPack {
    /// The pack id, `YYYY.M.D` — the revision a `pack install` reports.
    pub pack_id: String,
    /// `zapret_strategies.sort_order` bands (`§2.1 Z4`), as data so a curator can see the fence posts.
    #[serde(default)]
    pub bands: BTreeMap<String, [i64; 2]>,
    /// The source this pack is built from.
    pub source: PackSource,
    /// The allowlist.
    #[serde(default)]
    pub strategy: Vec<CuratedEntry>,
}

impl CuratedPack {
    /// The band token an entry's `sort` must fall in, derived from its source+engine.
    #[must_use]
    pub fn band_for(entry: &CuratedEntry) -> String {
        format!("{}-{}", entry.source, entry.engine)
    }
}

// ---------------------------------------------------------------------------------------------
// The artifact
// ---------------------------------------------------------------------------------------------

/// The header line of a pack.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PackHeader {
    pub pack: String,
    pub format: u32,
    pub id: String,
    pub source: PackSource,
    pub lua: PackLua,
}

/// The Lua pin the pack was built against.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PackLua {
    pub version: String,
    pub compat: u32,
}

/// One asset line.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PackAsset {
    pub t: String,
    pub sha256: String,
    pub kind: String,
    pub name: String,
    pub b64: String,
}

/// One strategy line.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PackStrategy {
    pub t: String,
    pub slug: String,
    pub name: String,
    pub sort: i64,
    pub label: String,
    pub spec: ZapretStrategySpec,
    /// Where this row came from, in the **corpus's** vocabulary — see [`PackOrigin`].
    ///
    /// Optional in the format so that a pack built before the field existed still decodes. No such
    /// pack can be committed here: `zapret-pack-check` rebuilds every pack from its committed inputs
    /// and diffs the bytes, so a pack without this field is one this build did not produce.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub origin: Option<PackOrigin>,
}

/// The corpus coordinates of a packed strategy: who wrote it and what they called it.
///
/// Both facts are already known to the builder and neither survives in the other fields. The display
/// name (`PackStrategy::name`) is what a *user* reads and is allowed to change for cosmetic reasons —
/// it carries the source in a bracket and, for the seventeen names that exist on two engines, the
/// engine as well. The slug is lowercase and hyphenated, so the upstream spelling is gone. The
/// seeding filter needs the pair **exactly as the corpus spells it**, because that is the vocabulary
/// `packaging/zapret-pack/known-bad.toml` is written in.
///
/// A struct rather than two `Option<String>`s on [`PackStrategy`]: the two are one fact — "which
/// corpus row is this" — and a pack that carried one without the other would be unfilterable in a
/// way no compiler would notice.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PackOrigin {
    /// The vendor token (`"flowseal"`), the same one the display name is bracketed with.
    pub source: String,
    /// The upstream name, before [`PresetSource::display_name`] wrapped it in a bracket.
    pub upstream: String,
}

/// A decoded pack.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pack {
    pub header: PackHeader,
    pub assets: Vec<PackAsset>,
    pub strategies: Vec<PackStrategy>,
}

impl Pack {
    /// Decode a deflated pack.
    ///
    /// # Errors
    ///
    /// [`ErrorCode::InvalidArgument`] for an unknown format, a malformed line, a missing header, or a
    /// deflate stream that does not decode. The message names the first offending line, because a pack
    /// is a build artifact and the only reader of a broken one is whoever built it.
    pub fn decode(bytes: &[u8]) -> Result<Self, PublicError> {
        let mut text = String::new();
        DeflateDecoder::new(bytes)
            .read_to_string(&mut text)
            .map_err(|error| malformed(format!("deflate stream does not decode: {error}")))?;
        let mut header: Option<PackHeader> = None;
        let mut assets = Vec::new();
        let mut strategies = Vec::new();
        for (index, line) in text.lines().enumerate() {
            if line.trim().is_empty() {
                continue;
            }
            let value: serde_json::Value = serde_json::from_str(line)
                .map_err(|error| malformed(format!("line {} is not JSON: {error}", index + 1)))?;
            if header.is_none() {
                let parsed: PackHeader = serde_json::from_value(value).map_err(|error| {
                    malformed(format!("the first line is not a pack header: {error}"))
                })?;
                if parsed.pack != PACK_NAME {
                    return Err(malformed(format!(
                        "the pack name is {:?}, not {PACK_NAME:?}",
                        parsed.pack
                    )));
                }
                if parsed.format != PACK_FORMAT {
                    return Err(PublicError::new(
                        ErrorCode::InvalidArgument,
                        format!("pack format {} is not supported", parsed.format),
                    )
                    .detail(format!(
                        "this build reads format {PACK_FORMAT}; a newer pack needs a newer binary"
                    )));
                }
                header = Some(parsed);
                continue;
            }
            let kind = value
                .get("t")
                .and_then(serde_json::Value::as_str)
                .unwrap_or_default()
                .to_owned();
            match kind.as_str() {
                "asset" => assets.push(
                    serde_json::from_value(value)
                        .map_err(|error| malformed(format!("line {}: {error}", index + 1)))?,
                ),
                "strategy" => strategies.push(
                    serde_json::from_value(value)
                        .map_err(|error| malformed(format!("line {}: {error}", index + 1)))?,
                ),
                other => {
                    return Err(malformed(format!(
                        "line {}: unknown record type {other:?}",
                        index + 1
                    )));
                }
            }
        }
        let header = header.ok_or_else(|| malformed("the pack has no header line"))?;
        Ok(Self {
            header,
            assets,
            strategies,
        })
    }

    /// Decode the packed asset bytes.
    ///
    /// # Errors
    ///
    /// [`ErrorCode::InvalidArgument`] when the line is not base64, or when the bytes do not hash to the
    /// digest the line claims. The second check is what makes the pack self-verifying: a truncated file
    /// is refused at install rather than materialised as a corrupt asset.
    pub fn asset_bytes(asset: &PackAsset) -> Result<Vec<u8>, PublicError> {
        use base64::Engine as _;
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(asset.b64.as_bytes())
            .map_err(|error| malformed(format!("asset {:?} is not base64: {error}", asset.name)))?;
        let digest = crate::zapret::assets::digest(&bytes);
        if hex::encode(digest) != asset.sha256 {
            return Err(malformed(format!(
                "asset {:?} does not hash to {}",
                asset.name, asset.sha256
            )));
        }
        Ok(bytes)
    }
}

fn malformed(message: impl Into<String>) -> PublicError {
    PublicError::new(
        ErrorCode::InvalidArgument,
        "the strategy pack is not readable",
    )
    .detail(message.into())
}

// ---------------------------------------------------------------------------------------------
// Gate results
// ---------------------------------------------------------------------------------------------

/// Why a curated entry did not make it into the pack.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PackExclusion {
    pub slug: String,
    /// The gate that excluded it (`"G6"`), or `"G8"` when the entry itself is absent upstream.
    pub gate: &'static str,
    pub reason: String,
    /// The asset files that did not resolve, when the gate is G6.
    pub missing_assets: Vec<String>,
}

/// The result of a build.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PackBuild {
    /// The deflated artifact.
    pub bytes: Vec<u8>,
    pub header: PackHeader,
    pub strategies: Vec<PackStrategy>,
    pub assets: Vec<PackAsset>,
    /// The strategies G6 excluded, with the files that were missing.
    pub exclusions: Vec<PackExclusion>,
    /// The `curated.toml` entries that are not in the source tree at all (G8 — a build failure).
    pub absent: Vec<String>,
}

impl PackBuild {
    /// The table the build prints (§10.3 G6).
    #[must_use]
    pub fn exclusion_table(&self) -> String {
        if self.exclusions.is_empty() {
            return String::new();
        }
        let mut out = String::from("excluded by G6 (unresolved assets):\n");
        for exclusion in &self.exclusions {
            let detail = if exclusion.missing_assets.is_empty() {
                exclusion.reason.clone()
            } else {
                exclusion.missing_assets.join(", ")
            };
            let _ = writeln!(out, "  {:<34} {}", exclusion.slug, detail);
        }
        out
    }

    /// `"added N, excluded M"`, for the CLI.
    #[must_use]
    pub fn summary(&self) -> String {
        format!(
            "{} strategies, {} assets, {} excluded",
            self.strategies.len(),
            self.assets.len(),
            self.exclusions.len()
        )
    }
}

// ---------------------------------------------------------------------------------------------
// The builder
// ---------------------------------------------------------------------------------------------

/// Read a preset's text from a checkout.
pub trait PresetStore {
    /// The text of `name` from `source`, or an error naming both.
    fn read_preset(&mut self, source: &str, name: &str) -> Result<String, PublicError>;
}

/// Build a pack from `curated`, resolving assets through `assets`.
///
/// `presets` reads the upstream text; `assets` resolves and (for the pack) supplies bytes. The function
/// is deterministic in its inputs: the same checkout, assets directory and `curated.toml` produce the
/// same bytes, which §22.7 makes a requirement rather than a nicety.
///
/// # Errors
///
/// [`ErrorCode::Internal`] when the resulting pack exceeds [`MAX_PACK_DEFLATED_BYTES`] (G7), and
/// [`ErrorCode::InvalidArgument`] for a `curated.toml` that cannot build: a duplicate slug, a `sort`
/// outside its band, an entry whose slug does not match its own source/engine/name, or an entry the
/// source tree does not contain at all (G5/G8 — an allowlist may never silently lose a record).
/// A strategy failing G1–G4 is a **build failure**, not an exclusion: those gates describe our own
/// converter, and a converter that cannot read a curated preset is a bug to fix, not to skip.
pub fn build(
    curated: &CuratedPack,
    presets: &mut dyn PresetStore,
    assets: &mut dyn AssetResolver,
    index: &dyn LuaIndex,
) -> Result<PackBuild, PublicError> {
    let mut slugs: BTreeSet<String> = BTreeSet::new();
    let mut displays: BTreeSet<String> = BTreeSet::new();
    let mut absent: Vec<String> = Vec::new();
    let mut exclusions: Vec<PackExclusion> = Vec::new();
    let mut collected: Vec<(CuratedEntry, ZapretStrategySpec)> = Vec::new();

    for entry in &curated.strategy {
        let source = PresetSource {
            source: entry.source.clone(),
            engine: entry.engine.clone(),
            upstream_name: entry.name.clone(),
            upstream_ref: format!("{}@{}", curated.source.repo, curated.source.commit),
            license: curated.source.license.clone(),
            display_override: entry.display.clone(),
        };
        let expected = source.slug();
        if expected != entry.slug {
            return Err(PublicError::new(
                ErrorCode::InvalidArgument,
                format!("curated slug {:?} does not match {expected:?}", entry.slug),
            )
            .detail(
                "a slug is derived from `<source>-<engine>-<name>` (ADR-0081); edit the name, not \
                 the slug",
            ));
        }
        if !slugs.insert(entry.slug.clone()) {
            return Err(PublicError::new(
                ErrorCode::InvalidArgument,
                format!("curated slug {:?} appears twice", entry.slug),
            ));
        }
        // The display name is what a user types to address a row, so two of them inside one pack is
        // the defect this field exists to remove — a `display` that collides with a derived name
        // would put it straight back. Checked here rather than in `zapret_insert`, which reconciles
        // on the slug and would happily write both.
        let display = source.display_name();
        if display.trim().is_empty() {
            return Err(PublicError::new(
                ErrorCode::InvalidArgument,
                format!("curated slug {:?} has an empty display name", entry.slug),
            ));
        }
        if !displays.insert(display.clone()) {
            return Err(PublicError::new(
                ErrorCode::InvalidArgument,
                format!("curated display name {display:?} appears twice"),
            )
            .detail(
                "a display name is how a strategy is addressed by name, so it has to be unique \
                 within the catalog; give one of the two a `display`",
            ));
        }
        if let Some([low, high]) = curated.bands.get(&CuratedPack::band_for(entry)).copied()
            && (entry.sort < low || entry.sort > high)
        {
            return Err(PublicError::new(
                ErrorCode::InvalidArgument,
                format!(
                    "{:?}: sort {} is outside the {}-{} band for {} (handbook §2.1 Z4)",
                    entry.slug,
                    entry.sort,
                    low,
                    high,
                    CuratedPack::band_for(entry)
                ),
            ));
        }

        let text = match presets.read_preset(&entry.source, &entry.name) {
            Ok(text) => text,
            Err(error) => {
                // G8: the allowlist names something the pinned source does not hold. That is a
                // maintainer error, not an upstream gap, so the build refuses rather than dropping it.
                absent.push(format!(
                    "{}: {}",
                    entry.slug,
                    error.detail.unwrap_or(error.message)
                ));
                continue;
            }
        };

        // G1/G2/G3/G4 are read off the scan so that a failure can name the rule without a spec.
        let requirements = z2preset::scan(&text, &entry.name)
            .map_err(|error: PresetError| error.to_public())
            .map_err(add_slug(&entry.slug))?;
        // The strategy's own Lua, resolved before the gates because G2 has to know which names the
        // module defines: a preset that calls `stall_arm` is only buildable when the module that
        // defines it is part of the same entry.
        let lua_module = match entry.lua.as_deref() {
            None => None,
            Some(file) => {
                let bytes = assets.read_asset(file).map_err(|error| {
                    PublicError::new(
                        ErrorCode::InvalidArgument,
                        format!("{}: its Lua module {file:?} cannot be read", entry.slug),
                    )
                    .detail(error.detail.unwrap_or(error.message))
                })?;
                let functions = lua_functions(&bytes).map_err(|reason| {
                    PublicError::new(
                        ErrorCode::InvalidArgument,
                        format!("{}: its Lua module {file:?} {reason}", entry.slug),
                    )
                })?;
                let Some(stem) = file.strip_suffix(".lua") else {
                    return Err(PublicError::new(
                        ErrorCode::InvalidArgument,
                        format!(
                            "{}: its Lua module must be a `.lua` file, not {file:?}",
                            entry.slug
                        ),
                    ));
                };
                Some(neko_domain::Nfqws2LuaModule {
                    name: stem.to_owned(),
                    asset: neko_domain::AssetRef {
                        sha256: crate::zapret::assets::digest(&bytes),
                        name: file.to_owned(),
                        size: u64::try_from(bytes.len()).unwrap_or(u64::MAX),
                    },
                    functions,
                })
            }
        };
        if let Some(reason) = gate_g2(&requirements, index, lua_module.as_ref()) {
            return Err(gate_failure(&entry.slug, "G2", reason));
        }
        if let Some(reason) = gate_g3(&requirements, &text) {
            return Err(gate_failure(&entry.slug, "G3", reason));
        }
        if let Some(reason) = gate_g4(&requirements) {
            return Err(gate_failure(&entry.slug, "G4", reason));
        }

        // G6: every reachable asset must resolve. This is the only gate that excludes.
        let missing = missing_assets(&requirements, assets);
        if !missing.is_empty() {
            exclusions.push(PackExclusion {
                slug: entry.slug.clone(),
                gate: "G6",
                reason: format!("{} asset file(s) are not in --assets-dir", missing.len()),
                missing_assets: missing,
            });
            continue;
        }

        let provenance = StrategyProvenance::Pack {
            pack_id: curated.pack_id.clone(),
            slug: entry.slug.clone(),
            source: source.upstream_ref.clone(),
            license: source.license.clone(),
            superseded: false,
        };
        let parsed =
            z2preset::parse_with_lua(&text, &entry.name, &source, provenance, assets, lua_module)
                .map_err(|error: PresetError| error.to_public())
                .map_err(add_slug(&entry.slug))?;
        // G1's structural half: V1–V6 on the built spec.
        let mut spec = parsed.spec;
        // The id is **derived from the slug**, not minted. `ZapretStrategyId::new()` is a UUIDv7 and
        // therefore differs on every build, which would make the artifact unreproducible for a reason
        // nobody could see in a diff — the one field in the pack that is not a fact about the strategy.
        // §22.7 asks for a reproducible pack; a pack whose bytes change on every run cannot be
        // `grep`-ed, cached or compared, and `zapret-pack-check` would fail every time.
        //
        // Deriving it rather than nil-ing it keeps the value a usable row id (the store inserts a new
        // pack row with the spec's own id) and makes re-installing the same pack reuse the same one.
        spec.id = slug_id(&entry.slug);
        spec.validate()
            .map_err(|invalid| gate_failure(&entry.slug, "G1", invalid.to_string()))?;
        collected.push((entry.clone(), spec));
    }

    if !absent.is_empty() {
        return Err(PublicError::new(
            ErrorCode::InvalidArgument,
            "curated.toml names presets the pinned source does not contain (G8)",
        )
        .detail(absent.join("; ")));
    }

    // Deterministic order: by slug for strategies, by (sha256, name) for assets.
    collected.sort_by(|a, b| a.0.slug.cmp(&b.0.slug));
    let mut assets_by_digest: BTreeMap<String, PackAsset> = BTreeMap::new();
    let mut strategies: Vec<PackStrategy> = Vec::with_capacity(collected.len());
    for (entry, spec) in collected {
        for asset in pack_assets(&spec) {
            let bytes = assets.read_asset(&asset.name)?;
            if bytes.len() > MAX_PACK_ASSET_BYTES {
                return Err(PublicError::new(
                    ErrorCode::InvalidArgument,
                    format!(
                        "asset {:?} is {} bytes, above the {} byte pack cap (G6)",
                        asset.name,
                        bytes.len(),
                        MAX_PACK_ASSET_BYTES
                    ),
                ));
            }
            let digest = hex::encode(crate::zapret::assets::digest(&bytes));
            assets_by_digest
                .entry(digest.clone())
                .or_insert_with(|| PackAsset {
                    t: "asset".to_owned(),
                    sha256: digest,
                    kind: asset_kind_name(&spec, &asset.name).to_owned(),
                    name: asset.name.clone(),
                    b64: {
                        use base64::Engine as _;
                        base64::engine::general_purpose::STANDARD.encode(&bytes)
                    },
                });
        }
        strategies.push(PackStrategy {
            t: "strategy".to_owned(),
            slug: entry.slug.clone(),
            // The record's `name` is the *display* name `z2preset::parse` already stamped on the spec
            // (`ADR-0085`), read back rather than recomputed so the pack record and the spec cannot
            // drift. `entry.name` is the upstream name the slug is derived from, so writing it here
            // would leave a pack install and a fixture import spelling the same strategy two ways.
            name: spec.name.clone(),
            sort: entry.sort,
            label: entry.label.clone(),
            origin: Some(PackOrigin {
                source: entry.source.clone(),
                upstream: entry.name.clone(),
            }),
            spec,
        });
    }
    let assets: Vec<PackAsset> = assets_by_digest.into_values().collect();

    let header = PackHeader {
        pack: PACK_NAME.to_owned(),
        format: PACK_FORMAT,
        id: curated.pack_id.clone(),
        source: curated.source.clone(),
        lua: PackLua {
            version: index.lua_version(),
            compat: index.compat_ver(),
        },
    };
    let bytes = encode(&header, &assets, &strategies)?;
    if bytes.len() > MAX_PACK_DEFLATED_BYTES {
        return Err(PublicError::new(
            ErrorCode::Internal,
            "the strategy pack is larger than the 8 MiB cap (G7)",
        )
        .detail(format!(
            "{} bytes after deflate; raising the cap is an ADR (handbook §10.3)",
            bytes.len()
        )));
    }
    Ok(PackBuild {
        bytes,
        header,
        strategies,
        assets,
        exclusions,
        absent,
    })
}

/// A stable [`ZapretStrategyId`] for `slug`.
///
/// SHA-256 of the slug, first 16 bytes, stamped as a version-8 (custom) UUID so the value declares
/// that it is derived rather than claiming to be a v7 timestamp that it is not. The collision space is
/// the slug space: two strategies with the same slug are the same strategy (§10.5 reconciles by slug),
/// so the only way to collide is to have already collided on identity.
fn slug_id(slug: &str) -> neko_domain::ZapretStrategyId {
    let digest = crate::zapret::assets::digest(slug.as_bytes());
    let mut bytes = [0u8; 16];
    bytes.copy_from_slice(&digest[..16]);
    bytes[6] = (bytes[6] & 0x0f) | 0x80;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    neko_domain::ZapretStrategyId::from_uuid(uuid::Uuid::from_bytes(bytes))
}

/// Serialize the three record kinds in the fixed field order.
fn encode(
    header: &PackHeader,
    assets: &[PackAsset],
    strategies: &[PackStrategy],
) -> Result<Vec<u8>, PublicError> {
    let mut text = String::new();
    text.push_str(&serde_json::to_string(header).map_err(|error| serialize_error(&error))?);
    text.push('\n');
    for asset in assets {
        text.push_str(&serde_json::to_string(asset).map_err(|error| serialize_error(&error))?);
        text.push('\n');
    }
    for strategy in strategies {
        text.push_str(&serde_json::to_string(strategy).map_err(|error| serialize_error(&error))?);
        text.push('\n');
    }
    let mut encoder = DeflateEncoder::new(Vec::new(), Compression::default());
    encoder
        .write_all(text.as_bytes())
        .map_err(|error| malformed(format!("deflate failed: {error}")))?;
    encoder
        .finish()
        .map_err(|error| malformed(format!("deflate failed: {error}")))
}

fn serialize_error(error: &serde_json::Error) -> PublicError {
    PublicError::new(ErrorCode::Internal, "a pack record could not be serialized")
        .detail(error.to_string())
}

fn add_slug(slug: &str) -> impl Fn(PublicError) -> PublicError + '_ {
    move |error| {
        let detail = error.detail.unwrap_or(error.message.clone());
        PublicError::new(
            error.code,
            format!("curated entry {slug:?} could not be converted"),
        )
        .detail(detail)
    }
}

fn gate_failure(slug: &str, gate: &str, reason: String) -> PublicError {
    PublicError::new(ErrorCode::InvalidArgument, format!("{slug} fails {gate}")).detail(reason)
}

/// G2 — every called function is in the pinned index and is not a debug module.
///
/// The gate has a second half, and it is the same rule: a name the strategy depends on must be one the
/// pinned Lua actually provides. A **blob** defined by `lua/custom_funcs.lua` fails that rule exactly
/// as an unknown function does — the file that creates it is not in the image's `lua/` — and the
/// failure would otherwise appear at run time as an engine whose desync refers to a global that does
/// not exist. It is reported here for the same reason the function half is: the fix is a pin, not a
/// strategy.
fn gate_g2(
    requirements: &z2preset::PresetRequirements,
    index: &dyn LuaIndex,
    lua: Option<&neko_domain::Nfqws2LuaModule>,
) -> Option<String> {
    // A name the strategy's own module defines is a resolution, not an unknown: the compiler emits
    // `--lua-init` for that module and the engine finds the function there. Everything else is
    // checked against the pinned index exactly as before.
    if !requirements.lua_defined_blobs.is_empty() {
        return Some(format!(
            "{} is created by `lua/custom_funcs.lua`, which is not in the image's pinned Lua ({}); \
             the strategy would reference a blob the engine never defines",
            requirements
                .lua_defined_blobs
                .iter()
                .map(|name| format!("`{name}`"))
                .collect::<Vec<_>>()
                .join(", "),
            index.lua_version()
        ));
    }
    for function in &requirements.lua_functions {
        match index.module_of(function) {
            Some(LuaModuleKind::Runtime) => {}
            Some(LuaModuleKind::Debug) => {
                return Some(format!(
                    "`{function}` lives in a debug module and a strategy may not depend on it"
                ));
            }
            // The strategy's own module is a resolution, not an unknown name.
            None if lua
                .is_some_and(|module| module.functions.iter().any(|own| own == function)) => {}
            None => {
                return Some(format!(
                    "`{function}` is not in the pinned zapret2 Lua index (lua_compat_ver {})",
                    index.compat_ver()
                ));
            }
        }
    }
    None
}

/// The global function names a strategy-owned Lua module defines.
///
/// # Why the bytes are the source of truth
///
/// The alternative is a list in `curated.toml` naming what the module exports, and it would be a
/// second copy of a fact the file already carries — one that goes stale the moment the module is
/// edited, in the direction that hurts (G2 would keep accepting a name the module no longer defines,
/// and the strategy would fail at activation with the pack installed and nothing to point at).
///
/// # What counts as an export
///
/// A statement starting with `function <identifier>(`. That deliberately excludes:
///
/// * `local function f(` — a file-local helper, which `--lua-desync` cannot reach;
/// * `function a.b(` / `function a:b(` — a field on a table, likewise not a global name;
/// * `function<something>` with no separating space, which is not a definition at all.
///
/// Comments are skipped, so a module may document a function it does not define.
///
/// # Errors
///
/// `Err` with a reason to append to the caller's message: the bytes are not UTF-8, or no global
/// function was found. The second is not pedantry — an entry that names a module and exports nothing
/// is a maintainer error, and failing here names it, whereas the alternative is a G2 refusal for each
/// `--lua-desync` in turn that says nothing about the module.
fn lua_functions(bytes: &[u8]) -> Result<Vec<String>, String> {
    let text = std::str::from_utf8(bytes).map_err(|_| "is not UTF-8 text")?;
    let mut found: Vec<String> = Vec::new();
    for raw in text.lines() {
        let line = raw.trim_start();
        if line.starts_with("--") {
            continue;
        }
        let Some(rest) = line.strip_prefix("function") else {
            continue;
        };
        // `functionfoo` is an identifier, not a definition.
        let Some(rest) = rest.strip_prefix([' ', '\t']) else {
            continue;
        };
        let Some((name, _)) = rest.trim_start().split_once('(') else {
            continue;
        };
        let name = name.trim_end();
        if is_lua_identifier(name) {
            found.push(name.to_owned());
        }
    }
    found.sort();
    found.dedup();
    if found.is_empty() {
        return Err("defines no global function".to_owned());
    }
    Ok(found)
}

/// `true` when `name` is a Lua identifier: a letter or `_`, then letters, digits or `_`.
fn is_lua_identifier(name: &str) -> bool {
    let mut chars = name.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    (first.is_ascii_alphabetic() || first == '_')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// G3 — no `circular` orchestrator, and no inbound window this IR cannot express.
///
/// `--in-range` used to be refused here, because the capture steered outbound packets only and an
/// inbound instance would have been dead weight the author could not see. That is no longer true:
/// [`neko_domain::WindowSpec::inbound`] exists and `capture::ruleset` renders a second chain from it,
/// so a directed `--in-range` is a requirement this pipeline **meets** — refusing it now would refuse
/// the vendored `bobr` strategy for a reason that stopped applying.
///
/// `--wf-*-in` is still refused, and for a reason that did not change: it declares an inbound *port
/// set* that may differ from the outbound one, and the IR carries a single set. Accepting it would
/// steer the wrong ports and look like success.
fn gate_g3(requirements: &z2preset::PresetRequirements, text: &str) -> Option<String> {
    if !requirements.wf_in.is_empty() {
        return Some(format!(
            "{} declares an inbound window of its own, and the IR carries one port set for both \
             directions",
            requirements.wf_in.join(", ")
        ));
    }
    if text.contains("circular") {
        return Some("`circular` orchestrators are excluded in the MVP".to_owned());
    }
    None
}

/// G4 — a capture window exists and is not wider than the NFQUEUE budget.
fn gate_g4(requirements: &z2preset::PresetRequirements) -> Option<String> {
    if requirements.window_empty {
        return Some("the preset declares no --wf-tcp-out/--wf-udp-out".to_owned());
    }
    for (transport, ports) in [
        ("tcp", requirements.window_tcp_ports),
        ("udp", requirements.window_udp_ports),
    ] {
        if ports > MAX_WINDOW_PORTS {
            return Some(format!(
                "the {transport} window covers {ports} ports, above the {MAX_WINDOW_PORTS} cap"
            ));
        }
    }
    None
}

/// The files a preset needs that no asset resolver has.
fn missing_assets(
    requirements: &z2preset::PresetRequirements,
    assets: &mut dyn AssetResolver,
) -> Vec<String> {
    let mut missing: Vec<String> = Vec::new();
    for name in &requirements.blob_files {
        if assets.resolve_asset(AssetKind::Payload, name).is_err() && !missing.contains(name) {
            missing.push(name.clone());
        }
    }
    for name in &requirements.list_files {
        let resolvable = assets.resolve_asset(AssetKind::Hostlist, name).is_ok()
            || assets.resolve_asset(AssetKind::Ipset, name).is_ok();
        if !resolvable && !missing.contains(name) {
            missing.push(name.clone());
        }
    }
    missing
}

// ---------------------------------------------------------------------------------------------
// Asset plumbing
// ---------------------------------------------------------------------------------------------

/// The assets a spec references, in a stable order.
fn pack_assets(spec: &ZapretStrategySpec) -> Vec<neko_domain::AssetRef> {
    let mut out: Vec<neko_domain::AssetRef> = Vec::new();
    for asset in spec.hostlists.iter().chain(spec.payloads.iter()) {
        if !out.contains(asset) {
            out.push(asset.clone());
        }
    }
    if let Some(program) = &spec.nfqws2 {
        for profile in &program.profiles {
            for asset in profile
                .filter
                .hostlist
                .iter()
                .chain(profile.filter.hostlist_exclude.iter())
                .chain(profile.filter.ipset.iter())
                .chain(profile.filter.ipset_exclude.iter())
            {
                if !out.contains(asset) {
                    out.push(asset.clone());
                }
            }
        }
        for blob in &program.blobs {
            // A blob whose bytes are a file. Inline hex has nothing to pack: it is already text.
            if let neko_domain::Nfqws2BlobSource::Asset { asset } = &blob.source
                && !out.contains(asset)
            {
                out.push(asset.clone());
            }
        }
        // A strategy-owned Lua module travels with the strategy for the same reason a blob does: the
        // pack is what a machine that has never seen the upstream corpus installs from, and the
        // compiler's `--lua-init=@/zapret/<file>` names a file this list materialises.
        for module in &program.lua {
            if !out.contains(&module.asset) {
                out.push(module.asset.clone());
            }
        }
    }
    out
}

/// The kind to look an asset up under: a blob is a payload, everything else is decided by its own ref.
fn asset_kind_of(spec: &ZapretStrategySpec, name: &str) -> AssetKind {
    if let Some(program) = &spec.nfqws2
        && program.blobs.iter().any(|blob| {
            matches!(&blob.source, neko_domain::Nfqws2BlobSource::Asset { asset } if asset.name == name)
        })
    {
        return AssetKind::Payload;
    }
    if let Some(profile) = spec
        .nfqws2
        .as_ref()
        .and_then(|program| program.profiles.first())
    {
        if profile
            .filter
            .hostlist
            .iter()
            .chain(profile.filter.hostlist_exclude.iter())
            .any(|asset| asset.name == name)
        {
            return AssetKind::Hostlist;
        }
        if profile
            .filter
            .ipset
            .iter()
            .chain(profile.filter.ipset_exclude.iter())
            .any(|asset| asset.name == name)
        {
            return AssetKind::Ipset;
        }
    }
    AssetKind::Hostlist
}

fn asset_kind_name(spec: &ZapretStrategySpec, name: &str) -> &'static str {
    match asset_kind_of(spec, name) {
        AssetKind::Hostlist => "hostlist",
        AssetKind::Ipset => "ipset",
        AssetKind::Payload => "payload",
    }
}

// ---------------------------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------------------------

#[cfg(test)]
mod tests;
