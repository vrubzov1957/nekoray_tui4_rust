//! The zapret control surface (handbook §9.1, §9.3, §9.4, §14).
//!
//! This module is where a user's intent about the raw tier becomes a series of typed operations:
//! import a strategy, list the catalog, enable one, test it, stop it. It is the layer §14.1 assigns
//! to "the control layer", which is why the detection and conversion of a pasted `.bat` happen here
//! rather than in the CLI that calls it — a TUI, an HTTP route and a one-shot command must all take
//! the same path through the same converter, or the three will eventually disagree about what a
//! strategy means.
//!
//! Importing a whole directory ([`ZapretService::import_directory`]) is the same path taken once per
//! file, for the same reason: an upstream release unpacks to a folder of scripts, and a batch that
//! converted them by some other route would be a second converter to keep in agreement with this one.
//!
//! # Why the engine is reached through the coordinator
//!
//! [`ZapretService`] holds a [`RuntimeHandle`] and never builds an engine itself. That is not
//! ceremony: handbook §1 п.11's exclusion between the TUN plane and the raw tier is enforced inside
//! the coordinator's actor, because the coordinator is the only thing that knows whether TUN is
//! live. A service that started `nfqws`/`zapretd` on its own would be able to put the raw tier up
//! while a TUN profile was already capturing, which is exactly the combination ADR-0030 refuses on
//! every platform. The one thing this module adds on top of [`RuntimeHandle::zapret_apply`] is
//! §9.3's steps 1-4 (load the spec, resolve the tier, compile) and steps 7-8 (the database write and
//! the snapshot).
//!
//! # What this module deliberately does not do
//!
//! It does not write to the `zapret_assets` index table. The bytes a strategy references are
//! materialised into the content-addressed catalog directory by the importer, and the engine reads
//! them from there; the index is a *view* over what the catalog holds, for a catalog screen that
//! does not exist yet. Recording rows nothing reads would be bookkeeping that can only drift, so it
//! is left out and named in `project.json` instead.

use neko_domain::{
    CapabilityTier, EngineFamily, ErrorCode, GroupId, GroupKind, PlatformMask, PublicError,
    RawEngineKind, RuntimeSnapshot, ServerId, StrategyProvenance, TestOutcome,
    ZapretEngineSnapshot, ZapretEngineStatus, ZapretStrategyId, ZapretStrategySpec,
    ZapretStrategySummary, ZapretTestDegree,
};
use neko_import::zapret::{
    ZapretSource,
    assets::CatalogAssets,
    batconv::{self, ConvertOptions, FLOWSEAL_SOURCE},
    codec, detect_source,
};
use neko_platform::AppPaths;
use neko_runtime::{
    RuntimeHandle, ports,
    zapret::{
        Carrier, CompileTarget, ExitNetwork, ExitRun, compile, exit, referenced_assets,
        tester::{HttpsProbe, ProbeRoute, ZapretTestConfig, ZapretTestReport, ZapretTester},
    },
};
use neko_store::DbHandle;
use serde::{Deserialize, Serialize};
use std::{
    net::{Ipv4Addr, TcpListener},
    path::{Path, PathBuf},
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use tokio_util::sync::CancellationToken;

/// The group a strategy lands in when the caller names none.
pub const DEFAULT_GROUP: &str = "zapret";

/// The group a pack installs into (handbook §10.5 п.2).
///
/// It is the same `Zapret` group the `.bat` importer uses — a pack install and a folder import differ
/// in where the strategies came from, not in where they live (handbook §2.1 Z3: one virtual group, the
/// engine is a badge).
pub const PACK_GROUP: &str = DEFAULT_GROUP;

/// The upstream tag recorded for a `.bat` the user supplied from somewhere unknown.
///
/// A user's own file makes no version claim, and inventing `1.10.3` would put a false statement in
/// the stored provenance — which is precisely what `StrategyProvenance::BatConvert`'s tag field
/// exists to prevent.
pub const UNKNOWN_TAG: &str = "user-supplied";

/// Wall-clock milliseconds, for the columns that carry a timestamp.
fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .ok()
        .and_then(|since_epoch| i64::try_from(since_epoch.as_millis()).ok())
        .unwrap_or_default()
}

// =============================================================================================
// Requests and results
// =============================================================================================

/// What one `pack install` did (handbook §10.5 п.7).
///
/// The four counts are the sentence the CLI prints and the notice the TUI will show, and all four are
/// separate because they answer different questions: `added` is growth, `replaced` is an upgrade,
/// `unchanged` is a second install of the same pack (the idempotence §10.5 requires), and `superseded`
/// is a curation decision the user should see rather than discover.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ZapretPackInstallReport {
    /// The pack's own revision (`"2026.10.6"`), so an operator can tell which pack produced this.
    pub pack_id: String,
    pub group_id: GroupId,
    pub group_name: String,
    pub group_created: bool,
    pub added: usize,
    pub replaced: usize,
    pub unchanged: usize,
    pub superseded: usize,
    /// How many distinct assets the pack carried. Not a count of writes: content addressing makes a
    /// re-materialise a no-op, and reporting it as a write would be a claim about the disk.
    pub assets: usize,
    /// Strategies the seeding filter declined to install, with the measurement that says why.
    pub skipped: Vec<ZapretSkip>,
}

/// What a pack holds, for `nekotui zapret pack install --dry-run`.
///
/// Decoding is exposed here rather than in the CLI because the pack format belongs to
/// `neko-import`, which the binary does not depend on; the control layer is the boundary that already
/// re-exports everything a caller needs from the format.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ZapretPackPreview {
    pub pack_id: String,
    pub format: u32,
    pub lua_compat: u32,
    pub lua_version: String,
    pub strategies: usize,
    pub assets: usize,
    /// `(slug, sort, label)` per strategy, in pack order.
    pub entries: Vec<(String, i64, String)>,
}

/// The vendored strategy pack, embedded in this binary (handbook §20.2, §20.3; ADR-0081).
///
/// `xtask zapret-pack` builds `packaging/zapret-pack/flowseal/pack-v1.jsonl.deflate` from the pinned corpus
/// and commits it; this is that file, so a user gets the strategies offline from the release they
/// already downloaded. It is **not** in the archive as a separate file (§20.2) — embedding it is what
/// makes `nekotui zapret pack install` work with no argument and no network.
///
/// The path is relative to this source file: `crates/neko-control/src/zapret.rs` → repo root is three
/// levels up. A build whose pack is missing fails here rather than at install time.
pub const EMBEDDED_PACK: &[u8] =
    include_bytes!("../../../packaging/zapret-pack/flowseal/pack-v1.jsonl.deflate");

impl ZapretPackPreview {
    /// Decode `bytes` far enough to describe the pack. Writes nothing.
    ///
    /// # Errors
    ///
    /// The same decode errors [`ZapretService::pack_install`] reports.
    pub fn decode(bytes: &[u8]) -> Result<Self, PublicError> {
        let pack = neko_import::zapret::pack::Pack::decode(bytes)?;
        Ok(Self {
            pack_id: pack.header.id,
            format: pack.header.format,
            lua_compat: pack.header.lua.compat,
            lua_version: pack.header.lua.version,
            strategies: pack.strategies.len(),
            assets: pack.assets.len(),
            entries: pack
                .strategies
                .iter()
                .map(|strategy| (strategy.slug.clone(), strategy.sort, strategy.label.clone()))
                .collect(),
        })
    }
}

impl ZapretPackInstallReport {
    /// The one-line summary §10.5 п.7 asks for.
    #[must_use]
    pub fn summary(&self) -> String {
        format!(
            "pack {}: добавлено {}, заменено {}, без изменений {}, помечено устаревшими {} ({} assets)",
            self.pack_id, self.added, self.replaced, self.unchanged, self.superseded, self.assets
        )
    }
}

/// What to import, and where it came from.
#[derive(Debug, Clone)]
pub struct ZapretImportRequest {
    /// The name recorded as the source, and used to derive a strategy name when none is given.
    pub source_file: String,
    /// The buffer itself.
    pub text: String,
    /// The path it was read from, when there is one. The importer uses it to classify a `.bat`, and
    /// its directory to find the list files the strategy references.
    pub path: Option<PathBuf>,
    /// Overrides the name derived from `source_file`.
    pub name: Option<String>,
    /// Target group name; [`DEFAULT_GROUP`] when `None`. Created when it does not exist.
    pub group: Option<String>,
    /// Recorded in the provenance. [`UNKNOWN_TAG`] when `None`.
    pub upstream_tag: Option<String>,
    /// Extra directories searched for the assets a `.bat` references, after the source file's own
    /// directory and its `lists/`/`bin/` subdirectories.
    ///
    /// This exists because a `.bat` on its own is not a strategy: it names the list files and payload
    /// blobs it needs, and the converter refuses rather than guesses when one is missing. The
    /// committed fixture corpus keeps the two apart on purpose — `fixtures/zapret/bat/` holds the
    /// scripts and `fixtures/zapret/assets/` holds the payloads, so that one copy of each payload
    /// serves every strategy that references it — and a user who unzipped an upstream release
    /// somewhere unusual has the same problem for the same reason.
    pub extra_asset_dirs: Vec<PathBuf>,
    /// The supplier the display name is bracketed with (ADR-0086); [`FLOWSEAL_SOURCE`] when `None`.
    ///
    /// Passed in rather than derived from the file, because "who wrote this" is not recoverable from
    /// a name: `ZapretGUI` ships presets it wrote next to ones it republished from bol-van, in one
    /// directory. The caller importing a known corpus is the only party that knows which is which.
    pub source: Option<String>,
}

impl ZapretImportRequest {
    /// A request for `text` read from `path`.
    #[must_use]
    pub fn from_path(path: &Path, text: String) -> Self {
        Self {
            source_file: path.file_name().map_or_else(
                || path.display().to_string(),
                |name| name.to_string_lossy().into_owned(),
            ),
            text,
            path: Some(path.to_path_buf()),
            name: None,
            group: None,
            upstream_tag: None,
            extra_asset_dirs: Vec::new(),
            source: None,
        }
    }

    /// A request for `text` pasted from somewhere with no path — §15.2's paste path.
    #[must_use]
    pub fn from_text(source_file: impl Into<String>, text: String) -> Self {
        Self {
            source_file: source_file.into(),
            text,
            path: None,
            name: None,
            group: None,
            upstream_tag: None,
            extra_asset_dirs: Vec::new(),
            source: None,
        }
    }

    /// The tag to record.
    fn tag(&self) -> String {
        self.upstream_tag
            .clone()
            .unwrap_or_else(|| UNKNOWN_TAG.to_owned())
    }

    /// The supplier to record.
    fn supplier(&self) -> String {
        self.source
            .clone()
            .unwrap_or_else(|| FLOWSEAL_SOURCE.to_owned())
    }
}

/// What an import produced.
#[derive(Debug, Clone)]
pub struct ZapretImportOutcome {
    /// The **row's** id. On a fresh import this is the id the converter minted; when the group
    /// already held a strategy of this name it is that row's id, because the import replaced it
    /// rather than adding a second one.
    pub id: ZapretStrategyId,
    pub group_id: GroupId,
    pub group_name: String,
    /// The group did not exist and was created by this import.
    pub group_created: bool,
    /// The group already held a strategy of this name, and this import rewrote that row.
    ///
    /// Reported rather than swallowed: re-running an import over an unchanged release is the normal
    /// way to pick up an upstream update, and "imported 22 of 22" must not be read as "the catalog
    /// doubled".
    pub replaced: bool,
    /// The name of the file the buffer came from, which is not always the strategy's name: a batch
    /// import of `general (ALT).bat` with `--name` unset keeps the file's name, but a caller may
    /// override it, and a report that showed only one of the two would be unable to say which file
    /// a failure belonged to.
    pub source_file: String,
    pub name: String,
    pub tier: CapabilityTier,
    pub platforms: PlatformMask,
    /// Files copied into the catalog while converting, by the name the strategy refers to them by.
    pub assets: Vec<String>,
    /// Non-fatal fidelity notes from the converter, already formatted.
    pub warnings: Vec<String>,
}

/// The defaults a batch import applies to every file it reads.
///
/// A batch cannot carry a per-file `--name`, so this type is narrower than
/// [`ZapretImportRequest`] on purpose: what it holds is exactly what is meaningful to repeat.
#[derive(Debug, Clone, Default)]
pub struct ZapretImportDefaults {
    /// Target group name; [`DEFAULT_GROUP`] when `None`. Created once, then reused.
    pub group: Option<String>,
    /// Recorded in the provenance of every imported file. [`UNKNOWN_TAG`] when `None`.
    pub upstream_tag: Option<String>,
    /// Extra asset directories, as in [`ZapretImportRequest::extra_asset_dirs`].
    pub extra_asset_dirs: Vec<PathBuf>,
    /// Supplier recorded in every display name, as in [`ZapretImportRequest::source`].
    pub source: Option<String>,
    /// Per-file supplier overrides, as `(file-name prefix, supplier)`, first match winning.
    ///
    /// This exists because a corpus can hold two authors in one directory. `ZapretGUI` publishes
    /// the complete `winws1_builtin` corpus in one flat folder, and nine of its 149 files are its
    /// **republication** of bol-van's own presets (`original_bolvan*`, ADR-0081). A batch that could
    /// only name one supplier would either label bol-van's recipes as `ZapretGUI`'s or force the
    /// caller back to one import per file — and one process per file is what made a 149-file import
    /// look like a hang rather than a job.
    ///
    /// The prefix is matched against the file name, not the path, so the rule survives the corpus
    /// being walked from a different directory.
    pub source_prefixes: Vec<(String, String)>,
    /// Install a strategy the project has measured as bad, instead of skipping it.
    ///
    /// Off by default, and it belongs to the *defaults* rather than to a parameter because it is
    /// exactly that: what a batch does with every file it reads. `true` is the re-check path — the
    /// filter must never become a dump from which nothing can be recovered.
    pub include_skipped: bool,
}

impl ZapretImportDefaults {
    /// The supplier for one file: the first matching prefix rule, else [`Self::source`].
    #[must_use]
    pub fn supplier_for(&self, file_name: &str) -> Option<String> {
        self.source_prefixes
            .iter()
            .find(|(prefix, _)| file_name.starts_with(prefix.as_str()))
            .map(|(_, supplier)| supplier.clone())
            .or_else(|| self.source.clone())
    }
}

/// One file a batch import refused, and why.
#[derive(Debug, Clone)]
pub struct ZapretBatchFailure {
    /// The file's name, as a report can name it.
    pub file: String,
    /// The converter's or the store's own words, not a summary of them.
    pub reason: String,
}

/// One strategy a seed **left out on purpose**, because the project has already measured it.
///
/// Deliberately a different type from [`ZapretBatchFailure`], and a different bucket in the report:
/// a failure is a file that should have installed and did not, and it is the caller's problem. A skip
/// is the filter doing its job, and a command that exits non-zero over one would teach a user to
/// ignore the exit code.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ZapretSkip {
    /// The file the strategy would have come from, or the pack slug for a packed one.
    pub source_file: String,
    /// The name it would have carried — the name a user would have looked for, so a report can say
    /// what is missing in the vocabulary of the list rather than of the corpus.
    pub name: String,
    pub engine: EngineFamily,
    /// The verdict the file records — one value more than [`TestOutcome`] has.
    ///
    /// Carried rather than flattened into the outcome, because `broken-by-conversion` says the
    /// strategy is sound and *we* broke it. Printing `unusable` over that would be the same mistake
    /// this whole filter exists to stop: a row that reads as a measurement of the strategy when the
    /// measurement is of our own importer.
    pub verdict: neko_import::zapret::known_bad::Verdict,
    /// The project's own words, quoted from `known-bad.toml`.
    ///
    /// Quoted rather than rephrased: this is the same string a `test_reason` column would carry, and
    /// two phrasings of one measurement is two truths waiting to disagree.
    pub reason: String,
    /// When and how it was measured, so a reader can tell "bad" from "we did not know how to test it
    /// yet" — which is the question this whole file exists to keep answerable.
    pub evidence: String,
}

/// The seeding filter: what the project has measured and will not install.
///
/// # Why a filter rather than a corpus edit
///
/// The vendored corpora stay complete and `curated*.toml` keeps every entry. A row is simply not
/// written, so the measurement that produced a verdict can be superseded by a better one without
/// anyone re-deriving what the corpus should contain — and `--include-skipped` (or deleting the entry
/// from `packaging/zapret-pack/known-bad.toml`) puts the row back.
///
/// # Why it lives here and not in the pack builder
///
/// A pack must be built from the full allowlist: if the filter ran at build time, "skip when seeding"
/// would silently become "skip in the artifact", and the artifact would stop being a faithful
/// conversion of the pinned corpus. Both seeding paths — the `.bat` importer and the pack installer —
/// are in this module, which is why one instance serves both.
///
/// # What it does not decide
///
/// It does not touch a row that is already installed. A strategy that becomes known-bad after it was
/// seeded is left alone on a re-install (the pack reports it `superseded`, never deleted), because
/// deleting a row a user may have pointed an exit at is a bigger act than declining to add one.
#[derive(Debug, Clone)]
pub struct SeedFilter {
    known: neko_import::zapret::known_bad::KnownBad,
    include_skipped: bool,
}

impl SeedFilter {
    /// The committed list, plus the one flag that overrides it.
    #[must_use]
    pub fn embedded(include_skipped: bool) -> Self {
        Self {
            known: neko_import::zapret::known_bad::KnownBad::embedded(),
            include_skipped,
        }
    }

    /// A filter over a list the caller supplies.
    ///
    /// Every seeding path uses [`Self::embedded`]; this exists so the *wiring* — that a corpus file
    /// and a packed strategy are both answered from a list, with the entry's verdict and evidence
    /// carried into the report — can be tested against a list the test controls. A test that pinned
    /// the committed file's contents instead would make the file unfixable: emptying it, which is
    /// what fixing the defects it recorded requires, would read as a regression. Iteration 70 is
    /// that case — the file went to zero entries and two tests failed for saying "five".
    #[cfg(test)]
    #[must_use]
    pub(crate) fn new(
        known: neko_import::zapret::known_bad::KnownBad,
        include_skipped: bool,
    ) -> Self {
        Self {
            known,
            include_skipped,
        }
    }

    /// `true` when nothing can be skipped, so a caller may say so instead of reporting an empty list.
    #[must_use]
    pub fn is_open(&self) -> bool {
        self.include_skipped || self.known.is_empty()
    }

    /// The decision for one strategy, given the corpus's own coordinates for it.
    fn check(
        &self,
        source: &str,
        engine: EngineFamily,
        upstream: &str,
        source_file: String,
        name: String,
    ) -> Option<ZapretSkip> {
        if self.include_skipped {
            return None;
        }
        let entry = self.known.find(source, engine, upstream)?;
        Some(ZapretSkip {
            source_file,
            name,
            engine,
            verdict: entry.verdict,
            reason: entry.reason.clone(),
            evidence: entry.evidence.clone(),
        })
    }

    /// The decision for one `.bat`/`.txt` corpus file, before it is converted.
    ///
    /// `None` for anything that is not a corpus profile: a `zapret://` link is a strategy the *user*
    /// supplied, and the file is written in the vocabulary of the vendored corpus. Filtering by a name
    /// that a link happens to share would be answering a question nobody asked.
    ///
    /// The name is `request.name` when the caller renamed the strategy, and the corpus's spelling
    /// otherwise — no exception is needed for the override, because a strategy is addressed by the
    /// name it will be stored under and this is that name.
    #[must_use]
    pub fn check_request(&self, request: &ZapretImportRequest) -> Option<ZapretSkip> {
        if self.include_skipped {
            return None;
        }
        let engine = match detect_source(&request.text, request.path.as_deref())? {
            ZapretSource::Bat | ZapretSource::Profile => EngineFamily::Nfqws1,
            ZapretSource::Uri => return None,
        };
        let supplier = request.supplier();
        let upstream = request
            .name
            .clone()
            .unwrap_or_else(|| batconv::upstream_name(&request.text, &request.source_file));
        let name = batconv::display_name_for(&request.text, &request.source_file, &supplier);
        self.check(
            &supplier,
            engine,
            &upstream,
            request.source_file.clone(),
            name,
        )
    }

    /// The decision for one strategy a pack ships.
    ///
    /// A pack built by this workspace always carries [`PackOrigin`], so the only way to reach the
    /// `None` arm is a pack produced by an older build — which `zapret-pack-check` makes impossible
    /// inside the repository.
    #[must_use]
    pub fn check_pack_strategy(
        &self,
        strategy: &neko_import::zapret::pack::PackStrategy,
    ) -> Option<ZapretSkip> {
        if self.include_skipped {
            return None;
        }
        let origin = strategy.origin.as_ref()?;
        self.check(
            &origin.source,
            strategy.spec.engine,
            &origin.upstream,
            strategy.slug.clone(),
            strategy.name.clone(),
        )
    }
}

/// What a directory import produced.
#[derive(Debug, Clone)]
pub struct ZapretBatchOutcome {
    /// The group every file was imported into, created on the first file when it did not exist.
    pub group_id: GroupId,
    pub group_name: String,
    /// The group did not exist and was created by this batch.
    pub group_created: bool,
    pub imported: Vec<ZapretImportOutcome>,
    /// Files that did not import. A batch does not abort on one bad file: the Flowseal corpus holds
    /// 22 scripts of varying vintage, and a user importing the folder wants the ones that work plus a
    /// list of the ones that do not, rather than nothing at all.
    pub failed: Vec<ZapretBatchFailure>,
    /// Files the seeding filter declined to install, with the measurement that says why.
    ///
    /// Its own bucket rather than a `failed` entry, because the two answer different questions: a
    /// failure is a file that should have installed, a skip is a strategy that should not have.
    pub skipped: Vec<ZapretSkip>,
}

impl ZapretBatchOutcome {
    /// How many files were read, in any of the three ways a file can end.
    ///
    /// Skips count: a corpus of 149 files that installs 143 and skips 6 was read completely, and a
    /// total that left them out would make the report look like six files had gone missing.
    #[must_use]
    pub fn total(&self) -> usize {
        self.imported.len() + self.failed.len() + self.skipped.len()
    }

    /// How many strategies were added to the catalog by this batch.
    #[must_use]
    pub fn added(&self) -> usize {
        self.imported
            .iter()
            .filter(|outcome| !outcome.replaced)
            .count()
    }

    /// How many already-present strategies this batch rewrote in place.
    ///
    /// Separate from [`Self::added`] because the two read completely differently to the person who
    /// ran the command: `22 added` on a catalog that already held the corpus would be a doubling.
    #[must_use]
    pub fn replaced(&self) -> usize {
        self.imported
            .iter()
            .filter(|outcome| outcome.replaced)
            .count()
    }
}

/// One zapret group with its strategies.
///
/// Serializable because it crosses the `neko-api` boundary to reach the TUI, which is the consumer
/// §15's catalog surface was specified for. `strategies` is a `Vec` rather than a map because the
/// order is the catalog's own and the UI renders it as-is.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ZapretGroup {
    pub id: GroupId,
    pub name: String,
    pub strategies: Vec<ZapretStrategySummary>,
}

/// The whole zapret catalog.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ZapretCatalog {
    pub groups: Vec<ZapretGroup>,
}

impl ZapretCatalog {
    /// `true` when no zapret group exists at all, which is the state a fresh install is in.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.groups.is_empty()
    }

    /// Total strategies across every group.
    #[must_use]
    pub fn strategy_count(&self) -> usize {
        self.groups.iter().map(|group| group.strategies.len()).sum()
    }

    /// Every strategy, flattened in group order.
    #[must_use]
    pub fn strategies(&self) -> Vec<&ZapretStrategySummary> {
        self.groups
            .iter()
            .flat_map(|group| group.strategies.iter())
            .collect()
    }

    /// Names held by more than one strategy **of the same engine**, in first-appearance order.
    ///
    /// This is the explanation behind a refusal a user otherwise cannot account for:
    /// [`ZapretService::resolve`] refuses a name that matches two strategies, and "general-alt9 names
    /// 2 strategies" is only actionable once you know the catalog holds it twice. Counting across
    /// the **whole catalog** rather than per group is deliberate, because that is the scope
    /// [`ZapretService::resolve`] searches: two groups each holding `general` make the name
    /// ambiguous exactly as much as one group holding it twice.
    ///
    /// The engine is part of the key (ADR-0086): `general ALT11 [flowseal]` on `nfqws1` beside the
    /// same name on `nfqws2` is the design, not a defect, and since the pack gives its side of each
    /// such pair a name that says which engine it runs on (`general ALT11 [flowseal·z2]`) the two are
    /// distinguishable by name as well — see [`Self::ambiguous_names`], which is the predicate that
    /// holds the catalog to it. Only two rows of **one** engine sharing a name are unselectable and
    /// worth reporting here.
    ///
    /// A catalog written before importing became idempotent can hold such a pair, and this is how
    /// that is reported rather than repaired — deleting a row the user may have chosen would be a
    /// worse answer than naming it.
    #[must_use]
    pub fn duplicated_names(&self) -> Vec<&str> {
        let mut seen: Vec<(&str, EngineFamily)> = Vec::new();
        let mut duplicated: Vec<&str> = Vec::new();
        for strategy in self.strategies() {
            let key = (strategy.name.as_str(), strategy.engine);
            if seen.contains(&key) {
                if !duplicated.contains(&key.0) {
                    duplicated.push(key.0);
                }
            } else {
                seen.push(key);
            }
        }
        duplicated
    }

    /// Names held by more than one row **whatever engine it runs on**.
    ///
    /// [`Self::duplicated_names`] asks a question about the store: two rows of one name on one engine
    /// are unselectable. This asks the question about the *user*: `nekotui zapret test "<name>"`
    /// resolves a name across the whole catalog, so a name held on two engines is refused with
    /// `names 2 strategies` — and that refusal is correct, because the two rows are different
    /// programs and one of them may be harmful (`general ALT11 [flowseal]`: reachable on `nfqws1`,
    /// harmful on `nfqws2`).
    ///
    /// Empty is the invariant a seeded catalog is expected to satisfy, and the way it is satisfied is
    /// the `display` field in `curated.toml`: the `nfqws2` side of each doubled name says so in its
    /// own name (`general ALT11 [flowseal·z2]`). The predicate lives here so that the property is
    /// **checkable** rather than merely intended — a TOML edit is a claim, this is the test of it.
    #[must_use]
    pub fn ambiguous_names(&self) -> Vec<&str> {
        let mut seen: Vec<&str> = Vec::new();
        let mut ambiguous: Vec<&str> = Vec::new();
        for strategy in self.strategies() {
            if seen.contains(&strategy.name.as_str()) {
                if !ambiguous.contains(&strategy.name.as_str()) {
                    ambiguous.push(&strategy.name);
                }
            } else {
                seen.push(&strategy.name);
            }
        }
        ambiguous
    }
}

/// What an arm produced: the tier is enabled and its placement was verified, but no strategy is
/// steering yet.
///
/// A separate type from [`ZapretEnableOutcome`] rather than an `Option` inside it, because the two
/// describe different acts and an optional field would push the distinction onto every reader. An
/// enable names **a strategy** and can report what the compiler dropped for it; an arm names none, so
/// `dropped` and `asset_count` would be fields that are structurally always empty — and a reader who
/// saw them would reasonably ask what they mean. What an arm does carry is the readiness it verified,
/// so the caller can say what was checked rather than only that something succeeded.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ZapretArmOutcome {
    /// The engine snapshot the arm wrote: `Armed`, no strategy, no engine, no pid.
    pub snapshot: ZapretEngineSnapshot,
    /// What the arm verified — the runtime, whether its daemon answers, the image, and the exits
    /// already running. Carried rather than discarded so a UI can report *what* was checked, which is
    /// the whole content of the user's request for this operation.
    pub status: ZapretExitStatus,
}

/// What an enable produced.
///
/// Serializable for the same reason the catalog is: it is the `neko-api` response the TUI's `Enter`
/// handler reads, and it carries the three things a UI has to show — which strategy went up, what
/// the engine says now, and what the compile target could not express.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ZapretEnableOutcome {
    pub strategy: ZapretStrategySummary,
    pub snapshot: ZapretEngineSnapshot,
    /// Fields the compile target could not express, already formatted. Non-empty means the engine is
    /// running something slightly different from what the strategy says, which §25 requires the
    /// caller to surface rather than hide.
    pub dropped: Vec<String>,
    /// How many files the strategy references and therefore needs staged.
    pub asset_count: usize,
    /// Where the strategy actually went.
    ///
    /// Reported rather than implied, because the answer stopped being obvious the moment there were
    /// two placements: "enabled" now means either a container exists at a loopback endpoint or the
    /// deprecated host engine is steering, and a UI that cannot tell them apart cannot explain why
    /// traffic behaves the way it does.
    pub placement: ZapretEnablePlacement,
}

/// Which placement took a strategy, and what a caller needs to say about it.
///
/// The container exit is the main path (ADR-0041) and the host engine is legacy. The variant is
/// therefore not a preference but a fact about the machine — and the legacy variant carries its
/// reason so the UI can say *why* the main path was unavailable instead of leaving the user to guess.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ZapretEnablePlacement {
    /// A container exit runs the strategy and publishes SOCKS on `endpoint`.
    ///
    /// `endpoint` is what an application — or an AUX slot — connects to. It is **inert** until
    /// something routes into it, because an AUX inbound exists only inside a running `sing-box` and
    /// `sing-box` is started for the Primary (ADR-0042 decision 1); the UI must say so rather than
    /// leave the user wondering why a running exit changed nothing.
    Exit {
        container: String,
        endpoint: String,
        strategy: String,
    },
    /// The deprecated per-platform engine steers on this host, because no container runtime could.
    ///
    /// DEPRECATED — see ADR-0044. Reached only when the container tier cannot serve at all, so that a
    /// machine without a container runtime is not left without a product (ADR-0041 decision 2).
    HostEngine {
        engine: RawEngineKind,
        reason: String,
    },
}

impl ZapretEnablePlacement {
    /// The one line a UI shows about where the strategy went.
    #[must_use]
    pub fn summary(&self) -> String {
        match self {
            Self::Exit { endpoint, .. } => format!("exit at {endpoint}"),
            Self::HostEngine { engine, .. } => {
                format!("deprecated host engine ({})", engine.display_name())
            }
        }
    }

    /// Whether this placement is the deprecated one.
    #[must_use]
    pub const fn is_deprecated(&self) -> bool {
        matches!(self, Self::HostEngine { .. })
    }
}

/// One strategy's line in a sweep: the strategy that was measured, and what the probe observed.
///
/// The measurement is the whole of the step, because the probe reaches the strategy **through the
/// exit that runs it** ([`ZapretService::plan_test_route`]) — so putting the strategy in the path is
/// part of probing it rather than something the caller does first. That was not always true: while
/// the engine was a host process, a probe of a strategy that was not running measured the incumbent
/// and reported it under the candidate's name, which is why this type used to describe an
/// activation. See [`ZapretService::sweep_step`] for why the activation is now internal.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ZapretSweepStep {
    /// The strategy as the catalog holds it *after* the observation was recorded, so the degree on
    /// it is the one that was just written rather than the one that preceded it.
    pub strategy: ZapretStrategySummary,
    pub outcome: TestOutcome,
    pub degree: ZapretTestDegree,
    /// `true` when §9.4's rate-limit returned the persisted observation and no probe ran.
    ///
    /// Carried rather than folded into the outcome because it changes what the line *means*: a
    /// cached step reports what was measured some minutes ago, and a caller that presented it as a
    /// fresh measurement would be claiming a probe that did not happen.
    pub from_cache: bool,
}

impl ZapretSweepStep {
    /// Whether this step found the strategy working, in whole.
    ///
    /// "In whole" is [`neko_domain::TestOutcome::Reachable`]'s own definition — every endpoint
    /// answered — and it is deliberately not "answered something". §25's rule against optimistic
    /// reporting decides it: a strategy that unblocks the front page and leaves the video CDN cut
    /// has not done what the user asked, and a sweep exists to tell the user which strategies did.
    #[must_use]
    pub fn is_whole(&self) -> bool {
        self.outcome == TestOutcome::Reachable
    }
}

/// How this platform captures the machine's traffic, and whether it is capturing now.
///
/// There is no separate "capture" switch on any of the three platforms, and modelling one would be
/// a lie: on macOS the `zapretd` daemon owns its own `pf` anchor, on Linux the engine's supervisor
/// installs the `nftables` rule as part of `start`, and on Windows the `WinDivert` driver is opened
/// by `winws.exe`. Enabling a strategy *is* enabling capture, so this type exists to name the
/// mechanism and report its state — which is what a UI needs in order to be honest about it —
/// rather than to offer a second toggle that would have to be kept in sync with the first.
#[derive(Debug, Clone)]
pub struct ZapretCaptureReport {
    /// The mechanism, named the way the platform names it.
    pub mechanism: &'static str,
    /// Who installs and removes it.
    pub owned_by: &'static str,
    /// Always `false`; recorded so the shape of the answer is explicit rather than implied.
    pub separate_switch: bool,
    /// Whether traffic is being captured right now.
    pub active: bool,
    /// Where the mechanism lives, in the platform's own terms.
    pub detail: String,
}

// =============================================================================================
// The service
// =============================================================================================

/// The zapret catalog and raw-tier commands.
///
/// # Read-only instances
///
/// The runtime is optional, and that is a deliberate shape rather than a convenience. A diagnostic
/// (`nekotui zapret status`, a doctor report, a `--json` dump) must be runnable **while a TUI owns
/// the runtime** — asking a user to quit their session in order to look at the catalog would make
/// the diagnostic useless exactly when it is needed. [`ZapretService::read_only`] therefore builds
/// one without a runtime, and only the two commands that change the engine refuse to run without it.
pub struct ZapretService {
    paths: AppPaths,
    db: DbHandle,
    runtime: Option<RuntimeHandle>,
    /// The base port of the distribution block, from the one owner that knows it
    /// ([`neko_platform::AppConfig::socks_port`], after the `NEKOTUI_BASE_PORT` override).
    ///
    /// Stored rather than read from the environment here, because the exit allocator must agree with
    /// the runtime's AUX listeners and the runtime got its base at startup: two readers of the same
    /// variable that happen to be called at different times is the drift `neko_domain::ports` exists
    /// to remove.
    base_port: u16,
    /// The container runtime the exits must use, exactly as `NEKOTUI_CTR_RUNTIME` names it, when the
    /// process was started with one.
    ///
    /// Resolved **once**, at the binary's edge ([`neko_runtime::zapret::runtime_from_env`]), and
    /// carried here rather than read from the environment at each detection: the interface and the
    /// daemon are separate processes, and one variable read at two instants is how they would come to
    /// disagree about which daemon holds the exits (`ADR-0150`). It is also the seam that lets a test
    /// name a runtime which resolves to nothing, so the suite sees the machine a runtime-free user
    /// has instead of reaching the live daemon.
    ///
    /// `None` means "detect it", which is what a hand-built service and every test want.
    carrier_runtime: Option<String>,
    tester: ZapretTester<HttpsProbe>,
}

impl std::fmt::Debug for ZapretService {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ZapretService")
            .field("catalog_dir", &self.paths.zapret_catalog_dir())
            .field("has_runtime", &self.runtime.is_some())
            .finish_non_exhaustive()
    }
}

impl ZapretService {
    /// Build the service around the database and the runtime.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorCode::Internal`] when the tester's TLS backend cannot be initialised, which is
    /// a defect in the build rather than anything about the user's machine.
    pub fn new(
        paths: AppPaths,
        db: DbHandle,
        runtime: RuntimeHandle,
        base_port: u16,
        carrier_runtime: Option<String>,
    ) -> Result<Self, PublicError> {
        Ok(Self {
            paths,
            db,
            runtime: Some(runtime),
            base_port,
            carrier_runtime,
            tester: ZapretTester::new(HttpsProbe::new()?, ZapretTestConfig::default()),
        })
    }

    /// Build a service that can read the catalog but cannot touch the engine.
    ///
    /// # Errors
    ///
    /// As [`Self::new`].
    pub fn read_only(
        paths: AppPaths,
        db: DbHandle,
        base_port: u16,
        carrier_runtime: Option<String>,
    ) -> Result<Self, PublicError> {
        Ok(Self {
            paths,
            db,
            runtime: None,
            base_port,
            carrier_runtime,
            tester: ZapretTester::new(HttpsProbe::new()?, ZapretTestConfig::default()),
        })
    }

    /// The runtime, or the refusal that names why there is none.
    fn runtime(&self) -> Result<&RuntimeHandle, PublicError> {
        self.runtime.as_ref().ok_or_else(|| {
            PublicError::new(
                ErrorCode::RuntimeBusy,
                "this zapret service was built without a runtime",
            )
            .detail(
                "the engine can only be started or stopped through the runtime that owns the raw \
                 tier; a read-only diagnostic cannot do it",
            )
        })
    }
}

/// The port an `exit_up` for `strategy` in `role` should re-point, when one already exists.
///
/// Three facts must agree before a port is reused, and each one is a defect that was reported when
/// it was missing:
///
/// * **The strategy and the engine** (`ADR-0086`): the same name exists once per engine, so
///   reusing by name alone re-pointed one engine's exit at the other engine's container.
/// * **The role** — the fix for the collision with a running sweep: `+` on a row whose strategy was
///   *being measured* reused the probe's port, so the channel's start removed the sweep's instrument
///   (`docker rm` by the port's name) and the sweep's teardown then removed the channel that had
///   taken the port back — `nekotui-zapret-exit-2081 is removing`, reported as "the engine refused
///   this strategy". A probe keeps its port until the measurement that started it is over; a channel
///   starts on the next free slot (ADR-0160).
/// * **A port label at all**: a container the runtime lists without one names no listener, and
///   `None` from this function is the "allocate" answer.
///
/// A **new** probe starts at the top of the block and a new channel at the bottom (ADR-0160's
/// follow-up), but an existing probe is reused where it lies: a stale exited probe on a low slot is
/// re-used once, then removed by the sweep that started the new measurement. That is the only case
/// where a test can still appear below the top, and it costs one test rather than a permanent slot.
fn reusable_exit_port(
    existing: &[exit::ExitRecord],
    strategy: &ZapretStrategySummary,
    role: exit::ZapretExitRole,
) -> Option<u16> {
    existing
        .iter()
        .find(|record| {
            record.strategy.as_deref() == Some(strategy.name.as_str())
                && record.engine == Some(strategy.engine)
                && record.role == role
        })
        .and_then(|record| record.host_port)
}

/// The refusal a pinned slot deserves when a running measurement holds it, or `None`.
///
/// The same question [`ZapretService::exit_up`] asks about a pinned port — "may this exit take the
/// slot?" — for the one holder it used to be blind to. The SOCKS half is asked one layer up
/// (`runtime_port_holder`); this is the container half, and only a **running probe** refuses: an
/// exited container holding the name is removed and re-created by the ordinary path, which is what
/// a stale instrument wants anyway.
///
/// The wording is `release_aux_exit`'s verbatim, on purpose: a slot occupied by a measurement is one
/// fact with two entry points, and two spellings of "wait for the test" would be two chances for a
/// user to be told something else.
fn pinned_probe_conflict(existing: &[exit::ExitRecord], port: u16) -> Option<PublicError> {
    let row = existing.iter().find(|record| {
        record.host_port == Some(port) && record.is_running() && record.role.is_probe()
    })?;
    let strategy = row.strategy.as_deref().unwrap_or("a strategy");
    Some(PublicError::new(
        ErrorCode::Conflict,
        format!("AUX slot {port} is measuring {strategy}"),
    )
    .detail(
        "a strategy test publishes its probe from the same AUX pool, at its top, so the slot is busy \
         until the test finishes; moving the probe would re-point a measurement that is already \
         running. Press `+` to start this strategy on the next free slot, or `shift+<n>` for a \
         different named slot",
    ))
}

/// Whether a failed **container** start is a case for the deprecated host engine.
///
/// The fallback exists for one question only: "this machine or this placement cannot run the
/// strategy at all" (ADR-0041 decision 2, ADR-0044 decision 2). It does not exist to retry a call
/// that was refused for a reason the user can act on, and retrying such a call is not harmless —
/// on Linux the host path would start `nfqws` over a tier the user is already running, on a port
/// or a slot that the refusal had just protected.
///
/// So the applicable codes are the ones a **start** can fail with when the container tier itself
/// cannot serve:
///
/// * [`ErrorCode::UnsupportedEnvironment`] — no runtime, or a mount the container cannot see. This
///   is the case ADR-0041 decision 2 was written for.
/// * [`ErrorCode::ExternalProcessFailed`] — a runtime whose daemon/CLI refuses.
/// * [`ErrorCode::Timeout`] — the runtime did not answer, which is the same "cannot serve now".
/// * [`ErrorCode::NotFound`] — the exit image is not built ([`ZapretService::exit_up_with`] reports
///   the missing image this way; a strategy selector typo also lands here and is answered the same
///   way by both placements).
/// * [`ErrorCode::ZapretCapabilityUnsupported`], [`ErrorCode::ZapretIncompatibleField`],
///   [`ErrorCode::ZapretLuaUnknownFunction`] and [`ErrorCode::ZapretAssetMissing`] — the container's
///   engine/document could not express the strategy.
///
/// Everything else is the **call's** answer and stops there:
/// [`ErrorCode::Conflict`] (a slot held by a SOCKS connection or a running probe),
/// [`ErrorCode::PortBusy`] (the pool is full), [`ErrorCode::InvalidArgument`] (a port outside the
/// exit range, an ambiguous selector, or a token the command-line file cannot carry),
/// [`ErrorCode::Cancelled`] (the user stopped it), and the store's errors. Falling back on one of
/// those would take a different path on the user's behalf, and the reported defect was exactly
/// that: a refused pinned start answered with `winws` advice on a machine that has no `winws`.
fn host_fallback_applicable(code: ErrorCode) -> bool {
    matches!(
        code,
        ErrorCode::UnsupportedEnvironment
            | ErrorCode::ExternalProcessFailed
            | ErrorCode::Timeout
            | ErrorCode::NotFound
            | ErrorCode::ZapretCapabilityUnsupported
            | ErrorCode::ZapretIncompatibleField
            | ErrorCode::ZapretLuaUnknownFunction
            | ErrorCode::ZapretAssetMissing
    )
}

impl ZapretService {
    /// The catalog: every [`GroupKind::Zapret`] group and its strategies, in display order.
    ///
    /// # Errors
    ///
    /// Returns whatever the store reports for the two reads.
    pub async fn catalog(&self) -> Result<ZapretCatalog, PublicError> {
        let groups = self.db.list_groups().await?;
        let mut collected = Vec::new();
        for group in groups
            .into_iter()
            .filter(|group| group.kind == GroupKind::Zapret)
        {
            let strategies = self.db.zapret_list_summaries(group.id).await?;
            collected.push(ZapretGroup {
                id: group.id,
                name: group.name,
                strategies,
            });
        }
        Ok(ZapretCatalog { groups: collected })
    }

    /// The strategy currently marked active in the database, if any.
    ///
    /// # Errors
    ///
    /// Returns whatever the store reports for the reads.
    pub async fn active(&self) -> Result<Option<ZapretStrategySummary>, PublicError> {
        Ok(self
            .catalog()
            .await?
            .strategies()
            .into_iter()
            .find(|strategy| strategy.active)
            .cloned())
    }

    /// The persisted engine snapshot (handbook §10.4's slot, as the database last saw it).
    ///
    /// # Errors
    ///
    /// Returns whatever the store reports for the read.
    pub async fn engine_snapshot(&self) -> Result<ZapretEngineSnapshot, PublicError> {
        self.db.zapret_engine_state().await
    }

    /// Import one strategy into a zapret group, creating the group when it does not exist.
    ///
    /// **Importing is idempotent per name and engine.** A group holds at most one strategy of a
    /// given name per engine, because the name is how the user selects one (`nekotui zapret enable
    /// 'general ALT9 [flowseal]'`) and the badge in the list is what tells two engines' rows apart;
    /// when the group already holds that name for this engine the row is rewritten and
    /// [`ZapretImportOutcome::replaced`] is `true`. Rows named before ADR-0086 are found by their
    /// former slug and renamed in place rather than duplicated. Re-importing a release therefore
    /// updates the catalog instead of doubling it — the failure these rules exist to prevent is a
    /// group of 44 rows holding 22 strategies, in which no strategy can be named at all.
    ///
    /// # Errors
    ///
    /// * [`ErrorCode::InvalidArgument`] when the buffer is not a recognisable zapret strategy, or
    ///   when the requested group exists with a different kind — a `manual` group must not silently
    ///   become a strategy catalog.
    /// * [`ErrorCode::ZapretAssetMissing`] when the `.bat` references a list file that is not next
    ///   to it, with every missing name in one message rather than one per attempt.
    /// * Whatever the store reports for the group lookup, the insert and the group creation.
    pub async fn import(
        &mut self,
        request: &ZapretImportRequest,
    ) -> Result<ZapretImportOutcome, PublicError> {
        let group_name = request
            .group
            .clone()
            .unwrap_or_else(|| DEFAULT_GROUP.to_owned());
        let (group_id, group_created) = self.ensure_group(&group_name).await?;
        let (spec, warnings) = self.convert(request)?;
        let provenance = provenance_of(request);
        // ADR-0086: the display name is now `<upstream name> [flowseal]`, while rows written
        // before it are called by the slug of their source file. The slug travels as a fallback
        // key so a re-import renames the row it replaces instead of adding a second one.
        let aliases = match &provenance {
            StrategyProvenance::BatConvert { source_file, .. }
            | StrategyProvenance::ProfileConvert { source_file, .. }
                if !source_file.is_empty() =>
            {
                vec![batconv::legacy_name(source_file)]
            }
            _ => Vec::new(),
        };
        let stored = self
            .db
            .zapret_insert(group_id, spec.clone(), provenance, aliases)
            .await?;
        let outcome = ZapretImportOutcome {
            // The row's id, not the converter's: on a replacement they differ, and the row is what
            // every other command addresses.
            id: stored.id,
            group_id,
            group_name,
            group_created,
            replaced: stored.replaced,
            source_file: request.source_file.clone(),
            name: spec.name.clone(),
            tier: spec.capability_tier(),
            platforms: spec.derived_platforms(),
            assets: referenced_assets(&spec)
                .into_iter()
                .map(|asset| asset.name.clone())
                .collect(),
            warnings,
        };
        Ok(outcome)
    }

    /// Install a strategy pack into the `Zapret` group (handbook §10.5, §11.1).
    ///
    /// The operation is **idempotent**: a second install of the same pack adds nothing and replaces
    /// nothing, because reconciliation is by `provenance.slug` and a row whose IR already matches is
    /// left alone. A row the pack no longer ships is **marked** `superseded`, never deleted, and a row
    /// whose provenance is not `Pack` is never touched (rule §22.8).
    ///
    /// The pack's `lua.compat` is checked against the Lua the binary was built with before anything is
    /// written: a pack compiled against a different Lua names functions this image does not have, and
    /// installing it would produce strategies that start and do nothing.
    ///
    /// # Errors
    ///
    /// * [`ErrorCode::InvalidArgument`] when the pack cannot be decoded, when its `lua.compat` does
    ///   not match this build, when an embedded asset fails its digest check, or when a strategy
    ///   violates V1–V6.
    /// * Whatever the store reports for the group lookup, creation or write.
    pub async fn pack_install(&self, bytes: &[u8]) -> Result<ZapretPackInstallReport, PublicError> {
        self.pack_install_filtered(bytes, false).await
    }

    /// [`Self::pack_install`], with the seeding filter's one override.
    ///
    /// `include_skipped` installs a strategy `known-bad.toml` lists anyway, which is the re-check
    /// path: the filter is a decision about what to *offer*, and it has to be reversible without
    /// editing a committed file.
    ///
    /// A skipped strategy is not passed to the store at all, so on an upgrade an already-installed
    /// row for it is reported `superseded` by the pack's own reconciliation — visible and reversible,
    /// rather than deleted. The pack's assets are still materialised: they are content-addressed and
    /// shared between strategies, so writing the bytes of one strategy that will not be installed
    /// costs a hash comparison and nothing else.
    ///
    /// # Errors
    ///
    /// As [`Self::pack_install`].
    pub async fn pack_install_filtered(
        &self,
        bytes: &[u8],
        include_skipped: bool,
    ) -> Result<ZapretPackInstallReport, PublicError> {
        let pack = neko_import::zapret::pack::Pack::decode(bytes)?;
        let build_compat = neko_runtime::zapret::lua_index::LuaIndex::embedded().compat_ver();
        if pack.header.lua.compat != build_compat {
            return Err(PublicError::new(
                ErrorCode::ZapretEngineUnavailable,
                "the strategy pack was built for a different zapret2 Lua",
            )
            .detail(format!(
                "the pack is for lua_compat {} and this build embeds {}; rebuild the exit image \
                 (`just zapret-ctr-build`) or install a pack for this build",
                pack.header.lua.compat, build_compat
            )));
        }
        let (group_id, group_created) = self.ensure_group(PACK_GROUP).await?;
        let catalog_dir = self.paths.zapret_catalog_dir();
        let mut assets_written = 0usize;
        for asset in &pack.assets {
            let bytes = neko_import::zapret::pack::Pack::asset_bytes(asset)?;
            if neko_import::zapret::assets::materialize(&catalog_dir, &bytes, &asset.name)?.sha256
                != neko_import::zapret::assets::digest(&bytes)
            {
                return Err(PublicError::new(
                    ErrorCode::Internal,
                    "an asset materialised to the wrong digest",
                ));
            }
            assets_written += 1;
        }
        let (rows, skipped) = {
            let filter = SeedFilter::embedded(include_skipped);
            let mut skipped = Vec::new();
            let mut rows = Vec::with_capacity(pack.strategies.len());
            for strategy in &pack.strategies {
                if let Some(skip) = filter.check_pack_strategy(strategy) {
                    skipped.push(skip);
                    continue;
                }
                rows.push(neko_store::ZapretPackRow {
                    spec: strategy.spec.clone(),
                    sort_order: strategy.sort,
                });
            }
            (rows, skipped)
        };
        let outcome = self
            .db
            .zapret_pack_install(group_id, pack.header.id.clone(), rows)
            .await?;
        Ok(ZapretPackInstallReport {
            pack_id: pack.header.id,
            group_id,
            group_name: PACK_GROUP.to_owned(),
            group_created,
            added: outcome.added,
            replaced: outcome.replaced,
            unchanged: outcome.unchanged,
            superseded: outcome.superseded,
            assets: assets_written,
            skipped,
        })
    }

    /// Import every strategy file in `dir` into one zapret group.
    ///
    /// This is the "populate the strategy group" operation: a user who unpacks an upstream strategy
    /// release gets a directory of scripts, and importing them one command at a time is 22 commands
    /// that must each repeat the same group and tag. The batch is the same conversion path as
    /// [`Self::import`] — one call per file — so a strategy imported here is indistinguishable from
    /// one imported singly.
    ///
    /// Both z1 formats are accepted in one pass: `.bat` files and `.txt` profiles are classified per
    /// file by [`provenance_of`], so pointing at a directory holding both imports both.
    ///
    /// The supplier is per file (`--supplier` plus any `--supplier-prefix` rules), because one
    /// directory can hold two authors and a batch that could name only one would either mislabel a
    /// republished preset or force the caller back to one process per file.
    ///
    /// Files are read in a stable order (by name) so a report can be compared between runs. A file
    /// that fails is recorded and the batch continues.
    ///
    /// # Errors
    ///
    /// * [`ErrorCode::NotFound`] when `dir` is not a directory.
    /// * [`ErrorCode::InvalidArgument`] when the directory holds no strategy file at all — reported
    ///   as an error rather than an empty success, because "0 imported, 0 failed" reads like the
    ///   import worked.
    /// * Whatever the store reports for the group lookup or creation.
    pub async fn import_directory(
        &mut self,
        dir: &Path,
        defaults: &ZapretImportDefaults,
    ) -> Result<ZapretBatchOutcome, PublicError> {
        let files = strategy_files_in(dir)?;
        let group_name = defaults
            .group
            .clone()
            .unwrap_or_else(|| DEFAULT_GROUP.to_owned());
        let (group_id, group_created) = self.ensure_group(&group_name).await?;
        let filter = SeedFilter::embedded(defaults.include_skipped);
        let mut imported = Vec::new();
        let mut failed = Vec::new();
        let mut skipped = Vec::new();
        for path in files {
            let file = path.file_name().map_or_else(
                || path.display().to_string(),
                |name| name.to_string_lossy().into_owned(),
            );
            let text = match std::fs::read_to_string(&path) {
                Ok(text) => text,
                Err(error) => {
                    failed.push(ZapretBatchFailure {
                        file,
                        reason: format!("cannot read {}: {error}", path.display()),
                    });
                    continue;
                }
            };
            let mut request = ZapretImportRequest::from_path(&path, text);
            request.group = Some(group_name.clone());
            request.upstream_tag.clone_from(&defaults.upstream_tag);
            request
                .extra_asset_dirs
                .clone_from(&defaults.extra_asset_dirs);
            let source_file = request.source_file.clone();
            request.source = defaults.supplier_for(&source_file);
            // Before the conversion, not after the write: a skip must cost nothing, and the filter
            // needs only what the request already carries (the text for the upstream name, the path
            // for the file kind, the supplier for the bracket).
            if let Some(skip) = filter.check_request(&request) {
                skipped.push(skip);
                continue;
            }
            match self.import(&request).await {
                Ok(outcome) => imported.push(outcome),
                Err(error) => failed.push(ZapretBatchFailure {
                    file,
                    reason: error.message,
                }),
            }
        }
        Ok(ZapretBatchOutcome {
            group_id,
            group_name,
            group_created,
            imported,
            failed,
            skipped,
        })
    }

    /// Convert `request`'s buffer into a spec, staging every asset it references.
    ///
    /// The search path is the source file's own directory plus its `lists/` and `bin/`
    /// subdirectories, which is the layout the Flowseal release unpacks to — so a user who points at
    /// a `.bat` inside a real checkout gets its lists resolved, and a user who pastes one gets a
    /// clear "this asset was not found" naming the file to go and fetch.
    fn convert(
        &self,
        request: &ZapretImportRequest,
    ) -> Result<(ZapretStrategySpec, Vec<String>), PublicError> {
        let source = detect_source(&request.text, request.path.as_deref()).ok_or_else(|| {
            PublicError::new(
                ErrorCode::InvalidArgument,
                "the input is not a zapret strategy",
            )
            .detail(
                "expected a `zapret://` link, a `winws.exe` .bat, or a buffer carrying both \
                 `winws.exe` and `--dpi-desync`",
            )
        })?;
        match source {
            ZapretSource::Uri => Ok((codec::decode(request.text.trim())?, Vec::new())),
            ZapretSource::Bat | ZapretSource::Profile => {
                let mut search_dirs =
                    asset_search_dirs(request.path.as_deref(), &request.extra_asset_dirs);
                // Appended last, so every directory the caller named wins over the default. The
                // count is a warning rather than a silent write: a user who finds three files they
                // did not create should learn it from the import that created them.
                let (user_lists_dir, created) = self.seed_user_lists()?;
                search_dirs.push(user_lists_dir);
                let mut assets = CatalogAssets::new(self.paths.zapret_catalog_dir(), search_dirs);
                let tag = request.tag();
                let supplier = request.supplier();
                let mut options = ConvertOptions::new(&request.source_file, &tag);
                options.name.clone_from(&request.name);
                options.source = &supplier;
                // Two front ends, one flag vocabulary: the formats differ only in lexing, so the
                // choice of converter is the whole difference between importing a `.bat` and a
                // profile. Everything around it — assets, user lists, warnings — is shared.
                let converted = match source {
                    ZapretSource::Profile => {
                        batconv::convert_profile(&request.text, &options, &mut assets)
                    }
                    _ => batconv::convert(&request.text, &options, &mut assets),
                }
                .map_err(|error| {
                    PublicError::new(ErrorCode::InvalidArgument, error.to_string()).detail(
                        "handbook §14.1: an input that cannot be represented in IR is refused \
                         rather than partially converted",
                    )
                })?;
                let mut warnings: Vec<String> = converted
                    .warnings
                    .iter()
                    .map(|warning| format!("line {}: {}", warning.line, warning.message))
                    .collect();
                if created > 0 {
                    warnings.push(format!(
                        "created {created} user list file(s) under {} — upstream's service.bat \
                         makes the same files on first run, because the release does not ship them",
                        self.paths.zapret_user_lists_dir().display()
                    ));
                }
                Ok((converted.spec, warnings))
            }
        }
    }

    /// Write the three list files upstream's `service.bat` creates on first run, and return the
    /// directory holding them plus how many were created by this call.
    ///
    /// Every strategy in the pinned Flowseal corpus references all three, and the release does not
    /// ship them: without this step a freshly-unpacked release converts **nothing**, failing 22 times
    /// for the same three names. Upstream's own answer is `load_user_lists`, which materialises them
    /// when the service starts; this is the same answer, at the same moment in the pipeline.
    ///
    /// They are written empty and never overwritten, so a user who edits one keeps their edit.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorCode::IoError`] when the directory or a file cannot be written — a failure the
    /// caller must see, because continuing would convert a strategy that silently lacks a list it
    /// references.
    fn seed_user_lists(&self) -> Result<(PathBuf, usize), PublicError> {
        let dir = self.paths.zapret_user_lists_dir();
        std::fs::create_dir_all(&dir).map_err(|error| {
            PublicError::new(
                ErrorCode::IoError,
                format!("cannot create {}", dir.display()),
            )
            .detail(error.to_string())
        })?;
        let mut created = 0;
        for name in neko_import::zapret::USER_LIST_NAMES {
            let path = dir.join(name);
            if path.exists() {
                continue;
            }
            std::fs::write(&path, b"").map_err(|error| {
                PublicError::new(
                    ErrorCode::IoError,
                    format!("cannot create the user list {}", path.display()),
                )
                .detail(error.to_string())
            })?;
            created += 1;
        }
        Ok((dir, created))
    }

    /// Find the zapret group named `name`, creating it when it does not exist.
    ///
    /// A name that already belongs to a `manual` or `subscription` group is an error rather than a
    /// new group: silently creating `zapret-2` would leave the user's strategies somewhere they did
    /// not ask for, and quietly retyping an existing group would move their servers.
    async fn ensure_group(&self, name: &str) -> Result<(GroupId, bool), PublicError> {
        if let Some(existing) = self
            .db
            .list_groups()
            .await?
            .into_iter()
            .find(|group| group.name == name)
        {
            if existing.kind != GroupKind::Zapret {
                return Err(PublicError::new(
                    ErrorCode::InvalidArgument,
                    format!("group {name:?} exists but is not a zapret group"),
                )
                .detail(format!(
                    "its kind is {:?}; pass --group with a different name",
                    existing.kind
                )));
            }
            return Ok((existing.id, false));
        }
        let created = self
            .db
            .create_group(name.to_owned(), GroupKind::Zapret, None)
            .await?;
        Ok((created.id, true))
    }

    /// Resolve a user's `--strategy` argument to one strategy.
    ///
    /// Accepts an exact id, a unique id prefix, an engine-qualified name
    /// (`nfqws2:general ALT11 [flowseal]`, also `2:`, `z2:`, `nfqws1:`, `1:`, `z1:`) or an exact
    /// name. A name that matches more than one strategy is refused with the candidates listed
    /// rather than resolved to whichever came first: since ADR-0086 the same name may legitimately
    /// exist once per engine, and picking one for the user is how the wrong engine's strategy gets
    /// enabled.
    ///
    /// # Errors
    ///
    /// * [`ErrorCode::NotFound`] when nothing matches.
    /// * [`ErrorCode::InvalidArgument`] when a name or prefix matches more than one strategy.
    pub async fn resolve(&self, selector: &str) -> Result<ZapretStrategySummary, PublicError> {
        let catalog = self.catalog().await?;
        let all = catalog.strategies();
        let selector = selector.trim();
        if let Some((engine, name)) = engine_selector(selector) {
            let scoped: Vec<&&ZapretStrategySummary> = all
                .iter()
                .filter(|strategy| strategy.engine == engine && strategy.name == name)
                .collect();
            return match scoped.as_slice() {
                [only] => Ok((**only).clone()),
                [] => Err(PublicError::new(
                    ErrorCode::NotFound,
                    format!("no {} strategy named {name:?}", engine.display_name()),
                )
                .detail(format!(
                    "the catalog holds {} strateg{}; run `nekotui zapret list`",
                    all.len(),
                    if all.len() == 1 { "y" } else { "ies" }
                ))),
                many => Err(ambiguous_name(name, many)),
            };
        }
        if let Ok(id) = selector.parse::<ZapretStrategyId>()
            && let Some(found) = all.iter().find(|strategy| strategy.id == id)
        {
            return Ok((*found).clone());
        }
        let by_name: Vec<&&ZapretStrategySummary> = all
            .iter()
            .filter(|strategy| strategy.name == selector)
            .collect();
        match by_name.as_slice() {
            [only] => Ok((**only).clone()),
            [] => resolve_by_prefix(&all, selector),
            many => Err(ambiguous_name(selector, many)),
        }
    }
}

/// The engine half of a qualified selector: `nfqws2:general ALT11 [flowseal]`.
///
/// Since ADR-0086 a display name is identity only within one engine, so a selector needs a way to
/// say which engine's row it means — this is it. `None` for anything whose prefix is not an
/// engine: a name may contain a colon, and only a prefix that *is* an engine turns the rest into a
/// name lookup rather than a literal match.
fn engine_selector(selector: &str) -> Option<(EngineFamily, &str)> {
    let (prefix, name) = selector.split_once(':')?;
    let name = name.trim();
    if name.is_empty() {
        return None;
    }
    let engine = match prefix {
        "1" | "z1" | "nfqws1" => EngineFamily::Nfqws1,
        "2" | "z2" | "nfqws2" => EngineFamily::Nfqws2,
        _ => return None,
    };
    Some((engine, name))
}

/// The id-prefix half of [`ZapretService::resolve`], split out to keep both under clippy's line
/// budget. A free function rather than a method because it reads nothing from the service: it works
/// entirely on the catalog `resolve` already loaded.
fn resolve_by_prefix(
    all: &[&ZapretStrategySummary],
    selector: &str,
) -> Result<ZapretStrategySummary, PublicError> {
    let by_prefix: Vec<&&ZapretStrategySummary> = all
        .iter()
        .filter(|strategy| strategy.id.to_string().starts_with(selector))
        .collect();
    match by_prefix.as_slice() {
        [only] => Ok((**only).clone()),
        [] => Err(PublicError::new(
            ErrorCode::NotFound,
            format!("no zapret strategy matches {selector:?}"),
        )
        .detail(format!(
            "the catalog holds {} strateg{}; run `nekotui zapret list`",
            all.len(),
            if all.len() == 1 { "y" } else { "ies" }
        ))),
        many => Err(PublicError::new(
            ErrorCode::InvalidArgument,
            format!(
                "{selector:?} matches {} strategies by id prefix",
                many.len()
            ),
        )),
    }
}

// =============================================================================================
// The remaining commands
// =============================================================================================

impl ZapretService {
    /// Bring `selector`'s strategy up, on the **container exit** (ADR-0041).
    ///
    /// # The main path is the container, and the host engine is deprecated
    ///
    /// This method used to resolve the **host** engine — `zapretd` on macOS, `nfqws` on Linux,
    /// `winws` on Windows — and fail with `the <engine> raw-tier engine is unavailable` when that
    /// binary was absent. That is the failure a user reported from a machine where the whole
    /// container ecosystem was already built and ready: the product told them to fetch a binary it
    /// had stopped needing. ADR-0041 moved the engine into a container whose netns is the scope, so
    /// this method now starts (or re-points) an exit, and the machine needs **no engine of its own**.
    ///
    /// The per-platform engine is not gone. It is the **deprecated** fallback
    /// ([`Self::enable_host_engine`], ADR-0044), taken only when the container tier cannot serve at
    /// all, so that a machine without a container runtime keeps a working product rather than losing
    /// the feature outright (ADR-0041 decision 2). The reason travels into the outcome, so the
    /// caller can always say which placement took the strategy and why.
    ///
    /// # Errors
    ///
    /// * [`ErrorCode::ZapretCapabilityUnsupported`] when the strategy needs a technique the
    ///   container's engine cannot express, with every incompatible field listed rather than the
    ///   first. This is now `nfqws` on **every** platform, including macOS, where the host target
    ///   would have been the `zapretd` TOML document — so a strategy only the Darwin daemon could
    ///   express is refused on the main path and is reachable through the deprecated one.
    /// * Whatever the container tier reports when it cannot serve **and** the deprecated path cannot
    ///   either — the exit's own failure is a reason, not the answer, once a fallback was possible.
    /// * [`ErrorCode::ZapretMutualExclusionTun`] when the TUN plane is live (handbook §1 п.11). Raised
    ///   by the deprecated path: an exit holds no host rule, so it has nothing to conflict with.
    ///
    /// Takes `&self` rather than `&mut self`, unlike [`Self::test`]: nothing here touches the tester,
    /// so requiring exclusive access would have made the service unusable from a shared handle —
    /// which is exactly the shape a TUI holds it in.
    pub async fn enable(&self, selector: &str) -> Result<ZapretEnableOutcome, PublicError> {
        self.enable_at(selector, None).await
    }

    /// [`Self::enable`], with the exit's published port chosen by the caller.
    ///
    /// A sibling rather than a wider `enable`, because the port is the **exit's identity** and not a
    /// tuning knob: `Some(port)` is what `shift+<n>` in the TUI's `Zapret` view means, and it has to
    /// be able to name a slot the automatic allocation would not have picked. Passing `None` is the
    /// ordinary case and is spelled by [`Self::enable`], so the port never appears at a call site
    /// that has no opinion about it.
    ///
    /// The fallback — when it exists at all: when the container exit cannot serve, the deprecated
    /// host engine is tried **only on a platform whose host backend exists** and **only for a
    /// failure the container placement is responsible for** (ADR-0160). A refused call — a slot
    /// conflict, a full port pool, an invalid port — is not a reason to try another placement, and
    /// the fallback ignores the port because a host engine owns no published one.
    ///
    /// # Why the fallback is gated, and what happens instead where it is
    ///
    /// On Windows `HostEngine` is the refusing placeholder (bootstrap step Z5) and on macOS the
    /// `zapretd` arm is retired (ADR-0044), so an attempted fallback there can only *retitle* a
    /// container failure as advice nobody can act on — the reported
    /// `winws is not installed … fetch it with 'just zapret-dev-setup'` arriving on a machine whose
    /// raw tier runs entirely in container exits, ending in a line that then contradicted it ("a
    /// zapret exit is a container, so it needs no engine on this host"). Where no backend can
    /// exist, the exit's own failure **is** the answer, carried as it stands with
    /// [`with_container_tier_hint`] appended. A machine that genuinely has no container runtime is
    /// still answered by the exit error itself: it is [`ErrorCode::UnsupportedEnvironment`] with the
    /// ecosystem commands in its detail.
    ///
    /// # Errors
    ///
    /// As [`Self::enable`], plus [`ErrorCode::InvalidArgument`] when `port` is outside the exit range
    /// [`exit_slot_port`] describes.
    pub async fn enable_at(
        &self,
        selector: &str,
        port: Option<u16>,
    ) -> Result<ZapretEnableOutcome, PublicError> {
        match self.enable_exit(selector, port).await {
            Ok(outcome) => Ok(outcome),
            // A runtime `if` rather than `cfg` so the two arms stay one readable decision and both
            // compile everywhere — the platform fact itself lives in exactly one place,
            // `neko_runtime::zapret::host_engine_backend_exists`, beside the constructors it
            // describes (the rule `host.rs` already states for its own `cfg`s).
            //
            // `host_fallback_applicable` is the second half of the gate: a `Conflict`/`PortBusy`/
            // `InvalidArgument` is the call's answer, not proof that the container tier cannot serve,
            // and retrying it through another placement would override the user's own slot.
            Err(exit_error)
                if neko_runtime::zapret::host_engine_backend_exists()
                    && host_fallback_applicable(exit_error.code) =>
            {
                self.enable_host_engine(selector, exit_error).await
            }
            Err(exit_error) => Err(with_container_tier_hint(exit_error)),
        }
    }

    /// Enable the raw tier **without choosing a strategy**, after verifying that its placement can
    /// serve at all.
    ///
    /// # Why this exists now and could not exist before
    ///
    /// Until ADR-0044 the raw tier *was* one host process configured **from** a strategy document
    /// (`Daemon.Run` loads it before binding the socket, and the daemon's own default is not ours), so
    /// a strategy-less "zapret mode" genuinely did not exist to enable. ADR-0040 recorded that and the
    /// user accepted it («тогда приемлемо»). The container placement removes the premise: there is no
    /// host-side engine process at all, each strategy runs in its own container exit, and the tier can
    /// therefore be **on** while nothing is steering. That state is [`ZapretEngineStatus::Armed`], and
    /// recording it as `Running` would be the claim ADR-0037 forbids — nothing is touching a packet.
    ///
    /// # What it verifies, and what it does not do
    ///
    /// It reads [`Self::exit_status`] and refuses when the container tier cannot serve, with
    /// [`ZapretExitStatus::advice`] as the message: that is the one line naming the state and the
    /// command, and arming a tier whose placement is missing would leave the user with a lit control
    /// and no way to use it. It does **not** start an exit, does not touch `last_strategy_id` (arming
    /// is not a choice, so it does not write the column that records one), and does not clear
    /// `active_strategy_id` — an arm makes no claim about which strategy is chosen, and a caller that
    /// wants that column cleared is asking for [`Self::disable`].
    ///
    /// # Errors
    ///
    /// * [`ErrorCode::UnsupportedEnvironment`] when the container tier cannot serve — no runtime, a
    ///   stopped daemon, or a missing image. The detail carries [`ZapretExitStatus::guidance`], which
    ///   is the block of commands, when there is one.
    /// * [`ErrorCode::ExternalProcessFailed`] when a runtime is present but its daemon refuses to list
    ///   containers, which [`Self::exit_status`] already reports as an error.
    /// * Whatever the store reports.
    pub async fn arm(&self) -> Result<ZapretArmOutcome, PublicError> {
        let status = self.exit_status().await?;
        if !status.ready() {
            return Err(arm_refusal(&status));
        }
        let previous = self.db.zapret_engine_state().await?;
        let snapshot = armed_snapshot(&previous, now_ms());
        self.db.zapret_save_engine_state(snapshot.clone()).await?;
        Ok(ZapretArmOutcome { snapshot, status })
    }

    /// Bring the container carrier up if it is down, best effort, and say whether it is up.
    ///
    /// # Why this is separate from [`Self::arm`], and who calls it
    ///
    /// Arming starts nothing (`ADR-0044`): it is the gate that says the tier *may* steer, and
    /// `ZapretEngineStatus::Armed` is exactly "on with nothing steering". So the gate itself must not
    /// start a virtual machine either — a restore that re-arms a saved tier
    /// (`layer.rs`'s `T10`) would otherwise stall its transaction for as long as a `colima start`
    /// takes, on a machine whose exits, when the plan has any, already paid that once.
    ///
    /// The **user's** arm is a different thing: it is the keystroke that makes the strategies
    /// reachable, and a carrier that is merely stopped is a state the product can repair
    /// (`ADR-0150`). So [`neko_control::AppService::zapret_arm`] — the interface's path — calls this
    /// first, and the layer's restore path does not.
    ///
    /// A machine with no carrier at all is **not** an error here: that state has its own answer
    /// (install one), and it is [`Self::arm`] and [`Self::exit_status`] that report it.
    pub async fn ensure_carrier(&self) -> bool {
        let config = ZapretExitConfig::from_env();
        match Carrier::detect_with(&config.image, self.carrier_runtime.clone()).await {
            Ok(carrier) => carrier.ensure_daemon().await.is_some(),
            Err(_) => false,
        }
    }

    /// The main path: start (or re-point) the exit that runs `selector`'s strategy, and record it.
    ///
    /// Split out from [`Self::enable`] so the deprecated path is a sibling of it rather than an
    /// `else` buried in the middle of a long function — the two placements differ in far more than a
    /// branch, and a reader has to be able to see which one is primary.
    ///
    /// # Errors
    ///
    /// Everything [`Self::exit_up`] reports, plus the store's errors.
    async fn enable_exit(
        &self,
        selector: &str,
        port: Option<u16>,
    ) -> Result<ZapretEnableOutcome, PublicError> {
        let exit = self.exit_up(selector, port).await?;
        let snapshot = self.record_placement_running(exit.strategy.id).await?;
        Ok(ZapretEnableOutcome {
            strategy: exit.strategy.clone(),
            snapshot,
            dropped: exit.dropped.clone(),
            asset_count: exit.assets,
            placement: ZapretEnablePlacement::Exit {
                container: exit.container.clone(),
                endpoint: exit.endpoint(),
                strategy: exit.strategy.name.clone(),
            },
        })
    }

    /// Record that `id` is the strategy now steering, in the placement the caller just established.
    ///
    /// The row this writes is the one every reader of the raw tier consults — `nekotui zapret status`,
    /// the TUI's zapret toggle, and `z`'s own "re-activate what the user last chose". So it has to be
    /// written by **both** placements and describe neither: `engine` stays `None` for an exit because
    /// no per-platform engine is involved, and `pid` stays `None` because a container's process id is
    /// in the container's namespace and naming it here would be a number the user cannot use.
    ///
    /// # Errors
    ///
    /// Whatever the store reports. A failed write is returned rather than swallowed: a strategy that
    /// is running but not recorded is exactly the state `z` cannot recover from.
    async fn record_placement_running(
        &self,
        id: ZapretStrategyId,
    ) -> Result<ZapretEngineSnapshot, PublicError> {
        let previous = self.db.zapret_engine_state().await?;
        let snapshot = ZapretEngineSnapshot {
            active_strategy_id: Some(id),
            engine: None,
            generation: previous.generation.saturating_add(1),
            pid: None,
            status: ZapretEngineStatus::Running,
            last_error: None,
            updated_at_ms: now_ms(),
            last_strategy_id: previous.last_strategy_id,
        };
        // `zapret_set_active` first: it is the write that records the *choice*, and the column it
        // touches is deliberately absent from `zapret_save_engine_state` (migration `0007`).
        self.db.zapret_set_active(Some(id)).await?;
        self.db.zapret_save_engine_state(snapshot.clone()).await?;
        Ok(snapshot)
    }

    /// The **deprecated** per-platform path: compile for the host engine and start it.
    ///
    /// DEPRECATED — see ADR-0044. Reached from [`Self::enable`] only when the container tier cannot
    /// serve, so that a machine without a container runtime keeps a working product (ADR-0041
    /// decision 2). Everything it needs still works and ADR-0028's pins still resolve; what changed
    /// is that it is no longer where a strategy goes by default, and the outcome says so.
    ///
    /// Kept as a separate method rather than deleted because the alternative — removing it — would
    /// leave a user with no container runtime with no raw tier at all, and would throw away a
    /// documented, pinned engine path that ADR-0041 decision 2 explicitly preserves.
    ///
    /// # Errors
    ///
    /// The failure of the deprecated path, with the container tier's own failure folded into the
    /// detail so the user sees both halves of "nothing can run this".
    async fn enable_host_engine(
        &self,
        selector: &str,
        exit_error: PublicError,
    ) -> Result<ZapretEnableOutcome, PublicError> {
        let strategy = self.resolve(selector).await?;
        let spec = self.db.zapret_get_spec(strategy.id).await?;
        let target = CompileTarget::host();
        let config = compile(&spec, target).map_err(|error| {
            PublicError::new(
                ErrorCode::ZapretCapabilityUnsupported,
                format!(
                    "{} cannot run {:?} on this platform",
                    target.engine().display_name(),
                    strategy.name
                ),
            )
            .detail(
                error
                    .incompatible
                    .iter()
                    .map(ToString::to_string)
                    .collect::<Vec<_>>()
                    .join("; "),
            )
        })?;
        let asset_count = config.assets().map_or(0, <[_]>::len);
        let dropped: Vec<String> = config.dropped().iter().map(ToString::to_string).collect();
        let snapshot = match self.runtime()?.zapret_apply(strategy.id, config).await {
            Ok(snapshot) => snapshot,
            Err(error) => return Err(explain_deprecated_fallback(error, &exit_error)),
        };
        self.db.zapret_set_active(Some(strategy.id)).await?;
        self.db.zapret_save_engine_state(snapshot.clone()).await?;
        Ok(ZapretEnableOutcome {
            strategy,
            snapshot,
            dropped,
            asset_count,
            placement: ZapretEnablePlacement::HostEngine {
                engine: target.engine(),
                reason: exit_error.message,
            },
        })
    }

    /// Take the raw tier down, whichever placement is holding it.
    ///
    /// # Both placements, in the order that cannot strand anything
    ///
    /// The exits go first and best effort: they are the main path, and a machine with no container
    /// runtime has none to stop — which is not a failure, it is the same success that "there was
    /// nothing running" is. The deprecated host engine is stopped after, and **also** best effort,
    /// because a strategy enabled by an older build is still steering on this host and a `disable`
    /// that skipped it would leave a datapath the user cannot see and did not ask for.
    ///
    /// Neither half is allowed to mask the other: a failure to stop the exits is reported only when
    /// the host engine stopped cleanly, so the user is told about the thing that is still running
    /// rather than about the thing that already went away.
    ///
    /// Succeeds when nothing was running, which is what makes a `Disable` after a crash — or before
    /// anything was ever enabled — not an error.
    ///
    /// # Errors
    ///
    /// Only when a running engine cannot be reaped, or the daemon refuses a container removal.
    pub async fn disable(&self) -> Result<ZapretEngineSnapshot, PublicError> {
        // "There is no container runtime on this machine" is not a failure to stop exits — it is the
        // proof that there are none. Treating it as one would make `z`-off fail on every machine that
        // has no Docker, which is the opposite of what the container tier being optional means.
        let exit_error = match self.exit_down(&ZapretExitTarget::All).await {
            Err(error) if error.code == ErrorCode::UnsupportedEnvironment => None,
            other => other.err(),
        };
        // The host half runs regardless: an exit failing to go away says nothing about whether a
        // legacy engine is steering, and the two are independent. It is best effort for the same
        // reason the exit half is — a service with no coordinator handle still has exits to stop, and
        // returning early there would leave the database claiming a datapath that is gone.
        let host = match self.runtime() {
            Ok(runtime) => runtime.zapret_stop().await,
            Err(error) => Err(error),
        };
        let host_error = host.as_ref().err().map(ToString::to_string);
        let snapshot = match host {
            Ok(snapshot) => snapshot,
            Err(_) => ZapretEngineSnapshot::default(),
        };
        self.db.zapret_set_active(None).await?;
        self.db.zapret_save_engine_state(snapshot.clone()).await?;
        // The exits are reported second so that a user who cannot stop them still learns that the
        // host engine is down — the more surprising of the two states.
        if let Some(error) = exit_error {
            return Err(error.detail(format!(
                "the deprecated host engine was stopped ({}); the exits could not be, so one may \
                 still be listening — run 'nekotui zapret exit status'",
                host_error.as_deref().unwrap_or("nothing was running")
            )));
        }
        Ok(snapshot)
    }

    /// Take the raw tier down **and remove the macOS daemon's launchd jobs**.
    ///
    /// The stronger sibling of [`Self::disable`], and the one `nekotui zapret stop` uses: a plain
    /// stop leaves a `RunAtLoad` job that brings the datapath back at the next boot, which is the
    /// state a user who just ran `nekotui zapret stop` does not expect to be left in.
    ///
    /// On a platform whose engine is a child process this is the same as [`Self::disable`], because
    /// there is no system job to remove.
    ///
    /// # Errors
    ///
    /// Only when a running engine cannot be reaped, or the privileged job removal fails.
    pub async fn teardown(&self) -> Result<ZapretEngineSnapshot, PublicError> {
        let snapshot = self.runtime()?.zapret_teardown().await?;
        self.db.zapret_set_active(None).await?;
        self.db.zapret_save_engine_state(snapshot.clone()).await?;
        Ok(snapshot)
    }

    /// Measure what a **WARP node's own tunnel** carries, with the zapret tester's target set.
    ///
    /// This is not `test`: there is no strategy to enable, no engine to place and no verdict to
    /// record. A WARP row's question is narrower — "does this endpoint reach Cloudflare, Google,
    /// Discord and YouTube right now" — and the answer is the same degree the strategy table renders
    /// (`ADR-0215`). The route is the caller's, because the caller is the one that started the
    /// sidecar the probes must go through.
    ///
    /// `None` means the pass was cancelled or probed nothing, and must be written as "no
    /// observation": [`neko_domain::ServerPatch::test_degree`]'s outer `None` is exactly that.
    pub async fn service_suite(
        &self,
        route: ProbeRoute,
        cancellation: &CancellationToken,
    ) -> Option<ZapretTestDegree> {
        self.tester.service_suite(route, cancellation).await
    }

    /// Probe `selector`'s strategy against §9.4's endpoint set and record the outcome.
    ///
    /// `refresh` bypasses the rate-limit. Without it, a test inside
    /// `min_interval_per_strategy` returns the persisted observation and performs no network I/O —
    /// including across processes, because the persisted observation is seeded into the tester
    /// before the call. [`Self::sweep_step`] passes it deliberately: an explicit sweep re-measures
    /// every row it walks (`ADR-0196`), while the single-strategy `test` keeps the window.
    ///
    /// # Where the probes go, which is the whole point of the route
    ///
    /// A verdict is only about a strategy if the request met the engine running it, and since
    /// ADR-0044 that engine lives inside a container's network namespace. A plain HTTPS request from
    /// this process never gets there, so this method sends the probes **through the exit that runs
    /// the strategy** — starting one when none is running — and reports the route it used. See
    /// [`Self::plan_test_route`] for the three cases and
    /// [`neko_runtime::zapret::ProbeRoute`] for why a route exists at all.
    ///
    /// # Errors
    ///
    /// * [`ErrorCode::NotFound`] / [`ErrorCode::InvalidArgument`] from [`Self::resolve`].
    /// * As [`Self::plan_test_route`], when no placement could be established.
    /// * Whatever the store reports when recording the outcome.
    pub async fn test(
        &mut self,
        selector: &str,
        refresh: bool,
        cancellation: &CancellationToken,
    ) -> Result<ZapretTestReport, PublicError> {
        let strategy = self.resolve(selector).await?;
        // §9.4's window is consulted *before* the route is planned, because planning a route can
        // start a container. A rate-limited test performs no I/O at all, and starting an engine in
        // order to measure nothing is the opposite of that promise — as well as being the one way a
        // "cheap" repeat press could cost a container.
        if let Some(outcome) = self.cached_outcome(&strategy, refresh) {
            return Ok(self.tester.cached_report(strategy.id, outcome));
        }
        let planned = match self.plan_test_route(&strategy).await {
            Ok(planned) => planned,
            // A refusal that is a property of the **strategy** — it cannot be compiled, or its
            // bundle cannot be written — is an observation, not a failure of the operation. It is
            // recorded as one and reported as `unusable`, so a caller walking a catalogue can carry
            // on and a user sees *why* a row has no numbers.
            //
            // This is the shape of the bug ADR-0094 records: the refusal used to travel back as an
            // `Err`, `run_zapret_sweep` ended on it, and the strategies after it were never measured
            // at all — with the refused row still reading `unknown`, which is the one thing a reader
            // cannot distinguish from "nobody has tried this yet".
            Err(error) if is_strategy_fault(error.code) => {
                // The refusal's own words go **onto the observation**, not only into the log line
                // below. This is the one place they exist: the error is about to be swallowed so the
                // sweep can walk past this row, and the daemon's log rotates at 10 MB, so a reason
                // kept only there is gone by the time anyone asks why the row says one word
                // (`zapret-strategy-audit-2026-11-11` §4.3). The store keeps it in `test_reason`;
                // the TUI still shows the verdict alone (ADR-0092).
                let report = self
                    .tester
                    .unusable_report(strategy.id, error.message.clone());
                self.db
                    .zapret_record_test(
                        strategy.id,
                        report.outcome,
                        report.degree(),
                        report.reason.clone(),
                    )
                    .await?;
                tracing::warn!(
                    strategy = %strategy.name,
                    code = ?error.code,
                    message = %error.message,
                    "the strategy cannot be run on this machine; recorded as unusable"
                );
                return Ok(report);
            }
            // Everything else — no container runtime, a daemon that will not answer, a port pool with
            // no free slot — is a fact about the machine, and it is returned as a failure because
            // continuing a sweep through it would measure the strategies after it against a datapath
            // this step never established.
            Err(error) => return Err(error),
        };
        let report = self
            .probe_and_record(&strategy, planned.route, cancellation)
            .await?;
        // The exit this test started goes away again, best effort and **after** the measurement: the
        // report is already true and already recorded, and failing the test because a container
        // would not stop would throw away a real observation. A leftover exit is not silent either —
        // it is exactly what `nekotui zapret exit status` and the TUI's `m` window list.
        //
        // By [`ZapretExitTarget::Probe`], not by the port alone: by the time the measurement ends,
        // the port may no longer hold what it held when the plan started — a user's `+` may have
        // published a channel there once the instrument was gone (or once its own listing raced the
        // teardown), and a name-based `docker rm` resolves whatever holds the name *now*. A
        // measurement removes its instrument, and only its instrument (ADR-0160).
        if let Some(port) = planned.started {
            let _ = self.exit_down(&ZapretExitTarget::Probe { port }).await;
        }
        Ok(report)
    }

    /// The outcome §9.4's window already holds for `strategy`, after seeding it from the row.
    ///
    /// One method rather than the seeding and the lookup at each call site, because the two are one
    /// rule and the call that needs it — [`Self::test`] — has to ask *before* it does anything with a
    /// side effect. A caller that asked afterwards would have started an engine to answer a question
    /// the database had already answered. [`Self::sweep_step`] reaches it through `test` and passes
    /// `refresh = true`: a sweep is a deliberate re-measurement (`ADR-0196`), while a bare `test`
    /// keeps §9.4's 60-second window.
    ///
    /// `refresh` is the caller's bypass, and it forgets the in-memory observation rather than
    /// skipping the seeding: a refresh must override what this process remembers *and* what the row
    /// remembers, or a `--refresh` inside the window would still be answered from the database.
    fn cached_outcome(
        &mut self,
        strategy: &ZapretStrategySummary,
        refresh: bool,
    ) -> Option<TestOutcome> {
        if refresh {
            self.tester.forget(strategy.id);
            return None;
        }
        // §9.4's rate-limit has to hold across processes, and the row is the only place the
        // observation time survives one. A negative age means the clock moved backwards, which is
        // not a reason to skip the probe.
        if let (Some(outcome), Some(at_ms)) = (strategy.last_test, strategy.last_test_at_ms)
            && let Ok(age_ms) = u64::try_from(now_ms().saturating_sub(at_ms))
        {
            self.tester
                .seed(strategy.id, outcome, Duration::from_millis(age_ms));
        }
        self.tester.cached(strategy.id)
    }

    /// Probe `strategy` through `route` and persist what ran.
    ///
    /// The caller has already established that §9.4's window does not cover `strategy`. The tester
    /// checks again anyway — it owns the rule — and a run that lands on the window's boundary between
    /// the two checks is answered from the cache rather than by a second probe, which is the safe
    /// direction for a guarantee that exists to bound how often this product touches the network.
    ///
    /// # Errors
    ///
    /// Whatever the store reports when recording the outcome.
    async fn probe_and_record(
        &mut self,
        strategy: &ZapretStrategySummary,
        route: ProbeRoute,
        cancellation: &CancellationToken,
    ) -> Result<ZapretTestReport, PublicError> {
        let report = self.tester.test(strategy.id, route, cancellation).await;
        if !report.from_cache && report.outcome != TestOutcome::Unknown {
            // `report.reason` rather than `None`: the tester is the one place that knows why a run
            // reached a verdict without numbers, and the store clears the column when it is `None`.
            // Passing `None` here unconditionally would keep a stale `could not mod tls` beside a row
            // that has since started working — the exact confusion the column exists to remove.
            self.db
                .zapret_record_test(
                    strategy.id,
                    report.outcome,
                    report.degree(),
                    report.reason.clone(),
                )
                .await?;
        }
        Ok(report)
    }

    /// Decide where a test of `strategy` must send its probes, starting an exit when it has to.
    ///
    /// # The three cases, in the order they are tried
    ///
    /// 1. **An exit already runs this strategy.** Use it and leave it alone. Its lifetime belongs to
    ///    whoever started it — a sweep's `enable`, or the user's `Enter` — and a test that tore it
    ///    down would take the datapath away from the caller that put it there.
    /// 2. **The container tier can serve.** Start an exit for the strategy and record that this plan
    ///    started it, so the caller can put the machine back. This is what makes a bare
    ///    `nekotui zapret test` honest on a machine where nothing is steering: without it the probe
    ///    would measure the direct path and file that answer under the strategy's name, which is the
    ///    lie the route exists to remove.
    /// 3. **It cannot.** Fall back to [`ProbeRoute::Host`] — the route of the deprecated
    ///    per-platform engine, and the only placement such a machine has.
    ///
    /// # Why the decision is one method
    ///
    /// "Is one already running" and "start one" are the same decision, and the second half needs the
    /// port-allocation rule. A caller that asked the first question and acted on it itself would be a
    /// second place for both to drift.
    ///
    /// # Errors
    ///
    /// * [`ErrorCode::ExternalProcessFailed`] when a container runtime is present but its daemon
    ///   refuses to list containers. There is deliberately **no** fallback to the host route in that
    ///   case: it is a state in which this method cannot know which path it would be measuring, and
    ///   reporting a verdict about the wrong one is the class of claim ADR-0037 exists to keep out
    ///   of this subsystem.
    /// * Everything [`Self::exit_up`] reports, when the tier can serve but the exit will not start.
    async fn plan_test_route(
        &self,
        strategy: &ZapretStrategySummary,
    ) -> Result<PlannedTestRoute, PublicError> {
        let status = self.exit_status().await?;
        // `(strategy, engine)`, not the strategy alone (`ADR-0086`). A running exit whose *name*
        // matches but whose engine does not is a different container running a different engine's
        // compilation of a same-named strategy; probing through it would file the `z2` channel's
        // behaviour under the `z1` row. Matching both is what makes "reuse the exit that is already
        // up" mean what it says.
        let running = status
            .exits
            .iter()
            .find(|row| {
                row.running
                    && row.strategy.as_deref() == Some(strategy.name.as_str())
                    && row.engine == Some(strategy.engine)
            })
            .and_then(|row| row.host_port);
        if let Some(port) = running {
            return Ok(PlannedTestRoute {
                route: ProbeRoute::socks(port),
                started: None,
            });
        }
        if !status.ready() {
            return Ok(PlannedTestRoute {
                route: ProbeRoute::Host,
                started: None,
            });
        }
        // By id, so the exit runs exactly the row this test resolved rather than whatever a
        // re-resolution of the user's spelling would pick if the catalog changed in between.
        //
        // The exit is started as a [`exit::ZapretExitRole::Probe`] and not as a channel: it is an
        // instrument this measurement owns, it is torn down by [`Self::test`] when the measurement
        // ends, and while it lives it must not be reported as a channel a user can route through —
        // which is exactly what the TUI's `-` marker and its green row would otherwise claim about a
        // strategy that is merely *being measured*. The role is a container label, so it is the one
        // fact about the exit that survives the round trip through the runtime.
        let exit = self
            .exit_up_with(
                &strategy.id.to_string(),
                None,
                None,
                exit::ZapretExitRole::Probe,
            )
            .await?;
        Ok(PlannedTestRoute {
            route: ProbeRoute::socks(exit.host_port),
            started: Some(exit.host_port),
        })
    }

    /// Measure `selector`'s strategy, as one step of a sweep.
    ///
    /// # What a step is now, and why it stopped calling `enable`
    ///
    /// This used to be `enable` then `test`, and that pair was correct for exactly as long as the
    /// engine was a **host process**: `winws` and a host `nfqws` desynchronise the machine's own
    /// traffic, so putting a strategy up meant installing a host rule, and a probe without that rule
    /// measured the incumbent and filed the result under the candidate's name. `enable` was the only
    /// way to put the engine in the path.
    ///
    /// The container placement (ADR-0044) moved the activation **into the test**. An exit's netns is
    /// the scope, the probe enters it through the exit's published SOCKS listener, and
    /// [`Self::plan_test_route`] therefore starts the exit the strategy needs — which is precisely
    /// what `enable` was being called for. Keeping the `enable` on top of it was not a harmless
    /// duplicate:
    ///
    /// * **It leaked exits.** `enable` starts an exit on the first free pool port for *that*
    ///   strategy, and nothing tore it down, so a sweep of twenty-two strategies left one container
    ///   per strategy until the pool's fifteen slots ran out and the sweep died with `PortBusy`.
    /// * **It overwrote the engine row.** `enable` records the strategy as *the* active one, so a
    ///   sweep rewrote the machine's reported state once per step — and `z` reads that row.
    /// * **It turned the tier off at the end.** The sweep's caller put the engine back by calling
    ///   `disable` when nothing had been active before it, and `disable` stops **every** exit and the
    ///   host engine. A user who had armed the tier and then swept lost the tier: the virtual group
    ///   vanished and the header control went dark, with no keystroke behind it. That is the
    ///   complaint this method's change closes.
    ///
    /// A step is now only what the handbook says a test is: put the strategy in the path, measure,
    /// record. The exit a step starts belongs to the test and [`Self::test`] tears it down.
    ///
    /// # Errors
    ///
    /// * As [`Self::resolve`]: an unknown or ambiguous selector.
    /// * As [`Self::test`]: planning the route, and the recording write.
    pub async fn sweep_step(
        &mut self,
        selector: &str,
        cancellation: &CancellationToken,
    ) -> Result<ZapretSweepStep, PublicError> {
        // Resolved once and then addressed by id, because re-resolving a name could pick a different
        // row if the catalog changed between the two calls.
        let id = self.resolve(selector).await?.id.to_string();
        // An explicit sweep is a **re-measurement**, so `refresh = true`. §9.4's window still governs
        // the single-strategy `test` and every programmatic caller, but a sweep is the user asking
        // for a new observation of each row it walks — and with `refresh = false` a row measured a
        // minute ago is answered from the database in the same tick as its `testing…` announcement.
        // The walk then *looks* as though it skipped that row, which is the regression `ADR-0196`
        // records. Repeated presses do not re-probe either: `begin_test` refuses a second sweep on
        // the same scope, and the TUI's `l` cancels the running one instead of starting another.
        let report = self.test(&id, true, cancellation).await?;
        // Re-read the row rather than patching the summary in hand: the degree lives in the database
        // (migration `0006`), and a step that reported the pre-test row would tell the caller the
        // observation was not recorded.
        let strategy = self.resolve(&id).await?;
        Ok(ZapretSweepStep {
            strategy,
            outcome: report.outcome,
            degree: report.degree(),
            from_cache: report.from_cache,
        })
    }

    /// What a report from [`Self::test`] was measured with.
    ///
    /// Exposed so a caller that has to *describe* a report can do so from the configuration that
    /// actually ran rather than from a copy of the defaults — a second source of truth for the
    /// budget is exactly how a report ends up claiming a number the probe never used.
    #[must_use]
    pub const fn test_config(&self) -> &ZapretTestConfig {
        self.tester.config()
    }

    /// The rate-limit window still covering `selector`, for a caller that wants to show a countdown.
    ///
    /// # Errors
    ///
    /// From [`Self::resolve`].
    pub async fn retest_after(&self, selector: &str) -> Result<Option<Duration>, PublicError> {
        let strategy = self.resolve(selector).await?;
        Ok(self.tester.retest_after(strategy.id))
    }

    /// How this platform captures traffic, and whether it is capturing now.
    ///
    /// # Errors
    ///
    /// Returns whatever the store reports for the persisted engine snapshot.
    pub async fn capture(&self) -> Result<ZapretCaptureReport, PublicError> {
        let snapshot = self.db.zapret_engine_state().await?;
        Ok(capture_report(
            snapshot.status == ZapretEngineStatus::Running,
        ))
    }

    /// The paths this service works with.
    #[must_use]
    pub const fn paths(&self) -> &AppPaths {
        &self.paths
    }

    /// Render `selector`'s strategy into a directory a **container exit** can be started from.
    ///
    /// This is the host half of the container track and the answer to "the container executes, the
    /// host compiles" (handbook §5.2, Р8). Nothing is started and no runtime is needed: the output is
    /// four things on disk — a command line, an nftables batch, the exit's own `sing-box` document
    /// and the strategy's assets — which `docker run` mounts. See [`neko_runtime::zapret::exit`] for
    /// the layout and for why the entrypoint reads the command line **one token per line** rather than
    /// splitting it (ADR-0094): a profile label may hold a space, and a reader that word-split the file
    /// would hand the engine three arguments where the strategy wrote one.
    ///
    /// # Why the target is `NfqwsArgv` and not [`CompileTarget::host`]
    ///
    /// The container is **Linux on every host**, so an exit is always an `nfqws` argv. On macOS
    /// [`CompileTarget::host`] answers [`CompileTarget::ZapretdToml`], and a document for the Darwin
    /// daemon mounted into an Alpine/Debian container would be an engine that starts with nothing to
    /// run — the silent failure this track exists to stop producing. The target is therefore spelled
    /// out rather than derived, and `the_export_target_is_the_containers_not_the_hosts` fails if that
    /// ever changes back.
    ///
    /// # Errors
    ///
    /// * [`ErrorCode::NotFound`] / [`ErrorCode::InvalidArgument`] from [`Self::resolve`].
    /// * [`ErrorCode::ZapretCapabilityUnsupported`] when the strategy needs a technique the `nfqws`
    ///   argv cannot express, with every incompatible field listed rather than the first.
    /// * Whatever [`neko_runtime::zapret::exit::write`] reports: [`ErrorCode::IoError`] when the
    ///   directory cannot be written, [`ErrorCode::ZapretAssetMissing`] when the catalog does not hold
    ///   an asset the strategy references, and [`ErrorCode::InvalidArgument`] when a token cannot
    ///   survive the trip through the command-line file.
    pub async fn export_exit(
        &self,
        selector: &str,
        dir: &Path,
    ) -> Result<ZapretExitExport, PublicError> {
        self.export_exit_network(selector, dir, &ExitNetwork::default())
            .await
    }

    /// [`Self::export_exit`], with the exit's network made explicit.
    ///
    /// Split out rather than folded into one method with a parameter, because the resolver is a
    /// policy a caller usually has no opinion about: an exit that is being rendered for inspection
    /// (`nekotui zapret export`) wants the measured default, and one that is being started
    /// ([`Self::exit_up`]) wants whatever the environment configured. Making both spell it would put
    /// the default in two places.
    ///
    /// # Errors
    ///
    /// As [`Self::export_exit`].
    pub async fn export_exit_network(
        &self,
        selector: &str,
        dir: &Path,
        network: &ExitNetwork,
    ) -> Result<ZapretExitExport, PublicError> {
        let strategy = self.resolve(selector).await?;
        let spec = self.db.zapret_get_spec(strategy.id).await?;
        let target = exit_target_for(&spec);
        let config = compile(&spec, target).map_err(|error| {
            PublicError::new(
                error.code,
                format!(
                    "{} cannot run {:?} in a container",
                    spec.engine.display_name(),
                    strategy.name
                ),
            )
            .detail(
                error
                    .incompatible
                    .iter()
                    .map(ToString::to_string)
                    .collect::<Vec<_>>()
                    .join("; "),
            )
        })?;
        let plan = exit::plan(&config, exit::QUEUE)?;
        let dropped: Vec<String> = plan.dropped().iter().map(ToString::to_string).collect();
        let queue = plan.queue();
        let bundle = exit::write(&plan, network, &self.paths.zapret_assets_dir(), dir)?;
        Ok(ZapretExitExport {
            strategy,
            queue,
            tokens: bundle.tokens(),
            bundle,
            dropped,
        })
    }
}

/// What [`ZapretService::export_exit`] wrote, for a caller that reports it.
#[derive(Debug)]
pub struct ZapretExitExport {
    /// The strategy that was rendered.
    pub strategy: ZapretStrategySummary,
    /// The queue the exit's rule feeds and its engine binds.
    pub queue: u16,
    /// How many tokens the container will run, so "the strategy is empty" is visible before the
    /// container is started rather than after.
    pub tokens: usize,
    /// Where everything landed, including the two paths the container mounts.
    pub bundle: exit::ExitBundle,
    /// The fields the compiler could not express, reported rather than refused (handbook §9.3 step 4).
    pub dropped: Vec<String>,
}

// =============================================================================================
// Container exits: the product owns the traffic
// =============================================================================================

/// The image the ecosystem tier builds, and the one an exit is started from unless told otherwise.
pub const DEFAULT_EXIT_IMAGE: &str = "nekotui-zapret-exit:latest";

/// How an exit is configured beyond the strategy it runs.
///
/// Two fields, and neither is a strategy or a port: those are the two choices this product makes per
/// activation, and a configuration object that could carry them would be a place for a script to put
/// them back.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ZapretExitConfig {
    /// The image, which the ecosystem tier built and this tier only names.
    pub image: String,
    /// How the exit resolves names and where it listens inside its netns.
    pub network: ExitNetwork,
}

impl Default for ZapretExitConfig {
    fn default() -> Self {
        Self {
            image: DEFAULT_EXIT_IMAGE.to_owned(),
            network: ExitNetwork::default(),
        }
    }
}

impl ZapretExitConfig {
    /// The configuration the environment asks for, over the measured defaults.
    ///
    /// The variable names are the **ecosystem tier's own** (`NEKOTUI_CTR_*`), deliberately: the image
    /// name and the resolver are the two things a build script and the product must agree about, and
    /// two spellings of them would be two machines that look like one.
    #[must_use]
    pub fn from_env() -> Self {
        let mut config = Self::default();
        if let Some(image) = env_non_empty("NEKOTUI_CTR_IMAGE") {
            config.image = image;
        }
        if let Some(resolver) = env_non_empty("NEKOTUI_CTR_RESOLVER") {
            config.network.resolver = resolver;
        }
        if let Some(port) =
            env_non_empty("NEKOTUI_CTR_RESOLVER_PORT").and_then(|value| value.parse::<u16>().ok())
        {
            config.network.resolver_port = port;
        }
        config
    }
}

/// One exit, as [`ZapretService::exit_up`] left it.
///
/// `Serialize`/`Deserialize` because the LAN toggle answers over the API with the exit it re-created,
/// so a remote TUI gets the new direction without a second list call.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ZapretExit {
    /// The strategy the exit runs.
    pub strategy: ZapretStrategySummary,
    /// The host port the exit is published on: nekotui's choice, and the exit's identity.
    pub host_port: u16,
    /// Whether the exit is published on the LAN (`0.0.0.0`) rather than on loopback.
    ///
    /// Carried here so a caller that has just started an exit can say which direction it opens
    /// without re-reading the container list, exactly as the port is carried.
    pub share_lan: bool,
    /// The container's name.
    pub container: String,
    /// The queue the exit's rule feeds and its engine binds.
    pub queue: u16,
    /// How many tokens the engine runs, so "the strategy is empty" is visible.
    pub tokens: usize,
    /// The fields the compiler could not express, reported rather than refused (handbook §9.3 step 4).
    ///
    /// Carried on the exit rather than only on [`ZapretExitExport`] because `enable` reaches the exit
    /// through `exit_up`, and a caller that never sees the export would otherwise lose the report —
    /// which is exactly the §25 requirement that a strategy running "slightly different" from its
    /// text must be surfaced rather than hidden.
    pub dropped: Vec<String>,
    /// How many asset files the strategy references and the bundle therefore staged.
    pub assets: usize,
    /// Where the bundle the container mounts lives.
    pub bundle: PathBuf,
    /// The container's log so far — both streams, the engine's errors included — empty when the
    /// entrypoint has printed nothing.
    pub logs: String,
}

impl ZapretExit {
    /// The endpoint an application — or an AUX slot — connects to.
    ///
    /// The one line a caller needs to wire this exit into the runtime, which is why it is a method
    /// rather than a `format!` at each site: the published port and the container's own port are
    /// different numbers and it is the **published** one that goes here.
    #[must_use]
    pub fn endpoint(&self) -> String {
        format!("127.0.0.1:{}", self.host_port)
    }
}

/// Which exits [`ZapretService::exit_down`] should remove.
///
/// Serializable because the TUI's `+` toggle sends one: an exit is stopped by naming what it *is*
/// rather than by naming a container, and the three names here are the three ways a user can point at
/// one — "all of them", "the one on this port", "the one a measurement left running on this port",
/// "the one running this strategy on this engine".
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ZapretExitTarget {
    /// Every exit this product started.
    All,
    /// The exit published on this port.
    ///
    /// A struct variant for the same reason [`Self::Strategy`] is one: `#[serde(tag = "kind")]` can
    /// only flatten a payload that serialises as a map, so `Port(u16)` compiled and then failed at
    /// **serialization** — `cannot serialize tagged newtype variant … containing an integer` — which
    /// made every `exit down --port` fail on the daemon path and work only in-process, where nothing
    /// is serialized at all. `All`, being a unit variant, was the one target that ever worked.
    Port { port: u16 },
    /// The **probe** exit a measurement started on this port — and nothing else.
    ///
    /// The sweep tears its instrument down by the port it started it on, but a port's identity is
    /// shared with channels (ADR-0047) and can change owners while a measurement is still finishing
    /// its last words: the reported `nekotui-zapret-exit-2081 is removing` during a running `l` was a
    /// channel's start and the sweep's teardown meeting on one name. A probe target therefore
    /// carries the **role** as well as the port, so a measurement can only ever remove the kind of
    /// container it created — `docker rm` by name can resolve to a container created after the
    /// listing, and this is what makes that window harmless (ADR-0160).
    Probe { port: u16 },
    /// The exit running this strategy **on this engine**, as a **channel**.
    ///
    /// Transport only: a probe running the same strategy is a measurement's instrument, never the
    /// object of a key. `+`/`shift+<n>` stop and move *their own* container, and a running sweep's
    /// probe survives both (ADR-0052, ADR-0160) — a probe is torn down by [`Self::Probe`] by
    /// whoever started it.
    ///
    /// Both halves, because `ADR-0086` gives the two engines the same strategy names on purpose: a
    /// target that named the strategy alone would select two containers, and did — it is how a probe
    /// of the `z1` row stopped the `z2` channel beside it.
    ///
    /// A struct variant rather than a two-field tuple, and that is not style: `#[serde(tag = "kind")]`
    /// can only flatten a variant whose payload serialises as a map, so a tuple of two primitives
    /// would fail at *serialization* time — which is to say, only on the daemon path, where the TUI
    /// would have seen "exit down failed" with no way to tell why.
    Strategy { name: String, engine: EngineFamily },
}

/// Whether a listed container is the one `target` names.
///
/// A free function rather than a `match` inside [`ZapretService::exit_down`] so the rule is
/// testable without a container runtime — and so the rule is *one* thing. It was three lines inside
/// an `async fn`, which is why the strategy arm could match on the name alone for a whole iteration
/// after `ADR-0086` made a name ambiguous between the two engines (`ADR-0088`).
///
/// A record with **no** engine label never matches a strategy target: it was started by a build
/// before the label existed, and "unknown engine" is not a licence to guess.
fn exit_matches(record: &exit::ExitRecord, target: &ZapretExitTarget) -> bool {
    match target {
        ZapretExitTarget::All => true,
        ZapretExitTarget::Port { port } => record.host_port == Some(*port),
        ZapretExitTarget::Probe { port } => {
            record.role.is_probe() && record.host_port == Some(*port)
        }
        ZapretExitTarget::Strategy { name, engine } => {
            record.is_transport()
                && record.strategy.as_deref() == Some(name.as_str())
                && record.engine == Some(*engine)
        }
    }
}

/// Where a test will send its probes, and what it had to start in order to do it.
///
/// The pair travels together because they are one decision with two halves: a caller that knew only
/// the route could not put the machine back, and a caller that knew only what was started could not
/// issue the probe. See [`ZapretService::plan_test_route`].
#[derive(Debug, Clone)]
struct PlannedTestRoute {
    /// The path the probes are issued through.
    route: ProbeRoute,
    /// The **port** of the exit this plan started, when it started one.
    ///
    /// The port, and not the strategy: the port is the exit's identity everywhere else in this
    /// subsystem (`exit up` chooses it, the AUX slot points at it, `shift+<n>` names it), and it
    /// names exactly one container. A strategy name does not — `ADR-0086` gives the two engines the
    /// same names, so tearing a probe down by name is how a measurement removed the user's channel.
    started: Option<u16>,
}

/// One row of [`ZapretExitStatus`].
///
/// `Serialize`/`Deserialize` because the TUI reads this list over the API to render the exits
/// beside the runtime's own AUX slots. Without it the `m` window could only show exits in the
/// embedded case, and a TUI talking to a daemon would silently show an empty list — the worst
/// outcome, because it reads as "nothing is running".
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ZapretExitRow {
    /// The container's name.
    pub name: String,
    /// The published port, or `None` for a container carrying no port label.
    pub host_port: Option<u16>,
    /// The strategy it runs, or `None`.
    ///
    /// Half of the identity: since `ADR-0086` one strategy name exists once per engine, so a caller
    /// matching a running exit uses this together with [`Self::engine`].
    pub strategy: Option<String>,
    /// The engine family the exit executes, or `None` for a container started before the label
    /// existed.
    ///
    /// `#[serde(default)]` for the same reason [`Self::probe`] has it: a payload from a build
    /// without the field deserializes to `None`, which reads as "unknown engine" rather than
    /// silently claiming the engine the reader had in mind — the assumption that made a `z1` probe
    /// run through a `z2` exit.
    #[serde(default)]
    pub engine: Option<EngineFamily>,
    /// Whether it is published to the LAN (`0.0.0.0`) rather than to loopback.
    pub share_lan: bool,
    /// Whether the runtime calls it running.
    pub running: bool,
    /// Whether a *measurement* started it rather than the user.
    ///
    /// Read from the container's role label, so it is the fact the container was started with. A
    /// probe exit is a `Running` container with a strategy and a published port — indistinguishable
    /// from a channel in every other field — and a UI that could not tell them apart presented a
    /// strategy that was merely *being measured* as connected, which is the claim ADR-0037 exists to
    /// keep out of this subsystem.
    ///
    /// `#[serde(default)]` because the field is new: a payload from a build without it deserializes
    /// to `false`, which reads as the channel — the conservative direction, since calling a channel a
    /// probe would hide a connection the user established.
    #[serde(default)]
    pub probe: bool,
    /// The runtime's own status line, verbatim.
    pub state: String,
    /// The address another device can dial, set exactly when this exit really is reachable from the
    /// network.
    ///
    /// # Why this is not `share_lan`
    ///
    /// [`Self::share_lan`] is the **container's** publish address, and on Windows the container has no
    /// address on this machine's network at all: the carrier is a `dockerd` inside a WSL2 distribution,
    /// `0.0.0.0` there is the VM's wildcard, and Windows mirrors it onto the host only through its
    /// localhost relay. An exit the row called shared therefore had no listener a phone could reach —
    /// the reported "it says shared, but YouTube does not work from another device". This field is the
    /// reachability fact: the host-side publication (`neko_runtime::zapret::lan_relay`) is running and
    /// answers on the address printed here, or it is `None` and [`Self::lan_error`] says why.
    ///
    /// `#[serde(default)]` because the field is new: an older build's payload reads as "nothing is
    /// published", which is the conservative direction and the one the interface already handles.
    #[serde(default)]
    pub lan_endpoint: Option<String>,
    /// Why a shared exit has no [`Self::lan_endpoint`].
    #[serde(default)]
    pub lan_error: Option<String>,
}

impl ZapretExitRow {
    fn from_record(record: &exit::ExitRecord) -> Self {
        Self {
            name: record.name.clone(),
            host_port: record.host_port,
            strategy: record.strategy.clone(),
            engine: record.engine.clone(),
            share_lan: record.share_lan,
            running: record.is_running(),
            probe: record.role.is_probe(),
            state: record.state.clone(),
            // Filled by whoever knows this machine's network, which is not the container runtime:
            // `AppService::zapret_exits` reconciles the host-side publication and stamps the result.
            lan_endpoint: None,
            lan_error: None,
        }
    }

    /// Whether this row is a channel a user can route traffic through.
    ///
    /// The positive spelling of [`Self::probe`], so a reader that is asking "is this a channel" does
    /// not have to negate a field name to say so.
    #[must_use]
    pub const fn is_transport(&self) -> bool {
        !self.probe
    }

    /// Whether this row is a channel that is up and reachable right now.
    ///
    /// The conjunction every per-strategy reader actually wants — the `C` column, the green row, the
    /// `m` window's port — asked once here rather than spelled out at each site, where one of the
    /// three terms is the one that gets forgotten.
    #[must_use]
    pub fn is_connected_channel(&self) -> bool {
        self.is_transport() && self.running && self.host_port.is_some()
    }

    /// The local SOCKS endpoint a client dials, or `None` when the row carries no published port.
    ///
    /// The **loopback** endpoint, not an outbound address: an exit's traffic leaves through its own
    /// container, so it has no server address to name, and the string a user actually needs is the one
    /// they paste into a client. Those are different things and this is the second — the reason a row
    /// without a port returns `None` rather than the container's own `1080`, which is inside the
    /// container's netns and unreachable from the host.
    ///
    /// The same computation as [`ZapretExit::endpoint`], and deliberately so: the CLI prints this
    /// string under its `endpoint` label and the TUI's `m` window shows it per row, so two `format!`s
    /// that drifted apart would have the two surfaces disagree about where to connect.
    #[must_use]
    pub fn endpoint(&self) -> Option<String> {
        self.host_port.map(|port| format!("127.0.0.1:{port}"))
    }

    /// The string a user pastes into a universal SOCKS client.
    ///
    /// [`Self::endpoint`] is always `127.0.0.1` because that is where the port is published for local
    /// use. A **LAN-shared** exit is also reachable from another machine, and there the string a user
    /// needs is the address the product really published — [`Self::lan_endpoint`], filled by the read
    /// that reconciles the publication (`ADR-0159`). Printing `0.0.0.0` would name a bind no client can
    /// dial, and printing the machine's own address for a share that produced no listener is what the
    /// maintainer disproved from another device; so a share without an endpoint reads as loopback.
    ///
    /// `lan_ip` is the fallback for a payload from a build that does not fill the field: it is used only
    /// when nothing says the publication exists, which keeps an older daemon's window as useful as it
    /// was and no more confident than it deserves.
    #[must_use]
    pub fn dial_endpoint(&self, lan_ip: Option<std::net::Ipv4Addr>) -> Option<String> {
        let port = self.host_port?;
        if let Some(endpoint) = &self.lan_endpoint {
            return Some(endpoint.clone());
        }
        // The machine's own address is used only when nothing says the publication **failed**: that is
        // a payload from a build which does not fill the field, and the address it printed before is the
        // best answer available there. A share this build tried and could not publish carries a reason,
        // and then loopback is the truth.
        if self.share_lan
            && self.lan_error.is_none()
            && let Some(ip) = lan_ip
        {
            return Some(format!("{ip}:{port}"));
        }
        Some(format!("127.0.0.1:{port}"))
    }
}

/// What [`ZapretService::exit_status`] found.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ZapretExitStatus {
    /// The container runtime's CLI, or `None` when there is none — in which case [`Self::guidance`]
    /// says what to install and the rest of the struct is empty rather than an error.
    pub runtime: Option<String>,
    /// Whether that runtime's **daemon** answers.
    ///
    /// A separate field from [`Self::runtime`] because a CLI with a stopped daemon is the state a
    /// fresh install is in, and it has a different fix from "nothing is installed": telling someone
    /// to install Docker when they already have it wastes the one message they will read.
    pub daemon: bool,
    /// The image name this tier would start an exit from.
    pub image: String,
    /// Whether that image exists locally.
    pub image_present: bool,
    /// The exits this product started, running or not.
    pub exits: Vec<ZapretExitRow>,
    /// The ecosystem commands to run, set exactly when [`Self::runtime`] is `None`.
    pub guidance: Option<String>,
}

impl ZapretExitStatus {
    /// Whether an exit could be started right now.
    ///
    /// All three halves are required and none is optional: a runtime with no daemon can start
    /// nothing, a daemon with no image can start nothing, and an image with no runtime is a tarball.
    #[must_use]
    pub fn ready(&self) -> bool {
        self.runtime.is_some() && self.daemon && self.image_present
    }

    /// The **one line** to print when an exit cannot be started, or that it can.
    ///
    /// One line is the contract rather than a figure of speech: the CLI prints it under an `advice`
    /// label, and the TUI uses it as the heading of the error modal *and* as the footer flash, which
    /// is a single clipped row. So each arm names the state and the command and nothing else — the
    /// spelling-out lives in [`Self::guidance`], which is a block, and in the error's `detail`.
    ///
    /// A single method rather than a `match` at each surface, because this is the text a user reads
    /// at the exact moment the product has failed them. Three spellings of "what do I do now" is how
    /// a user ends up doing the wrong one.
    ///
    /// The four states are distinguished rather than collapsed into "unavailable", and the
    /// distinction is the point: `docker` installed with the daemon stopped and `docker` not
    /// installed at all look identical to a version check and have different fixes.
    #[must_use]
    pub fn advice(&self) -> String {
        match (self.runtime.as_deref(), self.daemon, self.image_present) {
            (None, _, _) => {
                "no container runtime — run `just zapret-ctr-doctor` to see what to install"
                    .to_owned()
            }
            (Some(runtime), false, _) => format!(
                // The platform's own word for the carrier, and the same parenthetical the DNS
                // subsystem uses: a stopped daemon is fixed by starting the runtime, not by a
                // maintainer's build recipe — and the product has just tried to start it itself
                // (ADR-0150). Kept inside the footer's one clipped row.
                "the {runtime} daemon is not answering — start it (macOS: `colima start`), retry"
            ),
            (Some(_), true, false) => format!(
                "the exit image {} is not built — `just zapret-ctr-setup`",
                self.image
            ),
            (Some(runtime), true, true) => format!(
                "the container exit is ready on {runtime} — `nekotui zapret exit up <strategy>`"
            ),
        }
    }
}

/// The published port a pinned exit slot maps to, or `None` when there is no such slot.
///
/// `slot` is 1-based, because that is how the AUX hotkeys are numbered: `shift+1` is the first slot,
/// which is [`neko_domain::ports::first_aux_port`] — one above `base` — and the span runs 15 ports,
/// one per AUX slot the runtime can hold.
///
/// # Why the mapping lives here and not in the caller
///
/// The AUX pool is allocated in this crate, and a caller that re-derives a port range is a second
/// source of truth for it whose failure mode is silent: two ranges drift into each other and the
/// product binds a port it did not mean to. The TUI therefore passes the digit and the owner's base
/// port and never computes the number itself.
///
/// `base` is a parameter rather than a constant because the block has one owner
/// ([`neko_domain::ports`]): set `NEKOTUI_BASE_PORT=3055` and slot 1 is 3056, for a server row and a
/// strategy exit alike (ADR-0047).
#[must_use]
pub const fn exit_slot_port(base: u16, slot: u8) -> Option<u16> {
    neko_domain::ports::aux_port(base, slot as u16)
}

/// The ports an exit must not take: the runtime's own, held or planned, plus the exits already up.
///
/// This is the whole of the "one pool, two writers, no loose ends" argument (ADR-0047). The runtime's
/// own allocator already skips ports it can *bind*, but a port it has assigned to an AUX and not yet
/// bound is invisible to a bind probe — so the planned ports are unioned in explicitly. `desired` is
/// consulted as well as `applied` because that gap is exactly the window between "the runtime decided"
/// and "sing-box is listening".
///
/// A free function rather than four lines inside the service so the union is unit-testable without a
/// container runtime: it is the part with a contract, and the `snapshot()` call is the only part that
/// needs the machine.
fn exit_port_reservations(
    runtime: Option<&RuntimeHandle>,
    existing: &[exit::ExitRecord],
) -> Vec<u16> {
    let mut reserved: Vec<u16> = existing
        .iter()
        .filter_map(|record| record.host_port)
        .collect();
    if let Some(runtime) = runtime {
        let snapshot = runtime.snapshot();
        reserved.extend(
            snapshot
                .applied
                .connections
                .iter()
                .map(|connection| connection.socks_addr.port()),
        );
        if let Some(desired) = &snapshot.desired {
            reserved.extend(
                desired
                    .connections
                    .iter()
                    .filter_map(|conn| conn.socks_port),
            );
        }
    }
    reserved
}

/// The connection the runtime is serving (or has planned) on `port`, if any.
///
/// # Why this is a question about two writers
///
/// The 208x range is one namespace with two occupants: a SOCKS listener the runtime owns, and a
/// container exit this product publishes (ADR-0047). [`exit_port_reservations`] already makes the
/// **exit** allocator avoid the runtime's ports; this is the same fact asked the other way round, so
/// that a caller about to publish on a *named* port can find out whether the name is taken by a
/// connection rather than by another exit.
///
/// `applied` and `desired` are both consulted for the same reason the reservation set unions them: a
/// port the runtime has *planned* is as taken as one it has already bound, and the gap between the
/// two is exactly the window in which a second writer would otherwise be told the port is free.
///
/// `None` therefore means "no connection", not "free" — a foreign process and a running exit both
/// answer `None` here, and are found by [`neko_runtime::ports::is_free`] or by the exit list.
#[must_use]
pub fn runtime_port_holder(runtime: Option<&RuntimeHandle>, port: u16) -> Option<ServerId> {
    snapshot_port_holder(&runtime?.snapshot(), port)
}

/// The decision [`runtime_port_holder`] makes, taken on a snapshot rather than on a handle.
///
/// It is split out for one reason: the two-writer question is the whole of the behaviour, and it is
/// answerable from a value. A caller that reads the live handle can only be tested by standing up a
/// coordinator, which would test the coordinator rather than the rule. The rule is: a port the
/// runtime has **applied** is taken by the server serving it, and a port it has **desired** is taken
/// by the server that will serve it — applied first, because a port that is already bound has an
/// owner even while a newer plan is still in flight.
#[must_use]
pub fn snapshot_port_holder(snapshot: &RuntimeSnapshot, port: u16) -> Option<ServerId> {
    snapshot
        .applied
        .connections
        .iter()
        .find(|connection| connection.socks_addr.port() == port)
        .map(|connection| connection.server_id)
        .or_else(|| {
            snapshot.desired.as_ref().and_then(|desired| {
                desired
                    .connections
                    .iter()
                    .find(|connection| connection.socks_port == Some(port))
                    .map(|connection| connection.server_id)
            })
        })
}

impl ZapretService {
    /// Start (or re-point) the exit that runs `selector`'s strategy.
    ///
    /// # The three choices this method makes, and why they are here rather than in a recipe
    ///
    /// * **Which strategy.** The argument, resolved against the catalog — the same resolution
    ///   `import` and `enable` use, so a strategy the CLI can enable is one an exit can run.
    /// * **Which port.** `port` when the caller named one, otherwise the port an exit already running
    ///   this strategy publishes, otherwise a free AUX port above the configured base. A **channel**
    ///   takes the lowest free slot; a **probe** takes the highest one, so a test does not occupy the
    ///   slot `+` would choose next ([`Self::allocate_probe_exit_port`]). The middle case is what
    ///   makes a repeated `exit up` idempotent instead of piling up exits, and it is the reason the
    ///   port is the exit's identity rather than the strategy's.
    /// * **Which container.** [`exit::container_name`] of that port, which is why re-pointing an exit
    ///   at a new strategy replaces a container rather than adding one.
    ///
    /// # The order, which is not arbitrary
    ///
    /// The previous container is removed **before** the bundle is rewritten. The bundle directory is
    /// mounted into it, so clearing the directory while the old container still ran would leave it
    /// reading a hole; and removing the container first costs nothing because the netns and the rule
    /// inside it die with it (handbook §5.4). The removal is best effort: "there was no previous
    /// exit" and "it is gone" are the same state.
    ///
    /// # Errors
    ///
    /// * [`ErrorCode::UnsupportedEnvironment`] when there is no container runtime, with the
    ///   ecosystem commands in the detail. This is the "nekotui cannot reach the container-router"
    ///   case, and it is answered by telling the user what to install rather than by failing quietly.
    /// * [`ErrorCode::ExternalProcessFailed`] when the daemon is stopped, or when the image is not
    ///   built — the two states that look the same to a user and have different fixes, so they are
    ///   reported separately.
    /// * [`ErrorCode::PortBusy`] when no port above the base is free.
    /// * Everything [`Self::export_exit_network`] reports.
    pub async fn exit_up(
        &self,
        selector: &str,
        port: Option<u16>,
    ) -> Result<ZapretExit, PublicError> {
        self.exit_up_with(selector, port, None, exit::ZapretExitRole::Transport)
            .await
    }

    /// Re-point the exit `selector`'s strategy runs on, turning LAN sharing on or off.
    ///
    /// A start rather than a live change, because a container's publish mapping is fixed when it is
    /// created: the container is removed and started again on the same port with the new binding. The
    /// port does not move, so a client already pointed at it keeps working — only the interface the
    /// port is reachable on changes.
    ///
    /// # Errors
    ///
    /// * [`ErrorCode::NotFound`] when no exit is running that strategy. Sharing an exit to the
    ///   network is a property of a running exit; starting one here would turn a share key into a
    ///   connect key, which is not a meaning `shift+-` has ever had.
    /// * Otherwise as [`Self::exit_up`].
    pub async fn exit_share(
        &self,
        selector: &str,
        share_lan: bool,
    ) -> Result<ZapretExit, PublicError> {
        let config = ZapretExitConfig::from_env();
        let carrier = Carrier::detect_with(&config.image, self.carrier_runtime.clone()).await?;
        let strategy = self.resolve(selector).await?;
        let running = carrier.list().await.unwrap_or_default();
        // Only a **channel** counts, and the role is what says so: a probe exit left over from a
        // measurement runs the same strategy on the same kind of port, and turning *it* into a
        // channel would answer a share key by silently re-pointing an instrument the user never
        // established — the same substitution the TUI refuses one layer up, which is why the two
        // agree on what "connected" means.
        let Some(port) = running
            .iter()
            .find(|record| {
                record.is_transport() && record.strategy.as_deref() == Some(strategy.name.as_str())
            })
            .and_then(|record| record.host_port)
        else {
            return Err(PublicError::new(
                ErrorCode::NotFound,
                format!("{:?} is not connected", strategy.name),
            )
            .detail(
                "start its exit first with `+` (or `shift+<n>` for a named slot); sharing a \
                 strategy that is not connected would have to start one, which is what `+` is for",
            ));
        };
        self.exit_up_with(
            selector,
            Some(port),
            Some(share_lan),
            exit::ZapretExitRole::Transport,
        )
        .await
    }

    /// [`Self::exit_up`] with every choice explicit.
    ///
    /// `share_lan` is tri-state on purpose: `None` means "keep whatever the current exit has" (the
    /// ordinary `exit up`), `Some(_)` means the caller decided (which is only [`Self::exit_share`]).
    ///
    /// `role` is not tri-state and has no default, because it is the one choice the caller always
    /// knows and the container is the only place it can be recorded: `exit up` is the user's channel
    /// and a measurement's route is an instrument, and a reader of the exit list can tell them apart
    /// only from the label this writes. See [`exit::ZapretExitRole`].
    async fn exit_up_with(
        &self,
        selector: &str,
        port: Option<u16>,
        share_lan: Option<bool>,
        role: exit::ZapretExitRole,
    ) -> Result<ZapretExit, PublicError> {
        let config = ZapretExitConfig::from_env();
        let carrier = Carrier::detect_with(&config.image, self.carrier_runtime.clone()).await?;
        // The carrier is **brought up** rather than only asked about: a stopped Colima is a state this
        // product can repair itself (ADR-0150), and refusing there is what left the reported user
        // with a dead control and advice they could not run. `ensure_daemon` is one `docker info` in
        // the ordinary case and bounded at every step in the other, and it is only here — on the path
        // that starts an exit — and never on a read.
        // The returned carrier is the one that answered: on Windows starting the native `dockerd`
        // switches away from the desktop runtime that was detected but cannot desynchronise
        // (`ADR-0165`), so every step below must ask **that** carrier about the image and the bundle.
        let Some(carrier) = carrier.ensure_daemon().await else {
            return Err(PublicError::new(
                ErrorCode::ExternalProcessFailed,
                format!("the {} daemon is not answering", carrier.cli()),
            )
            .detail(
                "the container runtime is installed but its daemon is stopped, and this product \
                 could not start it; start it and try again, then run 'nekotui doctor' to see which \
                 carrier this machine has",
            ));
        };
        if !carrier.image_present().await {
            return Err(PublicError::new(
                ErrorCode::NotFound,
                format!("the exit image {} is not built", carrier.image()),
            )
            .detail(
                "the ecosystem tier builds it: 'just zapret-ctr-setup' checks the carrier, builds \
                 the image and converts the strategy corpus",
            ));
        }

        let strategy = self.resolve(selector).await?;
        // A caller-supplied port is checked against the exit range before anything is started. The
        // three ranges this product owns are adjacent, and publishing an exit on a 208x AUX listener
        // or on the image's own 1080 would produce a container that binds a port another part of the
        // product believes it owns — the failure the range split exists to prevent, arriving through
        // the one door that takes a number from outside.
        let aux_range = neko_domain::ports::aux_range(self.base_port);
        if let Some(port) = port
            && !aux_range.contains(&port)
        {
            return Err(PublicError::new(
                ErrorCode::InvalidArgument,
                format!("{port} is not a zapret exit port"),
            )
            .detail(format!(
                "an exit publishes on {}..={}; pick one of those, or omit the port and let nekotui \
                 choose the first free one",
                aux_range.start(),
                aux_range.end()
            )));
        }
        // A **pinned** port is not exempt from the pool. `allocate_exit_port` reserves the runtime's
        // ports when it chooses one; naming a port used to skip that check entirely, so an exit could
        // be published over a SOCKS listener the runtime was serving — the container wins the bind and
        // sing-box's inbound for that connection never comes up, which is the reported "with more than
        // three groups sing-box cannot start and it writes a lot of open ports". The check is the same
        // reservation fact, asked of the one occupant that has a name.
        //
        // It is a refusal rather than an eviction because this function cannot move a connection: the
        // desired runtime belongs to `AppService`. The caller that *can* move it does so before
        // arriving here (`AppService::zapret_enable_at`), which is why the TUI never sees this error.
        if let Some(port) = port
            && let Some(holder) = runtime_port_holder(self.runtime().ok(), port)
        {
            return Err(PublicError::new(
                ErrorCode::Conflict,
                format!("AUX slot {port} is served by a SOCKS connection"),
            )
            .detail(format!(
                "server {holder} is the runtime's listener on {port}, and the exit would be a \
                 second writer of a port the runtime already owns; disconnect that server first, or \
                 start the exit from the interface, which frees the slot for you"
            )));
        }
        let existing = carrier.list().await.unwrap_or_default();
        // A **pinned** slot held by a running measurement is refused before anything is removed.
        // The container name below is the *port's* name (`nekotui-zapret-exit-2081`), so the
        // removal a re-point performs would rip the sweep's probe out from under it — and the
        // sweep's own teardown, resolving the same name, would then remove the channel that took
        // the port back. That collision is the reported `2081 is removing` while `l` was running,
        // and the refusal is the one `release_aux_exit` already makes for the same slot: a probe's
        // slot frees itself when the test finishes (ADR-0160).
        if let Some(port) = port
            && let Some(error) = pinned_probe_conflict(&existing, port)
        {
            return Err(error);
        }
        let host_port = match port {
            Some(port) => port,
            None => match reusable_exit_port(&existing, &strategy, role) {
                Some(port) => port,
                None if role.is_probe() => self.allocate_probe_exit_port(&existing)?,
                None => self.allocate_exit_port(&existing)?,
            },
        };
        // The slot's LAN state survives a strategy change unless the caller decided otherwise. It is
        // a property of the *port* the user chose (`shift+-`), not of the strategy that happens to
        // be on it, so re-pointing at another strategy must not silently close the port to the LAN.
        let share_lan = share_lan.unwrap_or_else(|| {
            existing
                .iter()
                .find(|record| record.host_port == Some(host_port))
                .is_some_and(|record| record.share_lan)
        });
        let name = exit::container_name(host_port);

        // Best effort, and before the bundle is rewritten: see the order note above.
        let _ = carrier.remove(&name).await;

        let dir = self.paths.zapret_ctr_exit_dir(host_port);
        exit::reset(&dir)?;
        let exported = self
            .export_exit_network(&strategy.id.to_string(), &dir, &config.network)
            .await?;

        let started = carrier
            .run(&ExitRun {
                name: name.clone(),
                host_port,
                container_port: config.network.socks_port,
                controller_port: self.controller_port()?,
                strategy: &strategy.name,
                engine: strategy.engine,
                queue: exported.queue,
                bundle_dir: &exported.bundle.dir,
                assets_dir: &exported.bundle.assets_dir,
                resolver: &config.network.resolver,
                share_lan,
                role,
            })
            .await?;

        Ok(ZapretExit {
            strategy,
            host_port,
            share_lan,
            container: name,
            queue: exported.queue,
            tokens: exported.tokens,
            dropped: exported.dropped,
            assets: exported.bundle.assets.len(),
            bundle: exported.bundle.dir.clone(),
            logs: started.logs.merged(),
        })
    }

    /// The lowest free port of the shared AUX pool for a **channel**, skipping the ports the runtime
    /// holds or has planned and the ports other exits publish on.
    ///
    /// `+` walks **up** from the first slot; a measurement's probe walks **down** from the last one
    /// ([`Self::allocate_probe_exit_port`]). Keeping the two directions apart is what stops a running
    /// test from taking `2081` — the slot `+` would choose next — without introducing a second pool.
    ///
    /// # Errors
    ///
    /// [`ErrorCode::PortBusy`] when every port in the pool is taken — which is also the honest
    /// signal that the 15-channel ceiling has been reached (ADR-0042 decision 2).
    fn allocate_exit_port(&self, existing: &[exit::ExitRecord]) -> Result<u16, PublicError> {
        ports::allocate_reserved(
            neko_domain::ports::first_aux_port(self.base_port),
            exit::HOST_PORT_SPAN,
            &exit_port_reservations(self.runtime().ok(), existing),
        )
    }

    /// The highest free port of the shared AUX pool for a **measurement's probe**.
    ///
    /// The probe keeps using the one pool (ADR-0047): it is still an exit, and a full pool must be
    /// able to say `PortBusy` rather than publish a second range nobody owns. What changes is the
    /// **direction**. `+` allocates from the bottom, so a test that allocated from the bottom too
    /// occupied exactly the slot the user was about to take; the reported `AUX slot 2081 is
    /// measuring …` was that collision, made worse by the probe's container being named after the
    /// port (ADR-0160). Allocating the probe from the top leaves the ordinary slots free and makes
    /// the two writers meet only when the pool is nearly full, where a refusal is the honest answer.
    ///
    /// # Errors
    ///
    /// [`ErrorCode::PortBusy`] when every port in the pool is taken.
    fn allocate_probe_exit_port(&self, existing: &[exit::ExitRecord]) -> Result<u16, PublicError> {
        ports::allocate_reserved_down(
            neko_domain::ports::last_aux_port(self.base_port),
            exit::HOST_PORT_SPAN,
            &exit_port_reservations(self.runtime().ok(), existing),
        )
    }

    /// Stop and remove exits, returning the containers that were removed.
    ///
    /// # Errors
    ///
    /// [`ErrorCode::UnsupportedEnvironment`] when there is no container runtime, and
    /// [`ErrorCode::ExternalProcessFailed`] when the daemon refuses a removal.
    pub async fn exit_down(&self, target: &ZapretExitTarget) -> Result<Vec<String>, PublicError> {
        let config = ZapretExitConfig::from_env();
        let carrier = Carrier::detect_with(&config.image, self.carrier_runtime.clone()).await?;
        let records = carrier.list().await?;
        let selected = records.iter().filter(|record| exit_matches(record, target));
        let mut removed = Vec::new();
        for record in selected {
            carrier.remove(&record.name).await?;
            removed.push(record.name.clone());
        }
        Ok(removed)
    }

    /// What exits exist, and whether this machine could start one.
    ///
    /// # Availability and content are two questions, asked in that order
    ///
    /// The daemon answering is the whole of availability; the image and the exit list are *content*,
    /// and the two must not be conflated. So the daemon is asked first, and the two content reads are
    /// skipped when it does not answer — which is both the cheapest shape (a stopped daemon costs two
    /// spawns, not four) and the honest one, because `image inspect` against a stopped daemon fails
    /// for a reason that has nothing to do with the image, and reporting "not built" there would send
    /// a user to rebuild something that is already there.
    ///
    /// The two content reads are independent once the daemon has answered, so they run
    /// **concurrently**. This is the cheap half of the fix for a reported defect: the TUI probes this
    /// path on a timer, and a probe that is systematically slower than the timer's budget looks
    /// exactly like a router that is gone. Three sequential spawns become two, and the second is a
    /// `max` rather than a sum.
    ///
    /// # Errors
    ///
    /// [`ErrorCode::ExternalProcessFailed`] when a runtime is present but its daemon refuses to
    /// list. The no-runtime case is **not** an error: it is the state a fresh machine is in, and
    /// [`ZapretExitStatus::guidance`] is the answer to it.
    pub async fn exit_status(&self) -> Result<ZapretExitStatus, PublicError> {
        let config = ZapretExitConfig::from_env();
        let Ok(carrier) = Carrier::detect_with(&config.image, self.carrier_runtime.clone()).await
        else {
            return Ok(ZapretExitStatus {
                runtime: None,
                daemon: false,
                image: config.image,
                image_present: false,
                exits: Vec::new(),
                guidance: Some(neko_runtime::zapret::CARRIER_GUIDANCE.to_owned()),
            });
        };
        let daemon = carrier.daemon_answers().await;
        let (image_present, exits) = if daemon {
            let (image_present, listed) = tokio::join!(carrier.image_present(), carrier.list());
            let exits = listed?.iter().map(ZapretExitRow::from_record).collect();
            (image_present, exits)
        } else {
            (false, Vec::new())
        };
        Ok(ZapretExitStatus {
            runtime: Some(carrier.cli().to_owned()),
            daemon,
            image: config.image,
            image_present,
            exits,
            guidance: None,
        })
    }

    /// The running **transport** exits whose traffic can be accounted right now.
    ///
    /// A separate read from [`Self::exit_status`], and deliberately lighter: the graph asks this
    /// every few seconds, so it must not pay for the daemon probe and the image check that
    /// `exit_status` needs to answer "can this machine start an exit". An exit the runtime does not
    /// call running, a measurement's probe, and a container started before the controller label
    /// existed are all absent — the graph must not present a test or an unreadable API as traffic.
    ///
    /// Best effort by construction: no carrier, no daemon and a failed `docker ps` all read as "no
    /// measurable exits", which is the state in which the other scopes keep working.
    pub async fn running_exit_controllers(&self) -> Vec<ExitController> {
        let config = ZapretExitConfig::from_env();
        let Ok(carrier) = Carrier::detect_with(&config.image, self.carrier_runtime.clone()).await
        else {
            return Vec::new();
        };
        let Ok(records) = carrier.list().await else {
            return Vec::new();
        };
        measurable_exits(records)
    }

    /// A free loopback port for an exit's Clash API (`ADR-0208`).
    ///
    /// The operating system picks it on `127.0.0.1:0` and it is released immediately, the same
    /// reservation the WARP sidecar uses (`ADR-0118`): the container binds it a moment later. It is
    /// deliberately **not** drawn from the AUX block — the API is not a channel, and a free operating
    /// system port that happened to land in the AUX block or the chain range is skipped rather than
    /// published.
    ///
    /// # Errors
    ///
    /// [`ErrorCode::PortBusy`] when no acceptable port could be reserved, and [`ErrorCode::IoError`]
    /// when the loopback interface cannot be bound at all.
    fn controller_port(&self) -> Result<u16, PublicError> {
        let first_aux = neko_domain::ports::first_aux_port(self.base_port);
        let last_aux = first_aux.saturating_add(neko_domain::ports::AUX_SPAN);
        for _ in 0..8 {
            let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).map_err(|error| {
                PublicError::new(
                    ErrorCode::IoError,
                    "cannot reserve a loopback port for the exit's traffic API",
                )
                .detail(error.to_string())
            })?;
            let port = listener.local_addr().map_err(|error| {
                PublicError::new(ErrorCode::IoError, "cannot read the reserved loopback port")
                    .detail(error.to_string())
            })?;
            let port = port.port();
            drop(listener);
            if neko_domain::is_chain_port(self.base_port, port)
                || (self.base_port..=last_aux).contains(&port)
            {
                continue;
            }
            return Ok(port);
        }
        Err(PublicError::new(
            ErrorCode::PortBusy,
            "no free loopback port for the exit's traffic API",
        ))
    }
}

/// One running exit whose Clash API answers.
///
/// The three fields the accounting reader needs and nothing else: the name keys the dedupe of
/// connection lines across polls, the channel port is what a log line names, and the controller port
/// is where the JSON is (`ADR-0208`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExitController {
    /// The container's name, from [`exit::container_name`].
    pub name: String,
    /// The published SOCKS port — the exit's identity, and the number a log line names.
    pub host_port: u16,
    /// The host loopback port the Clash API is published on.
    pub controller_port: u16,
}

/// Which of `records` can be measured, in the order the runtime listed them.
fn measurable_exits(records: Vec<exit::ExitRecord>) -> Vec<ExitController> {
    records
        .into_iter()
        .filter_map(|record| {
            if !record.is_running() || !record.is_transport() {
                return None;
            }
            Some(ExitController {
                name: record.name,
                host_port: record.host_port?,
                controller_port: record.controller_port?,
            })
        })
        .collect()
}

/// The refusal [`ZapretService::arm`] raises when the container tier cannot serve.
///
/// Split out from `arm` so the *message* is testable without a container runtime, a daemon or an
/// image: the three things that decide it are all fields of [`ZapretExitStatus`], which the tests
/// build by hand, and the readiness probe itself is the only part that needs the machine.
///
/// The message is [`ZapretExitStatus::advice`] — the one line naming the state and the command —
/// because arming is the moment a user finds out the placement is missing, and it is the same
/// sentence the CLI prints under its `advice` label and the TUI shows as the modal heading. Three
/// spellings of "what do I do now" is how a user ends up doing the wrong one. The spelling-out goes
/// in the detail, and the fallback sentence is used exactly when there is no guidance block, which is
/// the case for every state where a runtime *was* found.
fn arm_refusal(status: &ZapretExitStatus) -> PublicError {
    PublicError::new(ErrorCode::UnsupportedEnvironment, status.advice()).detail(
        status.guidance.clone().unwrap_or_else(|| {
            "the container-router subsystem is the raw tier's main path, so arming it is what \
             this needs; `nekotui zapret exit status` reports the same facts, and the \
             deprecated per-platform engine is reached by choosing a strategy, not by arming"
                .to_owned()
        }),
    )
}

/// The snapshot an arm writes, given the row it replaces.
///
/// A free function rather than four lines inside `arm` so the transition can be asserted without a
/// store: what an arm records is the whole of its contract, and every field of it is a decision.
///
/// * `Armed`, never `Running` — nothing is steering, and ADR-0037 forbids the claim.
/// * `active_strategy_id: None`, `engine: None`, `pid: None` — an arm names no strategy and starts no
///   process. A snapshot that kept the previous `active_strategy_id` would have the catalog paint a
///   running row for a tier with no exit.
/// * `generation` bumped, because this is a new transition and a subscriber that missed it must be
///   able to tell the two apart.
/// * `last_strategy_id` **carried over untouched**. Arming is not a choice, so it does not write the
///   column that records one — and clearing it here would be a `disable`'s job done by the wrong
///   operation, silently forgetting the user's strategy on a keystroke that only turned the tier on.
/// * `last_error` cleared: whatever failed before, this transition succeeded, and a stale error left
///   beside a fresh status is the state that reads as "degraded" in the header.
fn armed_snapshot(previous: &ZapretEngineSnapshot, now_ms: i64) -> ZapretEngineSnapshot {
    ZapretEngineSnapshot {
        active_strategy_id: None,
        engine: None,
        generation: previous.generation.saturating_add(1),
        pid: None,
        status: ZapretEngineStatus::Armed,
        last_error: None,
        updated_at_ms: now_ms,
        last_strategy_id: previous.last_strategy_id,
    }
}

/// A non-empty environment variable, trimmed.
fn env_non_empty(name: &str) -> Option<String> {
    std::env::var(name)
        .ok()
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty())
}

/// The one sentence that says which placement is which, for a message that has to distinguish them.
///
/// A function rather than a literal in [`ZapretService::enable`]'s message so that the CLI's `status`
/// and the TUI's raw-tier screen can say the same thing. The point of the container track is that a
/// user stops needing to know the host engine exists, and three different phrasings of that is three
/// chances to imply the opposite.
#[must_use]
pub fn container_tier_hint() -> &'static str {
    "a zapret exit is a container, so it needs no engine on this host — see `nekotui zapret exit status`"
}

/// The ecosystem commands that bring the container router up, for a surface that could not reach it.
///
/// The same block [`ZapretExitStatus::guidance`] carries, exposed without a status because a surface
/// can fail to *read* the status — a daemon that does not answer, or a check that timed out — and
/// still has to tell the user what to run. One spelling, so the TUI's modal and the error's detail
/// cannot disagree about which commands start the ecosystem.
#[must_use]
pub fn container_router_guidance() -> &'static str {
    neko_runtime::zapret::CARRIER_GUIDANCE
}

/// Append [`container_tier_hint`] to an error that the container tier itself produced.
///
/// The hint is the one sentence that stops a container failure from reading as "install the host
/// engine": the exit is a container, and the machine needs no engine of its own. It belongs in the
/// **detail**, not the message, because the footer is one clipped row and the command a user has to
/// run is already in the detail the exit error carries (ADR-0160).
fn with_container_tier_hint(mut error: PublicError) -> PublicError {
    let detail = error.detail.get_or_insert_with(String::new);
    if !detail.is_empty() {
        detail.push_str("\n\n");
    }
    detail.push_str(container_tier_hint());
    error
}

/// Recompose the two failures — the container exit's and the deprecated host engine's — into one.
///
/// Reached only when **both** placements have failed, which is now the only way a raw-tier error
/// reaches a user at all: the container is the main path, and the host engine is only tried when the
/// container could not serve. So this is not "the host engine is missing, here is an alternative" —
/// that case no longer produces an error. It is "nothing on this machine could run this strategy",
/// and the message has to say both halves or it under-reports what was attempted.
///
/// The **container's** failure is reported inside the detail even though the host engine's is the one
/// that finally failed, because the two are not equally actionable: the container's fix is
/// `just zapret-ctr-setup`, which is where the project is going, and the host engine's fix no longer
/// exists as a recipe — the `zapret-dev-*` family went with the track ADR-0044 retires. A user who
/// reads only the message
/// learns what finally failed; a user who opens the detail learns which fix is worth doing.
///
/// Pure, and separate from the service, because the probing half needs a `ZapretService` and the
/// composition half is the part with a contract worth testing.
fn explain_deprecated_fallback(host_error: PublicError, exit_error: &PublicError) -> PublicError {
    let mut host_error = host_error;
    let mut detail = format!(
        "the container exit could not run it either: {}",
        exit_error.message
    );
    if let Some(existing) = exit_error.detail.as_deref() {
        detail.push_str("\n\n");
        detail.push_str(existing);
    }
    if let Some(existing) = host_error.detail.take() {
        detail.push_str("\n\n");
        detail.push_str(&existing);
    }
    detail.push_str("\n\n");
    detail.push_str(container_tier_hint());
    host_error.detail = Some(detail);
    host_error
}

/// Why `selector` is ambiguous.
fn ambiguous_name(selector: &str, candidates: &[&&ZapretStrategySummary]) -> PublicError {
    // Two engines may now hold rows of the same display name (ADR-0086), so the refusal names
    // each candidate with its engine: the badge the list shows is what tells them apart.
    let listed = candidates
        .iter()
        .map(|strategy| format!("`{}` ({})", strategy.id, strategy.engine.display_name()))
        .collect::<Vec<_>>()
        .join(", ");
    PublicError::new(
        ErrorCode::InvalidArgument,
        format!("{selector:?} names {} strategies", candidates.len()),
    )
    .detail(format!(
        "pass one of their ids instead: {listed} — or qualify the name with its engine \
         (`nfqws1:…`/`nfqws2:…`, `1:…`/`2:…`)"
    ))
}

/// The provenance recorded alongside the spec.
fn provenance_of(request: &ZapretImportRequest) -> StrategyProvenance {
    match detect_source(&request.text, request.path.as_deref()) {
        Some(ZapretSource::Bat) => StrategyProvenance::BatConvert {
            source_file: request.source_file.clone(),
            upstream_tag: request.tag(),
        },
        Some(ZapretSource::Profile) => StrategyProvenance::ProfileConvert {
            source_file: request.source_file.clone(),
            upstream_tag: request.tag(),
        },
        _ => StrategyProvenance::Imported,
    }
}

/// The directories an asset name is searched for in, given where the `.bat` was read from.
///
/// `extra` is appended rather than prepended: a caller-supplied directory is a *fallback* for assets
/// the source's own neighbourhood does not hold, and letting it win would let a stale copy shadow the
/// one that shipped beside the script.
fn asset_search_dirs(path: Option<&Path>, extra: &[PathBuf]) -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    if let Some(dir) = path.and_then(Path::parent) {
        // The Flowseal release unpacks to `<root>/general*.bat` with the list files under
        // `<root>/lists` and the payload blobs under `<root>/bin`, so all three are searched. The
        // order matters only when two of them hold the same name, which the release does not do.
        dirs.push(dir.to_path_buf());
        dirs.push(dir.join("lists"));
        dirs.push(dir.join("bin"));
    }
    dirs.extend(extra.iter().cloned());
    dirs
}

/// Every strategy file in `dir`, sorted by name.
///
/// Two extensions are accepted because there are two z1 input formats (iteration 31): the Flowseal
/// corpus is `.bat`, and `ZapretGUI` ships the same engine's configuration as `.txt` profiles. The
/// extension only *selects candidates* — [`provenance_of`] re-runs the content detector on each
/// file, so a `.txt` that is not a profile is classified on its contents rather than its suffix.
///
/// The extension test is case-insensitive because the corpus and a user's own files are not
/// consistent about it, and a `.BAT` that was silently skipped would look like a missing strategy.
fn strategy_files_in(dir: &Path) -> Result<Vec<PathBuf>, PublicError> {
    let entries = std::fs::read_dir(dir).map_err(|error| {
        PublicError::new(
            ErrorCode::NotFound,
            format!("cannot read the directory {}", dir.display()),
        )
        .detail(error.to_string())
    })?;
    let mut files = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        let is_strategy = path
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("bat") || ext.eq_ignore_ascii_case("txt"));
        if is_strategy && path.is_file() {
            files.push(path);
        }
    }
    files.sort();
    if files.is_empty() {
        return Err(PublicError::new(
            ErrorCode::InvalidArgument,
            format!("{} holds no .bat or .txt strategy file", dir.display()),
        )
        .detail(
            "point at a directory of winws scripts — the Flowseal release unpacks to one — or at a \
             directory of nfqws profiles, or pass a single file instead",
        ));
    }
    Ok(files)
}

/// Describe this platform's capture mechanism.
///
/// The three descriptions are returned from one function rather than selected by `#[cfg]`, because
/// the answer is a *description*: a `#[cfg]`-ed description is one nobody ever reads on the other
/// platforms, which is how a wrong one survives. Every branch must compile and be reviewable on
/// every host, so the macOS socket path is looked up through a helper that does not.
fn capture_report(running: bool) -> ZapretCaptureReport {
    if cfg!(target_os = "macos") {
        return ZapretCaptureReport {
            mechanism: "pf anchor + divert socket",
            owned_by: "the zapretd daemon",
            separate_switch: false,
            active: running,
            detail: format!(
                "the daemon loads its own pf anchor and reads from a divert socket; the control \
                 socket is {}",
                macos_socket_path()
            ),
        };
    }
    if cfg!(target_os = "linux") {
        return ZapretCaptureReport {
            mechanism: "nftables rule queueing to an NFQUEUE",
            owned_by: "the nfqws supervisor",
            separate_switch: false,
            active: running,
            detail: format!(
                "table `inet {}` with hook priority 99, and `queue num` on the engine's side; \
                 installed on start and deleted on every stop",
                neko_runtime::zapret::CAPTURE_TABLE
            ),
        };
    }
    ZapretCaptureReport {
        mechanism: "WinDivert driver filter",
        owned_by: "the winws.exe process",
        separate_switch: false,
        active: running,
        detail: "the driver is opened by the engine with the strategy's --wf-tcp/--wf-udp window"
            .to_owned(),
    }
}

/// The macOS daemon's control socket, or the reason it could not be named.
///
/// DEPRECATED (ADR-0044): the `zapretd` daemon is off the tree's active path, so there is no socket
/// to name — the diagnostic says so instead of resolving a path nothing will talk to. Kept as a
/// function so the report line and its callers do not have to change shape.
fn macos_socket_path() -> String {
    "unavailable (the zapretd daemon path is retired; the engine is a container exit)".to_owned()
}

/// The engine this build runs, for a diagnostic that has to name it without resolving it.
#[must_use]
pub const fn host_engine() -> RawEngineKind {
    CompileTarget::host().engine()
}

/// The compile target a **container exit** is built for.
///
/// Always [`CompileTarget::NfqwsArgv`], because the container is Linux on every host: an exit runs
/// `nfqws` inside its own netns whatever the developer's machine is. Deliberately **not**
/// [`CompileTarget::host`], and the difference is a real trap rather than a formality — on macOS the
/// host target is [`CompileTarget::ZapretdToml`], a document for the Darwin PFLOG/BPF daemon, and
/// mounting that into a Linux container would produce an engine that starts with nothing to run.
///
/// A named function rather than a literal at the call site so that the decision has one home and the
/// test that guards it (`the_export_target_is_the_containers_not_the_hosts`) cannot drift from it.
#[must_use]
/// The compile target for a strategy: the engine follows the strategy, not the host (handbook X2).
///
/// A zapret2 strategy compiles to [`CompileTarget::Nfqws2Argv`] and a zapret one to
/// [`CompileTarget::NfqwsArgv`]; both run in the same container image, which carries both engines.
pub fn exit_target_for(spec: &neko_domain::ZapretStrategySpec) -> CompileTarget {
    match spec.engine {
        neko_domain::EngineFamily::Nfqws2 => CompileTarget::Nfqws2Argv,
        neko_domain::EngineFamily::Nfqws1 => CompileTarget::NfqwsArgv,
    }
}

pub const fn exit_target() -> CompileTarget {
    CompileTarget::NfqwsArgv
}

/// Whether `code` says "this **strategy** cannot be run here" rather than "the machine cannot run
/// anything right now".
///
/// The distinction decides whether a test that never issued a probe is an observation or a failure,
/// and it is drawn on the error codes the *strategy* produces rather than on the stage that produced
/// them, because the same stage also reports machine faults: planning a route compiles the strategy
/// **and** starts a container, and only the first of those is about the strategy.
///
/// The three:
///
/// * [`ErrorCode::ZapretIncompatibleField`] — the compiler refused the strategy, including the case
///   where a token of its command line cannot be carried into the container (ADR-0094).
/// * [`ErrorCode::ZapretLuaUnknownFunction`] — an `nfqws2` strategy names a Lua function the pinned
///   engine does not have. Running it would start an engine that desynchronises nothing.
/// * [`ErrorCode::ZapretAssetMissing`] — a payload or list the strategy references is not in the
///   catalog. Running it would mean running a strategy with bytes removed from it.
///
/// All three are stable properties: the same strategy will fail the same way on the next press, which
/// is what makes recording them worth doing. A `PortBusy` or an absent daemon is not — those are
/// transient, and the sweep still stops on them.
#[must_use]
pub const fn is_strategy_fault(code: ErrorCode) -> bool {
    matches!(
        code,
        ErrorCode::ZapretIncompatibleField
            | ErrorCode::ZapretLuaUnknownFunction
            | ErrorCode::ZapretAssetMissing
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A catalog row for the report tests. Only the fields the reports read are interesting, and a
    /// fresh id per call is what makes "two rows, one name" expressible at all.
    fn summary(name: &str) -> ZapretStrategySummary {
        ZapretStrategySummary {
            id: ZapretStrategyId::new(),
            group_id: GroupId::new(),
            name: name.to_owned(),
            tier: CapabilityTier::RawRequired,
            platforms: PlatformMask::ALL,
            active: false,
            engine: neko_domain::EngineFamily::Nfqws1,
            last_test: None,
            last_test_at_ms: None,
            last_test_degree: None,
            update_rev: 1,
        }
    }

    /// The default group is a name a user can predict, and it is not a reserved word anywhere else.
    #[test]
    fn the_default_group_is_stable() {
        assert_eq!(DEFAULT_GROUP, "zapret");
        assert_eq!(UNKNOWN_TAG, "user-supplied");
    }

    /// Every platform names a capture mechanism, and none of them offers a second switch. This is
    /// the assertion that keeps a future "capture toggle" from being added without deleting this
    /// test — which is the point of writing the answer down.
    #[test]
    fn capture_is_not_a_separate_switch_on_any_platform() {
        let report = capture_report(false);
        assert!(!report.separate_switch);
        assert!(!report.mechanism.is_empty());
        assert!(!report.owned_by.is_empty());
        assert!(!report.detail.is_empty());
        assert!(
            !report.active,
            "nothing is capturing when nothing is running"
        );
        assert!(capture_report(true).active);
    }

    /// The host engine is the one the compile target feeds — the pairing ADR-0027 decision 2
    /// requires, restated here because this module is where a caller would otherwise guess.
    #[test]
    fn the_host_engine_is_the_compile_targets_engine() {
        assert_eq!(host_engine(), CompileTarget::host().engine());
    }

    /// A container exit is compiled for `nfqws` **whatever the host is** — the container is Linux.
    ///
    /// The interesting half is the platform split: on Linux the two answers coincide, which is
    /// exactly why the bug would be invisible on the machine most of this work was written on. Off
    /// Linux they must not, because the host target there is a `zapretd` document or a `winws` argv,
    /// and neither is something a Linux container can run.
    #[test]
    fn the_export_target_is_the_containers_not_the_hosts() {
        assert_eq!(exit_target(), CompileTarget::NfqwsArgv);
        assert_eq!(exit_target().engine(), RawEngineKind::Nfqws);
        #[cfg(target_os = "linux")]
        assert_eq!(
            exit_target(),
            CompileTarget::host(),
            "on Linux the container's target and the host's are the same answer"
        );
        #[cfg(not(target_os = "linux"))]
        assert_ne!(
            exit_target(),
            CompileTarget::host(),
            "the host compiles for its own engine here, which a Linux container cannot run"
        );
    }

    /// The exit's compile target follows the **strategy's** engine family, not the host (handbook
    /// X2): a zapret2 strategy must reach the container as an `nfqws2` argv, and a zapret one as an
    /// `nfqws` argv, in the same image.
    #[test]
    fn the_exit_target_follows_the_strategy_engine() {
        fn spec(engine: neko_domain::EngineFamily) -> neko_domain::ZapretStrategySpec {
            let program =
                (engine == neko_domain::EngineFamily::Nfqws2).then(|| neko_domain::Nfqws2Program {
                    lua: Vec::new(),
                    globals: Vec::new(),
                    blobs: Vec::new(),
                    profiles: Vec::new(),
                });
            neko_domain::ZapretStrategySpec {
                id: neko_domain::ZapretStrategyId::new(),
                name: "s".into(),
                description: None,
                window: neko_domain::WindowSpec::default(),
                profiles: Vec::new(),
                hostlists: Vec::new(),
                payloads: Vec::new(),
                provenance: neko_domain::StrategyProvenance::Manual,
                engine_compat: Vec::new(),
                engine,
                nfqws2: program,
                ir_schema_version: neko_domain::IR_SCHEMA_VERSION,
            }
        }
        assert_eq!(
            exit_target_for(&spec(neko_domain::EngineFamily::Nfqws1)),
            CompileTarget::NfqwsArgv
        );
        assert_eq!(
            exit_target_for(&spec(neko_domain::EngineFamily::Nfqws2)),
            CompileTarget::Nfqws2Argv
        );
    }

    /// The exit's default queue is the engine's, because one number is rendered into the rule and
    /// passed to `--qnum`; two defaults that happened to match would be a queue nothing feeds.
    #[test]
    fn the_exit_queue_is_the_engine_default() {
        assert_eq!(exit::QUEUE, 200);
        assert_eq!(exit::QUEUE, neko_runtime::zapret::engines::DEFAULT_QUEUE);
    }

    /// The placement says which path took the strategy, and only the legacy one is deprecated.
    ///
    /// The distinction is load-bearing rather than cosmetic: the two placements need different
    /// follow-ups, and ADR-0044 makes the host engine a path the project has stopped developing. A UI
    /// that cannot tell them apart cannot warn the user that they are on the road being abandoned.
    #[test]
    fn only_the_host_engine_placement_is_deprecated() {
        let exit = ZapretEnablePlacement::Exit {
            container: exit::container_name(2081),
            endpoint: "127.0.0.1:2081".to_owned(),
            strategy: "general-alt9".to_owned(),
        };
        // The summary names the endpoint an application connects to — the published port — and
        // never the container's own, which is a number nothing outside the container can use.
        assert_eq!(exit.summary(), "exit at 127.0.0.1:2081");
        assert!(!exit.is_deprecated());

        let host = ZapretEnablePlacement::HostEngine {
            engine: RawEngineKind::Zapretd,
            reason: "no container runtime on this machine".to_owned(),
        };
        assert!(host.is_deprecated());
        // The legacy summary says so in words, because a user reading a status line is the only one
        // who can decide whether to move off it.
        assert!(host.summary().contains("deprecated"));
        assert!(host.summary().contains("zapretd"));
    }

    /// The exit's endpoint is the **published** port, not the container's own.
    ///
    /// The two are different numbers by design (see `neko_runtime::zapret::exit`'s port table), and
    /// this is the line a caller pastes into the runtime's server list. Printing the container's
    /// internal port here would produce a connection refused that looks like a broken exit.
    #[test]
    fn the_exit_endpoint_is_the_published_port() {
        let exit = ZapretExit {
            strategy: summary("general-alt9"),
            host_port: 2081,
            share_lan: false,
            container: exit::container_name(2081),
            queue: exit::QUEUE,
            tokens: 87,
            dropped: Vec::new(),
            assets: 2,
            bundle: PathBuf::from("/state/exits/2081"),
            logs: String::new(),
        };
        assert_eq!(exit.endpoint(), "127.0.0.1:2081");
        assert_ne!(
            exit.host_port,
            exit::CONTAINER_SOCKS_PORT,
            "the published port must not be the container's own, or the two roles would collide"
        );
        assert_eq!(exit.container, "nekotui-zapret-exit-2081");
    }

    /// A status row computes the same endpoint as the exit it came from, and says nothing when it has
    /// no port.
    ///
    /// The two surfaces this pins are the CLI's `endpoint` line and the TUI's `m` window, which read
    /// the string from different structs — [`ZapretExit`] while the exit is being started, and
    /// [`ZapretExitRow`] when it is listed later. A `format!` duplicated between them would drift, and
    /// the failure would be a user pasting a port into a client with no host.
    #[test]
    fn a_listed_row_names_the_same_endpoint_as_the_exit_it_came_from() {
        let row = |port: Option<u16>| ZapretExitRow {
            name: "nekotui-zapret-exit".to_owned(),
            host_port: port,
            strategy: Some("general-alt9".to_owned()),
            engine: Some(EngineFamily::Nfqws1),
            share_lan: false,
            running: true,
            probe: false,
            state: "Up 1 minute".to_owned(),
            lan_endpoint: None,
            lan_error: None,
        };
        assert_eq!(
            row(Some(2081)).endpoint().as_deref(),
            Some("127.0.0.1:2081")
        );
        assert_eq!(
            row(Some(
                neko_domain::ports::first_aux_port(neko_domain::ports::DEFAULT_BASE_PORT)
                    + exit::HOST_PORT_SPAN
                    - 1
            ))
            .endpoint()
            .as_deref(),
            Some("127.0.0.1:2094"),
            "the last port of the pool is the last one a slot can name"
        );
        assert_eq!(
            row(None).endpoint(),
            None,
            "a container with no published port has no endpoint — not the container's own 1080"
        );
    }

    /// A pinned slot names a port inside the exit range, and every port in the range has a slot.
    ///
    /// Both halves matter and they fail differently. A slot that mapped outside the range would have
    /// `shift+<n>` publish an exit onto a server AUX listener or onto the image's own port — the
    /// collision the shared pool exists to prevent, arriving through the one door that takes a
    /// number from a keystroke. A port with no slot would be one the user can only reach by letting
    /// nekotui choose, which would make "pinned" mean "sometimes pinnable".
    #[test]
    fn every_exit_port_has_a_slot_and_no_slot_leaves_the_range() {
        let base = neko_domain::ports::DEFAULT_BASE_PORT;
        let first = neko_domain::ports::first_aux_port(base);
        let last = neko_domain::ports::last_aux_port(base);
        let last_slot = u8::try_from(exit::HOST_PORT_SPAN + 1).expect("the span fits in a slot");
        assert_eq!(
            exit_slot_port(base, 1),
            Some(first),
            "slot 1 is the first exit port"
        );
        assert_eq!(
            exit_slot_port(base, last_slot),
            Some(last),
            "the last slot is the last exit port"
        );
        assert_eq!(exit_slot_port(base, 0), None, "slots are 1-based");
        assert_eq!(
            exit_slot_port(base, last_slot + 1),
            None,
            "there is no slot past the range"
        );

        // Every slot in the range maps to a distinct port inside it, and the set of them is the range
        // itself — which is what makes the mapping a bijection rather than an injection.
        let mut ports = (1..=last_slot)
            .map(|slot| exit_slot_port(base, slot).expect("in range"))
            .collect::<Vec<_>>();
        ports.sort_unstable();
        ports.dedup();
        assert_eq!(ports.len(), usize::from(last_slot));
        assert_eq!(ports.first(), Some(&first));
        assert_eq!(ports.last(), Some(&last));
    }

    /// The configuration's environment variables are the ecosystem tier's own names.
    ///
    /// Two spellings of the image name would be two machines that look like one: the script builds
    /// `nekotui-zapret-exit:latest` and this tier has to start *that*, not a name it invented.
    #[test]
    fn the_exit_configuration_reads_the_ecosystem_variables() {
        // Not set in the test environment, so the measured defaults stand.
        assert_eq!(ZapretExitConfig::from_env().image, DEFAULT_EXIT_IMAGE);
        assert_eq!(
            ZapretExitConfig::default().network,
            ExitNetwork::default(),
            "the default configuration is the measured one"
        );
        assert_eq!(DEFAULT_EXIT_IMAGE, "nekotui-zapret-exit:latest");
    }

    /// A status with no runtime is not an error, and it carries the commands to fix it.
    ///
    /// The distinction matters: a fresh machine has no runtime, and reporting that as a failure
    /// would make `exit status` unusable exactly when a user needs it to find out what to install.
    #[test]
    fn a_status_without_a_runtime_is_ready_to_be_unready_and_says_what_to_run() {
        let status = ZapretExitStatus {
            runtime: None,
            daemon: false,
            image: DEFAULT_EXIT_IMAGE.to_owned(),
            image_present: false,
            exits: Vec::new(),
            guidance: Some(neko_runtime::zapret::CARRIER_GUIDANCE.to_owned()),
        };
        assert!(!status.ready());
        let guidance = status.guidance.as_ref().expect("guidance");
        assert!(guidance.contains("zapret-ctr-setup"));
        assert!(guidance.contains("nekotui zapret exit up"));
        assert!(status.advice().contains("zapret-ctr-doctor"));
    }

    /// A runtime with no image can start nothing, and `ready` has to say so.
    ///
    /// The two halves fail with different fixes — start the daemon versus run the ecosystem setup —
    /// so a `ready` that only checked the runtime would send a user down the wrong one.
    #[test]
    fn an_image_that_is_not_built_is_not_ready() {
        let status = ZapretExitStatus {
            runtime: Some("docker".to_owned()),
            daemon: true,
            image: DEFAULT_EXIT_IMAGE.to_owned(),
            image_present: false,
            exits: Vec::new(),
            guidance: None,
        };
        assert!(!status.ready());
        assert!(
            status.guidance.is_none(),
            "there is a runtime, so nothing to install"
        );
        assert!(status.advice().contains("zapret-ctr-setup"));
    }

    /// The four readiness states are distinguished, because they have four different fixes.
    ///
    /// This is the message a user reads at the moment the product failed them, and the whole reason
    /// it is a check rather than a sentence: "docker is not installed" and "docker is installed and
    /// its daemon is stopped" are the same answer to a version check and opposite instructions.
    #[test]
    fn the_advice_names_the_state_the_machine_is_actually_in() {
        let status = |runtime: Option<&str>, daemon: bool, image_present: bool| ZapretExitStatus {
            runtime: runtime.map(str::to_owned),
            daemon,
            image: DEFAULT_EXIT_IMAGE.to_owned(),
            image_present,
            exits: Vec::new(),
            guidance: None,
        };

        let none = status(None, false, false);
        assert!(none.advice().contains("zapret-ctr-doctor"));

        let stopped = status(Some("docker"), false, false);
        assert!(stopped.advice().contains("docker daemon is not answering"));
        // …and it names a fix the user of an installed product can actually run. A stopped daemon is
        // one carrier command away (`colima start` on the platform that has a carrier to start,
        // ADR-0150), while the ecosystem's `just` recipe needs a repository the user does not have.
        assert!(stopped.advice().contains("colima start"));
        assert!(!stopped.advice().contains("just "));

        let unbuilt = status(Some("docker"), true, false);
        assert!(unbuilt.advice().contains("is not built"));
        assert!(unbuilt.advice().contains(DEFAULT_EXIT_IMAGE));

        let ready = status(Some("docker"), true, true);
        assert!(ready.ready());
        assert!(ready.advice().contains("nekotui zapret exit up"));

        // No two states share a message: collapsing any pair would send a user to the wrong fix.
        let all = [&none, &stopped, &unbuilt, &ready];
        for (index, left) in all.iter().enumerate() {
            for right in all.iter().skip(index + 1) {
                assert_ne!(left.advice(), right.advice());
            }
        }
    }

    /// The container hint names the product's own command, not the legacy engine.
    ///
    /// It is appended to the message a user sees when the host engine is missing, so a hint that
    /// mentioned `zapretd` would undo the point of appending it.
    #[test]
    fn the_container_hint_points_at_the_exit_and_not_the_host_engine() {
        let hint = container_tier_hint();
        assert!(hint.contains("nekotui zapret exit status"));
        assert!(!hint.contains("zapretd"));
        assert!(!hint.contains("zapret-dev-setup"));
    }

    /// A missing host engine is reported with the container's failure beside it, not instead of it.
    ///
    /// Before the container track this message was the whole story, and a user on a machine whose
    /// exit image was already built was told to fetch `zapretd`. Now the error is only reachable when
    /// **both** placements failed, and the test pins that both halves survive the composition — the
    /// container's because its fix is the one worth doing, the host engine's because "the deprecated
    /// path could not run it either" is a fact about the machine.
    #[test]
    fn a_double_failure_reports_both_placements() {
        let host = PublicError::new(
            ErrorCode::ZapretEngineUnavailable,
            "the zapretd raw-tier engine is unavailable",
        )
        .detail("the macOS `zapretd` engine is retired (ADR-0044); nothing fetched it for /x");
        let exit = PublicError::new(
            ErrorCode::UnsupportedEnvironment,
            "no container runtime on this machine",
        )
        .detail("`just zapret-ctr-doctor` says what to install");

        let out = explain_deprecated_fallback(host, &exit);

        // The terminal failure stays the message, so the error's code still means what the rest of
        // the tree reads it as: there is no engine available on this machine.
        assert_eq!(out.code, ErrorCode::ZapretEngineUnavailable);
        assert_eq!(out.message, "the zapretd raw-tier engine is unavailable");
        // A one-line contract: the TUI footer is one clipped row, and a longer message is cut.
        assert!(
            out.message.chars().count() <= 80,
            "message is {} chars",
            out.message.chars().count()
        );

        let detail = out.detail.expect("both halves are kept");
        assert!(detail.contains("no container runtime on this machine"));
        assert!(detail.contains("`just zapret-ctr-doctor` says what to install"));
        assert!(detail.contains("the macOS `zapretd` engine is retired (ADR-0044)"));
        assert!(detail.contains("nekotui zapret exit status"));
    }

    /// Every arm of `advice` fits the one clipped footer row the TUI gives it.
    #[test]
    fn every_advice_line_fits_the_footer() {
        let status = |runtime: Option<&str>, daemon: bool, image_present: bool| ZapretExitStatus {
            runtime: runtime.map(str::to_owned),
            daemon,
            image: DEFAULT_EXIT_IMAGE.to_owned(),
            image_present,
            exits: Vec::new(),
            guidance: None,
        };
        for state in [
            status(None, false, false),
            status(Some("docker"), false, false),
            status(Some("docker"), true, false),
            status(Some("docker"), true, true),
        ] {
            let advice = state.advice();
            assert!(
                advice.chars().count() <= 80,
                "{advice:?} is {} chars and would be clipped",
                advice.chars().count()
            );
        }
    }

    /// A row keeps the runtime's own vocabulary and adds only what it knows.
    #[test]
    fn a_row_carries_the_runtime_state_and_its_own_running_flag() {
        let records = exit::parse_records(
            "nekotui-zapret-exit-2081\t2081\tgeneral-alt9\t200\t0\ttransport\tnfqws\t49001\tExited (1) 3 \
             seconds ago\n",
        );
        let row = ZapretExitRow::from_record(&records[0]);
        assert_eq!(row.name, "nekotui-zapret-exit-2081");
        assert_eq!(row.host_port, Some(2081));
        assert_eq!(row.strategy.as_deref(), Some("general-alt9"));
        assert_eq!(row.engine, Some(EngineFamily::Nfqws1));
        assert!(!row.share_lan);
        assert!(!row.running);
        assert_eq!(row.state, "Exited (1) 3 seconds ago");
    }

    /// The role reaches the row, and it is the difference between a channel and an instrument.
    ///
    /// The row is what the TUI's `C` column, its green paint and its header colour all read, so this
    /// is the point where "a measurement started this" has to survive: `probe` is the only field that
    /// distinguishes a test's transient exit from a connection the user established, and the two are
    /// identical in every other one.
    #[test]
    fn a_probe_exit_is_not_a_connected_channel_and_a_transport_exit_is() {
        let records = exit::parse_records(
            "nekotui-zapret-exit-2081\t2081\tgeneral-alt9\t200\t0\tprobe\tnfqws\t49001\tUp 3 seconds\n\
             nekotui-zapret-exit-2082\t2082\tgeneral-alt11\t200\t0\ttransport\tnfqws\t49002\tUp 4 minutes\n\
             nekotui-zapret-exit-2083\t2083\tgeneral-alt12\t200\t0\ttransport\tnfqws\t49003\tExited (0)\n",
        );
        let probe = ZapretExitRow::from_record(&records[0]);
        assert!(probe.probe);
        assert!(!probe.is_transport());
        assert!(
            !probe.is_connected_channel(),
            "a running probe is not a channel a user can route through"
        );
        assert!(ZapretExitRow::from_record(&records[1]).is_connected_channel());
        assert!(
            !ZapretExitRow::from_record(&records[2]).is_connected_channel(),
            "a channel that is not running is not connected"
        );
    }

    /// Asset search directories follow the Flowseal release layout.
    #[test]
    fn asset_search_dirs_cover_the_release_layout() {
        let dirs = asset_search_dirs(Some(Path::new("/opt/flowseal/general (ALT).bat")), &[]);
        assert_eq!(
            dirs,
            vec![
                PathBuf::from("/opt/flowseal"),
                PathBuf::from("/opt/flowseal/lists"),
                PathBuf::from("/opt/flowseal/bin"),
            ]
        );
        assert!(asset_search_dirs(None, &[]).is_empty());
    }

    /// A caller-supplied asset directory is appended, never prepended: the copy that shipped beside
    /// the script wins, and the extra directory only fills what the neighbourhood lacks.
    #[test]
    fn extra_asset_dirs_are_appended_not_prepended() {
        let extra = vec![PathBuf::from("/srv/assets")];
        let dirs = asset_search_dirs(Some(Path::new("/opt/flowseal/general.bat")), &extra);
        assert_eq!(dirs.len(), 4);
        assert_eq!(dirs[0], PathBuf::from("/opt/flowseal"));
        assert_eq!(dirs[3], PathBuf::from("/srv/assets"));
        // A pasted `.bat` has no neighbourhood, so the extra directory is all it gets — which is the
        // whole point of the flag for §15.2's paste path.
        assert_eq!(asset_search_dirs(None, &extra), extra);
    }

    /// A directory with no strategy file is an error, not an empty success: "0 imported, 0 failed"
    /// reads like the import worked.
    #[test]
    fn a_directory_without_strategies_is_refused() {
        let dir = std::env::temp_dir().join(format!("nekotui-empty-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("create the probe directory");
        let error = strategy_files_in(&dir).expect_err("an empty directory is not a batch");
        assert_eq!(error.code, ErrorCode::InvalidArgument);
        let _ = std::fs::remove_dir(&dir);
    }

    /// Both z1 formats are picked up in one pass, and a file that is neither is ignored rather than
    /// imported as an empty strategy.
    #[test]
    fn a_directory_yields_both_bat_and_profile_files() {
        let dir = std::env::temp_dir().join(format!("nekotui-mixed-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("create the probe directory");
        for name in ["a.bat", "b.txt", "c.BAT", "notes.md", "d.TXT"] {
            std::fs::write(dir.join(name), "--wf-tcp=443\n").expect("write the probe file");
        }
        let found = strategy_files_in(&dir).expect("two formats are found");
        let names: Vec<String> = found
            .iter()
            .map(|path| path.file_name().unwrap().to_string_lossy().into_owned())
            .collect();
        assert_eq!(names, vec!["a.bat", "b.txt", "c.BAT", "d.TXT"]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A pasted `.bat` with no path is still classified, and gets no search path — so its missing
    /// assets are reported rather than silently dropped.
    #[test]
    fn a_pasted_bat_has_no_search_path() {
        let request = ZapretImportRequest::from_text(
            "pasted.bat",
            "winws.exe --wf-tcp=80,443 --dpi-desync=fake".to_owned(),
        );
        assert!(request.path.is_none());
        assert!(asset_search_dirs(request.path.as_deref(), &[]).is_empty());
        assert_eq!(
            detect_source(&request.text, request.path.as_deref()),
            Some(ZapretSource::Bat)
        );
        assert_eq!(request.tag(), UNKNOWN_TAG);
    }

    /// A `.bat` with a path is classified by its extension even when its body looks like nothing.
    #[test]
    fn a_named_bat_is_classified_by_its_extension() {
        let request = ZapretImportRequest::from_path(
            Path::new("/tmp/general (ALT).bat"),
            "@echo off".to_owned(),
        );
        assert_eq!(request.source_file, "general (ALT).bat");
        assert_eq!(
            detect_source(&request.text, request.path.as_deref()),
            Some(ZapretSource::Bat)
        );
        assert!(matches!(
            provenance_of(&request),
            StrategyProvenance::BatConvert { .. }
        ));
    }

    /// A `zapret://` link is recorded as `Imported`, not as a `.bat` conversion.
    #[test]
    fn a_uri_is_recorded_as_imported() {
        let request = ZapretImportRequest::from_text("clipboard", "zapret://v1/AAAA".to_owned());
        assert!(matches!(
            provenance_of(&request),
            StrategyProvenance::Imported
        ));
    }

    /// The catalog's own arithmetic, so a report cannot disagree with what it prints.
    #[test]
    fn the_catalog_counts_what_it_holds() {
        let empty = ZapretCatalog::default();
        assert!(empty.is_empty());
        assert_eq!(empty.strategy_count(), 0);
        assert!(empty.duplicated_names().is_empty());
        let catalog = ZapretCatalog {
            groups: vec![
                ZapretGroup {
                    id: GroupId::new(),
                    name: "zapret".to_owned(),
                    strategies: vec![summary("general"), summary("general (ALT)")],
                },
                ZapretGroup {
                    id: GroupId::new(),
                    name: "extra".to_owned(),
                    strategies: vec![summary("alt")],
                },
            ],
        };
        assert!(!catalog.is_empty());
        assert_eq!(catalog.strategy_count(), 3);
        assert_eq!(catalog.strategies().len(), 3);
        assert!(catalog.duplicated_names().is_empty());
    }

    /// A duplicated name is reported once, in first-appearance order, and the scope is the whole
    /// catalog — which is the scope `resolve` searches.
    #[test]
    fn a_name_held_twice_is_reported_once_across_the_whole_catalog() {
        let catalog = ZapretCatalog {
            groups: vec![
                ZapretGroup {
                    id: GroupId::new(),
                    name: "zapret".to_owned(),
                    // The shape a pre-idempotence import left behind: the corpus twice over.
                    strategies: vec![
                        summary("general"),
                        summary("general-alt9"),
                        summary("general"),
                        summary("general-alt9"),
                        summary("general"),
                    ],
                },
                ZapretGroup {
                    id: GroupId::new(),
                    name: "mine".to_owned(),
                    // A *different* group holding one of the same names is ambiguous too, because
                    // `resolve` does not know about groups.
                    strategies: vec![summary("general"), summary("only-here")],
                },
            ],
        };
        assert_eq!(catalog.duplicated_names(), ["general", "general-alt9"]);
    }

    /// ADR-0086: the same name on two engines is the design — the badge and the engine-qualified
    /// selector tell them apart — while the same engine holding one name twice is still the
    /// unselectable state `duplicated_names` exists to report.
    #[test]
    fn the_same_name_on_two_engines_is_not_a_duplicate_but_twice_in_one_engine_is() {
        let mut twin = summary("general ALT11 [flowseal]");
        twin.engine = neko_domain::EngineFamily::Nfqws2;
        let catalog = ZapretCatalog {
            groups: vec![ZapretGroup {
                id: GroupId::new(),
                name: "zapret".to_owned(),
                strategies: vec![summary("general ALT11 [flowseal]"), twin],
            }],
        };
        assert!(
            catalog.duplicated_names().is_empty(),
            "one row per engine is not a duplicate: {:?}",
            catalog.duplicated_names()
        );

        let mut grouped = catalog;
        grouped.groups[0]
            .strategies
            .push(summary("general ALT11 [flowseal]"));
        assert_eq!(grouped.duplicated_names(), ["general ALT11 [flowseal]"]);
    }

    /// `ADR-0088`: a target that names a strategy also names its engine, because the two engines
    /// share strategy names by design (`ADR-0086`). A name-only match selected *both* engines'
    /// containers, which is how a probe of the `z1` row stopped the `z2` channel beside it.
    #[test]
    fn a_strategy_target_selects_one_engine_and_an_unlabelled_container_never_matches() {
        let record = |engine: Option<EngineFamily>, port: u16| exit::ExitRecord {
            name: format!("nekotui-zapret-exit-{port}"),
            host_port: Some(port),
            strategy: Some("general ALT11 [flowseal]".to_owned()),
            engine,
            queue: Some(200),
            controller_port: None,
            share_lan: false,
            state: "Up 1 minute".to_owned(),
            role: exit::ZapretExitRole::Transport,
        };
        let z1 = record(Some(EngineFamily::Nfqws1), 2081);
        let z2 = record(Some(EngineFamily::Nfqws2), 2082);
        let target = ZapretExitTarget::Strategy {
            name: "general ALT11 [flowseal]".to_owned(),
            engine: EngineFamily::Nfqws1,
        };
        assert!(exit_matches(&z1, &target));
        assert!(
            !exit_matches(&z2, &target),
            "the other engine's container is not the one this target names"
        );
        // A container started before the label existed has an unknown engine, and unknown is not a
        // licence to guess: the `z2` exit would otherwise be selected by a `z1` target.
        let legacy = record(None, 2083);
        assert!(!exit_matches(&legacy, &target));
        // The port arm still names exactly one container, and `All` still names every one.
        assert!(exit_matches(&z2, &ZapretExitTarget::Port { port: 2082 }));
        assert!(!exit_matches(&z2, &ZapretExitTarget::Port { port: 2081 }));
        assert!(exit_matches(&z1, &ZapretExitTarget::All));
        assert!(exit_matches(&legacy, &ZapretExitTarget::All));
    }

    /// `ADR-0160`: a measurement's instrument and a user's channel are two objects even when they
    /// run the same strategy on the same kind of port, so the three target names must not be
    /// synonyms. `Port` is the physical slot and matches either role; `Probe` is the sweep's
    /// instrument and matches only a probe; `Strategy` is the user's channel and matches only a
    /// channel. Without the last distinction a `+` toggle stopped a probe the user never started.
    #[test]
    fn a_probe_target_and_a_strategy_target_name_different_objects() {
        let record = |role: exit::ZapretExitRole, port: u16| exit::ExitRecord {
            name: format!("nekotui-zapret-exit-{port}"),
            host_port: Some(port),
            strategy: Some("general".to_owned()),
            engine: Some(EngineFamily::Nfqws1),
            queue: Some(200),
            controller_port: None,
            share_lan: false,
            state: "Up 1 minute".to_owned(),
            role,
        };
        let probe = record(exit::ZapretExitRole::Probe, 2081);
        let channel = record(exit::ZapretExitRole::Transport, 2081);
        let strategy = ZapretExitTarget::Strategy {
            name: "general".to_owned(),
            engine: EngineFamily::Nfqws1,
        };
        assert!(exit_matches(
            &probe,
            &ZapretExitTarget::Probe { port: 2081 }
        ));
        assert!(!exit_matches(
            &channel,
            &ZapretExitTarget::Probe { port: 2081 }
        ));
        assert!(exit_matches(&channel, &strategy));
        assert!(
            !exit_matches(&probe, &strategy),
            "a `+` toggle must not stop the sweep's instrument"
        );
        assert!(
            exit_matches(&probe, &ZapretExitTarget::Port { port: 2081 })
                && exit_matches(&channel, &ZapretExitTarget::Port { port: 2081 }),
            "the port target is the physical slot and names either role"
        );
    }

    /// `ADR-0208`: the accounting reader takes only what it can actually read — a running channel
    /// with a controller label. A probe is a measurement's instrument, not a user's channel; a
    /// container started before the label existed has no API to ask; and a stopped container has no
    /// bytes to count.
    #[test]
    fn only_running_channels_with_a_controller_are_measurable() {
        let record = |port: u16,
                      state: &str,
                      role: exit::ZapretExitRole,
                      controller: Option<u16>| exit::ExitRecord {
            name: format!("nekotui-zapret-exit-{port}"),
            host_port: Some(port),
            strategy: Some("general".to_owned()),
            engine: Some(EngineFamily::Nfqws1),
            queue: Some(200),
            controller_port: controller,
            share_lan: false,
            state: state.to_owned(),
            role,
        };
        let records = vec![
            record(
                2081,
                "Up 1 minute",
                exit::ZapretExitRole::Transport,
                Some(49152),
            ),
            record(
                2082,
                "Up 1 minute",
                exit::ZapretExitRole::Probe,
                Some(49153),
            ),
            record(2083, "Up 1 minute", exit::ZapretExitRole::Transport, None),
            record(
                2084,
                "Exited (0) 1 second ago",
                exit::ZapretExitRole::Transport,
                Some(49154),
            ),
        ];
        let measurable = measurable_exits(records);
        assert_eq!(measurable.len(), 1);
        assert_eq!(measurable[0].host_port, 2081);
        assert_eq!(measurable[0].controller_port, 49152);
        assert_eq!(measurable[0].name, "nekotui-zapret-exit-2081");
    }

    /// An automatic start reuses a port only when the strategy, the engine **and** the role agree.
    /// Strategy alone was enough before the sweep collision: a `+` on a strategy being measured
    /// reused the probe's slot, removed the probe by the slot-derived name, and the sweep's
    /// teardown then removed the channel that had taken the slot back.
    #[test]
    fn an_automatic_start_reuses_a_slot_only_for_the_same_strategy_engine_and_role() {
        let record = |port: u16, role: exit::ZapretExitRole| exit::ExitRecord {
            name: format!("nekotui-zapret-exit-{port}"),
            host_port: Some(port),
            strategy: Some("general ALT11 [flowseal]".to_owned()),
            engine: Some(EngineFamily::Nfqws1),
            queue: Some(200),
            controller_port: None,
            share_lan: false,
            state: "Up 1 minute".to_owned(),
            role,
        };
        let existing = vec![
            record(2081, exit::ZapretExitRole::Transport),
            record(2082, exit::ZapretExitRole::Probe),
        ];
        let strategy = summary("general ALT11 [flowseal]");
        assert_eq!(
            reusable_exit_port(&existing, &strategy, exit::ZapretExitRole::Transport),
            Some(2081)
        );
        assert_eq!(
            reusable_exit_port(&existing, &strategy, exit::ZapretExitRole::Probe),
            Some(2082),
            "the sweep reuses its own instrument's slot"
        );
        let mut other_engine = strategy.clone();
        other_engine.engine = EngineFamily::Nfqws2;
        assert_eq!(
            reusable_exit_port(&existing, &other_engine, exit::ZapretExitRole::Transport),
            None,
            "the same name on the other engine is a different container (ADR-0086)"
        );
        assert_eq!(
            reusable_exit_port(
                &existing,
                &summary("another strategy"),
                exit::ZapretExitRole::Transport
            ),
            None
        );
    }

    /// A **pinned** slot held by a running probe is refused before anything is removed; an exited
    /// probe or a channel on the same slot is not, because the ordinary re-point removes a dead
    /// container and a channel is the user's own object to replace.
    #[test]
    fn only_a_running_probe_refuses_a_pinned_slot() {
        let record = |role: exit::ZapretExitRole, state: &str| exit::ExitRecord {
            name: "nekotui-zapret-exit-2081".to_owned(),
            host_port: Some(2081),
            strategy: Some("general".to_owned()),
            engine: Some(EngineFamily::Nfqws1),
            queue: Some(200),
            controller_port: None,
            share_lan: false,
            state: state.to_owned(),
            role,
        };
        assert!(
            pinned_probe_conflict(
                &[record(exit::ZapretExitRole::Transport, "Up 1 minute")],
                2081
            )
            .is_none()
        );
        assert!(
            pinned_probe_conflict(
                &[record(
                    exit::ZapretExitRole::Probe,
                    "Exited (0) 2 seconds ago"
                )],
                2081
            )
            .is_none(),
            "a stale instrument is removed by the ordinary path"
        );
        let refusal =
            pinned_probe_conflict(&[record(exit::ZapretExitRole::Probe, "Up 4 seconds")], 2081)
                .expect("a running probe holds the slot");
        assert_eq!(refusal.code, ErrorCode::Conflict);
        assert!(refusal.message.contains("2081"), "{}", refusal.message);
        assert!(
            refusal.message.contains("general"),
            "the refusal names the measurement: {}",
            refusal.message
        );
        let detail = refusal.detail.as_deref().unwrap_or_default();
        assert!(
            detail.contains("`+`") && detail.contains("`shift+<n>`"),
            "the refusal has to answer the user's question with the keys that work: {detail}"
        );
        assert!(
            detail.contains("at its top"),
            "the refusal explains why ordinary slots are still free: {detail}"
        );
        assert!(
            pinned_probe_conflict(&[record(exit::ZapretExitRole::Probe, "Up 4 seconds")], 2082)
                .is_none(),
            "another slot is not the probe's"
        );
    }

    /// The fallback's scope, spelled as one list: a failure the container placement is responsible
    /// for may try the deprecated host path; a refused call may not. The negative half is the
    /// regression: falling back on a `Conflict` would answer a probe-held slot with a host engine,
    /// and on Linux it would start `nfqws` over the user's own tier.
    #[test]
    fn only_a_placement_failure_is_a_case_for_the_deprecated_host_engine() {
        for code in [
            ErrorCode::UnsupportedEnvironment,
            ErrorCode::ExternalProcessFailed,
            ErrorCode::Timeout,
            ErrorCode::NotFound,
            ErrorCode::ZapretCapabilityUnsupported,
            ErrorCode::ZapretIncompatibleField,
            ErrorCode::ZapretLuaUnknownFunction,
            ErrorCode::ZapretAssetMissing,
        ] {
            assert!(
                host_fallback_applicable(code),
                "{code:?}: the container tier could not serve"
            );
        }
        for code in [
            ErrorCode::Conflict,
            ErrorCode::PortBusy,
            ErrorCode::InvalidArgument,
            ErrorCode::Cancelled,
            ErrorCode::IoError,
            ErrorCode::DatabaseError,
            ErrorCode::Internal,
        ] {
            assert!(
                !host_fallback_applicable(code),
                "{code:?}: the call's answer is not a reason to try another placement"
            );
        }
    }

    /// The engine half of a selector: only a prefix that *is* an engine qualifies the rest, so a
    /// name containing a colon stays a literal match.
    #[test]
    fn an_engine_qualified_selector_splits_only_on_an_engine_prefix() {
        use neko_domain::EngineFamily::{Nfqws1, Nfqws2};
        assert_eq!(
            engine_selector("2:general ALT11 [flowseal]"),
            Some((Nfqws2, "general ALT11 [flowseal]"))
        );
        assert_eq!(engine_selector("1:general"), Some((Nfqws1, "general")));
        assert_eq!(engine_selector("nfqws2:general"), Some((Nfqws2, "general")));
        assert_eq!(engine_selector("z1:general"), Some((Nfqws1, "general")));
        assert_eq!(
            engine_selector("general (ALT): x"),
            None,
            "a colon inside a name does not make it an engine prefix"
        );
        assert_eq!(engine_selector("2:"), None);
        assert_eq!(engine_selector("2:  "), None);
    }

    /// A batch reports added and replaced separately, because the two read completely differently:
    /// `22 added` against a catalog that already held the corpus is a doubling.
    #[test]
    fn a_batch_separates_what_it_added_from_what_it_replaced() {
        let outcome = |name: &str, replaced: bool| ZapretImportOutcome {
            id: ZapretStrategyId::new(),
            group_id: GroupId::new(),
            group_name: "zapret".to_owned(),
            group_created: false,
            replaced,
            source_file: format!("{name}.bat"),
            name: name.to_owned(),
            tier: CapabilityTier::RawRequired,
            platforms: PlatformMask::MACOS_DIVERT,
            assets: Vec::new(),
            warnings: Vec::new(),
        };
        let batch = ZapretBatchOutcome {
            group_id: GroupId::new(),
            group_name: "zapret".to_owned(),
            group_created: false,
            imported: vec![
                outcome("general", false),
                outcome("general-alt", true),
                outcome("general-alt2", true),
            ],
            failed: Vec::new(),
            skipped: Vec::new(),
        };
        assert_eq!(batch.total(), 3);
        assert_eq!(batch.added(), 1);
        assert_eq!(batch.replaced(), 2);
    }

    /// Arming is refused, in the user's own words, whenever the container tier cannot serve.
    ///
    /// This is the "verify the container-router subsystem is available" half of the `z`-on gesture,
    /// and the assertion that matters is not *that* it refuses but **what it says**: the message has
    /// to be the same one-line advice the CLI prints and the TUI shows as a modal heading, because
    /// arming is the moment a user learns their placement is missing and three spellings of "what do
    /// I do now" is how they end up doing the wrong one.
    #[test]
    fn arming_refuses_with_the_advice_when_the_container_tier_cannot_serve() {
        let status = |runtime: Option<&str>,
                      daemon: bool,
                      image_present: bool,
                      guidance: Option<&str>| ZapretExitStatus {
            runtime: runtime.map(str::to_owned),
            daemon,
            image: DEFAULT_EXIT_IMAGE.to_owned(),
            image_present,
            exits: Vec::new(),
            guidance: guidance.map(str::to_owned),
        };

        // The three refusable states, each with a *different* fix — which is the reason `advice`
        // distinguishes them rather than collapsing them into "unavailable".
        for state in [
            status(None, false, false, Some("install a container runtime")),
            status(Some("docker"), false, false, None),
            status(Some("docker"), true, false, None),
        ] {
            assert!(!state.ready(), "{} is not ready", state.advice());
            let error = arm_refusal(&state);
            assert_eq!(error.code, ErrorCode::UnsupportedEnvironment);
            assert_eq!(
                error.message,
                state.advice(),
                "the refusal must be the advice, verbatim"
            );
            assert!(
                error.detail.is_some_and(|detail| !detail.is_empty()),
                "every refusal explains itself in the detail"
            );
        }

        // The guidance block is passed through when the machine has one — it is the list of commands
        // a fresh install needs, and paraphrasing it would lose the commands.
        let guided = status(
            None,
            false,
            false,
            Some("install docker, then `just zapret-ctr-setup`"),
        );
        assert_eq!(
            arm_refusal(&guided).detail.as_deref(),
            Some("install docker, then `just zapret-ctr-setup`")
        );
        // Without one there is still something to say, and it names the two commands that answer the
        // question: the status report and the *strategy* path, which is the only way to the
        // deprecated engine — arming never reaches it.
        let bare = arm_refusal(&status(Some("docker"), false, false, None));
        let detail = bare.detail.expect("the fallback detail");
        assert!(detail.contains("`nekotui zapret exit status`"), "{detail}");
        assert!(detail.contains("choosing a strategy"), "{detail}");
    }

    /// An arm records that the tier is on, and nothing about *which* strategy.
    ///
    /// Every field here is a decision, and the two that would be easy to get wrong are the pair
    /// `active_strategy_id`/`last_strategy_id`: the first must be cleared, because an arm starts no
    /// exit and a catalog painting a running row for it would be the claim ADR-0037 forbids; the
    /// second must be **kept**, because arming is not a choice and forgetting the user's strategy on
    /// a keystroke that only turned the tier on is a `disable`'s job done by the wrong operation.
    #[test]
    fn an_arm_records_no_strategy_and_keeps_the_remembered_one() {
        let remembered = ZapretStrategyId::new();
        let previous = ZapretEngineSnapshot {
            active_strategy_id: Some(ZapretStrategyId::new()),
            engine: Some(RawEngineKind::Zapretd),
            generation: 4,
            pid: Some(4242),
            status: ZapretEngineStatus::Running,
            last_error: Some("the daemon is up but its datapath is not active".to_owned()),
            updated_at_ms: 1,
            last_strategy_id: Some(remembered),
        };

        let snapshot = armed_snapshot(&previous, 9_000);

        assert_eq!(snapshot.status, ZapretEngineStatus::Armed);
        assert_ne!(
            snapshot.status,
            ZapretEngineStatus::Running,
            "an arm steers nothing, and `Running` is a claim about packets"
        );
        assert_eq!(snapshot.active_strategy_id, None);
        assert_eq!(snapshot.engine, None);
        assert_eq!(snapshot.pid, None);
        assert_eq!(
            snapshot.last_error, None,
            "the transition succeeded, so the previous failure is not the current state"
        );
        assert_eq!(
            snapshot.generation, 5,
            "a new transition is a new generation"
        );
        assert_eq!(snapshot.updated_at_ms, 9_000);
        assert_eq!(snapshot.last_strategy_id, Some(remembered));

        // A machine that never chose a strategy stays that way: an arm must not invent a memory.
        let fresh = armed_snapshot(&ZapretEngineSnapshot::default(), 1);
        assert_eq!(fresh.last_strategy_id, None);
        assert_eq!(fresh.status, ZapretEngineStatus::Armed);
    }

    /// A connection as the runtime reports it once it is bound.
    fn applied(server: ServerId, port: u16) -> neko_domain::AppliedConnection {
        neko_domain::AppliedConnection {
            server_id: server,
            socks_addr: format!("127.0.0.1:{port}").parse().expect("literal addr"),
            primary: false,
            share_lan: false,
        }
    }

    /// A connection as it is planned, before the coordinator has bound it.
    fn planned(server: ServerId, port: u16) -> neko_domain::RuntimeConnection {
        neko_domain::RuntimeConnection {
            group_id: GroupId::new(),
            server_id: server,
            profile_id: neko_domain::ProfileId::new(),
            socks_port: Some(port),
            primary: false,
            share_lan: false,
            parent_port: None,
        }
    }

    /// The port the runtime has **bound** has an owner, and it is the server serving it. This is the
    /// case `shift+<n>` hit: the slot was the runtime's own listener, not a foreign process.
    #[test]
    fn an_applied_connection_owns_its_port() {
        let server = ServerId::new();
        let mut snapshot = RuntimeSnapshot::default();
        snapshot.applied.connections.push(applied(server, 2083));

        assert_eq!(snapshot_port_holder(&snapshot, 2083), Some(server));
        assert_eq!(
            snapshot_port_holder(&snapshot, 2084),
            None,
            "a slot nobody holds is not held by the neighbour of one that is"
        );
    }

    /// A port the runtime has **planned** is already taken: the gap between `desired` and `applied` is
    /// exactly the window in which a second writer would otherwise be told the port is free.
    #[test]
    fn a_planned_connection_owns_its_port_before_it_is_bound() {
        let server = ServerId::new();
        let mut snapshot = RuntimeSnapshot::default();
        snapshot.desired = Some(neko_domain::DesiredRuntime {
            generation: 1,
            profile_id: neko_domain::ProfileId::new(),
            socks_enabled: true,
            tun_enabled: false,
            tun_aux_port: None,
            connections: vec![planned(server, 2085)],
            chain: None,
        });

        assert_eq!(snapshot_port_holder(&snapshot, 2085), Some(server));
    }

    /// When both sides name the same port — a re-point in flight — the **applied** connection answers,
    /// because a port that is already bound has an owner even while a newer plan is on its way.
    #[test]
    fn the_bound_connection_answers_for_a_port_both_sides_name() {
        let bound = ServerId::new();
        let upcoming = ServerId::new();
        let mut snapshot = RuntimeSnapshot::default();
        snapshot.applied.connections.push(applied(bound, 2081));
        snapshot.desired = Some(neko_domain::DesiredRuntime {
            generation: 2,
            profile_id: neko_domain::ProfileId::new(),
            socks_enabled: true,
            tun_enabled: false,
            tun_aux_port: None,
            connections: vec![planned(upcoming, 2081)],
            chain: None,
        });

        assert_eq!(snapshot_port_holder(&snapshot, 2081), Some(bound));
    }

    /// An empty snapshot holds nothing — and `None` means "no connection", not "free", which is the
    /// distinction the caller must not collapse (a foreign process answers `None` here too).
    #[test]
    fn an_empty_snapshot_holds_no_port() {
        let snapshot = RuntimeSnapshot::default();
        assert_eq!(snapshot_port_holder(&snapshot, 2081), None);
        assert_eq!(snapshot_port_holder(&snapshot, 2080), None);
    }

    /// The line between "this strategy cannot run here" and "the machine cannot run anything right
    /// now" is what decides whether a test that issued no probe is recorded or ends a sweep
    /// (ADR-0094). Both halves are asserted, because widening the set would turn a transient daemon
    /// failure into a permanent verdict on the strategy.
    #[test]
    fn only_a_strategy_fault_is_a_strategy_fault() {
        for code in [
            ErrorCode::ZapretIncompatibleField,
            ErrorCode::ZapretLuaUnknownFunction,
            ErrorCode::ZapretAssetMissing,
        ] {
            assert!(is_strategy_fault(code), "{code:?} is about the strategy");
        }
        for code in [
            ErrorCode::ExternalProcessFailed,
            ErrorCode::Timeout,
            ErrorCode::PortBusy,
            ErrorCode::NotFound,
            ErrorCode::InvalidArgument,
            ErrorCode::DatabaseError,
            ErrorCode::Cancelled,
        ] {
            assert!(
                !is_strategy_fault(code),
                "{code:?} is about the machine or the call, and a sweep must still stop on it"
            );
        }
    }

    /// The seeding filter answers from the list it was given, and carries the verdict and the
    /// measurement into the report.
    ///
    /// This is the half of the filter that the two `zapret_slice` integration tests can no longer
    /// state, because the committed list is empty by design (ADR-0191…0193 fixed the six defects it
    /// recorded). The wiring is still the thing that has to be true, so it is tested here against a
    /// list this test owns: a corpus file whose `(supplier, engine, upstream name)` is listed is
    /// skipped, and the skip says *why* rather than only *that*.
    #[test]
    fn the_filter_answers_from_the_list_it_was_given() {
        use neko_import::zapret::known_bad::KnownBad;

        let list = r#"
[[skip]]
source = "flowseal"
engine = "z1"
name = "general ALT11"
verdict = "broken-by-conversion"
reason = "the blob it names was dropped"
evidence = "2026-11-11 13:54 MSK"
"#;
        let known = KnownBad::parse(list).expect("a valid one-entry list");
        let request = ZapretImportRequest {
            source_file: "general ALT11.bat".to_owned(),
            text: "winws.exe --dpi-desync=multisplit\n".to_owned(),
            path: Some(std::path::PathBuf::from("general ALT11.bat")),
            name: Some("general ALT11".to_owned()),
            group: None,
            upstream_tag: None,
            extra_asset_dirs: Vec::new(),
            source: None,
        };

        let skip = SeedFilter::new(known.clone(), false)
            .check_request(&request)
            .expect("the list names this strategy");
        assert_eq!(
            skip.verdict,
            neko_import::zapret::known_bad::Verdict::BrokenByConversion
        );
        assert_eq!(skip.engine, EngineFamily::Nfqws1);
        assert_eq!(skip.reason, "the blob it names was dropped");
        assert!(
            skip.evidence.contains("2026-11-11"),
            "a skip without its measurement is an opinion: {:?}",
            skip.evidence
        );

        // The override is the way back, and it is the only difference between the two calls: the
        // list is the same, so a second run that still skipped would mean the flag is not read.
        assert!(
            SeedFilter::new(known, true)
                .check_request(&request)
                .is_none(),
            "`include_skipped` must put the row back without touching the list"
        );
    }

    /// A documented near-duplicate is still installed (`ADR-0198`).
    ///
    /// The registry is documentation only; `known-bad.toml` is the sole input that removes a row.
    /// This is a guard with a mutation probe: a synthetic one-entry skip list naming one of the
    /// registry's rows **must** produce a skip, so the assertion that the committed list produces
    /// none is not vacuous. A future change that starts filtering duplicates has to come here and
    /// make the decision explicit.
    #[test]
    fn the_duplicate_registry_does_not_remove_a_row() {
        use neko_import::zapret::known_bad::KnownBad;
        use neko_import::zapret::known_duplicates::KnownDuplicates;

        let registry = KnownDuplicates::embedded();
        assert!(
            !registry.is_empty(),
            "the guard needs at least one documented pair"
        );
        let entry = &registry.entries()[0];
        let decide = |filter: &SeedFilter| {
            filter.check(
                &entry.source,
                entry.engine,
                &entry.name,
                format!("{}.txt", entry.name),
                entry.name.clone(),
            )
        };
        let engine = if entry.engine == EngineFamily::Nfqws1 {
            "z1"
        } else {
            "z2"
        };
        let poisoned = format!(
            "[[skip]]\nsource = \"{}\"\nengine = \"{engine}\"\nname = \"{}\"\n\
             verdict = \"unusable\"\nreason = \"probe\"\nevidence = \"probe\"\n",
            entry.source, entry.name
        );
        assert!(
            decide(&SeedFilter::new(
                KnownBad::parse(&poisoned).expect("a valid one-entry list"),
                false
            ))
            .is_some(),
            "the guard is vacuous: a listed row must be detectable"
        );
        assert!(
            decide(&SeedFilter::embedded(false)).is_none(),
            "a documented duplicate is still seeded"
        );
    }
}
