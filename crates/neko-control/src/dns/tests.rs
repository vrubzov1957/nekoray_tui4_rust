// Tests extracted from `crates/neko-control/src/dns.rs` (lines 1872-3083) without changes.
// `use super::...` in this file still names the same parent module as before.

use super::*;
use std::sync::Mutex;

// ── the recording fake ───────────────────────────────────────────────────────────────────────

/// What the fake does, and where it stops.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Step {
    RuntimeReady,
    Sweep,
    EngineStart,
    CanaryDirect,
    ObserveSystem,
    SaveJournalBeforeApply,
    Apply,
    CanarySystem,
    SaveJournalCommit,
}

/// Every effect, recorded, with one of them fail-able.
///
/// The recording is the point: the properties under test are about which effects ran and in what
/// order, and a fake that only returned values could not state them.
struct FakeDns {
    log: Mutex<Vec<String>>,
    /// The step that fails, when one does. **One shot**: the first occurrence fails and the fault
    /// is then spent, because the property under test is what the transaction does *after* a step
    /// fails — and a fake that kept failing would make the rollback's own journal write fail too,
    /// which is a different scenario from the one each row of the table names.
    fails_at: Mutex<Option<Step>>,
    /// What `engine_health` answers.
    health: Mutex<DnsHealth>,
    /// The journal the fake is holding, which stands in for the store's row.
    journal: Mutex<DnsPersistedState>,
    /// The OS state, as `observe_system` reports it and `apply_system` returns it.
    os: Mutex<DnsOsSnapshot>,
    /// How many times `restore_system` was called.
    restores: Mutex<u32>,
    /// Whether `engine_start_existing` should make the engine healthy.
    repair_works: bool,
    backend: DnsBackendKind,
    upstreams: Vec<DnsUpstream>,
    /// What `resolver_endpoint` answers, and therefore what `apply_system` must be given and what
    /// `apply_system`'s returned observation must be written against.
    ///
    /// A field rather than a constant because the whole point of the endpoint being a question is
    /// that the answer varies (ADR-0071): a double hard-wired to loopback could not tell a
    /// transaction that threaded the answer from one that reached for a constant.
    endpoint: SocketAddr,
}

impl FakeDns {
    fn new(backend: DnsBackendKind) -> Self {
        Self {
            log: Mutex::new(Vec::new()),
            fails_at: Mutex::new(None),
            health: Mutex::new(DnsHealth::Serving),
            journal: Mutex::new(DnsPersistedState::default()),
            os: Mutex::new(DnsOsSnapshot {
                backend: "macos-networksetup".to_owned(),
                raw: serde_json::json!({ "services": {} }),
            }),
            restores: Mutex::new(0),
            repair_works: false,
            backend,
            upstreams: vec![DnsUpstream::parse("tls://1.1.1.1").expect("a valid upstream")],
            // Loopback, which is what a local container runtime answers and what a double that
            // never asked one should stand for. The tests that care about the other answer build
            // the fake with `..FakeDns::new(…)` and an endpoint of their own.
            endpoint: neko_domain::loopback_endpoint(),
        }
    }

    fn failing_at(step: Step) -> Self {
        let fake = Self::new(DnsBackendKind::MacOsNetworksetup);
        *fake.fails_at.lock().expect("not poisoned") = Some(step);
        fake
    }

    fn record(&self, step: &str) {
        self.log
            .lock()
            .expect("the log is not poisoned")
            .push(step.to_owned());
    }

    fn steps(&self) -> Vec<String> {
        self.log.lock().expect("the log is not poisoned").clone()
    }

    fn restore_count(&self) -> u32 {
        *self.restores.lock().expect("the count is not poisoned")
    }

    fn journal(&self) -> DnsPersistedState {
        self.journal
            .lock()
            .expect("the journal is not poisoned")
            .clone()
    }

    /// Whether this call is the injected failure, spending it when it is.
    fn fails(&self, step: Step) -> bool {
        let mut slot = self.fails_at.lock().expect("not poisoned");
        if *slot == Some(step) {
            *slot = None;
            return true;
        }
        false
    }

    /// The error every injected failure is reported as.
    ///
    /// An associated function, not a method: a refusal carries no instance state, and giving it a
    /// `&self` would suggest the fake's fields decide what the refusal says when they do not.
    fn refusal() -> PublicError {
        PublicError::new(
            ErrorCode::ExternalProcessFailed,
            "the fake refused this step",
        )
    }
}

/// The OS state a snapshot of one service with no servers is.
fn one_service_clean() -> DnsOsSnapshot {
    DnsOsSnapshot {
        backend: "macos-networksetup".to_owned(),
        raw: serde_json::json!({
            "services": { "Wi-Fi": { "servers": [] } }
        }),
    }
}

/// The OS state after we pointed the one service at `endpoint`.
///
/// Parameterised because "ours" is not an address: the machine is pointed at whatever the
/// container runtime said the resolver was reachable at (ADR-0071), and a fixture that hard-wired
/// loopback would make every coverage assertion below pass on a machine where nothing is covered.
fn one_service_ours(endpoint: SocketAddr) -> DnsOsSnapshot {
    DnsOsSnapshot {
        backend: "macos-networksetup".to_owned(),
        raw: serde_json::json!({
            "services": { "Wi-Fi": { "servers": [endpoint.ip().to_string()] } }
        }),
    }
}

// The trait declares its steps `async` because the production implementation talks to a container
// runtime, and this double answers from memory. `unused_async_trait_impl` therefore fires on every
// method here that awaits nothing, which is most of them. The signatures are the trait's, not the
// double's — and a double whose steps were synchronous would stop being a stand-in for the type the
// saga is written against, which is the one thing a fake may not be. Allowed once for the block
// rather than ten times for the methods, because it is one fact about the block.
#[allow(clippy::unused_async_trait_impl)]
impl DnsEffects for FakeDns {
    fn backend_kind(&self) -> DnsBackendKind {
        self.backend
    }

    async fn resolver_endpoint(&self) -> SocketAddr {
        self.record("resolver_endpoint");
        self.endpoint
    }

    async fn runtime_ready(&self) -> Result<(), PublicError> {
        self.record("runtime_ready");
        if self.fails(Step::RuntimeReady) {
            return Err(Self::refusal());
        }
        Ok(())
    }

    async fn sweep(&self) -> Result<Vec<DnsUpstream>, PublicError> {
        self.record("sweep");
        if self.fails(Step::Sweep) {
            return Err(Self::refusal());
        }
        Ok(self.upstreams.clone())
    }

    async fn engine_health(&self) -> DnsHealth {
        self.record("engine_health");
        self.health.lock().expect("not poisoned").clone()
    }

    async fn engine_start(&self, _upstreams: &[DnsUpstream]) -> Result<(), PublicError> {
        self.record("engine_start");
        if self.fails(Step::EngineStart) {
            return Err(Self::refusal());
        }
        Ok(())
    }

    async fn engine_stop(&self) -> Result<(), PublicError> {
        self.record("engine_stop");
        Ok(())
    }

    async fn engine_start_existing(&self) -> Result<(), PublicError> {
        self.record("engine_start_existing");
        if self.repair_works {
            *self.health.lock().expect("not poisoned") = DnsHealth::Serving;
        }
        Ok(())
    }

    async fn canary_direct(&self) -> Result<(), DnsIncident> {
        self.record("canary_direct");
        if self.fails(Step::CanaryDirect) {
            return Err(DnsIncident {
                reason: DnsIncidentReason::CanaryFailed,
                detail: "the fake refused the canary".to_owned(),
                at_ms: 0,
            });
        }
        Ok(())
    }

    async fn canary_system(&self) -> Result<(), DnsIncident> {
        self.record("canary_system");
        if self.fails(Step::CanarySystem) {
            return Err(DnsIncident {
                reason: DnsIncidentReason::UpstreamBlocked,
                detail: "the fake refused the system canary".to_owned(),
                at_ms: 0,
            });
        }
        Ok(())
    }

    fn observe_system(&self) -> Result<DnsOsSnapshot, PublicError> {
        self.record("observe_system");
        if self.fails(Step::ObserveSystem) {
            return Err(Self::refusal());
        }
        Ok(self.os.lock().expect("not poisoned").clone())
    }

    fn apply_system(
        &self,
        servers: &[IpAddr],
        _prompt: Prompt,
    ) -> Result<DnsOsSnapshot, PublicError> {
        self.record("apply_system");
        if self.fails(Step::Apply) {
            return Err(Self::refusal());
        }
        assert_eq!(
            servers,
            [self.endpoint.ip()],
            "the apply is the address the effect reports, never a constant"
        );
        let applied = one_service_ours(self.endpoint);
        *self.os.lock().expect("not poisoned") = applied.clone();
        Ok(applied)
    }

    fn restore_system(
        &self,
        _snapshot: &DnsOsSnapshot,
        _prompt: Prompt,
    ) -> Result<(), PublicError> {
        self.record("restore_system");
        *self.restores.lock().expect("not poisoned") += 1;
        *self.os.lock().expect("not poisoned") = one_service_clean();
        Ok(())
    }

    async fn load_journal(&self) -> Result<DnsPersistedState, PublicError> {
        self.record("load_journal");
        Ok(self.journal())
    }

    async fn save_journal(&self, state: DnsPersistedState) -> Result<(), PublicError> {
        // The two journal writes of the enable saga are told apart by what they carry: the one
        // before the apply has no applied state and no incident, the commit has an applied state.
        let step = if state.status == "enabling" {
            Step::SaveJournalBeforeApply
        } else {
            Step::SaveJournalCommit
        };
        self.record(if step == Step::SaveJournalBeforeApply {
            "save_journal(before_apply)"
        } else {
            "save_journal(commit)"
        });
        if self.fails(step) {
            return Err(Self::refusal());
        }
        *self.journal.lock().expect("not poisoned") = state;
        Ok(())
    }

    fn write_mirror(&self, _state: &DnsPersistedState) -> Result<(), PublicError> {
        self.record("write_mirror");
        Ok(())
    }

    fn clear_mirror(&self) -> Result<(), PublicError> {
        self.record("clear_mirror");
        Ok(())
    }
}

// ── the transaction's order ──────────────────────────────────────────────────────────────────

#[tokio::test]
async fn the_transaction_writes_the_snapshot_before_it_touches_the_machine() {
    // Rule 1 of the module docs. The order is the whole of the safety: a snapshot written after the
    // apply is a snapshot of the state we just replaced.
    let fake = FakeDns::new(DnsBackendKind::MacOsNetworksetup);
    let snapshot = enable(&fake, Prompt::Allowed)
        .await
        .expect("the fake succeeds");
    assert_eq!(snapshot.state, DnsState::On);
    let steps = fake.steps();
    let position = |needle: &str| {
        steps
            .iter()
            .position(|step| step == needle)
            .unwrap_or_else(|| panic!("{needle} did not run: {steps:?}"))
    };
    assert!(
        position("observe_system") < position("save_journal(before_apply)"),
        "the observation has to happen before it can be recorded: {steps:?}"
    );
    assert!(
        position("runtime_ready") < position("resolver_endpoint"),
        "the endpoint is asked of a runtime the preflight has already found: {steps:?}"
    );
    assert!(
        position("resolver_endpoint") < position("apply_system"),
        "the address has to be known before the machine is pointed at it: {steps:?}"
    );
    assert!(
        position("save_journal(before_apply)") < position("apply_system"),
        "the snapshot must be durable before the machine is changed: {steps:?}"
    );
    assert!(
        position("canary_direct") < position("apply_system"),
        "the resolver has to answer before the machine is pointed at it: {steps:?}"
    );
    assert!(
        position("apply_system") < position("canary_system"),
        "the system-path canary is what proves the apply worked: {steps:?}"
    );
    assert!(
        position("canary_system") < position("save_journal(commit)"),
        "the commit is the last thing, and only after the proof: {steps:?}"
    );
    // And nothing restored on the happy path.
    assert_eq!(fake.restore_count(), 0);
    assert!(!steps.contains(&"restore_system".to_owned()), "{steps:?}");
}

#[tokio::test]
async fn a_committed_transaction_claims_the_machine_and_records_the_upstreams() {
    let fake = FakeDns::new(DnsBackendKind::MacOsNetworksetup);
    let snapshot = enable(&fake, Prompt::Allowed)
        .await
        .expect("the fake succeeds");
    let journal = fake.journal();
    assert!(journal.enabled_by_us);
    assert!(journal.intent, "a committed enable is what intent records");
    assert_eq!(journal.status, "enabled");
    assert!(journal.snapshot_json.is_some());
    assert!(journal.applied_state_json.is_some());
    assert_eq!(
        journal.upstreams_json.as_deref(),
        Some("[\"tls://1.1.1.1\"]")
    );
    // And the reported snapshot says what was observed, not what was asked for.
    assert!(snapshot.is_pointed_at(neko_domain::loopback_endpoint()));
    assert_eq!(
        snapshot.coverage,
        Some(DnsCoverage {
            applied: 1,
            total: 1
        })
    );
}

#[tokio::test]
async fn the_machine_is_pointed_at_the_address_the_effects_report_and_not_a_constant() {
    // ADR-0071's regression test, and the reason `DnsEffects` grew a seventeenth method: on macOS
    // the container runtime is a virtual machine, and the address this machine reaches it at is
    // that machine's own. A transaction that applied a constant loopback would point the machine at
    // a port nothing is published on — a machine with no names at all, which is the one failure
    // this whole module is arranged around.
    //
    // The double reports the runtime's own address, and the assertions are on all three places the
    // address has to appear: the write, the reported endpoint, and the coverage count. A fake
    // hard-wired to loopback could not tell a threaded answer from a constant.
    let runtime_address = "192.168.64.2:53".parse().expect("a literal address");
    let fake = FakeDns {
        endpoint: runtime_address,
        ..FakeDns::new(DnsBackendKind::MacOsNetworksetup)
    };
    let snapshot = enable(&fake, Prompt::Allowed)
        .await
        .expect("the fake succeeds");
    assert_eq!(snapshot.state, DnsState::On);
    assert_eq!(snapshot.endpoint, Some(runtime_address));
    assert!(snapshot.is_pointed_at(runtime_address));
    assert!(
        !snapshot.is_pointed_at(neko_domain::loopback_endpoint()),
        "the loopback answer must not also be true, or the test proves nothing"
    );
    assert_eq!(
        snapshot.coverage,
        Some(DnsCoverage {
            applied: 1,
            total: 1
        })
    );
    // The fake's own assertion is the strongest one — it fails the transaction if `apply_system`
    // was given anything but its endpoint — and this checks it ran.
    assert!(fake.steps().contains(&"apply_system".to_owned()));
}

#[tokio::test]
async fn the_transaction_restores_exactly_once_however_it_fails() {
    // Rule 2 of the module docs, and the reason `DnsEffects` has seventeen methods: each step is
    // failed on its own, so the property is checked exhaustively rather than illustrated.
    //
    // The two halves are different questions. Before the snapshot is written there is nothing to
    // put back, and a restore there would be this code touching a machine it had not changed.
    // At or after the apply there is, and *exactly one* restore is the property: two would mean a
    // second path that restores, which is how a machine ends up with a setting nobody put back.
    for (step, restores) in [
        (Step::RuntimeReady, 0),
        (Step::Sweep, 0),
        (Step::EngineStart, 0),
        (Step::CanaryDirect, 0),
        (Step::ObserveSystem, 0),
        (Step::SaveJournalBeforeApply, 0),
        (Step::Apply, 1),
        (Step::CanarySystem, 1),
        (Step::SaveJournalCommit, 1),
    ] {
        let fake = FakeDns::failing_at(step);
        let outcome = enable(&fake, Prompt::Allowed).await;
        assert!(outcome.is_err(), "{step:?} must fail");
        assert_eq!(
            fake.restore_count(),
            restores,
            "a failure at {step:?} restored {restores} time(s): {:?}",
            fake.steps()
        );
        let journal = fake.journal();
        if restores == 1 {
            assert!(
                !journal.enabled_by_us,
                "a completed rollback must not leave a claim on the machine ({step:?})"
            );
            assert!(journal.applied_state_json.is_none(), "{step:?}");
            assert!(
                journal.intent,
                "a failure after the snapshot must stay wanted, so the guard re-arms ({step:?})"
            );
        }
    }
}

#[tokio::test]
async fn a_failure_before_the_snapshot_is_written_leaves_no_claim_behind() {
    // `intent` is written with the snapshot and not before, so a failure at the canary does not
    // schedule a background retry that would ask the same question and get the same forged answer.
    for step in [
        Step::RuntimeReady,
        Step::Sweep,
        Step::EngineStart,
        Step::CanaryDirect,
    ] {
        let fake = FakeDns::failing_at(step);
        let _ = enable(&fake, Prompt::Allowed).await;
        let journal = fake.journal();
        assert!(!journal.intent, "{step:?} must not leave an intent");
        assert!(
            !journal.enabled_by_us,
            "{step:?} must not leave an ownership claim"
        );
        assert!(journal.applied_state_json.is_none(), "{step:?}");
        // Whether the refusal is *also* recorded is a different question, and the boundary is the
        // point at which the machine may have gained something. A preflight that never reached the
        // runtime and a sweep that kept nothing leave the world exactly as they found it, so the
        // error the caller is given *is* the explanation. From `engine_start` onward a container may
        // exist, and `nekotui dns doctor` has to be able to talk about it.
        let recorded = journal.last_incident_json.is_some();
        let expected = matches!(step, Step::EngineStart | Step::CanaryDirect);
        assert_eq!(recorded, expected, "{step:?}: recorded = {recorded}");
    }
}

#[tokio::test]
async fn an_unsupported_backend_ends_ready_with_the_engine_left_running() {
    // §D3's other end: a platform this build cannot drive is not a failure, it is a "the resolver
    // is up and your machine was not changed". The engine is started and never stopped, and the
    // machine is never observed or touched.
    let fake = FakeDns::new(DnsBackendKind::Unsupported);
    let snapshot = enable(&fake, Prompt::Allowed)
        .await
        .expect("an unsupported backend is not an error");
    assert_eq!(snapshot.state, DnsState::Ready);
    assert!(!snapshot.is_pointed_at(neko_domain::loopback_endpoint()));
    assert_eq!(
        snapshot.last_incident.map(|incident| incident.reason),
        Some(DnsIncidentReason::NotSupported)
    );
    let steps = fake.steps();
    assert!(steps.contains(&"engine_start".to_owned()), "{steps:?}");
    assert!(!steps.contains(&"apply_system".to_owned()), "{steps:?}");
    assert!(!steps.contains(&"observe_system".to_owned()), "{steps:?}");
    assert_eq!(fake.restore_count(), 0);
    let journal = fake.journal();
    assert_eq!(journal.status, "ready");
    assert!(
        !journal.intent,
        "nothing was changed, so there is nothing for the guard to re-arm"
    );
}

#[tokio::test]
async fn an_empty_sweep_is_refused_by_name_before_anything_is_started() {
    let fake = FakeDns {
        upstreams: Vec::new(),
        ..FakeDns::new(DnsBackendKind::MacOsNetworksetup)
    };
    let error = enable(&fake, Prompt::Allowed)
        .await
        .expect_err("no upstream is not a configuration");
    assert_eq!(error.code, ErrorCode::Timeout);
    let steps = fake.steps();
    assert!(!steps.contains(&"engine_start".to_owned()), "{steps:?}");
    assert!(!steps.contains(&"apply_system".to_owned()), "{steps:?}");
}

// ── the disable ordering (§D7) ───────────────────────────────────────────────────────────────

#[tokio::test]
async fn a_disable_puts_the_system_back_before_it_stops_the_engine() {
    // §D7's rule, and the one whose violation is an outage: a machine pointed at a container that
    // has been stopped has no names at all.
    let fake = FakeDns::new(DnsBackendKind::MacOsNetworksetup);
    enable(&fake, Prompt::Allowed).await.expect("enable");
    fake.log.lock().expect("not poisoned").clear();
    let snapshot = disable(&fake, Prompt::Allowed).await.expect("disable");
    assert_eq!(snapshot.state, DnsState::Off);
    let steps = fake.steps();
    let restore = steps
        .iter()
        .position(|step| step == "restore_system")
        .unwrap_or_else(|| panic!("the restore must run: {steps:?}"));
    let stop = steps
        .iter()
        .position(|step| step == "engine_stop")
        .unwrap_or_else(|| panic!("the stop must run: {steps:?}"));
    assert!(
        restore < stop,
        "the system resolver goes back before the engine stops: {steps:?}"
    );
    let journal = fake.journal();
    assert!(!journal.intent, "a disable is what clears the intent");
    assert!(!journal.enabled_by_us);
    assert_eq!(journal.status, "idle");
}

#[tokio::test]
async fn a_disable_records_the_intent_before_it_changes_anything() {
    // The other half of the same safety: a crash mid-disable must not leave a durable "the user
    // wants this" that the guard would then re-arm from.
    let fake = FakeDns::new(DnsBackendKind::MacOsNetworksetup);
    enable(&fake, Prompt::Allowed).await.expect("enable");
    fake.log.lock().expect("not poisoned").clear();
    disable(&fake, Prompt::Allowed).await.expect("disable");
    let steps = fake.steps();
    let first_write = steps
        .iter()
        .position(|step| step.starts_with("save_journal"))
        .unwrap_or_else(|| panic!("the intent write must run: {steps:?}"));
    let restore = steps
        .iter()
        .position(|step| step == "restore_system")
        .unwrap_or_else(|| panic!("the restore must run: {steps:?}"));
    assert!(
        first_write < restore,
        "the intent is written before the machine is touched: {steps:?}"
    );
}

#[tokio::test]
async fn a_disable_of_something_we_do_not_own_does_not_touch_the_machine() {
    // The ownership rule: a resolver the user configured themselves is not ours to put back, and a
    // disable must not read a snapshot we never took.
    let fake = FakeDns::new(DnsBackendKind::MacOsNetworksetup);
    let snapshot = disable(&fake, Prompt::Allowed).await.expect("disable");
    assert_eq!(snapshot.state, DnsState::Off);
    assert_eq!(fake.restore_count(), 0);
    assert!(!fake.steps().contains(&"restore_system".to_owned()));
}

// ── the guard (§D8) ──────────────────────────────────────────────────────────────────────────

#[tokio::test]
async fn the_guard_rolls_back_when_we_own_a_setting_the_resolver_cannot_serve() {
    let fake = FakeDns::new(DnsBackendKind::MacOsNetworksetup);
    enable(&fake, Prompt::Allowed).await.expect("enable");
    *fake.health.lock().expect("not poisoned") = DnsHealth::Absent;
    fake.log.lock().expect("not poisoned").clear();
    let outcome = guard(&fake, Prompt::Never).await.expect("the guard runs");
    assert_eq!(outcome.action, DnsGuardAction::RolledBack);
    assert_eq!(outcome.snapshot.state, DnsState::Off);
    assert_eq!(fake.restore_count(), 1);
    let journal = fake.journal();
    assert!(!journal.enabled_by_us, "the rollback drops the claim");
    assert!(
        journal.intent,
        "and keeps the intent, or the subsystem would turn itself off after every reboot"
    );
    assert_eq!(journal.status, "rolled_back");
}

#[tokio::test]
async fn the_guard_starts_a_stopped_container_before_it_gives_up() {
    // §D8's one cheap repair. The distinction between `Stopped` and `Absent` is the whole reason
    // `ContainerState` has three variants: `docker start` fixes one and cannot fix the other.
    let fake = FakeDns {
        repair_works: true,
        ..FakeDns::new(DnsBackendKind::MacOsNetworksetup)
    };
    enable(&fake, Prompt::Allowed).await.expect("enable");
    *fake.health.lock().expect("not poisoned") = DnsHealth::Stopped;
    fake.log.lock().expect("not poisoned").clear();
    let outcome = guard(&fake, Prompt::Never).await.expect("the guard runs");
    assert_eq!(outcome.action, DnsGuardAction::Restarted);
    assert_eq!(
        fake.restore_count(),
        0,
        "a repairable container is not a rollback"
    );
    let steps = fake.steps();
    assert!(
        steps.contains(&"engine_start_existing".to_owned()),
        "{steps:?}"
    );
}

#[tokio::test]
async fn the_guard_re_arms_when_the_user_wants_it_and_the_resolver_is_serving() {
    // The boot sequence's second half. `intent` survives the rollback, so this is what makes the
    // subsystem come back by itself rather than staying off until the user notices.
    let fake = FakeDns::new(DnsBackendKind::MacOsNetworksetup);
    enable(&fake, Prompt::Allowed).await.expect("enable");
    *fake.health.lock().expect("not poisoned") = DnsHealth::Absent;
    guard(&fake, Prompt::Never).await.expect("roll back");
    assert!(!fake.journal().enabled_by_us);
    // The runtime comes up, the container is there and serving.
    *fake.health.lock().expect("not poisoned") = DnsHealth::Serving;
    *fake.os.lock().expect("not poisoned") = one_service_clean();
    let outcome = guard(&fake, Prompt::Never).await.expect("the guard runs");
    assert_eq!(outcome.action, DnsGuardAction::ReArmed);
    assert_eq!(outcome.snapshot.state, DnsState::On);
    assert!(fake.journal().enabled_by_us);
}

#[tokio::test]
async fn a_guard_pass_with_nothing_to_do_still_names_the_state_the_machine_is_in() {
    // Found on a live machine, with the resolver armed and answering: `nekotui dns guard --once`
    // reported `Ready` and "the system resolver is not pointed at us", while `dns status` — two
    // seconds later — reported `On` at `192.168.64.2:53` with 5/5 coverage. This branch is reached
    // only with `enabled_by_us` set, so "the system resolver is untouched" was a statement about a
    // setting this product had written itself.
    let fake = FakeDns::new(DnsBackendKind::MacOsNetworksetup);
    enable(&fake, Prompt::Allowed).await.expect("enable");
    *fake.health.lock().expect("not poisoned") = DnsHealth::Serving;
    let outcome = guard(&fake, Prompt::Never).await.expect("the guard runs");
    assert_eq!(outcome.action, DnsGuardAction::Idle, "nothing needed doing");
    assert_eq!(
        outcome.snapshot.state,
        DnsState::On,
        "we own the setting and the resolver is answering"
    );
    // And the pass still says it did not read the machine, which is what `checked_at_ms` is for.
    assert!(outcome.snapshot.checked_at_ms.is_none());
    assert!(
        fake.journal().enabled_by_us,
        "a pass with nothing to do must not change ownership"
    );
}

#[tokio::test]
async fn the_guard_does_nothing_when_nothing_is_wanted_and_nothing_is_held() {
    // The common case, and it must not spawn a probe: a subsystem nobody uses costs nothing on
    // every tick of a loop that runs every five seconds.
    let fake = FakeDns::new(DnsBackendKind::MacOsNetworksetup);
    let outcome = guard(&fake, Prompt::Never).await.expect("the guard runs");
    assert_eq!(outcome.action, DnsGuardAction::Idle);
    assert_eq!(outcome.snapshot.state, DnsState::Off);
    let steps = fake.steps();
    assert!(
        !steps.contains(&"engine_health".to_owned()),
        "a guard pass with nothing to decide must not probe: {steps:?}"
    );
}

#[tokio::test]
async fn a_guard_that_cannot_restore_keeps_its_claim_on_the_machine() {
    // The failure direction that matters: dropping the claim after a failed restore would leave a
    // machine pointing at a resolver nothing is going to fix.
    struct RefusingRestore(FakeDns);
    impl DnsEffects for RefusingRestore {
        fn backend_kind(&self) -> DnsBackendKind {
            self.0.backend_kind()
        }
        async fn resolver_endpoint(&self) -> SocketAddr {
            self.0.resolver_endpoint().await
        }
        async fn runtime_ready(&self) -> Result<(), PublicError> {
            self.0.runtime_ready().await
        }
        async fn sweep(&self) -> Result<Vec<DnsUpstream>, PublicError> {
            self.0.sweep().await
        }
        async fn engine_health(&self) -> DnsHealth {
            self.0.engine_health().await
        }
        async fn engine_start(&self, upstreams: &[DnsUpstream]) -> Result<(), PublicError> {
            self.0.engine_start(upstreams).await
        }
        async fn engine_stop(&self) -> Result<(), PublicError> {
            self.0.engine_stop().await
        }
        async fn engine_start_existing(&self) -> Result<(), PublicError> {
            self.0.engine_start_existing().await
        }
        async fn canary_direct(&self) -> Result<(), DnsIncident> {
            self.0.canary_direct().await
        }
        async fn canary_system(&self) -> Result<(), DnsIncident> {
            self.0.canary_system().await
        }
        fn observe_system(&self) -> Result<DnsOsSnapshot, PublicError> {
            self.0.observe_system()
        }
        fn apply_system(
            &self,
            servers: &[IpAddr],
            prompt: Prompt,
        ) -> Result<DnsOsSnapshot, PublicError> {
            self.0.apply_system(servers, prompt)
        }
        fn restore_system(
            &self,
            _snapshot: &DnsOsSnapshot,
            _prompt: Prompt,
        ) -> Result<(), PublicError> {
            Err(PublicError::new(
                ErrorCode::PermissionDenied,
                "the fake refuses to restore",
            ))
        }
        async fn load_journal(&self) -> Result<DnsPersistedState, PublicError> {
            self.0.load_journal().await
        }
        async fn save_journal(&self, state: DnsPersistedState) -> Result<(), PublicError> {
            self.0.save_journal(state).await
        }
        fn write_mirror(&self, state: &DnsPersistedState) -> Result<(), PublicError> {
            self.0.write_mirror(state)
        }
        fn clear_mirror(&self) -> Result<(), PublicError> {
            self.0.clear_mirror()
        }
    }

    let inner = FakeDns::new(DnsBackendKind::MacOsNetworksetup);
    enable(&inner, Prompt::Allowed).await.expect("enable");
    *inner.health.lock().expect("not poisoned") = DnsHealth::Absent;
    let fake = RefusingRestore(inner);
    let error = guard(&fake, Prompt::Never)
        .await
        .expect_err("a refused restore is an error");
    assert_eq!(error.code, ErrorCode::PermissionDenied);
    let journal = fake.0.journal();
    assert!(
        journal.enabled_by_us,
        "the claim has to survive, or nothing will try again"
    );
    assert_eq!(journal.status, "rollback_failed");
}

// ── coverage and the pure helpers ────────────────────────────────────────────────────────────

#[test]
fn coverage_counts_the_interfaces_that_are_pointed_at_us_out_of_the_eligible_ones() {
    // The status line's "N/M", and the two ways it is not complete: an interface left on the
    // provider, and an interface that arrived after the apply.
    let ours_here = neko_domain::loopback_endpoint();
    let clean = coverage_of(&one_service_clean(), ours_here);
    assert_eq!(
        clean,
        DnsCoverage {
            applied: 0,
            total: 1
        }
    );
    assert!(!clean.is_complete());
    let ours = coverage_of(&one_service_ours(ours_here), ours_here);
    assert_eq!(
        ours,
        DnsCoverage {
            applied: 1,
            total: 1
        }
    );
    assert!(ours.is_complete());

    let partial = DnsOsSnapshot {
        backend: "macos-networksetup".to_owned(),
        raw: serde_json::json!({
            "services": {
                "Wi-Fi": { "servers": ["127.0.0.1"] },
                "USB LAN": { "servers": ["8.8.8.8"] },
                "Thunderbolt": { "servers": ["127.0.0.1"] }
            }
        }),
    };
    assert_eq!(
        coverage_of(&partial, ours_here),
        DnsCoverage {
            applied: 2,
            total: 3
        }
    );

    // A list of two servers is not us: §D3 rejects a secondary, and it is no better as a leftover.
    let with_fallback = DnsOsSnapshot {
        backend: "macos-networksetup".to_owned(),
        raw: serde_json::json!({
            "services": { "Wi-Fi": { "servers": ["127.0.0.1", "8.8.8.8"] } }
        }),
    };
    assert_eq!(coverage_of(&with_fallback, ours_here).applied, 0);
    assert!(!observed_pointed_at_us(&with_fallback, ours_here));
}

#[test]
fn coverage_follows_the_address_it_is_judged_against_and_not_a_constant() {
    // ADR-0071's property, stated as a coverage count: the same machine, the same observation, and
    // two different answers depending on where the resolver is expected to be. A helper that
    // compared against loopback would report `0/1` on the second — which is the reading that says
    // "nothing is covered" about a machine where everything is.
    let runtime_address = "192.168.64.2:53".parse().expect("a literal address");
    let observed = one_service_ours(runtime_address);
    assert_eq!(
        coverage_of(&observed, runtime_address),
        DnsCoverage {
            applied: 1,
            total: 1
        }
    );
    assert!(observed_pointed_at_us(&observed, runtime_address));
    assert!(
        !observed_pointed_at_us(&observed, neko_domain::loopback_endpoint()),
        "a machine pointed at the runtime's own address is not pointed at loopback"
    );
    // And the loopback observation is the mirror image, so neither answer is the "always true" one.
    let loopback = one_service_ours(neko_domain::loopback_endpoint());
    assert!(observed_pointed_at_us(
        &loopback,
        neko_domain::loopback_endpoint()
    ));
    assert!(!observed_pointed_at_us(&loopback, runtime_address));
}

#[test]
fn the_same_address_written_differently_is_still_the_same_address() {
    // The comparison parses rather than comparing bytes, and the case where that matters is IPv6:
    // `::1` and `0:0:0:0:0:0:0:1` are one address, and the platform tools echo whatever spelling
    // they were given. A string test would call the second one somebody else's resolver and report
    // a machine that is pointed straight at us as `0/1`.
    let v6 = DnsOsSnapshot {
        backend: "systemd-resolved".to_owned(),
        raw: serde_json::json!({
            "links": { "enp0s3": { "dns": ["0:0:0:0:0:0:0:1"], "domain": ["~."] } }
        }),
    };
    assert!(observed_pointed_at_us(
        &v6,
        "[::1]:53".parse().expect("a literal address")
    ));

    // The IPv4 half of that argument does not exist, and the test says so rather than pretending
    // otherwise: a padded octet is not a spelling of an address at all, because Rust's `Ipv4Addr`
    // parser refuses leading zeros. It never reaches a snapshot either — `parse_networksetup_dns`
    // keeps only the lines that parse — so a fixture containing one would be testing a state the
    // product cannot be in.
    assert!("192.168.064.002".parse::<IpAddr>().is_err());

    // A name is not an address, and it must not be read as one. This one *can* reach a snapshot:
    // `resolvectl` prints whatever the link was configured with, and a link a user pointed at a
    // host name is a link that is not pointed at us.
    let named = DnsOsSnapshot {
        backend: "systemd-resolved".to_owned(),
        raw: serde_json::json!({
            "links": { "enp0s3": { "dns": ["localhost"], "domain": ["~."] } }
        }),
    };
    assert_eq!(
        coverage_of(&named, neko_domain::loopback_endpoint()).applied,
        0,
        "a host name is not the address we set"
    );
}

#[test]
fn coverage_reads_the_linux_shape_too_and_admits_when_it_cannot_read_anything() {
    let linux = DnsOsSnapshot {
        backend: "systemd-resolved".to_owned(),
        raw: serde_json::json!({
            "links": {
                "enp0s3": { "dns": ["127.0.0.1"], "domain": ["~."] },
                "wlan0": { "dns": [], "domain": [] }
            }
        }),
    };
    assert_eq!(
        coverage_of(&linux, neko_domain::loopback_endpoint()),
        DnsCoverage {
            applied: 1,
            total: 2
        }
    );
    assert!(!observed_pointed_at_us(
        &linux,
        neko_domain::loopback_endpoint()
    ));

    // A backend this build does not know, and a body that does not parse, are both `0/0` — "not
    // known", which is a different claim from "nothing is covered" and must not be reported as one.
    let unknown = DnsOsSnapshot {
        backend: "windows-dnsclient".to_owned(),
        raw: serde_json::json!({}),
    };
    assert_eq!(
        coverage_of(&unknown, neko_domain::loopback_endpoint()),
        DnsCoverage {
            applied: 0,
            total: 0
        }
    );
    assert!(
        !observed_pointed_at_us(&unknown, neko_domain::loopback_endpoint()),
        "0/0 is not 'pointed at us'"
    );
    let garbage = DnsOsSnapshot {
        backend: "macos-networksetup".to_owned(),
        raw: serde_json::json!("not an object"),
    };
    assert_eq!(
        coverage_of(&garbage, neko_domain::loopback_endpoint()),
        DnsCoverage {
            applied: 0,
            total: 0
        }
    );
}

#[test]
fn a_verdict_that_names_forgery_is_the_one_that_gets_its_own_reason() {
    // §D7: `NXDOMAIN + aa` is the signature of a provider forging the answer, and it is the one
    // diagnosis worth signing in words — the modal says so, and the reason code is what the TUI
    // switches on.
    let forged = vec![
        DnsProbeReport {
            target: "127.0.0.1:53 www.youtube.com/A".to_owned(),
            ok: true,
            verdict: "ok".to_owned(),
        },
        DnsProbeReport {
            target: "127.0.0.1:53 www.youtube.com/AAAA".to_owned(),
            ok: false,
            verdict: describe_verdict(&CanaryVerdict::NxdomainAuthoritative),
        },
    ];
    let incident = incident_from(&forged).expect("the second probe failed");
    assert_eq!(incident.reason, DnsIncidentReason::UpstreamBlocked);
    assert!(incident.detail.contains("www.youtube.com/AAAA"));
    assert!(incident.detail.contains("forged"), "{}", incident.detail);

    let timed_out = vec![DnsProbeReport {
        target: "127.0.0.1:53 example.com/A".to_owned(),
        ok: false,
        verdict: describe_verdict(&CanaryVerdict::Timeout),
    }];
    assert_eq!(
        incident_from(&timed_out).map(|incident| incident.reason),
        Some(DnsIncidentReason::CanaryFailed)
    );
    assert!(incident_from(&[]).is_none());
    assert!(
        incident_from(&[DnsProbeReport {
            target: "x".to_owned(),
            ok: true,
            verdict: "ok".to_owned(),
        }])
        .is_none()
    );
}

#[test]
fn the_direct_canary_asks_both_record_types_for_both_names_and_both_controls() {
    // The two facts §1 of the decision document records: one provider forged only `AAAA`, and a
    // resolver that answers `NOERROR` for a name that cannot exist is inventing. Neither is
    // checkable from the query list alone, so the list is pinned by the report's own targets.
    //
    // The probe itself needs a server, so it runs against a port nothing is listening on — the
    // *shape* of the pass is what is under test, and every probe will report a timeout.
    let server = SocketAddr::new(neko_domain::DNS_LOOPBACK, 1);
    let reports = canary_pass(server);
    assert_eq!(reports.len(), CANARY_POSITIVE.len() * 2 + 2);
    let targets: Vec<&str> = reports
        .iter()
        .map(|report| report.target.as_str())
        .collect();
    for name in CANARY_POSITIVE {
        assert!(
            targets.iter().any(|t| t.ends_with(&format!("{name}/A"))),
            "{targets:?}"
        );
        assert!(
            targets.iter().any(|t| t.ends_with(&format!("{name}/AAAA"))),
            "{targets:?}"
        );
    }
    assert!(targets.iter().any(|t| t.ends_with("example.com/A")));
    assert!(
        targets
            .iter()
            .any(|t| t.ends_with("nekotui-canary-check.example.com/A"))
    );
    assert!(
        reports.iter().all(|report| !report.ok),
        "nothing is listening"
    );
}

#[test]
fn a_raw_query_names_what_it_asked_and_reports_a_dead_server_as_a_failure() {
    // `raw_query` is the diagnostic half of the canary: it answers about *one* name the user chose,
    // and the property that matters is that "nothing answered" is reported as that rather than as a
    // verdict about the name. The probe runs against a port nothing is listening on, so the only
    // stable assertions are about the shape of the report and the fact that it did not pass.
    let report = raw_query(
        SocketAddr::new(neko_domain::DNS_LOOPBACK, 1),
        "example.com",
        RecordType::A,
    );
    assert!(!report.ok);
    assert!(report.target.contains("example.com/A"), "{}", report.target);
    assert_ne!(report.verdict, "ok");
    // The negative control is judged the other way round, and it is judged by the same function.
    let negative = raw_query(
        SocketAddr::new(neko_domain::DNS_LOOPBACK, 1),
        CANARY_NEGATIVE,
        RecordType::Aaaa,
    );
    assert!(!negative.ok);
    assert!(negative.target.contains("AAAA"), "{}", negative.target);
}

// ── the mirror ───────────────────────────────────────────────────────────────────────────────

#[test]
fn the_mirror_round_trips_and_is_written_private() {
    let dir = std::env::temp_dir().join(format!("nekotui-dns-mirror-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let path = dir.join("dns-snapshot.json");
    assert!(
        read_mirror(&path)
            .expect("absent is not an error")
            .is_none()
    );

    let journal = DnsPersistedState {
        generation: 7,
        intent: true,
        backend: Some("macos-networksetup".to_owned()),
        enabled_by_us: true,
        snapshot_json: Some(
            serde_json::to_string(&one_service_clean()).expect("a snapshot serializes"),
        ),
        applied_state_json: None,
        upstreams_json: None,
        last_incident_json: None,
        status: "enabled".into(),
    };
    write_mirror(&path, &journal).expect("the mirror is written");
    let mirror = read_mirror(&path).expect("read").expect("present");
    assert_eq!(mirror.version, MIRROR_VERSION);
    assert_eq!(mirror.generation, 7);
    assert!(mirror.intent && mirror.enabled_by_us);
    assert_eq!(
        mirror
            .snapshot()
            .map(|snapshot| coverage_of(&snapshot, neko_domain::loopback_endpoint())),
        Some(DnsCoverage {
            applied: 0,
            total: 1
        }),
        "the mirror has to carry enough to put the machine back"
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            std::fs::metadata(&path)
                .expect("metadata")
                .permissions()
                .mode()
                & 0o777,
            0o600,
            "the mirror records the machine's resolver configuration"
        );
    }

    clear_mirror(&path).expect("clear");
    assert!(read_mirror(&path).expect("absent again").is_none());
    clear_mirror(&path).expect("clearing twice is not an error");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_mirror_from_another_version_is_refused_rather_than_misread() {
    // The file is an interface between two programs, one of which may be from an older build: a
    // guard that read a newer document as if it were its own would act on fields it does not know.
    let dir = std::env::temp_dir().join(format!("nekotui-dns-mirror-v-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("create");
    let path = dir.join("dns-snapshot.json");

    std::fs::write(&path, b"{ this is not json").expect("write");
    let error = read_mirror(&path).expect_err("garbage is not 'nothing to do'");
    assert_eq!(error.code, ErrorCode::ParseFailed);

    std::fs::write(
        &path,
        br#"{"version":99,"generation":1,"intent":true,"enabled_by_us":true,"backend":null,"snapshot_json":null,"updated_at_ms":0}"#,
    )
    .expect("write");
    let error = read_mirror(&path).expect_err("a newer version is not readable");
    assert_eq!(error.code, ErrorCode::ParseFailed);
    assert!(
        error.detail.unwrap_or_default().contains("version 99"),
        "the refusal has to name what it found"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

// ── the shape of the module's own refusals ───────────────────────────────────────────────────

#[test]
fn an_incident_is_reported_under_the_code_that_says_who_can_fix_it() {
    // A forged answer is not a permission problem and a missing daemon is not a timeout: the code
    // is what a caller switches on, and flattening them would make every refusal read the same.
    assert_eq!(
        code_for(DnsIncidentReason::UpstreamBlocked),
        ErrorCode::ExternalProcessFailed
    );
    assert_eq!(
        code_for(DnsIncidentReason::DockerDown),
        ErrorCode::UnsupportedEnvironment
    );
    assert_eq!(code_for(DnsIncidentReason::PortLost), ErrorCode::PortBusy);
    assert_eq!(
        code_for(DnsIncidentReason::ApplyFailed),
        ErrorCode::PermissionDenied
    );
    assert_eq!(
        code_for(DnsIncidentReason::CanaryFailed),
        ErrorCode::ExternalProcessFailed
    );
    // And the health's own vocabulary maps onto it without a second table.
    assert_eq!(
        reason_for_health(&DnsHealth::Absent),
        DnsIncidentReason::EngineDown
    );
    assert_eq!(
        reason_for_health(&DnsHealth::Unanswered {
            detail: "x".to_owned()
        }),
        DnsIncidentReason::CanaryFailed
    );
}

#[test]
fn appending_to_an_error_keeps_what_was_already_there() {
    // The rollback's own failure is folded into the failure that caused it, and a fold that
    // replaced the detail would hide the cause behind its consequence.
    let mut error = PublicError::new(ErrorCode::Internal, "the first thing failed")
        .detail("because of a reason");
    append_detail(&mut error, "and then the rollback failed");
    let detail = error.detail.unwrap_or_default();
    assert!(detail.contains("because of a reason"), "{detail}");
    assert!(detail.contains("and then the rollback failed"), "{detail}");
    let mut bare = PublicError::new(ErrorCode::Internal, "no detail");
    append_detail(&mut bare, "one line");
    assert_eq!(bare.detail.as_deref(), Some("one line"));
}
