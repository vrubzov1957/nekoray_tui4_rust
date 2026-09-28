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
    CapabilityTier, ErrorCode, GroupId, GroupKind, PlatformMask, PublicError, RawEngineKind,
    StrategyProvenance, TestOutcome, ZapretEngineSnapshot, ZapretEngineStatus, ZapretStrategyId,
    ZapretStrategySpec, ZapretStrategySummary, ZapretTestDegree,
};
use neko_import::zapret::{
    ZapretSource,
    assets::CatalogAssets,
    batconv::{self, ConvertOptions},
    codec, detect_source,
};
use neko_platform::AppPaths;
use neko_runtime::{
    RuntimeHandle,
    zapret::{
        CompileTarget, compile, referenced_assets,
        tester::{HttpsProbe, ZapretTestConfig, ZapretTestReport, ZapretTester},
    },
};
use neko_store::DbHandle;
use serde::{Deserialize, Serialize};
use std::{
    path::{Path, PathBuf},
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use tokio_util::sync::CancellationToken;

/// The group a strategy lands in when the caller names none.
pub const DEFAULT_GROUP: &str = "zapret";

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
        }
    }

    /// The tag to record.
    fn tag(&self) -> String {
        self.upstream_tag
            .clone()
            .unwrap_or_else(|| UNKNOWN_TAG.to_owned())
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
}

/// One file a batch import refused, and why.
#[derive(Debug, Clone)]
pub struct ZapretBatchFailure {
    /// The file's name, as a report can name it.
    pub file: String,
    /// The converter's or the store's own words, not a summary of them.
    pub reason: String,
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
}

impl ZapretBatchOutcome {
    /// How many files were read, successfully or not.
    #[must_use]
    pub fn total(&self) -> usize {
        self.imported.len() + self.failed.len()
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

    /// Names held by more than one strategy, in first-appearance order.
    ///
    /// This is the explanation behind a refusal a user otherwise cannot account for:
    /// [`ZapretService::resolve`] refuses a name that matches two strategies, and "general-alt9 names
    /// 2 strategies" is only actionable once you know the catalog holds it twice. Counting across
    /// the **whole catalog** rather than per group is deliberate, because that is the scope
    /// [`ZapretService::resolve`] searches: two groups each holding `general` make the name
    /// ambiguous exactly as much as one group holding it twice.
    ///
    /// A catalog written before importing became idempotent can hold such a pair, and this is how
    /// that is reported rather than repaired — deleting a row the user may have chosen would be a
    /// worse answer than naming it.
    #[must_use]
    pub fn duplicated_names(&self) -> Vec<&str> {
        let mut seen: Vec<&str> = Vec::new();
        let mut duplicated: Vec<&str> = Vec::new();
        for strategy in self.strategies() {
            let name = strategy.name.as_str();
            if seen.contains(&name) {
                if !duplicated.contains(&name) {
                    duplicated.push(name);
                }
            } else {
                seen.push(name);
            }
        }
        duplicated
    }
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
}

/// One strategy's line in a sweep: what was put up, and what the probe then observed.
///
/// The activation is part of the step rather than something the caller does first, because the two
/// are not separable in fact. The probe issues an ordinary HTTPS request through the operating
/// system's network stack, so what it measures is **whatever datapath is currently steering** — a
/// probe of a strategy that is not running measures the one that is, and reports it under the
/// candidate's name. `sweep_step` is therefore the smallest honest unit: activate, then measure, and
/// the caller that wants to compare strategies has to walk it.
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
    pub fn new(paths: AppPaths, db: DbHandle, runtime: RuntimeHandle) -> Result<Self, PublicError> {
        Ok(Self {
            paths,
            db,
            runtime: Some(runtime),
            tester: ZapretTester::new(HttpsProbe::new()?, ZapretTestConfig::default()),
        })
    }

    /// Build a service that can read the catalog but cannot touch the engine.
    ///
    /// # Errors
    ///
    /// As [`Self::new`].
    pub fn read_only(paths: AppPaths, db: DbHandle) -> Result<Self, PublicError> {
        Ok(Self {
            paths,
            db,
            runtime: None,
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
    /// **Importing is idempotent per name.** A group holds at most one strategy of a given name,
    /// because the name is how the user selects one (`nekotui zapret enable general-alt9`); when the
    /// group already holds that name the row is rewritten and
    /// [`ZapretImportOutcome::replaced`] is `true`. Re-importing a release therefore updates the
    /// catalog instead of doubling it — the failure this rule exists to prevent is a group of 44
    /// rows holding 22 names, in which no strategy can be named at all.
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
        let stored = self
            .db
            .zapret_insert(group_id, spec.clone(), provenance_of(request))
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

    /// Import every `.bat` in `dir` into one zapret group.
    ///
    /// This is the "populate the strategy group" operation: a user who unpacks an upstream strategy
    /// release gets a directory of scripts, and importing them one command at a time is 22 commands
    /// that must each repeat the same group and tag. The batch is the same conversion path as
    /// [`Self::import`] — one call per file — so a strategy imported here is indistinguishable from
    /// one imported singly.
    ///
    /// Files are read in a stable order (by name) so a report can be compared between runs. A file
    /// that fails is recorded and the batch continues.
    ///
    /// # Errors
    ///
    /// * [`ErrorCode::NotFound`] when `dir` is not a directory.
    /// * [`ErrorCode::InvalidArgument`] when the directory holds no `.bat` at all — reported as an
    ///   error rather than an empty success, because "0 imported, 0 failed" reads like the import
    ///   worked.
    /// * Whatever the store reports for the group lookup or creation.
    pub async fn import_directory(
        &mut self,
        dir: &Path,
        defaults: &ZapretImportDefaults,
    ) -> Result<ZapretBatchOutcome, PublicError> {
        let files = bat_files_in(dir)?;
        let group_name = defaults
            .group
            .clone()
            .unwrap_or_else(|| DEFAULT_GROUP.to_owned());
        let (group_id, group_created) = self.ensure_group(&group_name).await?;
        let mut imported = Vec::new();
        let mut failed = Vec::new();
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
            ZapretSource::Bat => {
                let mut search_dirs =
                    asset_search_dirs(request.path.as_deref(), &request.extra_asset_dirs);
                // Appended last, so every directory the caller named wins over the default. The
                // count is a warning rather than a silent write: a user who finds three files they
                // did not create should learn it from the import that created them.
                let (user_lists_dir, created) = self.seed_user_lists()?;
                search_dirs.push(user_lists_dir);
                let mut assets = CatalogAssets::new(self.paths.zapret_catalog_dir(), search_dirs);
                let tag = request.tag();
                let mut options = ConvertOptions::new(&request.source_file, &tag);
                options.name.clone_from(&request.name);
                let converted =
                    batconv::convert(&request.text, &options, &mut assets).map_err(|error| {
                        PublicError::new(ErrorCode::InvalidArgument, error.to_string()).detail(
                            "handbook §14.1: a .bat that cannot be represented in IR is refused \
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
    /// Accepts an exact id, a unique id prefix, or an exact name. A name that matches more than one
    /// strategy in the catalog is refused with the ids listed rather than resolved to whichever came
    /// first: the pinned corpus holds both `general (ALT)` and `general (ALT2)`, and picking one for
    /// the user is how the wrong strategy ends up enabled.
    ///
    /// # Errors
    ///
    /// * [`ErrorCode::NotFound`] when nothing matches.
    /// * [`ErrorCode::InvalidArgument`] when a name or prefix matches more than one strategy.
    pub async fn resolve(&self, selector: &str) -> Result<ZapretStrategySummary, PublicError> {
        let catalog = self.catalog().await?;
        let all = catalog.strategies();
        let selector = selector.trim();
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
            many => Err(ambiguous_name(selector, many.len())),
        }
    }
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
    /// Compile `selector`'s strategy and bring the raw tier up (handbook §9.3 steps 1-8).
    ///
    /// # Errors
    ///
    /// * [`ErrorCode::ZapretCapabilityUnsupported`] when the strategy needs a technique this
    ///   platform's tier cannot express, with every incompatible field listed rather than the first.
    /// * [`ErrorCode::ZapretMutualExclusionTun`] when the TUN plane is live (handbook §1 п.11).
    /// * [`ErrorCode::ZapretEngineUnavailable`] when the engine is not installed.
    /// * Whatever the engine reports when it refuses to start.
    ///
    /// Takes `&self` rather than `&mut self`, unlike [`Self::test`]: nothing here touches the tester,
    /// so requiring exclusive access would have made the service unusable from a shared handle —
    /// which is exactly the shape a TUI holds it in.
    pub async fn enable(&self, selector: &str) -> Result<ZapretEnableOutcome, PublicError> {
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
        let snapshot = self.runtime()?.zapret_apply(strategy.id, config).await?;
        self.db.zapret_set_active(Some(strategy.id)).await?;
        self.db.zapret_save_engine_state(snapshot.clone()).await?;
        Ok(ZapretEnableOutcome {
            strategy,
            snapshot,
            dropped,
            asset_count,
        })
    }

    /// Take the raw tier down.
    ///
    /// Succeeds when nothing was running, which is what makes a `Disable` after a crash — or before
    /// anything was ever enabled — not an error.
    ///
    /// # Errors
    ///
    /// Only when a running engine cannot be reaped.
    pub async fn disable(&self) -> Result<ZapretEngineSnapshot, PublicError> {
        let snapshot = self.runtime()?.zapret_stop().await?;
        self.db.zapret_set_active(None).await?;
        self.db.zapret_save_engine_state(snapshot.clone()).await?;
        Ok(snapshot)
    }

    /// Take the raw tier down **and remove the macOS daemon's launchd jobs**.
    ///
    /// The stronger sibling of [`Self::disable`], and the one `nekotui zapret stop` uses: a plain
    /// stop leaves a `RunAtLoad` job that brings the datapath back at the next boot, which is the
    /// state a user who just ran `just zapret-dev-stop` does not expect to be left in.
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

    /// Probe `selector`'s strategy against §9.4's endpoint set and record the outcome.
    ///
    /// `refresh` bypasses the rate-limit. Without it, a test inside
    /// `min_interval_per_strategy` returns the persisted observation and performs no network I/O —
    /// including across processes, because the persisted observation is seeded into the tester
    /// before the call.
    ///
    /// # Errors
    ///
    /// * [`ErrorCode::NotFound`] / [`ErrorCode::InvalidArgument`] from [`Self::resolve`].
    /// * Whatever the store reports when recording the outcome.
    pub async fn test(
        &mut self,
        selector: &str,
        refresh: bool,
        cancellation: &CancellationToken,
    ) -> Result<ZapretTestReport, PublicError> {
        let strategy = self.resolve(selector).await?;
        if refresh {
            self.tester.forget(strategy.id);
        } else if let (Some(outcome), Some(at_ms)) = (strategy.last_test, strategy.last_test_at_ms)
        {
            // §9.4's rate-limit has to hold across processes, and the row is the only place the
            // observation time survives one. A negative age means the clock moved backwards, which
            // is not a reason to skip the probe.
            if let Ok(age_ms) = u64::try_from(now_ms().saturating_sub(at_ms)) {
                self.tester
                    .seed(strategy.id, outcome, Duration::from_millis(age_ms));
            }
        }
        let report = self.tester.test(strategy.id, cancellation).await;
        if !report.from_cache && report.outcome != TestOutcome::Unknown {
            self.db
                .zapret_record_test(strategy.id, report.outcome, report.degree())
                .await?;
        }
        Ok(report)
    }

    /// Put `selector`'s strategy up and probe it, as one step of a sweep.
    ///
    /// This is the only honest way to test a strategy that is not already running, and the reason is
    /// physical rather than stylistic: the probe is an ordinary HTTPS request, so it traverses the
    /// operating system's network stack and is desynced — or not — by whichever engine holds the
    /// datapath at that moment. Probing without activating would measure the *incumbent* strategy and
    /// file the result under the candidate's name, which is exactly the class of lie ADR-0037 exists
    /// to keep out of this subsystem.
    ///
    /// The cost is honest too: a sweep restarts the engine once per strategy. A caller that wants
    /// the machine left as it found it has to put the original back — see
    /// `AppService::start_zapret_test_from`, which does.
    ///
    /// # Errors
    ///
    /// * As [`Self::enable`]: the platform tier, the TUN exclusion, a missing engine.
    /// * As [`Self::test`]: selector resolution and the recording write.
    pub async fn sweep_step(
        &mut self,
        selector: &str,
        cancellation: &CancellationToken,
    ) -> Result<ZapretSweepStep, PublicError> {
        let enabled = self.enable(selector).await?;
        // By id rather than by the caller's spelling: `enable` has already resolved the selector, and
        // re-resolving a name could pick a different row if the catalog changed in between.
        let id = enabled.strategy.id.to_string();
        // `refresh = false` on purpose. §9.4's rate-limit is not a UI hint that a sweep may bypass —
        // handbook §9.4 says the opposite in as many words ("rate-limit **не** обходится повторным
        // нажатием") — and a persisted observation from the last minute is a legitimate answer. A
        // re-sweep therefore costs nothing for the strategies already measured, which is what makes
        // the control safe to press twice.
        let report = self.test(&id, false, cancellation).await?;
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
}

/// Why `selector` is ambiguous.
fn ambiguous_name(selector: &str, count: usize) -> PublicError {
    PublicError::new(
        ErrorCode::InvalidArgument,
        format!("{selector:?} names {count} strategies"),
    )
    .detail("pass one of their ids instead; run `nekotui zapret list`")
}

/// The provenance recorded alongside the spec.
fn provenance_of(request: &ZapretImportRequest) -> StrategyProvenance {
    match detect_source(&request.text, request.path.as_deref()) {
        Some(ZapretSource::Bat) => StrategyProvenance::BatConvert {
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

/// Every `.bat` in `dir`, sorted by name.
///
/// The extension test is case-insensitive because the corpus and a user's own files are not
/// consistent about it, and a `.BAT` that was silently skipped would look like a missing strategy.
fn bat_files_in(dir: &Path) -> Result<Vec<PathBuf>, PublicError> {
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
        let is_bat = path
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("bat"));
        if is_bat && path.is_file() {
            files.push(path);
        }
    }
    files.sort();
    if files.is_empty() {
        return Err(PublicError::new(
            ErrorCode::InvalidArgument,
            format!("{} holds no .bat file", dir.display()),
        )
        .detail(
            "point at a directory of winws scripts — the Flowseal release unpacks to one — or pass \
             a single .bat instead",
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
/// The lookup is a path construction and compiles on every platform, so it needs no `#[cfg]`; only
/// the *call* is interesting on macOS, and a failure there is reported rather than panicking, because
/// a diagnostic must not be the thing that breaks.
fn macos_socket_path() -> String {
    neko_platform::zapret_daemon::ZapretSystemPaths::resolve().map_or_else(
        |error| format!("unavailable ({})", error.message),
        |paths| paths.socket_path.display().to_string(),
    )
}

/// The engine this build runs, for a diagnostic that has to name it without resolving it.
#[must_use]
pub const fn host_engine() -> RawEngineKind {
    CompileTarget::host().engine()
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

    /// A directory with no `.bat` is an error, not an empty success: "0 imported, 0 failed" reads
    /// like the import worked.
    #[test]
    fn a_directory_without_bats_is_refused() {
        let dir = std::env::temp_dir().join(format!("nekotui-empty-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("create the probe directory");
        let error = bat_files_in(&dir).expect_err("an empty directory is not a batch");
        assert_eq!(error.code, ErrorCode::InvalidArgument);
        let _ = std::fs::remove_dir(&dir);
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
        };
        assert_eq!(batch.total(), 3);
        assert_eq!(batch.added(), 1);
        assert_eq!(batch.replaced(), 2);
    }
}
