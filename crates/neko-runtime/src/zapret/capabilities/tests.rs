// Tests extracted from `crates/neko-runtime/src/zapret/capabilities.rs` (lines 482-1100) without changes.
// `use super::...` in this file still names the same parent module as before.

use super::*;
use std::ffi::OsString;
use std::future::Future;
use std::sync::Mutex;

/// The engine this test host runs; every test that touches the disk needs it.
fn host() -> RawEngineKind {
    host_kind().expect("the test host is one of the three supported platforms")
}

/// A kind that is *not* native here, for the wrong-platform branch.
fn foreign() -> RawEngineKind {
    ALL_KINDS
        .into_iter()
        .find(|kind| *kind != host())
        .expect("at least two kinds exist")
}

/// The banner shapes the host engine can print, each paired with the version it must yield.
///
/// The probe is per-engine — `nfqws`/`winws` print `<origin> version <value>` while `zapretd`
/// prints `zapretd <version> (...)` — so the fixtures travel with the host. Hardcoding one shape
/// would make the suite pass on Linux and fail on macOS for an unrelated reason.
///
/// Every probe that runs a stand-in engine is `#[cfg(unix)]` (it needs a shell script that can
/// be marked executable), and these two are the fixtures those probes read, so they are gated
/// with them rather than left as dead code on Windows.
#[cfg(unix)]
fn host_banners() -> Vec<(&'static str, &'static str)> {
    match host() {
        RawEngineKind::Nfqws | RawEngineKind::Winws => vec![
            ("github version 72.13 (abcdef1)", "72.13"),
            (
                "self-built version Sep 26 2026 12:34:56",
                "self-built version Sep 26 2026 12:34:56",
            ),
        ],
        RawEngineKind::Zapretd => vec![
            ("zapretd 0.2.0 (go1.24 darwin/arm64)", "0.2.0"),
            ("zapretd dev (go1.24 darwin/arm64)", "dev"),
        ],
    }
}

/// The host engine's release-shaped banner and the version it must yield.
#[cfg(unix)]
fn host_release_banner() -> (&'static str, &'static str) {
    host_banners()[0]
}

fn temp_root(label: &str) -> PathBuf {
    let root = std::env::temp_dir().join(format!(
        "nekotui-zapret-caps-{label}-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).expect("temp root");
    root
}

/// Write an executable stand-in for an engine whose only behaviour is the given shell body.
#[cfg(unix)]
fn fake_engine(root: &Path, kind: RawEngineKind, body: &str) -> PathBuf {
    use std::os::unix::fs::PermissionsExt;

    let dir = root.join("bin");
    std::fs::create_dir_all(&dir).expect("bin dir");
    let path = dir.join(binary_name(kind));
    std::fs::write(&path, format!("#!/bin/sh\n{body}\n")).expect("fake engine");
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).expect("chmod");
    path
}

/// Write a stand-in for the *host* engine that prints `banner` and exits successfully.
#[cfg(unix)]
fn fake_host_engine(root: &Path, banner: &str) -> PathBuf {
    fake_engine(root, host(), &format!("printf '{banner}\\n\\n'"))
}

/// Guards every test in this module that drives a tokio runtime.
///
/// tokio reaps child processes through a process-wide mechanism, so when the test harness runs
/// several `#[tokio::test]` runtimes at once and more than one of them spawns a child, a
/// child-exit notification can be delivered to the wrong runtime. The observable effect is not
/// a wrong answer but a *missing* one: `output()` never resolves and only the probe's own
/// timeout ends the wait, which makes the suite slow and intermittently red. Production has a
/// single runtime per process, so this is a property of the harness, not of the probe; running
/// one runtime at a time here removes it. Verified: 25/25 pass serially and the failures are
/// non-deterministic in both identity and count when run in parallel.
static SPAWN_LOCK: Mutex<()> = Mutex::new(());

/// Drive one probe scenario to completion on a private runtime, alone in the process.
fn probe<F: Future>(future: F) -> F::Output {
    let _guard = SPAWN_LOCK
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("a current-thread runtime")
        .block_on(future)
}

// ---------------------------------------------------------------------------------------
// Static tables
// ---------------------------------------------------------------------------------------

#[test]
fn every_kind_has_a_distinct_binary_a_distinct_override_and_a_version_command() {
    let names: Vec<&str> = ALL_KINDS.iter().copied().map(binary_name).collect();
    let envs: Vec<&str> = ALL_KINDS.iter().copied().map(env_override).collect();
    let flags: Vec<&str> = ALL_KINDS.iter().copied().map(version_flag).collect();
    assert_eq!(names, vec!["winws.exe", "nfqws", "zapretd"]);
    assert_eq!(envs, vec![ENV_WINWS, ENV_NFQWS, ENV_ZAPRETD]);
    // `zapretd` is a Go CLI with subcommands, the other two are zapret's getopt binaries.
    assert_eq!(flags, vec!["--version", "--version", "version"]);
    assert_eq!(
        names
            .iter()
            .collect::<std::collections::BTreeSet<_>>()
            .len(),
        ALL_KINDS.len()
    );
}

#[test]
fn the_host_engine_matches_this_platform() {
    let expected = if cfg!(windows) {
        RawEngineKind::Winws
    } else if cfg!(target_os = "macos") {
        RawEngineKind::Zapretd
    } else {
        RawEngineKind::Nfqws
    };
    assert_eq!(host_kind(), Some(expected));
}

// ---------------------------------------------------------------------------------------
// §9.5 — a foreign installation is reported, never adopted
// ---------------------------------------------------------------------------------------

#[test]
fn only_the_host_engines_record_carries_the_foreign_install_warning() {
    // The warning is a fact about the machine, so a naive implementation would set it on all
    // three records and a user would read "a foreign install affects nfqws, winws and zapretd".
    assert!(carries_foreign_install(host(), Some(host())));
    assert!(
        !carries_foreign_install(foreign(), Some(host())),
        "a foreign install is not a fact about the engine this host does not run"
    );
    assert!(
        !carries_foreign_install(host(), None),
        "a host with no supported engine has no engine record to warn about"
    );
}

#[test]
fn the_host_engines_record_reports_the_machines_own_answer() {
    // Asserts the *wiring*, not the machine's state: whether upstream is installed is a property
    // of whoever runs the suite, so the claim has to be "the resolver reports what §9.5's
    // predicate says" rather than a hard-coded `false` that would pass on a clean machine and
    // fail on a developer's.
    probe(async {
        let root = temp_root("foreign-install");
        let resolver = ZapretEngineResolver::new(&root, true);
        let info = resolver.resolve(host()).await.expect("not an error");
        assert_eq!(info.foreign_install_detected, foreign_install());
    });
}

#[test]
fn an_absent_engine_still_reports_a_foreign_install() {
    // The case the warning exists for is "upstream is installed *and* our engine is missing", so
    // suppressing it on the unavailable paths would silence it exactly when it matters. This
    // asserts the flag survives `absent`, independently of what the machine actually has.
    let info = ZapretEngineInfo::absent(
        RawEngineKind::Zapretd,
        PathBuf::from("/opt/zapretd"),
        "gone".to_owned(),
    )
    .with_foreign_install(true);
    assert!(!info.available);
    assert!(info.foreign_install_detected);
}

// ---------------------------------------------------------------------------------------
// The lookup order (§11.3)
// ---------------------------------------------------------------------------------------

#[test]
fn the_bundled_binary_wins_over_the_dev_override() {
    let root = temp_root("bundled-wins");
    let bundled = root.join("bin").join(binary_name(RawEngineKind::Nfqws));
    std::fs::create_dir_all(bundled.parent().expect("bin")).expect("bin dir");
    std::fs::write(&bundled, b"x").expect("bundled");
    let override_path = root.join("elsewhere");
    std::fs::write(&override_path, b"y").expect("override");

    let chosen = candidate_path(
        RawEngineKind::Nfqws,
        &root,
        false,
        Some(override_path.as_os_str()),
    )
    .expect("a candidate");
    assert_eq!(chosen, bundled);
}

#[test]
fn a_dev_override_is_used_only_when_the_bundle_is_absent() {
    let root = temp_root("dev-override");
    let override_path = root.join("elsewhere");
    std::fs::write(&override_path, b"y").expect("override");

    let chosen = candidate_path(
        RawEngineKind::Nfqws,
        &root,
        false,
        Some(override_path.as_os_str()),
    )
    .expect("the override is a candidate");
    assert_eq!(chosen, override_path);
}

#[test]
fn release_mode_ignores_the_dev_override_and_never_searches_the_path() {
    let root = temp_root("release-mode");
    let override_path = root.join("elsewhere");
    std::fs::write(&override_path, b"y").expect("override");

    let reason = candidate_path(
        RawEngineKind::Nfqws,
        &root,
        true,
        Some(override_path.as_os_str()),
    )
    .expect_err("a release build must not honour an environment override");
    assert!(reason.contains("bundled nfqws is missing"), "{reason}");
}

#[test]
fn an_empty_override_is_treated_as_absent() {
    let root = temp_root("empty-override");
    let reason = candidate_path(RawEngineKind::Nfqws, &root, false, Some(OsStr::new("")))
        .expect_err("an empty override names no binary");
    assert!(reason.contains("NEKOTUI_ZAPRET_NFQWS"), "{reason}");
    // The bundled location is spelled with the host's separators (`bin/nfqws` where the
    // engine runs, `bin\nfqws` on Windows), so it is rebuilt the way `candidate_path`
    // builds it instead of being written out with one platform's separator.
    let bundled = root.join("bin").join(binary_name(RawEngineKind::Nfqws));
    assert!(reason.contains(&bundled.display().to_string()), "{reason}");
}

// ---------------------------------------------------------------------------------------
// Unusable engines are facts, not errors (§12.4)
// ---------------------------------------------------------------------------------------

#[test]
fn an_engine_for_another_platform_is_unavailable_without_touching_the_disk() {
    probe(async {
        let root = temp_root("wrong-platform");
        let resolver = ZapretEngineResolver::new(&root, false);
        let info = resolver.resolve(foreign()).await.expect("not an error");
        assert!(!info.available);
        assert!(info.version.is_empty(), "an unprobed engine has no version");
        let reason = info.unavailable_reason.as_deref().expect("a reason");
        assert!(reason.contains(os_name(foreign())), "{reason}");
        assert!(reason.contains(os_name(host())), "{reason}");
        assert!(info.unavailable_error().is_some());
    });
}

#[test]
fn a_missing_engine_names_its_expected_path_and_how_to_get_it() {
    probe(async {
        let root = temp_root("missing");
        let resolver = ZapretEngineResolver::new(&root, false);
        let info = resolver.resolve(host()).await.expect("not an error");
        assert!(!info.available);
        assert_eq!(info.path, root.join("bin").join(binary_name(host())));
        let reason = info.unavailable_reason.expect("a reason");
        assert!(reason.contains("just zapret-dev-setup"), "{reason}");
        assert!(reason.contains(env_override(host())), "{reason}");
    });
}

#[test]
fn a_release_build_reports_the_missing_bundle_rather_than_the_override() {
    probe(async {
        let root = temp_root("release-missing");
        let resolver = ZapretEngineResolver::new(&root, true);
        let info = resolver.resolve(host()).await.expect("not an error");
        assert!(!info.available);
        let reason = info.unavailable_reason.expect("a reason");
        assert!(reason.contains("bundled"), "{reason}");
        assert!(
            !reason.contains(env_override(host())),
            "release mode must not advertise a dev override: {reason}"
        );
    });
}

#[test]
fn the_unavailable_error_is_the_contract_code_and_carries_the_reason() {
    probe(async {
        let root = temp_root("error-code");
        let resolver = ZapretEngineResolver::new(&root, false);
        let info = resolver.resolve(host()).await.expect("not an error");
        let error = info
            .unavailable_error()
            .expect("an error for an unusable engine");
        assert_eq!(error.code, ErrorCode::ZapretEngineUnavailable);
        assert!(
            !error.retryable,
            "§9.6: unavailable engines are not retryable"
        );
        assert_eq!(error.detail.as_deref(), info.unavailable_reason.as_deref());
    });
}

#[cfg(unix)]
#[test]
fn a_usable_engine_reports_no_error() {
    probe(async {
        let root = temp_root("no-error");
        let (banner, _) = host_release_banner();
        fake_host_engine(&root, banner);
        let resolver = ZapretEngineResolver::new(&root, true);
        let info = resolver.resolve(host()).await.expect("probe");
        assert!(info.available);
        assert!(info.unavailable_error().is_none());
    });
}

// ---------------------------------------------------------------------------------------
// The probe itself
// ---------------------------------------------------------------------------------------

#[cfg(unix)]
#[test]
fn a_release_banner_yields_the_engines_own_version_and_an_absolute_path() {
    probe(async {
        let root = temp_root("release-banner");
        let (banner, expected) = host_release_banner();
        fake_host_engine(&root, banner);
        let resolver = ZapretEngineResolver::new(&root, true);
        let info = resolver.resolve(host()).await.expect("probe");
        assert!(info.available);
        assert_eq!(info.version, expected);
        assert!(info.path.is_absolute());
        assert!(info.path.ends_with(binary_name(host())));
        assert!(info.unavailable_reason.is_none());
    });
}

/// Only `nfqws`/`winws` can be built without a version stamp, so this shape exists on the two
/// platforms that compile zapret from source. The pure `parse_version` test below covers it
/// everywhere regardless.
#[cfg(all(unix, any(target_os = "linux", windows)))]
#[test]
fn a_source_build_keeps_its_build_stamp_instead_of_a_number() {
    probe(async {
        let root = temp_root("self-built");
        let (banner, expected) = host_banners()[1];
        fake_host_engine(&root, banner);
        let resolver = ZapretEngineResolver::new(&root, true);
        let info = resolver.resolve(host()).await.expect("probe");
        assert!(info.available);
        // Z3 builds `nfqws` from source, so this is the expected local shape. It must stay
        // identifiable as a build stamp: a floor check that read "Sep" as a version would be
        // wrong.
        assert_eq!(info.version, expected);
        assert!(info.version.contains("self-built"), "{}", info.version);
        assert!(info.version.contains("Sep 26 2026"), "{}", info.version);
        assert!(!is_numeric_version(&info.version));
    });
}

#[cfg(unix)]
#[test]
fn the_banner_may_arrive_on_stderr() {
    probe(async {
        let root = temp_root("stderr-banner");
        let (banner, expected) = host_release_banner();
        fake_engine(&root, host(), &format!("printf '{banner}\\n\\n' >&2"));
        let resolver = ZapretEngineResolver::new(&root, true);
        let info = resolver.resolve(host()).await.expect("probe");
        assert_eq!(info.version, expected);
    });
}

#[cfg(unix)]
#[test]
fn a_binary_that_fails_its_version_command_is_an_error() {
    probe(async {
        let root = temp_root("nonzero");
        fake_engine(&root, host(), "exit 3");
        let resolver = ZapretEngineResolver::new(&root, true);
        let error = resolver
            .resolve(host())
            .await
            .expect_err("a broken engine is an error, not a silent absence");
        assert_eq!(error.code, ErrorCode::ZapretEngineUnavailable);
        assert!(
            error
                .detail
                .as_deref()
                .unwrap_or_default()
                .contains("exited"),
            "{error:?}"
        );
    });
}

#[cfg(unix)]
#[test]
fn a_binary_that_answers_nothing_is_an_error() {
    probe(async {
        let root = temp_root("garbage");
        fake_engine(&root, host(), "printf 'this is not an engine banner\\n'");
        let resolver = ZapretEngineResolver::new(&root, true);
        let error = resolver
            .resolve(host())
            .await
            .expect_err("unparseable banner");
        assert_eq!(error.code, ErrorCode::ZapretEngineUnavailable);
        assert!(
            error
                .detail
                .as_deref()
                .unwrap_or_default()
                .contains("cannot parse the version banner"),
            "{error:?}"
        );
    });
}

#[cfg(unix)]
#[test]
fn an_engine_that_never_answers_is_bounded_by_the_probe_timeout() {
    probe(async {
        let root = temp_root("hang");
        // `exec` so the timeout kills the sleeper itself rather than orphaning it.
        fake_engine(&root, host(), "exec sleep 30");
        let resolver = ZapretEngineResolver::new(&root, true);
        let started = std::time::Instant::now();
        let error = resolver
            .resolve(host())
            .await
            .expect_err("a hang is an error");
        assert_eq!(error.code, ErrorCode::ZapretEngineUnavailable);
        assert!(
            started.elapsed() < Duration::from_secs(10),
            "the probe must be bounded, took {:?}",
            started.elapsed()
        );
        assert!(
            error
                .detail
                .as_deref()
                .unwrap_or_default()
                .contains("did not answer"),
            "{error:?}"
        );
    });
}

#[test]
fn a_path_that_is_not_a_regular_file_is_an_error() {
    probe(async {
        let root = temp_root("directory");
        std::fs::create_dir_all(root.join("bin").join(binary_name(host()))).expect("a directory");
        let resolver = ZapretEngineResolver::new(&root, true);
        let error = resolver
            .resolve(host())
            .await
            .expect_err("a directory is not an engine");
        assert_eq!(error.code, ErrorCode::ZapretEngineUnavailable);
        assert!(error.message.contains("not a regular file"), "{error:?}");
    });
}

// ---------------------------------------------------------------------------------------
// probe_all (§5.1)
// ---------------------------------------------------------------------------------------

#[test]
fn probe_all_reports_every_engine_in_a_stable_order() {
    probe(async {
        let root = temp_root("probe-all");
        let resolver = ZapretEngineResolver::new(&root, true);
        let probes = resolver.probe_all().await;
        let kinds: Vec<RawEngineKind> = probes.iter().map(|info| info.kind).collect();
        assert_eq!(kinds, ALL_KINDS.to_vec());
        for info in &probes {
            assert!(
                !info.available,
                "{:?} cannot exist in an empty root",
                info.kind
            );
            assert!(info.unavailable_reason.is_some());
        }
    });
}

#[cfg(unix)]
#[test]
fn probe_all_still_lists_a_broken_engine_instead_of_failing() {
    probe(async {
        let root = temp_root("probe-all-broken");
        fake_engine(&root, host(), "exit 1");
        let resolver = ZapretEngineResolver::new(&root, true);
        let probes = resolver.probe_all().await;
        assert_eq!(probes.len(), ALL_KINDS.len());
        let broken = probes
            .iter()
            .find(|info| info.kind == host())
            .expect("the host engine is listed");
        // `probe_all` must not propagate: one broken binary cannot hide the other two engines.
        assert!(!broken.available);
        assert!(
            broken
                .unavailable_reason
                .as_deref()
                .unwrap_or_default()
                .contains("cannot read the"),
            "{broken:?}"
        );
    });
}

// ---------------------------------------------------------------------------------------
// Version parsing
// ---------------------------------------------------------------------------------------

#[test]
fn the_two_nfqws_banner_shapes_are_told_apart() {
    assert_eq!(
        parse_version(RawEngineKind::Nfqws, "github version 72.13 (abcdef1)\n\n").as_deref(),
        Some("72.13")
    );
    assert_eq!(
        parse_version(RawEngineKind::Nfqws, "github version 72 (abcdef1)\n").as_deref(),
        Some("72")
    );
    assert_eq!(
        parse_version(
            RawEngineKind::Nfqws,
            "self-built version Sep 26 2026 12:34:56\n\n"
        )
        .as_deref(),
        Some("self-built version Sep 26 2026 12:34:56")
    );
}

#[test]
fn a_zapretd_banner_yields_the_build_version() {
    assert_eq!(
        parse_version(
            RawEngineKind::Zapretd,
            "zapretd 0.2.0 (go1.24 darwin/arm64)\n"
        )
        .as_deref(),
        Some("0.2.0")
    );
    // Upstream's unstamped default; it is not a number and must not be treated as one.
    assert_eq!(
        parse_version(
            RawEngineKind::Zapretd,
            "zapretd dev (go1.24 darwin/arm64)\n"
        )
        .as_deref(),
        Some("dev")
    );
}

#[test]
fn a_banner_that_is_not_a_banner_is_rejected() {
    assert!(parse_version(RawEngineKind::Nfqws, "").is_none());
    assert!(parse_version(RawEngineKind::Nfqws, "\n\n").is_none());
    assert!(parse_version(RawEngineKind::Nfqws, "Usage: nfqws [options]\n").is_none());
    assert!(parse_version(RawEngineKind::Zapretd, "zaprctl 0.2.0\n").is_none());
    assert!(parse_version(RawEngineKind::Zapretd, "").is_none());
}

#[test]
fn the_numeric_version_test_accepts_digits_and_rejects_words() {
    for good in ["72", "72.13", "0.2.0", "1.13.21"] {
        assert!(is_numeric_version(good), "{good} should be numeric");
    }
    for bad in ["", "dev", "Sep", "version", "-1", "v72", "72.13-beta"] {
        assert!(!is_numeric_version(bad), "{bad} should not be numeric");
    }
}

#[test]
fn an_absent_engine_carries_no_version_and_a_reason() {
    let info = ZapretEngineInfo::absent(
        RawEngineKind::Nfqws,
        PathBuf::from("/opt/nfqws"),
        "gone".to_owned(),
    );
    assert!(!info.available);
    assert!(info.version.is_empty());
    assert_eq!(info.unavailable_reason.as_deref(), Some("gone"));
    assert_eq!(info.path, PathBuf::from("/opt/nfqws"));
    assert!(!info.foreign_install_detected);
}

#[test]
fn the_constructor_is_the_only_place_the_two_fields_come_from() {
    let resolver = ZapretEngineResolver::new(OsString::from("/opt/nekotui"), true);
    assert_eq!(resolver.install_root, PathBuf::from("/opt/nekotui"));
    assert!(resolver.release_mode);
}
