// Tests extracted from `crates/neko-runtime/src/zapret/engines/nfqws.rs` (lines 493-716) without changes.
// `use super::...` in this file still names the same parent module as before.

use super::*;
use crate::zapret::{CompileTarget, CompiledArgv, IncompatibleField};

fn argv_config(target: CompileTarget, argv: &[&str]) -> CompiledZapretConfig {
    argv_config_with(target, argv, neko_domain::WindowSpec::default(), Vec::new())
}

fn argv_config_with(
    target: CompileTarget,
    argv: &[&str],
    window: neko_domain::WindowSpec,
    assets: Vec<neko_domain::AssetRef>,
) -> CompiledZapretConfig {
    CompiledZapretConfig::Argv(CompiledArgv {
        target,
        argv: argv.iter().map(OsString::from).collect(),
        window,
        assets,
        dropped: Vec::new(),
    })
}

/// An `AssetRef` for `bytes` under `name`, as the importer would produce it.
fn asset(name: &str, bytes: &[u8]) -> neko_domain::AssetRef {
    use sha2::{Digest, Sha256};
    neko_domain::AssetRef {
        sha256: Sha256::digest(bytes).into(),
        name: name.to_owned(),
        size: u64::try_from(bytes.len()).expect("fits"),
    }
}

fn temp_dir(label: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("nekotui-nfqws-{label}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("temp dir");
    dir
}

/// An engine whose binary is not the engine, so any test that reaches the spawn step fails
/// loudly instead of starting something. Tests that must not reach it stop earlier by design.
fn engine(dir: &std::path::Path) -> NfqwsEngine {
    NfqwsEngine::new(
        "/usr/bin/false",
        dir,
        dir.join("run"),
        dir.join("assets"),
        DEFAULT_QUEUE,
    )
}

#[test]
fn the_queue_number_is_added_and_the_strategy_argv_follows_it() {
    // `nfqws` defaults `params.qnum` to -1 on Linux, so an argv without this flag cannot bind a
    // queue. The flag must also come first, before the first profile.
    let config = argv_config(CompileTarget::NfqwsArgv, &["--filter-tcp=443", "--new"]);
    let full = NfqwsEngine::command_line(&config, 200).expect("a command line");
    let rendered: Vec<String> = full
        .iter()
        .map(|arg| arg.to_string_lossy().into_owned())
        .collect();
    assert_eq!(
        rendered,
        vec!["--qnum=200", "--filter-tcp=443", "--new"],
        "the queue flag is prepended and the strategy argv is untouched"
    );
}

#[test]
fn the_queue_number_is_the_one_the_engine_was_constructed_with() {
    let config = argv_config(CompileTarget::NfqwsArgv, &[]);
    let full = NfqwsEngine::command_line(&config, 4321).expect("a command line");
    assert_eq!(full[0].to_string_lossy(), "--qnum=4321");
    assert_eq!(full.len(), 1, "nothing is invented beyond the queue flag");
}

#[test]
fn a_configuration_for_another_engine_is_refused() {
    // A winws argv or a zapretd document reaching the Linux engine is a wiring bug, and running
    // either through `nfqws` would be nonsense rather than a harmless no-op.
    //
    // Asserted through the engine's own entry point rather than through the shared helper that
    // implements the check: the claim is about what *this* engine refuses, and a future change
    // that stopped calling the helper would leave a test of the helper passing.
    for config in [
        argv_config(CompileTarget::WinwsArgv, &["--wf-tcp=443"]),
        CompiledZapretConfig::Toml(crate::zapret::CompiledToml {
            toml: String::new(),
            assets: Vec::new(),
            dropped: Vec::new(),
        }),
    ] {
        let error = NfqwsEngine::command_line(&config, DEFAULT_QUEUE).expect_err("wrong engine");
        assert_eq!(error.code, ErrorCode::InvalidArgument);
        assert!(error.message.contains("nfqws argv"), "{error:?}");
    }
}

#[test]
fn a_lossy_configuration_is_still_runnable() {
    // The caller already decided to accept the drops at §9.3 step 4. Refusing here would make
    // the 10 of 21 parity strategies that need them permanently unrunnable.
    let config = CompiledZapretConfig::Argv(CompiledArgv {
        target: CompileTarget::NfqwsArgv,
        argv: vec![OsString::from("--filter-tcp=443")],
        window: neko_domain::WindowSpec::default(),
        assets: Vec::new(),
        dropped: vec![IncompatibleField {
            profile: "probe / profile 0 (p1)".to_owned(),
            op: "0 (tamper)".to_owned(),
            reason: "no argv spelling".to_owned(),
        }],
    });
    let full = NfqwsEngine::command_line(&config, 200).expect("a command line");
    assert_eq!(full.len(), 2);
}

#[test]
fn the_engine_reports_its_queue_and_has_no_pid_before_it_starts() {
    let dir = temp_dir("accessors");
    let engine = engine(&dir);
    assert_eq!(engine.queue(), DEFAULT_QUEUE);
    assert_eq!(engine.pid(), None);
    assert!(engine.output_tail().is_empty());
    assert!(engine.capture.is_none(), "nothing was installed");
    assert!(engine.degraded.is_none(), "nothing was reported");
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn a_missing_asset_is_refused_before_any_privileged_step() {
    // Staging runs before the capture rule is installed and before the process is launched, so a
    // strategy whose files are not in the catalog fails as an asset problem. The distinction
    // matters to the user: "this strategy's hostlist is missing from the catalog" is actionable,
    // "the engine could not be elevated" is not.
    let dir = temp_dir("staging-first");
    let mut engine = engine(&dir);
    let config = argv_config_with(
        CompileTarget::NfqwsArgv,
        &["--hostlist=list-general.txt"],
        neko_domain::WindowSpec::default(),
        vec![asset("list-general.txt", b"1.2.3.4\n")],
    );
    let error = engine.start(config).await.expect_err("must refuse");
    assert_eq!(error.code, ErrorCode::ZapretAssetMissing);
    assert!(error.message.contains("list-general.txt"), "{error:?}");
    assert_eq!(engine.pid(), None, "nothing was spawned");
    assert!(engine.capture.is_none(), "no rule was installed");
    assert_eq!(engine.health().await, ZapretEngineHealth::Stopped);
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn the_engine_kind_is_checked_before_anything_is_staged() {
    // A configuration built for the Windows engine names assets this host has no reason to
    // write, so the refusal has to come first — otherwise a wiring bug would leave files in the
    // run directory and only then report itself.
    let dir = temp_dir("kind-first");
    let mut engine = engine(&dir);
    let config = argv_config_with(
        CompileTarget::WinwsArgv,
        &["--wf-tcp=443"],
        neko_domain::WindowSpec::default(),
        vec![asset("list-general.txt", b"1.2.3.4\n")],
    );
    let error = engine.start(config).await.expect_err("must refuse");
    assert_eq!(error.code, ErrorCode::InvalidArgument);
    assert!(error.message.contains("nfqws argv"), "{error:?}");
    assert!(!dir.join("run").exists(), "nothing was staged");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn the_degraded_reason_says_what_is_missing_and_what_it_costs() {
    // The engine really does start in this case, so the reason has to read as a consequence
    // rather than as a validation failure: the fix is to author a window, not to fix a bug.
    let reason = no_capture_window();
    assert!(reason.contains("capture window"), "{reason}");
    assert!(reason.contains("nothing feeds"), "{reason}");
}

#[tokio::test]
async fn stopping_an_engine_that_never_started_succeeds() {
    // The rule is removed on every stop, including the stops that had nothing to kill, because
    // `health` can reap a dead child without going through this function. That makes "nothing to
    // remove" the normal case here, and it must stay a success: a `Disable` after a crash is not
    // an error.
    let dir = temp_dir("stop-idle");
    let mut engine = engine(&dir);
    engine.stop().await.expect("nothing to release");
    assert_eq!(engine.health().await, ZapretEngineHealth::Stopped);
    assert!(engine.capture.is_none());
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn staging_creates_the_run_directory_the_engine_is_launched_in() {
    // `nfqws` resolves the asset names in its argv against its working directory and never reads
    // `EXEDIR`, so the run directory has to exist before the process does. It is created by the
    // staging step, which is why a strategy with no assets still gets one.
    let dir = temp_dir("run-dir");
    let run = dir.join("run");
    assert!(!run.exists());
    crate::zapret::assets::materialise(&[], &dir.join("assets"), &run).expect("stage nothing");
    assert!(
        run.is_dir(),
        "the engine has a working directory to be launched in"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn the_summary_reports_when_there_was_no_output() {
    assert_eq!(summarise(&[]), "the engine produced no output");
    assert_eq!(
        summarise(&["bad port filter".to_owned(), "exit 1".to_owned()]),
        "bad port filter | exit 1"
    );
}
