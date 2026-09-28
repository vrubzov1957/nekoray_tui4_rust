//! Parity for the `IR -> argv` compiler over the whole Flowseal corpus, one strategy at a time.
//!
//! # Why this exists
//!
//! The `zapretd` backend has a golden comparison (`zapret_toml_golden.rs`) because its output is a
//! document that can be diffed. The argv backends had nothing of the sort, and the gap was not
//! theoretical: `collect_fake`, `collect_host_fake_split` and `collect_faked_split` never pushed the
//! mode name, so `general-alt9` compiled to
//!
//! ```text
//! --dpi-desync-repeats=6 … --dpi-desync-hostfakesplit-mod=host=www.google.com
//! ```
//!
//! — every knob present and **no `--dpi-desync=` at all**. `nfqws` accepts that, prints its profiles,
//! binds its queue and desynchronises nothing. The failure is silent, it looks exactly like "this
//! strategy does not work on this network", and it survived every existing test in the crate.
//!
//! The invariant below is the one that was violated: **a profile that carries an op the engine has a
//! mode for must emit that mode.** It is checked per profile rather than per strategy, because
//! "the argv contains a `--dpi-desync=` somewhere" would have passed on a nine-profile strategy with
//! eight of them broken.
//!
//! # The oracle is written out, not derived
//!
//! [`mode_carrying`] deliberately re-states the contract instead of calling the compiler's own
//! `desync_mode`. A test that asks the code under test what to expect cannot notice the code changing
//! its mind — and this bug *was* a code change of exactly that kind.
//!
//! # Dumping an argv
//!
//! The container spike needs the exact command line for a strategy, and no CLI subcommand prints one.
//! Setting `NEKOTUI_DUMP_ARGV=<stem>` makes this test print the argv for that fixture, so the spike
//! runs the real compiled line rather than a hand-written approximation:
//!
//! ```text
//! NEKOTUI_DUMP_ARGV=general-alt9 cargo test -p neko-runtime --test zapret_argv_parity -- --nocapture
//! ```

use neko_domain::{Technique, ZapretStrategySpec};
use neko_import::zapret::assets::InMemoryAssets;
use neko_import::zapret::batconv::{ConvertOptions, FLOWSEAL_TAG, convert};
use neko_runtime::zapret::{CompileTarget, CompiledZapretConfig, compile};
use std::path::{Path, PathBuf};

/// Files `service.bat` creates empty on a first run. The product writes them before converting, so a
/// converter run outside it has to do the same or a strategy that names them fails to resolve.
const USER_LIST_NAMES: [&str; 3] = [
    "list-general-user.txt",
    "list-exclude-user.txt",
    "ipset-exclude-user.txt",
];

fn fixture_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/zapret")
}

/// Load the committed asset directory plus the empty user lists.
fn assets() -> InMemoryAssets {
    let mut assets =
        InMemoryAssets::from_directory(&fixture_root().join("assets")).expect("load the assets");
    for name in USER_LIST_NAMES {
        assets.insert(name, Vec::new()).expect("insert a user list");
    }
    assets
}

/// Every `.bat` in the parity corpus, sorted so a failure is reproducible and the dump is stable.
fn corpus() -> Vec<PathBuf> {
    let dir = fixture_root().join("bat-parity");
    let mut files: Vec<PathBuf> = std::fs::read_dir(&dir)
        .expect("read the parity corpus")
        .map(|entry| entry.expect("a directory entry").path())
        .filter(|path| path.extension().is_some_and(|ext| ext == "bat"))
        .collect();
    files.sort();
    assert!(!files.is_empty(), "the parity corpus is empty: {dir:?}");
    files
}

fn convert_fixture(path: &Path, assets: &mut InMemoryAssets) -> ZapretStrategySpec {
    let source = std::fs::read_to_string(path).expect("read the fixture");
    let source_file = path
        .file_name()
        .expect("a file name")
        .to_string_lossy()
        .into_owned();
    let options = ConvertOptions::new(&source_file, FLOWSEAL_TAG);
    convert(&source, &options, assets)
        .expect("convert the fixture")
        .spec
}

/// Compile for `nfqws`. `winws` is the same argument language plus the `--wf-*` window flags, so the
/// invariant is checked on one target rather than duplicated.
fn argv_of(spec: &ZapretStrategySpec) -> Vec<String> {
    match compile(spec, CompileTarget::NfqwsArgv) {
        Ok(CompiledZapretConfig::Argv(compiled)) => compiled
            .argv
            .iter()
            .map(|arg| arg.to_string_lossy().into_owned())
            .collect(),
        Ok(other) => panic!("expected an argv, got {other:?}"),
        Err(error) => panic!("compiling {spec:?} failed: {error}"),
    }
}

/// Split an argv into per-profile chunks on the `--new` boundary.
///
/// `--new` is the engine's own profile separator, so this reads the argv the way `nfqws` does rather
/// than trusting a count of our own flags.
fn profiles_of(argv: &[String]) -> Vec<Vec<&str>> {
    let mut profiles = vec![Vec::new()];
    for arg in argv {
        if arg == "--new" {
            profiles.push(Vec::new());
        } else {
            profiles
                .last_mut()
                .expect("a current profile")
                .push(arg.as_str());
        }
    }
    profiles
}

/// `true` when the engine has a `--dpi-desync` mode by this op's name.
///
/// Written out on purpose: this is the oracle, and deriving it from `desync_mode` would make the test
/// agree with whatever that function happens to do.
fn mode_carrying(technique: &Technique) -> bool {
    matches!(
        technique,
        Technique::Fake { .. }
            | Technique::FakeKnown { .. }
            | Technique::Rst { .. }
            | Technique::SynData { .. }
            | Technique::FakedSplit { .. }
            | Technique::FakedDisorder { .. }
            | Technique::HostFakeSplit { .. }
            | Technique::Multisplit { .. }
            | Technique::Multidisorder { .. }
            | Technique::Tamper
            | Technique::Udplen
            | Technique::IpFrag1
            | Technique::IpFrag2
            | Technique::HopByHop
            | Technique::DestOpt
    )
    // `Block` and `TlsRec` are fatal for this target and never reach an argv; `WsSize` and `IpId` are
    // their own flags; `Unknown` is the escape hatch, whose mode is emitted by the passthrough path.
}

#[test]
fn every_profile_that_has_a_mode_carrying_op_emits_its_mode() {
    let mut assets = assets();
    let mut checked = 0_usize;

    for path in corpus() {
        let stem = path
            .file_stem()
            .expect("a stem")
            .to_string_lossy()
            .into_owned();
        let spec = convert_fixture(&path, &mut assets);
        let argv = argv_of(&spec);
        let profiles = profiles_of(&argv);

        assert_eq!(
            profiles.len(),
            spec.profiles.len(),
            "{stem}: {} profiles in the spec, {} in the argv: {argv:?}",
            spec.profiles.len(),
            profiles.len()
        );

        for (index, (profile, chunk)) in spec.profiles.iter().zip(&profiles).enumerate() {
            let expects = profile.ops.iter().any(mode_carrying);
            let emitted = chunk
                .iter()
                .any(|arg| arg.starts_with("--dpi-desync=") && arg.len() > "--dpi-desync=".len());
            assert_eq!(
                emitted, expects,
                "{stem} profile {index} ({}): mode-carrying op present = {expects}, \
                 `--dpi-desync=` in argv = {emitted}\n  chunk: {chunk:?}",
                profile.name
            );
        }
        checked += 1;
    }

    assert_eq!(checked, 21, "the parity corpus changed size");
}

#[test]
fn the_compiled_argv_of_every_strategy_is_non_empty_and_starts_with_a_filter() {
    // A weaker sanity net than the one above, and cheap: it catches an argv that came out empty or
    // lost its leading filter, which would otherwise show up only as "the strategy does nothing".
    let mut assets = assets();
    for path in corpus() {
        let stem = path
            .file_stem()
            .expect("a stem")
            .to_string_lossy()
            .into_owned();
        let spec = convert_fixture(&path, &mut assets);
        let argv = argv_of(&spec);
        assert!(!argv.is_empty(), "{stem} compiled to nothing");
        assert!(
            argv[0].starts_with("--filter-"),
            "{stem} starts with {} rather than a filter: {argv:?}",
            argv[0]
        );
    }
}

#[test]
fn dumping_is_opt_in_and_names_one_fixture() {
    // The spike needs the exact command line. Printing every argv on every run would bury the test
    // output, so the dump is behind an environment variable naming the fixture.
    let Ok(stem) = std::env::var("NEKOTUI_DUMP_ARGV") else {
        return;
    };
    let path = fixture_root()
        .join("bat-parity")
        .join(format!("{stem}.bat"));
    let mut assets = assets();
    let spec = convert_fixture(&path, &mut assets);
    let argv = argv_of(&spec);

    println!("=== ARGV {stem}: {} tokens ===", argv.len());
    for token in &argv {
        println!("{token}");
    }
    println!("=== END {stem} ===");
}
