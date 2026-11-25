// Tests extracted from `crates/neko-runtime/src/zapret/supervisor.rs` (lines 402-828) without changes.
// `use super::...` in this file still names the same parent module as before.

use super::*;
use neko_domain::ErrorCode;

#[test]
fn failed_and_running_are_distinguishable() {
    // The distinction is the whole point of the type: an observer that collapsed these two
    // would report a dead engine as healthy.
    let failed = ZapretEngineHealth::Failed {
        error: PublicError::new(ErrorCode::ExternalProcessFailed, "gone"),
    };
    assert_ne!(failed, ZapretEngineHealth::Running);
    assert_ne!(failed, ZapretEngineHealth::Stopped);
    assert_ne!(
        ZapretEngineHealth::Degraded {
            reason: "no capture rule".to_owned()
        },
        ZapretEngineHealth::Running
    );
}

#[test]
fn health_carries_the_reason_it_degraded_for() {
    let health = ZapretEngineHealth::Degraded {
        reason: "the capture rule is absent".to_owned(),
    };
    match health {
        ZapretEngineHealth::Degraded { reason } => {
            assert!(reason.contains("capture rule"), "{reason}");
        }
        other => panic!("expected Degraded, got {other:?}"),
    }
}

// -----------------------------------------------------------------------------------------
// The slot's state machine, driven by a scripted engine so it runs on any host.
// -----------------------------------------------------------------------------------------

/// An engine that records what was asked of it and fails on the starts a test names.
///
/// `fail_starts[n]` is whether the *n*-th `start` call fails (1-based); a missing entry means
/// success. Scripting by call number rather than by configuration is what makes the rollback path
/// reachable: the same configuration must succeed the first time and fail the second.
#[derive(Debug, Default)]
struct ScriptedEngine {
    fail_starts: Vec<bool>,
    starts: usize,
    stops: usize,
    alive: bool,
    pid: Option<u32>,
    privileged: bool,
}

impl ScriptedEngine {
    fn failing_on(starts: &[bool]) -> Self {
        Self {
            fail_starts: starts.to_vec(),
            ..Self::default()
        }
    }

    fn should_fail(&self) -> bool {
        self.fail_starts
            .get(self.starts.saturating_sub(1))
            .copied()
            .unwrap_or(false)
    }
}

// As in `host.rs`: the trait declares `async fn` but this scripted engine has no await points,
// which is the whole point of scripting it — the state machine is exercised without a process.
#[allow(clippy::unused_async_trait_impl)]
impl ZapretEngineSupervisor for ScriptedEngine {
    async fn start(&mut self, _config: CompiledZapretConfig) -> Result<(), PublicError> {
        self.starts = self.starts.saturating_add(1);
        if self.should_fail() {
            // A failed start leaves nothing running, exactly as `nfqws` does when it exits during
            // its readiness window.
            self.alive = false;
            self.pid = None;
            return Err(PublicError::new(
                ErrorCode::ExternalProcessFailed,
                format!("scripted start #{} failed", self.starts),
            ));
        }
        self.alive = true;
        self.pid = Some(4242);
        Ok(())
    }

    async fn stop(&mut self) -> Result<(), PublicError> {
        self.stops = self.stops.saturating_add(1);
        self.alive = false;
        self.pid = None;
        Ok(())
    }

    async fn health(&mut self) -> ZapretEngineHealth {
        if self.alive {
            ZapretEngineHealth::Running
        } else {
            ZapretEngineHealth::Stopped
        }
    }

    fn pid(&self) -> Option<u32> {
        self.pid
    }

    fn privileged(&self) -> bool {
        self.privileged
    }
}

fn config(argv: &[&str]) -> CompiledZapretConfig {
    CompiledZapretConfig::Argv(crate::zapret::CompiledArgv {
        target: CompileTarget::NfqwsArgv,
        argv: argv.iter().map(std::ffi::OsString::from).collect(),
        window: neko_domain::WindowSpec::default(),
        assets: Vec::new(),
        dropped: Vec::new(),
    })
}

fn slot(engine: ScriptedEngine) -> ZapretEngineSlot<ScriptedEngine> {
    ZapretEngineSlot::new(engine, RawEngineKind::Nfqws)
}

#[tokio::test]
async fn a_first_start_records_the_strategy_only_after_the_engine_confirms() {
    let mut slot = slot(ScriptedEngine::default());
    let strategy = ZapretStrategyId::new();

    slot.start(strategy, 7, config(&["--filter-tcp=443"]))
        .await
        .expect("the scripted engine starts");

    assert!(slot.is_running());
    let snapshot = slot.snapshot(&ZapretEngineHealth::Running, 1_700_000_000_000);
    assert_eq!(snapshot.active_strategy_id, Some(strategy));
    assert_eq!(snapshot.generation, 7);
    assert_eq!(snapshot.status, ZapretEngineStatus::Running);
    assert_eq!(snapshot.engine, Some(RawEngineKind::Nfqws));
    assert_eq!(snapshot.pid, Some(4242));
    assert_eq!(snapshot.last_error, None);
}

#[tokio::test]
async fn a_failed_first_start_leaves_no_active_strategy() {
    // §9.3 step 7 is "apply, then persist on success": a start that failed must not leave a
    // snapshot claiming a strategy is active.
    let mut slot = slot(ScriptedEngine::failing_on(&[true]));

    let error = slot
        .start(ZapretStrategyId::new(), 1, config(&["--filter-tcp=443"]))
        .await
        .expect_err("the scripted engine fails");

    assert_eq!(error.code, ErrorCode::ExternalProcessFailed);
    assert!(!slot.is_running());
    let snapshot = slot.snapshot(&ZapretEngineHealth::Stopped, 0);
    assert_eq!(snapshot.active_strategy_id, None);
    assert_eq!(snapshot.generation, 0, "a failed apply is not a generation");
    assert_eq!(snapshot.status, ZapretEngineStatus::Idle);
}

#[tokio::test]
async fn an_identical_configuration_is_not_restarted() {
    // Restarting would drop the capture window and `nfqws` would refuse the second bind anyway.
    let mut slot = slot(ScriptedEngine::default());
    let first = ZapretStrategyId::new();
    let second = ZapretStrategyId::new();
    slot.start(first, 1, config(&["--filter-tcp=443"]))
        .await
        .expect("first start");
    slot.start(second, 2, config(&["--filter-tcp=443"]))
        .await
        .expect("second start");

    assert_eq!(slot.engine.starts, 1, "the engine was started once");
    assert_eq!(slot.engine.stops, 0);
    let snapshot = slot.snapshot(&ZapretEngineHealth::Running, 0);
    assert_eq!(snapshot.active_strategy_id, Some(second));
    assert_eq!(snapshot.generation, 2);
}

#[tokio::test]
async fn a_different_configuration_replaces_the_running_engine() {
    let mut slot = slot(ScriptedEngine::default());
    slot.start(ZapretStrategyId::new(), 1, config(&["--filter-tcp=443"]))
        .await
        .expect("first start");
    slot.start(ZapretStrategyId::new(), 2, config(&["--filter-tcp=80"]))
        .await
        .expect("replacement start");

    assert_eq!(slot.engine.starts, 2);
    assert_eq!(slot.engine.stops, 1, "the old engine was stopped first");
    assert!(slot.is_running());
}

#[tokio::test]
async fn a_failed_replacement_restores_the_previous_configuration() {
    // `fail_starts` = [ok, fail, ok]: the first start works, the replacement fails, the rollback
    // start works. Without the rollback the user would be left with no engine at all.
    let mut slot = slot(ScriptedEngine::failing_on(&[false, true, false]));
    let original = ZapretStrategyId::new();
    slot.start(original, 1, config(&["--filter-tcp=443"]))
        .await
        .expect("first start");

    let error = slot
        .start(ZapretStrategyId::new(), 2, config(&["--filter-tcp=80"]))
        .await
        .expect_err("the replacement fails");

    assert_eq!(
        slot.engine.starts, 3,
        "the previous configuration was retried"
    );
    assert!(
        slot.is_running(),
        "the machine is not left without an engine"
    );
    assert!(
        error
            .detail
            .as_ref()
            .is_some_and(|d| d.contains("restored")),
        "{error:?}"
    );
    let snapshot = slot.snapshot(&ZapretEngineHealth::Running, 0);
    assert_eq!(
        snapshot.active_strategy_id,
        Some(original),
        "the snapshot must not claim the failed strategy is active"
    );
    assert_eq!(snapshot.generation, 1);
}

#[tokio::test]
async fn a_failed_replacement_that_cannot_roll_back_says_so() {
    let mut slot = slot(ScriptedEngine::failing_on(&[false, true, true]));
    slot.start(ZapretStrategyId::new(), 1, config(&["--filter-tcp=443"]))
        .await
        .expect("first start");

    let error = slot
        .start(ZapretStrategyId::new(), 2, config(&["--filter-tcp=80"]))
        .await
        .expect_err("both the replacement and the rollback fail");

    assert_eq!(error.code, ErrorCode::ExternalProcessFailed);
    assert!(error.message.contains("could not be restored"), "{error:?}");
    assert!(!slot.is_running());
    // Nothing is running, so the snapshot must not name a strategy.
    assert_eq!(
        slot.snapshot(&ZapretEngineHealth::Stopped, 0)
            .active_strategy_id,
        None
    );
}

#[tokio::test]
async fn stopping_clears_the_active_strategy_but_not_the_generation() {
    let mut slot = slot(ScriptedEngine::default());
    slot.start(ZapretStrategyId::new(), 9, config(&["--filter-tcp=443"]))
        .await
        .expect("start");

    slot.stop().await.expect("stop");

    let snapshot = slot.snapshot(&ZapretEngineHealth::Stopped, 0);
    assert_eq!(snapshot.active_strategy_id, None);
    assert_eq!(snapshot.status, ZapretEngineStatus::Idle);
    assert_eq!(
        slot.generation(),
        9,
        "a stop is not an apply, and a generation that went backwards would look stale"
    );
}

#[tokio::test]
async fn a_degraded_engine_still_reports_its_reason() {
    // `ZapretEngineStatus` has no `Degraded`, so the reason travels in `last_error`. Losing it
    // would be the silent degradation §25 rule 5 forbids.
    let slot = slot(ScriptedEngine::default());
    let snapshot = slot.snapshot(
        &ZapretEngineHealth::Degraded {
            reason: "the capture rule is absent".to_owned(),
        },
        0,
    );
    assert_eq!(snapshot.status, ZapretEngineStatus::Running);
    assert_eq!(
        snapshot.last_error.as_deref(),
        Some("the capture rule is absent")
    );
}

#[test]
fn a_failure_message_keeps_its_detail() {
    let slot = slot(ScriptedEngine::default());
    let snapshot = slot.snapshot(
        &ZapretEngineHealth::Failed {
            error: PublicError::new(ErrorCode::ExternalProcessFailed, "engine exited")
                .detail("bad port filter"),
        },
        0,
    );
    assert_eq!(snapshot.status, ZapretEngineStatus::Failed);
    assert_eq!(
        snapshot.last_error.as_deref(),
        Some("engine exited (bad port filter)")
    );
}

#[tokio::test]
async fn the_journal_record_names_the_zapret_slot_and_the_privilege_boundary() {
    let engine = ScriptedEngine {
        privileged: true,
        ..ScriptedEngine::default()
    };
    let mut slot = slot(engine);
    let instance = InstanceId::new();
    slot.start(ZapretStrategyId::new(), 3, config(&["--filter-tcp=443"]))
        .await
        .expect("start");

    let record = slot
        .journal_record(instance)
        .expect("a running engine is journalled");

    assert_eq!(record.slot, RuntimeSlot::Zapret);
    assert_eq!(record.pid, Some(4242));
    assert_eq!(record.generation, 3);
    assert!(
        record.privileged,
        "recovery would otherwise use an unelevated kill"
    );
    assert_eq!(record.owner_instance_id, instance.to_string());
    assert!(!record.plan_hash.is_empty());
    // Recovery calls `remove_file` on this path; a directory here would turn a clean recovery
    // into a hard error, and an argv engine has no configuration file to remove in the first
    // place.
    assert_eq!(record.config_path, None);
}

#[tokio::test]
async fn nothing_running_means_nothing_to_journal() {
    let slot = slot(ScriptedEngine::default());
    assert!(slot.journal_record(InstanceId::new()).is_none());
}

#[test]
fn the_plan_hash_separates_configurations_that_a_join_would_merge() {
    // `["a", "b c"]` and `["a b", "c"]` are the same string once a separator is gone; the digest
    // must not be, or the journal would confuse two different strategies.
    assert_ne!(
        config_hash(&config(&["a", "b c"])),
        config_hash(&config(&["a b", "c"]))
    );
    assert_ne!(
        config_hash(&config(&["--filter-tcp=443"])),
        config_hash(&config(&["--filter-tcp=80"]))
    );
    assert_eq!(
        config_hash(&config(&["--filter-tcp=443"])),
        config_hash(&config(&["--filter-tcp=443"])),
        "the digest is stable"
    );
    // The same flags compiled for two engines are two different plans.
    assert_ne!(
        config_hash(&config(&["--filter-tcp=443"])),
        config_hash(&CompiledZapretConfig::Argv(crate::zapret::CompiledArgv {
            target: CompileTarget::WinwsArgv,
            argv: vec![std::ffi::OsString::from("--filter-tcp=443")],
            window: neko_domain::WindowSpec::default(),
            assets: Vec::new(),
            dropped: Vec::new(),
        }))
    );
}

/// The real host engine — not a scripted one — satisfies the part of the contract an idle slot
/// depends on.
///
/// Every other test in this module drives a `ScriptedEngine`, which proves the state machine but
/// not that the type the coordinator actually names fits it. This one builds the real engine for
/// this platform and asks the two questions the coordinator asks before anything is started. It
/// touches no disk on either arm: `nfqws` is constructed around a path, and `zapretd` resolves
/// §12.3's compile-time constants. The refusal of a platform whose engine is a later step is
/// `host.rs`'s own test.
// Linux-only since ADR-0044: on macOS `HostEngine` is the refusing placeholder (uninhabited),
// so building one here would panic rather than exercise the slot.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn the_real_host_engine_reports_an_idle_slot_before_anything_is_started() {
    use crate::zapret::{HostEngine, ZapretEngineInfo};
    use std::path::{Path, PathBuf};

    let (kind, binary) = (RawEngineKind::Nfqws, "nfqws");
    let info = ZapretEngineInfo {
        kind,
        path: PathBuf::from("/usr/local/libexec").join(binary),
        version: "1.0".to_owned(),
        available: true,
        unavailable_reason: None,
        foreign_install_detected: false,
    };
    let mut engine = HostEngine::new(
        &info,
        Path::new("/tmp"),
        PathBuf::from("/tmp/run"),
        PathBuf::from("/tmp/assets"),
        crate::zapret::ZapretPlacement::Service,
    )
    .expect("this platform's own engine");
    assert_eq!(
        engine.pid(),
        None,
        "nothing has been started, so there is no pid to report"
    );
    assert_eq!(engine.health().await, ZapretEngineHealth::Stopped);
}
