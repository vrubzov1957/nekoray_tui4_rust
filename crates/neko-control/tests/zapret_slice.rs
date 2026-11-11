//! The raw tier's vertical slice, driven the way the CLI and a future UI drive it.
//!
//! `neko-control`'s unit tests cover the pieces; this covers the *chain*, because the failure this
//! file exists to catch is the one no unit test can see: a converter that works, a store that works
//! and a service that works, wired together in an order that does not. Importing the committed corpus
//! and then reading it back through [`ZapretService`] is the shortest path that exercises the
//! converter, the asset staging, the group creation, the store's rows and the catalog projection at
//! once.
//!
//! # What this deliberately does not do
//!
//! It never enables a strategy. `enable` reaches the engine through the runtime, and the runtime is
//! the one thing a hermetic test must not spawn: on Linux it would install an `nftables` rule and on
//! macOS it would install a system `LaunchDaemon`. Everything up to that boundary is exercised here;
//! the boundary itself is the runbook's job (`docs/zapret-dev-runbook.md`).
//!
//! It also reaches the network never, per handbook §19 — the corpus is committed and the only I/O is
//! the filesystem under a temporary root.

use neko_control::{ZapretImportDefaults, ZapretPackPreview, ZapretService};
use neko_domain::GroupKind;
use neko_platform::AppPaths;
use neko_store::DbHandle;
use std::path::{Path, PathBuf};

/// The committed corpus, resolved from this crate's manifest so the test does not depend on the
/// working directory `cargo test` happened to be invoked from.
fn fixtures() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/zapret")
}

/// The committed strategy pack — the artifact `nekotui zapret pack install` is handed.
///
/// The binary carries it as `include_bytes!` once Z2-5 lands the first-run install; until then the
/// file on disk is exactly what a user passes with `--file`, so this is the artifact under test rather
/// than a copy of it.
fn pack_file() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../packaging/zapret-pack/pack-v1.jsonl.deflate")
}

/// A private application root, so the test writes to a temporary directory and never to the
/// developer's own `NEKOTUI_HOME`.
///
/// The fields are built directly rather than through [`AppPaths::resolve`], which reads the
/// `NEKOTUI_HOME` environment variable: that variable is process-global, and a test that set it would
/// race every other test in this binary.
struct TempRoot {
    root: PathBuf,
    paths: AppPaths,
}

impl TempRoot {
    fn new(label: &str) -> Self {
        let root = std::env::temp_dir().join(format!(
            "nekotui-zapret-slice-{label}-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        let paths = AppPaths {
            config_dir: root.join("config"),
            data_dir: root.join("data"),
            state_dir: root.join("state"),
            runtime_dir: root.join("runtime"),
            log_dir: root.join("logs"),
        };
        paths
            .ensure()
            .expect("create the temporary application root");
        Self { root, paths }
    }

    /// A service over this root's database, with no runtime — the read-only shape, which is the one
    /// that can import, list and report without owning the raw tier.
    fn service(&self) -> ZapretService {
        let db = DbHandle::open(self.paths.db_file()).expect("open the catalog database");
        ZapretService::read_only(
            self.paths.clone(),
            db,
            neko_domain::ports::DEFAULT_BASE_PORT,
            Some(neko_runtime::zapret::NO_RUNTIME.to_owned()),
        )
        .expect("build the zapret service")
    }
}

impl Drop for TempRoot {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

/// The whole slice: import the shipped corpus into a zapret group, then read it back.
#[tokio::test]
async fn the_corpus_imports_into_a_zapret_group_and_reads_back() {
    let temp = TempRoot::new("corpus");
    let mut service = temp.service();

    // The batch needs `--assets` because the corpus keeps scripts and payloads apart on purpose: one
    // copy of each payload serves every strategy that names it. This is the same flag the CLI exposes
    // and the same directory `just zapret-dev-import` passes.
    let defaults = ZapretImportDefaults {
        group: None,
        upstream_tag: Some("1.10.3".to_owned()),
        extra_asset_dirs: vec![fixtures().join("assets")],
        source: None,
        source_prefixes: Vec::new(),
        include_skipped: true,
    };
    let batch = service
        .import_directory(&fixtures().join("bat"), &defaults)
        .await
        .expect("import the committed corpus");

    // Every file is read, whatever became of it: a batch that silently skipped one would make a
    // missing strategy indistinguishable from a strategy that failed to convert.
    assert_eq!(batch.total(), 22, "the corpus is 22 scripts");
    // The whole corpus converts. This is the assertion that would have caught the wall the three
    // missing `*-user.txt` lists made: before the service seeded them, all 22 failed for the same
    // three names, and "0 of 22" looked like a corpus problem rather than a missing file.
    assert!(
        batch.failed.is_empty(),
        "every script in the corpus must convert; failures: {:?}",
        batch.failed
    );
    assert_eq!(batch.imported.len(), 22);
    assert_eq!(batch.group_name, "zapret");
    assert!(batch.group_created, "the group did not exist before this");

    // The seeded user lists are announced, not written silently.
    assert!(
        batch
            .imported
            .iter()
            .any(|outcome| outcome.warnings.iter().any(|w| w.contains("user list"))),
        "the first import reports the files it created"
    );

    // The catalog is the same set, in one zapret group.
    let catalog = service.catalog().await.expect("read the catalog");
    assert_eq!(catalog.groups.len(), 1, "one group was created");
    assert_eq!(catalog.groups[0].name, "zapret");
    assert_eq!(catalog.groups[0].id, batch.group_id);
    assert_eq!(
        catalog.strategy_count(),
        batch.imported.len(),
        "the catalog holds exactly what the batch imported"
    );

    // The catalog only ever holds [`GroupKind::Zapret`] groups, so its shape cannot show the kind.
    // The store is where the claim is checkable, and it is the claim that matters: a `manual` or
    // `subscription` group that had been retyped would carry the user's servers into a strategy list.
    let verify = DbHandle::open(temp.paths.db_file()).expect("reopen the catalog database");
    let groups = verify.list_groups().await.expect("list the groups");
    let created = groups
        .iter()
        .find(|group| group.id == batch.group_id)
        .expect("the created group is in the store");
    assert_eq!(created.kind, GroupKind::Zapret);
    assert_eq!(created.zapret_strategy_count as usize, batch.imported.len());
    assert_eq!(created.server_count, 0, "a zapret group carries no servers");

    // Nothing is active yet, and capture is off with it — which is the state the first `enable`
    // changes, and the reason `capture` is not a switch of its own.
    assert!(
        service
            .active()
            .await
            .expect("read the active row")
            .is_none(),
        "importing a strategy does not activate it"
    );
    let capture = service.capture().await.expect("describe capture");
    assert!(!capture.active);
    assert!(!capture.separate_switch);

    // Every imported strategy is reachable by both the id the batch reported and its own name, which
    // is what `nekotui zapret enable <selector>` relies on.
    for imported in &batch.imported {
        let by_id = service
            .resolve(&imported.id.to_string())
            .await
            .unwrap_or_else(|error| panic!("resolve {} by id: {error:?}", imported.name));
        assert_eq!(by_id.id, imported.id);
        let by_name = service
            .resolve(&imported.name)
            .await
            .unwrap_or_else(|error| panic!("resolve {:?} by name: {error:?}", imported.name));
        assert_eq!(by_name.id, imported.id, "a name resolves to its own row");
    }
}

/// Importing the same corpus twice updates the catalog rather than doubling it.
///
/// This is the shape of a real failure: `just zapret-dev-import` run twice used to leave a group of 44
/// rows holding 22 names, and the next command a user types — `enable general-alt9` — was refused
/// with `"general-alt9" names 2 strategies`. The catalog was unusable and nothing said why.
#[tokio::test]
async fn a_second_import_replaces_the_rows_rather_than_duplicating_them() {
    let temp = TempRoot::new("twice");
    let mut service = temp.service();
    let defaults = ZapretImportDefaults {
        group: Some("strategies".to_owned()),
        upstream_tag: None,
        extra_asset_dirs: vec![fixtures().join("assets")],
        source: None,
        source_prefixes: Vec::new(),
        include_skipped: true,
    };
    let first = service
        .import_directory(&fixtures().join("bat"), &defaults)
        .await
        .expect("first import");
    assert!(first.group_created);
    assert_eq!(first.added(), 22, "a fresh group adds every strategy");
    assert_eq!(first.replaced(), 0);

    let second = service
        .import_directory(&fixtures().join("bat"), &defaults)
        .await
        .expect("second import");
    assert!(!second.group_created, "the group already existed");
    assert_eq!(second.group_id, first.group_id);
    // The second import rewrote all 22 rows and added none. `added() == 22` here would mean the
    // catalog doubled, which is exactly what `enable <name>` cannot survive.
    assert_eq!(second.added(), 0, "no row is added the second time");
    assert_eq!(second.replaced(), 22, "every row is rewritten in place");

    let catalog = service.catalog().await.expect("read the catalog");
    assert_eq!(catalog.groups.len(), 1, "still one group, not two");
    assert_eq!(catalog.groups[0].name, "strategies");
    assert_eq!(
        catalog.strategy_count(),
        22,
        "22 scripts, 22 strategies — not 44"
    );
    assert!(
        catalog.duplicated_names().is_empty(),
        "no name is held twice: {:?}",
        catalog.duplicated_names()
    );

    // The rows keep their identity, which is what keeps the names resolvable.
    for imported in &first.imported {
        let resolved = service
            .resolve(&imported.name)
            .await
            .unwrap_or_else(|error| panic!("resolve {:?}: {error:?}", imported.name));
        assert_eq!(
            resolved.id, imported.id,
            "a replacement keeps the row's id, so the name still resolves to it"
        );
    }
}

/// The pack installs into the same group the corpus imports into, is idempotent, and leaves the
/// imported rows alone.
///
/// This is §18.1's «Пак install» row and §22.8's rule, and the two halves are deliberately one test
/// because the failure mode is a *relationship*: the pack reconciles by `provenance.slug` and must
/// touch no row whose provenance is not `Pack`. A pack install that rewrote the z1 strategies would
/// look like a successful install.
#[tokio::test]
async fn the_pack_installs_idempotently_and_leaves_the_imported_rows_alone() {
    let temp = TempRoot::new("pack");
    let mut service = temp.service();

    // The z1 corpus first, so the pack has rows of another provenance to not touch — and so the group
    // already exists when the pack arrives, which is the state a user is actually in.
    let defaults = ZapretImportDefaults {
        group: None,
        upstream_tag: Some("1.10.3".to_owned()),
        extra_asset_dirs: vec![fixtures().join("assets")],
        source: None,
        source_prefixes: Vec::new(),
        include_skipped: true,
    };
    let imported = service
        .import_directory(&fixtures().join("bat"), &defaults)
        .await
        .expect("import the committed corpus");
    assert_eq!(imported.imported.len(), 22);

    let bytes = std::fs::read(pack_file()).expect("read the committed pack");

    // What the pack says it is, before anything is written.
    let preview = ZapretPackPreview::decode(&bytes).expect("decode the pack");
    assert_eq!(preview.pack_id, "2026.11.3");
    assert_eq!(preview.format, 1);
    // The Lua compatibility level is the one thing that makes a pack installable at all: a pack built
    // for another Lua names functions this image does not have.
    assert_eq!(
        preview.lua_compat,
        neko_runtime::zapret::lua_index::LuaIndex::embedded().compat_ver()
    );
    assert_eq!(preview.strategies, 19, "the MVP allowlist");

    // `true`: this test is about idempotency and about not touching the imported rows, so it
    // installs the whole allowlist. What the filter leaves out is its own test.
    let first = service
        .pack_install_filtered(&bytes, true)
        .await
        .expect("install the pack");
    assert_eq!(first.pack_id, "2026.11.3");
    assert_eq!(first.group_name, "zapret");
    assert!(
        !first.group_created,
        "the corpus import created the group, and the pack joins it rather than making a second one"
    );
    assert_eq!(first.added, 19, "every allowlisted strategy is new");
    assert_eq!(first.replaced, 0);
    assert_eq!(first.unchanged, 0);
    assert_eq!(first.superseded, 0);
    assert_eq!(
        first.assets, 59,
        "one line per distinct digest in the corpus"
    );
    assert!(
        first.summary().contains("добавлено 19"),
        "the CLI's sentence is the report: {}",
        first.summary()
    );

    // H9 — the second install of the same pack changes nothing. `added == 19` here would mean the
    // catalog doubled, which is exactly what resolving a strategy by name cannot survive.
    let second = service
        .pack_install_filtered(&bytes, true)
        .await
        .expect("a second install is harmless");
    assert_eq!(second.added, 0);
    assert_eq!(second.replaced, 0);
    assert_eq!(second.unchanged, 19, "the rows already match their IR");
    assert_eq!(second.superseded, 0);
    assert_eq!(second.group_id, first.group_id);

    // One group, and it holds the corpus and the pack together: the two are not two answers to one
    // question, and what tells a z1 strategy from a z2 one is its engine, not its group.
    let catalog = service.catalog().await.expect("read the catalog");
    assert_eq!(catalog.groups.len(), 1, "still one group, not two");
    assert_eq!(catalog.strategy_count(), 22 + 19);
    assert!(
        catalog.duplicated_names().is_empty(),
        "no name is held twice: {:?}",
        catalog.duplicated_names()
    );
    // The stricter property, and the one a user actually feels: a name held on two engines cannot be
    // addressed by name at all. This is the assertion that fails if the pack's `display` field is ever
    // dropped from `curated.toml`, and it is why the fix is a checkable property rather than a wish.
    assert!(
        catalog.ambiguous_names().is_empty(),
        "every name addresses exactly one row, whatever engine it runs on: {:?}",
        catalog.ambiguous_names()
    );

    // H10 — the imported rows kept their ids and are still resolvable. Their names now collide
    // with the pack's on purpose (ADR-0086: one row per name per engine), so the selector says
    // which engine it means — which is exactly the qualified form the refusal points at.
    for row in &imported.imported {
        let selector = format!("1:{}", row.name);
        let resolved = service
            .resolve(&selector)
            .await
            .unwrap_or_else(|error| panic!("resolve {selector:?}: {error:?}"));
        assert_eq!(resolved.id, row.id, "the pack did not touch {}", row.name);
    }
    // …and the packed strategies resolve by the display name the pack gives them (`ADR-0085`). The
    // **slug** is the pack's identity and is deliberately *not* the name any more: `resolve` accepts
    // an id, an id prefix or an exact name, so the fact that a slug used to resolve was an accident
    // of `name == slug`, not a contract — and the split is exactly what makes that visible.
    //
    // The persisted IR is read back through the store rather than trusted from the pack, because the
    // asset check below has to be about the rows that were written.
    let pack = neko_import::zapret::pack::Pack::decode(&bytes).expect("decode the pack");
    let verify = DbHandle::open(temp.paths.db_file()).expect("reopen the catalog database");
    let mut checked = 0usize;
    for packed in &pack.strategies {
        let slug = &packed.slug;
        assert_eq!(packed.label, "flowseal");
        assert!(
            (1000..2000).contains(&packed.sort),
            "{slug} sits in the z2 band, not at {}",
            packed.sort
        );
        let resolved = service
            .resolve(&format!("2:{}", packed.name))
            .await
            .unwrap_or_else(|error| panic!("resolve 2:{}: {error:?}", packed.name));
        // The two strings the ADR split: the name is what a user reads, the slug is what this row is
        // reconciled by, and neither is the other.
        assert_ne!(resolved.name, packed.slug, "the name is not the slug");
        // The name carries its source, and — for the seventeen names that exist on two engines — the
        // engine as well, so that a bare name addresses exactly one row: `general ALT [flowseal·z2]`
        // beside `general ALT [flowseal]`. Without the suffix `resolve` would answer
        // `names 2 strategies`, which is the report this whole change starts from.
        let bracket = resolved
            .name
            .rsplit_once('[')
            .map(|(_, tail)| tail)
            .unwrap_or_default();
        assert!(
            bracket.starts_with("flowseal"),
            "the name carries its source: {}",
            resolved.name
        );

        // The invariant that makes the pack's digest-keyed asset table safe: every asset a packed
        // strategy references must be readable out of the content-addressed catalog.
        //
        // The corpus is full of byte-identical aliases — 52 blob files, 41 distinct digests — so the
        // pack carries one copy per digest and **not** one per name. The engine opens assets by name,
        // and `assets::materialise` answers a name by looking that name's digest up in this catalog;
        // a pack that keyed its asset table by (name, digest) would leave an alias's bytes unlisted
        // and the strategy would fail at exit-plan time over a file no user ever named.
        let spec = verify
            .zapret_get_spec(resolved.id)
            .await
            .unwrap_or_else(|error| panic!("read the persisted IR of {slug}: {error:?}"));
        for asset in referenced_assets(&spec) {
            let path =
                neko_import::zapret::assets::asset_path(&temp.paths.zapret_catalog_dir(), asset);
            assert!(
                path.is_file(),
                "{slug} references {:?} ({}), which the install did not materialise at {}",
                asset.name,
                hex::encode(asset.sha256),
                path.display()
            );
            checked += 1;
        }
    }
    assert!(
        checked >= 19,
        "every packed strategy references at least one asset"
    );
}

/// Every asset a spec names, in the places the compiler reads them from.
fn referenced_assets(spec: &neko_domain::ZapretStrategySpec) -> Vec<&neko_domain::AssetRef> {
    let mut found: Vec<&neko_domain::AssetRef> = Vec::new();
    for asset in spec.hostlists.iter().chain(spec.payloads.iter()) {
        found.push(asset);
    }
    if let Some(program) = &spec.nfqws2 {
        for blob in &program.blobs {
            if let neko_domain::Nfqws2BlobSource::Asset { asset } = &blob.source {
                found.push(asset);
            }
        }
        for profile in &program.profiles {
            for asset in profile
                .filter
                .hostlist
                .iter()
                .chain(profile.filter.hostlist_exclude.iter())
                .chain(profile.filter.ipset.iter())
                .chain(profile.filter.ipset_exclude.iter())
            {
                found.push(asset);
            }
        }
    }
    found
}

/// A named group is refused when the name already belongs to another kind, rather than silently
/// retyping the user's servers into a strategy catalog.
#[tokio::test]
async fn a_group_of_another_kind_is_refused() {
    let temp = TempRoot::new("clash");
    let db = DbHandle::open(temp.paths.db_file()).expect("open the catalog database");
    db.create_group("servers".to_owned(), GroupKind::Manual, None)
        .await
        .expect("create a manual group");
    let mut service = ZapretService::read_only(
        temp.paths.clone(),
        db,
        neko_domain::ports::DEFAULT_BASE_PORT,
        Some(neko_runtime::zapret::NO_RUNTIME.to_owned()),
    )
    .expect("build the service");

    let defaults = ZapretImportDefaults {
        group: Some("servers".to_owned()),
        upstream_tag: None,
        extra_asset_dirs: vec![fixtures().join("assets")],
        source: None,
        source_prefixes: Vec::new(),
        include_skipped: false,
    };
    let error = service
        .import_directory(&fixtures().join("bat"), &defaults)
        .await
        .expect_err("a manual group is not a strategy catalog");
    assert!(
        error.message.contains("servers"),
        "the refusal names the group: {}",
        error.message
    );
}

/// A corpus that holds two authors in one directory imports in **one** batch, each file labelled
/// with its own supplier.
///
/// This is the rule that replaced one `import` process per file. The installer's `winws1_builtin`
/// tree is flat and 149 files wide, and nine of its files are `ZapretGUI`'s republication of
/// bol-van's presets — so a batch that could name only one supplier would either mislabel them or
/// force the caller back to 149 spawns, which is what made the install read as a hang. The test also
/// pins the corpus-wide conversion count, because this is the command a user's catalog is built by.
#[tokio::test]
async fn a_corpus_of_two_authors_imports_in_one_batch() {
    let temp = TempRoot::new("mixed-suppliers");
    let mut service = temp.service();
    let defaults = ZapretImportDefaults {
        group: None,
        upstream_tag: Some("21.1.1.7".to_owned()),
        extra_asset_dirs: vec![fixtures().join("assets")],
        source: Some("zapretgui".to_owned()),
        source_prefixes: vec![("original_bolvan".to_owned(), "bolvan".to_owned())],
        include_skipped: true,
    };

    let batch = service
        .import_directory(&fixtures().join("corpus").join("winws1"), &defaults)
        .await
        .expect("import the complete z1 corpus in one batch");

    assert_eq!(batch.total(), 149, "the corpus is 149 files");
    assert!(
        batch.failed.is_empty(),
        "every corpus file must convert; failures: {:?}",
        batch.failed
    );
    for imported in &batch.imported {
        let expected = if imported.source_file.starts_with("original_bolvan") {
            "bolvan"
        } else {
            "zapretgui"
        };
        assert!(
            imported.name.ends_with(&format!("[{expected}]")),
            "{} imported as {:?}, expected the {expected} supplier",
            imported.source_file,
            imported.name
        );
    }
}

/// The second z1 input format imports through the same path as the first, for two suppliers at once.
///
/// `fixtures/zapret/profile/<supplier>/` holds `nfqws` profiles rather than `.bat` scripts. This is
/// the test that proves the profile front end is wired into the *product* and not merely into the
/// converter: detection, the supplier bracket, the provenance variant and the asset staging all have
/// to line up before these rows exist. It also proves the two suppliers coexist in one catalog —
/// the bracket is not decoration, it is what tells a bol-van preset from a `ZapretGUI` one.
#[tokio::test]
async fn the_profile_corpus_imports_as_its_own_format() {
    let temp = TempRoot::new("profiles");
    let mut service = temp.service();

    let mut imported_all = Vec::new();
    for supplier in ["bolvan", "zapretgui"] {
        let defaults = ZapretImportDefaults {
            group: None,
            // The installer's version, not a git tag: an extracted tree has no commit to pin.
            upstream_tag: Some("21.1.1.7".to_owned()),
            extra_asset_dirs: vec![fixtures().join("assets")],
            // Told, not inferred: the directory states the supplier, and the caller passes it on.
            source: Some(supplier.to_owned()),
            source_prefixes: Vec::new(),
            include_skipped: true,
        };
        let batch = service
            .import_directory(&fixtures().join("profile").join(supplier), &defaults)
            .await
            .unwrap_or_else(|error| panic!("import the {supplier} corpus: {error}"));

        assert_eq!(batch.total(), 1, "{supplier} publishes one preset");
        assert!(
            batch.failed.is_empty(),
            "{supplier}: every preset must convert; failures: {:?}",
            batch.failed
        );
        // ADR-0086: the supplier the caller named is what the display name is bracketed with.
        for imported in &batch.imported {
            assert!(
                imported.name.ends_with(&format!("[{supplier}]")),
                "{:?} should carry its supplier",
                imported.name
            );
        }
        imported_all.extend(batch.imported);
    }

    assert_eq!(imported_all.len(), 2, "two presets across two suppliers");

    // The provenance records *which format* the row came from, so a catalog dump cannot claim a
    // profile was a Windows batch script.
    let verify = DbHandle::open(temp.paths.db_file()).expect("reopen the catalog database");
    for imported in &imported_all {
        let spec = verify
            .zapret_get_spec(imported.id)
            .await
            .expect("read the stored spec");
        assert!(
            matches!(
                spec.provenance,
                neko_domain::StrategyProvenance::ProfileConvert { .. }
            ),
            "{:?} came from a profile, not a .bat: {:?}",
            imported.name,
            spec.provenance
        );
    }
}

// =============================================================================================
// The seeding filter (`packaging/zapret-pack/known-bad.toml`)
// =============================================================================================

/// The filter is consulted for every corpus file, and it leaves out exactly what the list names.
///
/// The expectation is **derived from the list**, not written down here. It used to name five
/// strategies, which made "which strategies cannot be launched" a constant in a test — so iteration
/// 70, which fixed the six defects those entries recorded and therefore emptied the file
/// (ADR-0191…0193), failed this test for being right. A test that pins a data file's contents makes
/// the file unfixable; the wiring is what has to stay true.
///
/// The wiring is three statements: every `.bat` in the corpus is read, nothing is reported as a
/// *failure* (a skip is a decision, not an error), and the rows the list names are absent from the
/// catalog while every other row is present. Today the list is empty, so the count assertions say
/// "149 of 149 install" — which is the regression test for the three compiler fixes, and the reason
/// the file can be empty at all.
#[tokio::test]
async fn the_seeding_filter_leaves_out_the_measured_bad_strategies() {
    let temp = TempRoot::new("seeding-filter");
    let mut service = temp.service();
    let defaults = ZapretImportDefaults {
        group: None,
        upstream_tag: Some("21.1.1.7".to_owned()),
        extra_asset_dirs: vec![fixtures().join("assets")],
        source: Some("zapretgui".to_owned()),
        source_prefixes: vec![("original_bolvan".to_owned(), "bolvan".to_owned())],
        // The default. This test is about what the filter does, so it must not opt out of it.
        include_skipped: false,
    };

    let batch = service
        .import_directory(&fixtures().join("corpus").join("winws1"), &defaults)
        .await
        .expect("import the complete z1 corpus in one batch");

    // What the committed list names for the z1 corpus, spelled the way the batch reports it: the
    // file stores the upstream name, a display name adds the supplier it was imported from.
    let mut expected: Vec<String> = neko_import::zapret::known_bad::KnownBad::embedded()
        .entries()
        .iter()
        .filter(|entry| entry.engine == neko_domain::EngineFamily::Nfqws1)
        .map(|entry| format!("{} [{}]", entry.name, entry.source))
        .collect();
    expected.sort_unstable();

    // A skip is not a missing file: the batch reads every file it finds, and installs the rest.
    assert_eq!(batch.total(), 149, "every file is accounted for");
    assert!(
        batch.failed.is_empty(),
        "a skip is not a failure; failures: {:?}",
        batch.failed
    );
    assert_eq!(
        batch.imported.len(),
        149 - expected.len(),
        "the batch installed every file the list does not name"
    );

    let mut skipped: Vec<String> = batch.skipped.iter().map(|skip| skip.name.clone()).collect();
    skipped.sort_unstable();
    assert_eq!(
        skipped, expected,
        "the batch skipped what the list names and nothing else"
    );

    // Every skip carries its verdict, its reason and the measurement behind it — a skip that says
    // only "no" is an opinion, and an opinion must not decide what a user can see.
    for skip in &batch.skipped {
        assert!(
            !skip.reason.is_empty() && !skip.evidence.is_empty(),
            "{} was skipped without saying why or when: {skip:?}",
            skip.name
        );
        assert_eq!(skip.engine, neko_domain::EngineFamily::Nfqws1);
    }

    // And the rows really are absent, not merely reported as absent.
    let catalog = service.catalog().await.expect("read the catalog");
    assert_eq!(catalog.strategy_count(), 149 - expected.len());
    for name in &skipped {
        assert!(
            !catalog.strategies().iter().any(|row| row.name == *name),
            "{name} was reported skipped and is in the catalog anyway"
        );
    }
}

/// The pack's own half of the filter: a packed strategy is answered from the same list, and there is
/// a way back.
///
/// This is the test that would catch a filter wired into the importer and forgotten here — the pack
/// installer is the second seeding path, and it reads its rows out of an artifact rather than a corpus
/// directory, so nothing about the importer's test exercises it. The expectation is derived from the
/// list for the same reason as the corpus half: the entry it used to name (`general ALT11`, reachable
/// on `nfqws1` and harmful on `nfqws2` on the day it was measured) was removed in iteration 70,
/// because `harmful` is a measurement of one network on one day and the file is for what cannot be
/// launched at all.
///
/// The second half is not decoration: the list is a **seeding filter, not a corpus edit**, and the
/// only proof of that is that one flag puts the row back without touching a committed file.
#[tokio::test]
async fn the_pack_does_not_install_the_strategy_measured_harmful() {
    let temp = TempRoot::new("pack-filter");
    // Not `mut`: every call below takes `&self` — the pack installs through the store's own handle,
    // and a `mut` here would claim a mutation of the service that does not happen.
    let service = temp.service();
    let bytes = std::fs::read(pack_file()).expect("read the committed pack");

    // What the list names that the pack carries: the z2 entries of the Flowseal supplier, which is
    // the only supplier `curated.toml` draws from.
    let expected: Vec<String> = neko_import::zapret::known_bad::KnownBad::embedded()
        .entries()
        .iter()
        .filter(|entry| {
            entry.engine == neko_domain::EngineFamily::Nfqws2
                && entry.source.eq_ignore_ascii_case("flowseal")
        })
        .map(|entry| entry.name.clone())
        .collect();

    let filtered = service
        .pack_install(&bytes)
        .await
        .expect("install the pack through the filter");
    assert_eq!(
        filtered.added,
        19 - expected.len(),
        "nineteen allowlisted, less whatever the list names"
    );
    assert_eq!(filtered.skipped.len(), expected.len());
    for skip in &filtered.skipped {
        assert_eq!(skip.engine, neko_domain::EngineFamily::Nfqws2);
        assert!(
            !skip.source_file.is_empty() && !skip.reason.is_empty() && !skip.evidence.is_empty(),
            "{} was skipped without saying where it lives, why, or when: {skip:?}",
            skip.name
        );
    }

    let catalog = service.catalog().await.expect("read the catalog");
    assert_eq!(catalog.strategy_count(), 19 - expected.len());
    for skip in &filtered.skipped {
        assert!(
            !catalog.strategies().iter().any(|row| row.name == skip.name),
            "{} was reported skipped and is in the catalog anyway",
            skip.name
        );
    }

    // `--include-skipped`: the rows come back, and nothing else changes.
    let restored = service
        .pack_install_filtered(&bytes, true)
        .await
        .expect("install the whole allowlist");
    assert_eq!(
        restored.added,
        expected.len(),
        "only the skipped ones were missing"
    );
    assert_eq!(
        restored.skipped,
        Vec::new(),
        "the flag includes the row instead of reporting it"
    );
    let catalog = service.catalog().await.expect("read the catalog");
    assert_eq!(catalog.strategy_count(), 19);
}
