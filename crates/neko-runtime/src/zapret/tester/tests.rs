// Tests extracted from `crates/neko-runtime/src/zapret/tester.rs` (lines 1774-3428) without changes.
// `use super::...` in this file still names the same parent module as before.

use super::*;
use std::sync::Mutex;

/// A probe that answers from a script, so no test needs a network.
struct ScriptedProbe {
    responses: Mutex<Vec<ProbeResponse>>,
    /// Answers for the **second pass** only, when a test scripts them.
    ///
    /// `None` means "the same script", which is what every test that is not about the second pass
    /// wants: a run whose script runs dry reports a generic failure, and a full house over h1 is
    /// what earns the second pass, so an unscripted h2 pass would fail every endpoint and make
    /// the *exhausted-script* path the thing under test.
    second_pass: Option<Mutex<Vec<ProbeResponse>>>,
    calls: Mutex<Vec<String>>,
    /// The route each call was made through, so a test can assert the tester *forwards* the
    /// route rather than only accepting it.
    routes: Mutex<Vec<ProbeRoute>>,
    /// The version each call asked for, so a test can assert the second pass happened — and, in
    /// the tests that pin *when* it does not, that it did not.
    negotiations: Mutex<Vec<Negotiation>>,
}

impl ScriptedProbe {
    fn new(responses: Vec<ProbeResponse>) -> Self {
        Self {
            responses: Mutex::new(responses),
            second_pass: None,
            calls: Mutex::new(Vec::new()),
            routes: Mutex::new(Vec::new()),
            negotiations: Mutex::new(Vec::new()),
        }
    }

    /// Script the second pass separately from the first.
    ///
    /// Without this a test could only observe that a second pass *ran*; with it, a test can make
    /// the two passes disagree about one endpoint, which is the observation the whole feature
    /// exists to turn into a lower-case letter.
    fn with_second_pass(mut self, responses: Vec<ProbeResponse>) -> Self {
        self.second_pass = Some(Mutex::new(responses));
        self
    }

    /// The queue a call of this negotiation draws from.
    fn queue(&self, negotiation: Negotiation) -> &Mutex<Vec<ProbeResponse>> {
        match (&self.second_pass, negotiation) {
            (Some(second), Negotiation::Http2) => second,
            _ => &self.responses,
        }
    }

    fn calls(&self) -> usize {
        self.calls.lock().map_or(0, |calls| calls.len())
    }

    /// The URLs in the order they were requested.
    ///
    /// A count cannot say what the retry tests need to say: whether the second attempt of one
    /// target came before or after the first attempt of the next. That is a property of the
    /// *order*, and it is the whole difference between a wave and a loop.
    fn urls(&self) -> Vec<String> {
        self.calls
            .lock()
            .map(|calls| calls.clone())
            .unwrap_or_default()
    }

    fn routes(&self) -> Vec<ProbeRoute> {
        self.routes
            .lock()
            .map(|routes| routes.clone())
            .unwrap_or_default()
    }

    fn negotiations(&self) -> Vec<Negotiation> {
        self.negotiations
            .lock()
            .map(|seen| seen.clone())
            .unwrap_or_default()
    }
}

// `probe` awaits nothing, which is true and not a bug: the trait declares `async fn` and an impl
// must match. Silenced once here rather than at the method, so the reason stays next to the type
// that makes it true — the same treatment `host.rs`'s refusing arm gives this lint.
#[allow(clippy::unused_async_trait_impl)]
impl ZapretProbe for ScriptedProbe {
    async fn probe(
        &self,
        route: ProbeRoute,
        url: &str,
        _range_bytes: u32,
        _timeout: Duration,
        negotiation: Negotiation,
    ) -> ProbeResponse {
        if let Ok(mut calls) = self.calls.lock() {
            calls.push(url.to_owned());
        }
        if let Ok(mut routes) = self.routes.lock() {
            routes.push(route);
        }
        if let Ok(mut seen) = self.negotiations.lock() {
            seen.push(negotiation);
        }
        self.queue(negotiation)
            .lock()
            .ok()
            .and_then(|mut queued| queued.pop())
            .unwrap_or_else(|| {
                ProbeResponse::failed(ProbeFailureKind::Other, "script exhausted", Duration::ZERO)
            })
    }
}

/// A probe that records how many requests were in flight at once.
///
/// It yields to the runtime between the counter's two halves rather than sleeping, so the test
/// measures the *tester's* scheduling and not the host's timer resolution: with the probes run in
/// sequence the counter can never exceed one, and with `buffered(n)` it reaches exactly `n`.
#[derive(Default)]
struct ConcurrencyProbe {
    in_flight: std::sync::atomic::AtomicUsize,
    peak: std::sync::atomic::AtomicUsize,
}

impl ConcurrencyProbe {
    fn peak(&self) -> usize {
        self.peak.load(std::sync::atomic::Ordering::SeqCst)
    }
}

impl ZapretProbe for ConcurrencyProbe {
    async fn probe(
        &self,
        _route: ProbeRoute,
        _url: &str,
        _range_bytes: u32,
        _timeout: Duration,
        _negotiation: Negotiation,
    ) -> ProbeResponse {
        use std::sync::atomic::Ordering;

        let now = self.in_flight.fetch_add(1, Ordering::SeqCst) + 1;
        self.peak.fetch_max(now, Ordering::SeqCst);
        tokio::task::yield_now().await;
        self.in_flight.fetch_sub(1, Ordering::SeqCst);
        answered()
    }
}

/// A probe that cuts its first `failures` attempts and answers every attempt after them.
///
/// Global rather than per-URL because every retry test runs one target at a time
/// (`max_parallel: 1`), which makes the call count the attempt index and keeps the tests free of
/// a second source of ordering to reason about.
struct FlakyProbe {
    failures: usize,
    calls: std::sync::atomic::AtomicUsize,
}

impl FlakyProbe {
    fn new(failures: usize) -> Self {
        Self {
            failures,
            calls: std::sync::atomic::AtomicUsize::new(0),
        }
    }

    fn calls(&self) -> usize {
        self.calls.load(std::sync::atomic::Ordering::SeqCst)
    }
}

// The same silence, for the same reason, as `ScriptedProbe`'s impl.
#[allow(clippy::unused_async_trait_impl)]
impl ZapretProbe for FlakyProbe {
    async fn probe(
        &self,
        _route: ProbeRoute,
        _url: &str,
        _range_bytes: u32,
        _timeout: Duration,
        _negotiation: Negotiation,
    ) -> ProbeResponse {
        let call = self.calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst) + 1;
        if call <= self.failures {
            ProbeResponse::failed(
                ProbeFailureKind::Cut,
                "the middlebox won this handshake",
                Duration::from_millis(1),
            )
        } else {
            answered()
        }
    }
}

/// A probe that answers on the host's own route and cuts through an exit.
///
/// It is the measured finding reduced to two lines: `2:general ALT11 [flowseal]` answered nothing
/// through its exit while the control endpoints answered on the machine's own path in the same
/// run. Nothing else in the tester can produce [`TestOutcome::Harmful`], so nothing else can test
/// it — a probe that behaved the same way on both routes could never tell the two apart.
#[derive(Default)]
struct RouteAwareProbe {
    routes: Mutex<Vec<ProbeRoute>>,
    urls: Mutex<Vec<String>>,
}

impl RouteAwareProbe {
    fn routes(&self) -> Vec<ProbeRoute> {
        self.routes.lock().map(|r| r.clone()).unwrap_or_default()
    }

    fn urls(&self) -> Vec<String> {
        self.urls.lock().map(|u| u.clone()).unwrap_or_default()
    }
}

// The same silence, for the same reason, as `ScriptedProbe`'s impl.
#[allow(clippy::unused_async_trait_impl)]
impl ZapretProbe for RouteAwareProbe {
    async fn probe(
        &self,
        route: ProbeRoute,
        url: &str,
        _range_bytes: u32,
        _timeout: Duration,
        _negotiation: Negotiation,
    ) -> ProbeResponse {
        if let Ok(mut routes) = self.routes.lock() {
            routes.push(route);
        }
        if let Ok(mut urls) = self.urls.lock() {
            urls.push(url.to_owned());
        }
        if route == ProbeRoute::Host {
            answered()
        } else {
            ProbeResponse::failed(
                ProbeFailureKind::Cut,
                "the middlebox won this handshake",
                Duration::from_millis(5),
            )
        }
    }
}

fn config(targets: usize) -> ZapretTestConfig {
    config_with_attempts(targets, 1)
}

fn config_with_attempts(targets: usize, attempts: u32) -> ZapretTestConfig {
    ZapretTestConfig {
        targets: MVP_TARGETS.iter().take(targets).copied().collect(),
        min_interval_per_strategy: MIN_INTERVAL_PER_STRATEGY,
        // Jitter is disabled in every test: the delay is real behaviour and a test that waits up
        // to five seconds per case would be a test nobody runs.
        jitter: Duration::ZERO,
        timeout: Duration::from_millis(50),
        range_bytes: 1024,
        // One attempt unless a test says otherwise. Retrying is real behaviour and it changes
        // how many times a scripted probe is consulted, so the tests that are not about retries
        // opt out of it and the retry has its own tests below.
        attempts_per_target: attempts,
        // One at a time unless a test says otherwise, so a scripted probe's scripted order is
        // the order the probes are issued in. Concurrency is exercised deliberately by
        // `probes_run_concurrently_up_to_the_configured_limit`.
        max_parallel: 1,
    }
}

fn answered() -> ProbeResponse {
    ProbeResponse::answered(200, 1024, Duration::from_millis(12))
}

/// A status code is what "answered" means, and every code counts — a target that legitimately
/// refuses with `403` is proof the path works, not proof it does not.
#[test]
fn any_http_status_counts_as_answered() {
    for status in [200_u16, 204, 301, 403, 404, 500] {
        let response = ProbeResponse::answered(status, 0, Duration::from_millis(1));
        assert_eq!(classify(&response), ProbeOutcome::Answered, "{status}");
    }
}

/// A cut connection is distinguished from every other failure, because it is the one failure a
/// strategy is supposed to fix and the one a user needs to see named.
#[test]
fn a_cut_connection_is_not_a_generic_failure() {
    let cut = ProbeResponse::failed(ProbeFailureKind::Cut, "reset", Duration::from_millis(3));
    let timeout =
        ProbeResponse::failed(ProbeFailureKind::Timeout, "slow", Duration::from_millis(3));
    assert_eq!(classify(&cut), ProbeOutcome::Cut);
    assert_eq!(classify(&timeout), ProbeOutcome::Failed);
}

/// The strategy-level rule, in all five of its cases.
///
/// Every case passes an **empty** baseline except the `harmful` one, which is the point: with no
/// reference measured the rule is the four-case one it always was, so this test also pins that
/// adding `harmful` did not change any verdict a run without a baseline can reach.
#[test]
fn the_strategy_verdict_separates_a_blocked_path_from_a_broken_one() {
    use ProbeOutcome::{Answered, Cut, Failed};

    let target = MVP_TARGETS[0];
    let control = MVP_TARGETS
        .iter()
        .copied()
        .find(|target| target.control)
        .expect("the MVP set carries controls");
    let line_for = |target: TestTarget, outcome: ProbeOutcome| TargetProbe {
        target,
        outcome,
        status: None,
        bytes: 0,
        elapsed_ms: 1,
        attempts: 1,
        detail: None,
    };
    let line = |outcome: ProbeOutcome| line_for(target, outcome);
    assert_eq!(
        overall_outcome(&[line(Answered), line(Answered)], &[]),
        TestOutcome::Reachable
    );
    // Something is cutting the traffic: that is a strategy not doing its job.
    assert_eq!(
        overall_outcome(&[line(Cut), line(Cut)], &[]),
        TestOutcome::Unreachable
    );
    // Nothing is cutting it and nothing works: the machine has no usable network.
    assert_eq!(
        overall_outcome(&[line(Failed), line(Failed)], &[]),
        TestOutcome::Error
    );
    // Partial success is still not success.
    assert_eq!(
        overall_outcome(&[line(Answered), line(Cut)], &[]),
        TestOutcome::Unreachable
    );
    // Nothing answered, and the control — a target that needs no strategy — answered on the
    // machine's own path. Same nine lines as the `Cut` case above; the reference is the only
    // thing that separates them.
    assert_eq!(
        overall_outcome(
            &[line(Cut), line(Failed)],
            &[line_for(control, Answered), line_for(control, Answered)],
        ),
        TestOutcome::Harmful
    );
}

/// `harmful` is a claim about a *comparison*, so it needs both halves — and each half alone must
/// leave the verdict where it was.
///
/// The three cases are the three ways the reference can fail to license the claim: it was not
/// measured, it was measured and the controls did not answer, or it was measured with only some
/// of the controls answering. A rule that read the strategy's probes alone would report `harmful`
/// for all three, which is the over-claim this test exists to prevent — a machine whose own path
/// cannot reach Google and Cloudflare would label every all-cut strategy as breaking the network.
#[test]
fn harmful_needs_a_reference_that_actually_answered() {
    use ProbeOutcome::{Answered, Cut, Failed};

    let cut = MVP_TARGETS[0];
    let control = MVP_TARGETS
        .iter()
        .copied()
        .filter(|target| target.control)
        .collect::<Vec<_>>();
    assert!(control.len() >= 2, "the claim needs more than one control");
    let line_for = |target: TestTarget, outcome: ProbeOutcome| TargetProbe {
        target,
        outcome,
        status: None,
        bytes: 0,
        elapsed_ms: 1,
        attempts: 1,
        detail: None,
    };
    let probes = [line_for(cut, Cut), line_for(cut, Cut)];

    // Not measured at all.
    assert_eq!(overall_outcome(&probes, &[]), TestOutcome::Unreachable);
    // Measured, and the controls did not answer on the machine's own path either.
    assert_eq!(
        overall_outcome(
            &probes,
            &[line_for(control[0], Cut), line_for(control[1], Failed),],
        ),
        TestOutcome::Unreachable
    );
    // Measured, and only some of the controls answered — one that did not is not evidence.
    assert_eq!(
        overall_outcome(
            &probes,
            &[line_for(control[0], Answered), line_for(control[1], Cut),],
        ),
        TestOutcome::Unreachable
    );
    // All of them answered: the claim holds.
    assert_eq!(
        overall_outcome(
            &probes,
            &[
                line_for(control[0], Answered),
                line_for(control[1], Answered),
            ],
        ),
        TestOutcome::Harmful
    );
    // And the reference is only consulted when nothing answered: a partial run is decided by its
    // own probes, whatever the controls did.
    assert_eq!(
        overall_outcome(
            &[line_for(cut, Answered), line_for(cut, Cut)],
            &[
                line_for(control[0], Answered),
                line_for(control[1], Answered),
            ],
        ),
        TestOutcome::Unreachable
    );
}

/// A strategy that answers nothing through an exit while the controls answer on the host's own
/// path is `harmful`, and the reference it was judged against is on the report.
///
/// The whole claim is "these two measurements disagree", so the test asserts both of them: the
/// nine probes went through the exit and every one of them was cut, and exactly the two control
/// endpoints were then probed on [`ProbeRoute::Host`] and answered. A report that carried the
/// verdict without the reference would be unfalsifiable, which is why `baseline` is a field.
#[tokio::test]
async fn a_strategy_that_breaks_the_controls_is_harmful_and_carries_its_reference() {
    let probe = RouteAwareProbe::default();
    let mut tester = ZapretTester::new(probe, config(MVP_TARGETS.len()));
    let route = ProbeRoute::socks(2081);

    let report = tester
        .test(ZapretStrategyId::new(), route, &CancellationToken::new())
        .await;
    assert_eq!(report.outcome, TestOutcome::Harmful);
    assert_eq!(report.probes.len(), 9);
    assert!(
        report
            .probes
            .iter()
            .all(|probe| probe.outcome == ProbeOutcome::Cut)
    );
    assert_eq!(
        report.baseline.len(),
        2,
        "one reference line per control: {:?}",
        report.baseline
    );
    assert!(
        report
            .baseline
            .iter()
            .all(|probe| probe.outcome == ProbeOutcome::Answered),
        "the controls answered on the host's own path: {:?}",
        report.baseline
    );
    assert!(report.baseline.iter().all(|probe| probe.target.control));
    assert!(
        report.degree().is_empty(),
        "`harmful` shows its verdict, not `0/9`: {:?}",
        report.degree()
    );
    // The row's `test_reason` is written from this field, so the run must carry both halves of
    // the comparison in words — an empty degree leaves nothing else for a reader of the DB.
    let reason = report.reason.as_deref().unwrap_or_default();
    assert!(reason.contains("0/9"), "the strategy's count: {reason}");
    assert!(reason.contains("2/2"), "the reference's count: {reason}");

    // The routes are the evidence that the two halves were measured on different paths — and
    // that the reference was measured *after* the strategy, on the machine's own route, once per
    // control and with no retry.
    let routes = tester.probe.routes();
    assert_eq!(routes.len(), 11);
    assert!(routes[..9].iter().all(|seen| *seen == route));
    assert!(routes[9..].iter().all(|seen| *seen == ProbeRoute::Host));
    let urls = tester.probe.urls();
    let controls: Vec<&str> = MVP_TARGETS
        .iter()
        .filter(|target| target.control)
        .map(|target| target.url)
        .collect();
    assert_eq!(urls[9..].to_vec(), controls);
}

/// The reference is measured only when it can change the verdict, and each of the three
/// conditions is asserted, because each of them is what keeps it from being two extra probes on
/// every strategy of a sweep of nearly two hundred.
#[tokio::test]
async fn the_reference_is_measured_only_when_it_could_change_the_verdict() {
    // 1. Something answered. The verdict is decided from the probes alone, so the reference is
    //    not consulted — a scripted probe cannot answer only on the host route, so the assertion
    //    is on the call count: nine probes for nine targets and not one more.
    let mut script =
        vec![ProbeResponse::failed(ProbeFailureKind::Cut, "cut", Duration::from_millis(1)); 8];
    script.push(answered());
    let probe = ScriptedProbe::new(script);
    let mut tester = ZapretTester::new(probe, config(MVP_TARGETS.len()));
    let report = tester
        .test(
            ZapretStrategyId::new(),
            ProbeRoute::socks(2081),
            &CancellationToken::new(),
        )
        .await;
    assert_eq!(report.outcome, TestOutcome::Unreachable);
    assert!(report.baseline.is_empty());
    assert_eq!(
        tester.probe.calls(),
        9,
        "a run with an answer measured nothing extra"
    );

    // 2. The strategy ran on the host's own route, so the reference *is* the measurement.
    //    Probing the controls again would compare a thing with itself.
    let probe = ScriptedProbe::new(vec![
        ProbeResponse::failed(
            ProbeFailureKind::Cut,
            "cut",
            Duration::from_millis(1)
        );
        MVP_TARGETS.len()
    ]);
    let mut tester = ZapretTester::new(probe, config(MVP_TARGETS.len()));
    let report = tester
        .test(
            ZapretStrategyId::new(),
            ProbeRoute::Host,
            &CancellationToken::new(),
        )
        .await;
    assert_eq!(report.outcome, TestOutcome::Unreachable);
    assert!(report.baseline.is_empty());
    assert_eq!(tester.probe.calls(), 9);

    // 3. The configuration has no control endpoints, so the claim cannot be made. This is the
    //    `MVP_TARGETS.iter().take(2)` shape every other test in this module uses — two Discord
    //    endpoints and nothing to compare against — and it must stay `Unreachable` rather than
    //    becoming `Harmful` because the reference came back empty for the wrong reason.
    let probe = ScriptedProbe::new(vec![
        ProbeResponse::failed(
            ProbeFailureKind::Cut,
            "cut",
            Duration::from_millis(1)
        );
        2
    ]);
    let mut tester = ZapretTester::new(probe, config(2));
    let report = tester
        .test(
            ZapretStrategyId::new(),
            ProbeRoute::socks(2081),
            &CancellationToken::new(),
        )
        .await;
    assert_eq!(report.outcome, TestOutcome::Unreachable);
    assert!(report.baseline.is_empty());
    assert_eq!(tester.probe.calls(), 2);
}

/// The rate-limit: a second test inside the window returns the cached outcome and performs
/// **no** network I/O.
#[tokio::test]
async fn a_repeat_test_inside_the_window_runs_no_probes() {
    let probe = ScriptedProbe::new(vec![answered(), answered()]);
    let mut tester = ZapretTester::new(probe, config(2));
    let id = ZapretStrategyId::new();
    let token = CancellationToken::new();

    let first = tester.test(id, ProbeRoute::Host, &token).await;
    assert!(!first.from_cache);
    assert_eq!(first.outcome, TestOutcome::Reachable);
    assert_eq!(first.probes.len(), 2);
    assert_eq!(tester.probe.calls(), 2);

    let second = tester.test(id, ProbeRoute::Host, &token).await;
    assert!(
        second.from_cache,
        "the second test must come from the cache"
    );
    assert_eq!(second.outcome, TestOutcome::Reachable);
    assert!(second.probes.is_empty());
    assert_eq!(
        tester.probe.calls(),
        2,
        "the rate-limit is a guarantee, not a hint: no probe may run"
    );
}

/// The rate-limit is per strategy, so testing one strategy never suppresses another.
#[tokio::test]
async fn the_rate_limit_is_per_strategy() {
    let probe = ScriptedProbe::new(vec![answered(), answered()]);
    let mut tester = ZapretTester::new(probe, config(1));
    let token = CancellationToken::new();
    let first = ZapretStrategyId::new();
    let second = ZapretStrategyId::new();

    assert!(
        !tester
            .test(first, ProbeRoute::Host, &token)
            .await
            .from_cache
    );
    assert!(
        !tester
            .test(second, ProbeRoute::Host, &token)
            .await
            .from_cache,
        "a different strategy has its own window"
    );
}

/// A persisted observation suppresses a probe across a process boundary — which is the only
/// reason `seed` exists.
#[tokio::test]
async fn a_seeded_observation_suppresses_the_next_probe() {
    let probe = ScriptedProbe::new(vec![answered()]);
    let mut tester = ZapretTester::new(probe, config(1));
    let id = ZapretStrategyId::new();
    let token = CancellationToken::new();

    tester.seed(id, TestOutcome::Reachable, Duration::from_secs(5));
    let report = tester.test(id, ProbeRoute::Host, &token).await;
    assert!(report.from_cache);
    assert_eq!(tester.probe.calls(), 0);
    assert!(tester.retest_after(id).is_some());

    // An observation older than the window is not a reason to skip the probe.
    let stale = ZapretStrategyId::new();
    tester.seed(
        stale,
        TestOutcome::Reachable,
        MIN_INTERVAL_PER_STRATEGY + Duration::from_secs(1),
    );
    assert!(
        !tester
            .test(stale, ProbeRoute::Host, &token)
            .await
            .from_cache
    );
    assert_eq!(tester.probe.calls(), 1);
}

/// The retry: an endpoint that did not answer is tried again, and the report says how many
/// attempts the verdict took.
///
/// This is the defect the retry exists for. A desync engine wins a handshake by a race, so a
/// strategy that works can lose an endpoint once; reporting that single loss as `cut` is how a
/// working strategy came to be marked broken. The attempt count is on the line because
/// `answered` on the second attempt is a different observation from `answered` on the first.
#[tokio::test]
async fn an_endpoint_that_failed_once_is_retried_and_the_report_counts_the_attempts() {
    let probe = FlakyProbe::new(1);
    let mut tester = ZapretTester::new(probe, config_with_attempts(1, 2));

    let report = tester
        .test(
            ZapretStrategyId::new(),
            ProbeRoute::Host,
            &CancellationToken::new(),
        )
        .await;

    assert_eq!(
        report.outcome,
        TestOutcome::Reachable,
        "the second attempt answered, so the strategy works"
    );
    assert_eq!(report.probes[0].outcome, ProbeOutcome::Answered);
    assert_eq!(report.probes[0].attempts, 2);
    assert_eq!(tester.probe.calls(), 2);
}

/// An endpoint that fails **every** attempt is still a `cut`, and the attempt count is the
/// configured bound — the retry is a bound, not a loop that runs until something answers.
#[tokio::test]
async fn an_endpoint_that_fails_every_attempt_is_cut_at_the_configured_bound() {
    let probe = FlakyProbe::new(usize::MAX);
    let mut tester = ZapretTester::new(probe, config_with_attempts(1, 3));

    let report = tester
        .test(
            ZapretStrategyId::new(),
            ProbeRoute::Host,
            &CancellationToken::new(),
        )
        .await;

    assert_eq!(report.outcome, TestOutcome::Unreachable);
    assert_eq!(report.probes[0].outcome, ProbeOutcome::Cut);
    assert_eq!(report.probes[0].attempts, 3);
    assert_eq!(
        tester.probe.calls(),
        3,
        "the bound is the bound: not one attempt more"
    );
}

/// A healthy endpoint costs exactly one attempt, so the retry adds no load to a working path —
/// which is the whole reason it is spent only where a verdict was at risk.
#[tokio::test]
async fn an_endpoint_that_answered_is_not_retried() {
    let probe = FlakyProbe::new(0);
    let mut tester = ZapretTester::new(probe, config_with_attempts(1, 3));

    let report = tester
        .test(
            ZapretStrategyId::new(),
            ProbeRoute::Host,
            &CancellationToken::new(),
        )
        .await;

    assert_eq!(report.probes[0].outcome, ProbeOutcome::Answered);
    assert_eq!(report.probes[0].attempts, 1);
    assert_eq!(tester.probe.calls(), 1);
}

/// A cancelled run reports no verdict rather than inventing one.
#[tokio::test]
async fn a_cancelled_run_reports_no_verdict() {
    let probe = ScriptedProbe::new(vec![answered()]);
    let mut tester = ZapretTester::new(probe, config(1));
    let token = CancellationToken::new();
    token.cancel();
    let report = tester
        .test(ZapretStrategyId::new(), ProbeRoute::Host, &token)
        .await;
    assert_eq!(report.outcome, TestOutcome::Unknown);
    assert!(report.probes.is_empty());
    assert_eq!(tester.probe.calls(), 0);
}

/// A retry is a wave of its own: every first attempt is issued before any retry.
///
/// This is the whole reason [`ZapretTester::probe_all`] is shaped the way it is. The failures a
/// desync engine produces are a burst, not independent coins — `2:general ALT`, measured on
/// 2026-10-07, lost `discord-gateway`, `youtube-video-redirect` **and** `cloudflare-web` on the
/// same attempt and recovered all three on the next — so a retry issued while the rest of the
/// wave is still in flight is one measurement taken twice under the same conditions, and it
/// fails the same way. Issuing it after the wave has drained is what makes it a second sample.
///
/// Asserted as a call order rather than as a timing, because that is the property. With
/// `max_parallel: 1`, a loop inside one target's future produces `a, a, b, b`; a wave produces
/// `a, b, a, b`. The two are indistinguishable in the scores — both arms answer both targets —
/// which is exactly why the test has to look at the order and not at the verdict.
#[tokio::test]
async fn a_retry_is_a_second_wave_not_a_second_attempt_in_the_first_one() {
    let first = MVP_TARGETS[0];
    let second = MVP_TARGETS[1];
    let cut = || {
        ProbeResponse::failed(
            ProbeFailureKind::Cut,
            "the middlebox won this handshake",
            Duration::from_millis(1),
        )
    };
    // `ScriptedProbe` pops from the back, so the literal below reads as the call order reversed:
    // the first wave is cut for both targets, the second wave answers both.
    let probe = ScriptedProbe::new(vec![answered(), answered(), cut(), cut()]);
    let mut tester = ZapretTester::new(probe, config_with_attempts(2, 2));
    let report = tester
        .test(
            ZapretStrategyId::new(),
            ProbeRoute::Host,
            &CancellationToken::new(),
        )
        .await;

    assert_eq!(report.outcome, TestOutcome::Reachable);
    assert_eq!(report.probes.len(), 2);
    for line in &report.probes {
        assert_eq!(line.outcome, ProbeOutcome::Answered);
        assert_eq!(line.attempts, 2, "the verdict came from the second wave");
    }
    assert_eq!(
        tester.probe.urls(),
        vec![first.url, second.url, first.url, second.url],
        "both first attempts must be issued before either retry"
    );
}

/// A route names where its bytes go, and the SOCKS one names the proxy scheme whose `h` is
/// load-bearing.
#[test]
fn a_socks_route_names_the_exit_and_resolves_names_at_the_proxy() {
    assert_eq!(ProbeRoute::Host.endpoint(), None);
    assert_eq!(ProbeRoute::Host.proxy_url(), None);
    assert_eq!(ProbeRoute::Host.describe(), "the host's own stack");

    let route = ProbeRoute::socks(2081);
    assert_eq!(route.endpoint().as_deref(), Some("127.0.0.1:2081"));
    // `socks5h` and not `socks5`: the name must be resolved inside the exit's namespace, or the
    // DNS query travels the very path the strategy exists to repair.
    assert_eq!(
        route.proxy_url().as_deref(),
        Some("socks5h://127.0.0.1:2081")
    );
    assert_eq!(route.describe(), "the exit at 127.0.0.1:2081");
}

/// The route reaches every probe and comes back on the report. The tester is a conduit for it
/// and must not swallow it: a verdict is a verdict about a path, and a caller that could not
/// name the path could not tell a measurement from the direct-path number the container
/// placement used to produce under every strategy's name.
///
/// "Every probe" now includes the **second pass**, which is the point: an h2 measurement taken
/// through a different path than the h1 one would be a comparison of two routes, not of two
/// protocol versions. The script holds four answers so both passes answer — a full house over
/// h1 is what *earns* the second pass, so a two-answer script would have measured the
/// exhausted-script path instead of the one under test.
#[tokio::test]
async fn the_route_reaches_every_probe_and_comes_back_on_the_report() {
    let probe = ScriptedProbe::new(vec![answered(), answered(), answered(), answered()]);
    let mut tester = ZapretTester::new(probe, config(2));
    let route = ProbeRoute::socks(2081);

    let report = tester
        .test(ZapretStrategyId::new(), route, &CancellationToken::new())
        .await;
    assert_eq!(report.route, Some(route));
    // `max_parallel: 1`, so both probes of each pass are issued and both carry the route.
    assert_eq!(tester.probe.routes(), vec![route, route, route, route]);
    assert_eq!(
        report.http2.len(),
        2,
        "the second pass probed the same two endpoints"
    );
}

/// The second pass is a **measurement**, and this is the shape it takes on the report: the h1
/// count is untouched and the disagreement lands in the group lists.
///
/// The count staying at `2/2` is the deliberate half. Every other number in the product — the
/// store's `test_answered`/`test_total`, the row, the sweep's ranking — is the h1 number, so a
/// strategy whose h2 pass lost an endpoint must still be comparable with its previous run and with
/// every other strategy. What changes is the *letter*: `Discord` answered in full over h1 and lost
/// one endpoint over h2, and a browser speaks h2 to `discord.com`, so calling that group clear
/// would be the same blindness as reading the score off the wrong engine. It moves from
/// `clear_groups` to `partial_groups` — the same bucket a half-answered group lands in, because
/// to a user the two are the same observation: the video breaks somewhere in this service.
#[tokio::test]
async fn a_group_the_second_pass_loses_is_demoted_from_clear_to_partial() {
    let cut = || ProbeResponse::failed(ProbeFailureKind::Cut, "h2 reset", Duration::from_millis(9));
    let probe =
        ScriptedProbe::new(vec![answered(), answered()]).with_second_pass(vec![answered(), cut()]);
    let mut tester = ZapretTester::new(probe, config(2));

    let report = tester
        .test(
            ZapretStrategyId::new(),
            ProbeRoute::socks(2081),
            &CancellationToken::new(),
        )
        .await;

    // The verdict and the number are h1's, and only h1's.
    assert_eq!(report.outcome, TestOutcome::Reachable);
    assert_eq!(report.answered(), 2);
    assert_eq!(report.http2.len(), 2, "the second pass ran over both");

    let degree = report.degree();
    assert_eq!(
        degree.ratio(),
        "2/2",
        "the number a user reads is the h1 one"
    );
    assert!(
        degree.clear_groups.is_empty(),
        "a group that lost an endpoint over h2 is not clear: {:?}",
        degree.clear_groups
    );
    assert_eq!(degree.partial_groups, vec!["Discord".to_owned()]);
}

/// The other half of the rule, and the one that keeps the colour honest: h2 **only demotes**.
///
/// A second pass that agrees changes nothing — the group stays clear and the letter stays
/// upper-case. This is asserted rather than assumed because the cheap way to implement the
/// feature is "a second pass ran, so say something", and that would paint every full house in the
/// sweep differently from the one before it, which is noise dressed as information.
#[tokio::test]
async fn a_second_pass_that_agrees_leaves_the_group_clear() {
    let probe = ScriptedProbe::new(vec![answered(), answered()])
        .with_second_pass(vec![answered(), answered()]);
    let mut tester = ZapretTester::new(probe, config(2));

    let report = tester
        .test(
            ZapretStrategyId::new(),
            ProbeRoute::socks(2081),
            &CancellationToken::new(),
        )
        .await;

    let degree = report.degree();
    assert_eq!(degree.ratio(), "2/2");
    assert_eq!(degree.clear_groups, vec!["Discord".to_owned()]);
    // Compared against an empty vector rather than asserted empty, so a failure prints what the
    // list actually held — which is the whole question here.
    assert_eq!(degree.partial_groups, Vec::<String>::new());
}

/// The second pass is bought with a full house over h1, and this pins the purchase.
///
/// A strategy that answered eight of nine already carries a lower-case letter, so asking it nine
/// more questions costs a whole extra budget per endpoint across the ~125 broken rows of a sweep
/// to learn nothing the h1 count did not already say. The condition is asserted at the *probe*, not
/// only at the report, because an empty `http2` list on a report whose second pass quietly ran and
/// failed would read identically — and would be a lie about how much network the run used.
#[tokio::test]
async fn the_second_pass_is_not_bought_without_a_full_house() {
    let cut = ProbeResponse::failed(ProbeFailureKind::Cut, "reset", Duration::from_millis(4));
    let probe = ScriptedProbe::new(vec![answered(), cut]);
    let mut tester = ZapretTester::new(probe, config(2));

    let report = tester
        .test(
            ZapretStrategyId::new(),
            ProbeRoute::socks(2081),
            &CancellationToken::new(),
        )
        .await;

    assert_eq!(report.outcome, TestOutcome::Unreachable);
    assert_eq!(report.http2, Vec::new(), "no endpoint was asked again");
    assert_eq!(
        tester.probe.negotiations(),
        vec![Negotiation::Http1, Negotiation::Http1],
        "no endpoint was asked a second time"
    );
}

/// And it is never bought on the host's own route.
///
/// `ProbeRoute::Host` means no strategy is in the path, so a second pass there would be measuring
/// the machine twice: a disagreement would be a fact about the network on that afternoon, and
/// attaching it to a strategy's badge would be attributing the network's behaviour to the engine
/// under test. The h1 pass already answered; that is the whole measurement.
#[tokio::test]
async fn the_second_pass_is_never_bought_on_the_host_route() {
    let probe = ScriptedProbe::new(vec![answered(), answered()])
        .with_second_pass(vec![answered(), answered()]);
    let mut tester = ZapretTester::new(probe, config(2));

    let report = tester
        .test(
            ZapretStrategyId::new(),
            ProbeRoute::Host,
            &CancellationToken::new(),
        )
        .await;

    assert_eq!(report.outcome, TestOutcome::Reachable);
    assert_eq!(
        report.http2,
        Vec::new(),
        "the host route is measured once: no strategy is in the path to ask twice"
    );
    assert_eq!(
        tester.probe.negotiations(),
        vec![Negotiation::Http1, Negotiation::Http1]
    );
}

/// A refusal carries the engine's own words on the **observation**, not only in the caller's
/// error.
///
/// The error is about to be swallowed: a sweep must walk past a strategy it cannot run
/// (ADR-0094), so the only object that survives that decision is the report. A reason left on the
/// `PublicError` is a reason written to a log that rotates at 10 MB, and the row keeps one word
/// with nothing behind it — which is the defect `test_reason` was added to close.
///
/// The other constructors are asserted to carry **no** reason, and that half matters as much: a
/// numeric verdict explains itself with its numbers, and a reason invented for it would be a
/// second answer to "why" that no observation backs.
#[test]
fn an_unusable_report_carries_the_engines_own_words_and_a_numeric_one_carries_none() {
    let tester = ZapretTester::new(ScriptedProbe::new(Vec::new()), config(1));
    let id = ZapretStrategyId::new();

    let report = tester.unusable_report(id, "could not mod tls".to_owned());
    assert_eq!(report.outcome, TestOutcome::Unusable);
    assert_eq!(report.reason.as_deref(), Some("could not mod tls"));
    assert!(
        report.probes.is_empty() && report.http2.is_empty() && report.baseline.is_empty(),
        "nothing ran, so there is nothing to measure or compare"
    );
    assert!(
        report.degree().is_empty(),
        "an empty degree is what makes the store drop the numbers and the TUI show the verdict"
    );

    assert!(
        tester
            .cached_report(id, TestOutcome::Reachable)
            .reason
            .is_none(),
        "a cached answer carries the reason of the run that produced it, which the row still holds"
    );
}

/// The two verdicts a run decides without numbers carry the comparison that decided them.
///
/// `degree()` is empty for both (`ADR-0092`), so the database row would otherwise say one word
/// and nothing else — the exact question the maintainer asked about the seven `harmful` rows in
/// iteration 70. The reason has to be built from the same probes that decided the verdict, and
/// it must name **both** halves of `harmful`: a sentence that only said "nothing answered" would
/// be indistinguishable from an all-cut strategy.
#[test]
fn a_verdict_without_numbers_records_why_the_row_has_no_numbers() {
    use ProbeOutcome::{Answered, Cut, Failed};

    let line = |outcome: ProbeOutcome, control: bool| TargetProbe {
        target: TestTarget {
            key: "probe",
            group: "Test",
            url: "https://example.test",
            control,
        },
        outcome,
        status: None,
        bytes: 0,
        elapsed_ms: 1,
        attempts: 1,
        detail: None,
    };
    let probes = vec![line(Cut, false), line(Failed, false)];
    let baseline = vec![line(Answered, true), line(Answered, true)];

    let harmful = verdict_reason(&probes, &baseline, TestOutcome::Harmful)
        .expect("harmful has a reason the row can keep");
    assert!(
        harmful.contains("0/2"),
        "the strategy's own count: {harmful}"
    );
    assert!(
        harmful.contains("2/2 control endpoints"),
        "the reference that licensed the claim: {harmful}"
    );
    assert!(harmful.contains("ADR-0095"), "the rule: {harmful}");

    let error = verdict_reason(
        &[line(Failed, false), line(Failed, false)],
        &[],
        TestOutcome::Error,
    )
    .expect("error has a reason the row can keep");
    assert!(error.contains("0/2"), "the empty run: {error}");
    assert!(
        error.contains("measured nothing"),
        "what the verdict means: {error}"
    );

    // A numeric verdict explains itself with its numbers; a second answer beside them is what
    // `ADR-0190` refused to create.
    assert!(verdict_reason(&baseline, &[], TestOutcome::Reachable).is_none());
    assert!(verdict_reason(&probes, &[], TestOutcome::Unreachable).is_none());
    assert!(
        verdict_reason(&[], &[], TestOutcome::Unusable).is_none(),
        "unusable gets the engine's words from its own constructor, not from a run"
    );
}

/// A report that issued no probe names no route: there is no path to describe, and naming one
/// would attach a claim to an answer nobody measured.
#[tokio::test]
async fn a_report_with_no_probes_names_no_route() {
    let probe = ScriptedProbe::new(vec![answered()]);
    let mut tester = ZapretTester::new(probe, config(1));
    let id = ZapretStrategyId::new();

    // Cached: the rate-limit answered, so nothing was probed and nothing is claimed.
    tester.seed(id, TestOutcome::Reachable, Duration::from_secs(5));
    let cached = tester
        .test(id, ProbeRoute::socks(2081), &CancellationToken::new())
        .await;
    assert!(cached.from_cache);
    assert_eq!(cached.route, None);

    // Cancelled: a verdict was refused, so the route is refused with it.
    let token = CancellationToken::new();
    token.cancel();
    let aborted = tester
        .test(ZapretStrategyId::new(), ProbeRoute::socks(2081), &token)
        .await;
    assert_eq!(aborted.outcome, TestOutcome::Unknown);
    assert_eq!(aborted.route, None);
}

/// The classifier's rule, against the strings real runs actually produce.
///
/// Every literal below was captured from a run on the reference machine. The last two are the
/// pair this function exists for, and the last one is also its known limit.
#[test]
fn the_connectors_own_words_separate_a_blocked_path_from_a_dead_one() {
    // A refused connect: the peer answered, and said no.
    assert_eq!(
        classify_transport_error(
            "client error (Connect): tcp connect error: Connection refused (os error 61)",
            false,
        ),
        ProbeFailureKind::Connect
    );
    // A name that does not resolve.
    assert_eq!(
        classify_transport_error(
            "client error (Connect): dns error: failed to lookup address information: \
             nodename nor servname provided, or not known",
            false,
        ),
        ProbeFailureKind::Dns
    );
    // A black-holed network, which the connector names directly rather than timing out.
    assert_eq!(
        classify_transport_error("client error (Connect): no route to host", true),
        ProbeFailureKind::Connect
    );
    // A blocked host: the socket was established and the exchange stalled for the whole budget.
    // This is the DPI signature and the reference's `LIKELY_BLOCKED`.
    assert_eq!(
        classify_transport_error("client error (Connect): operation timed out", true),
        ProbeFailureKind::Cut
    );
    // A connect that *hangs* leaves the same chain, so it lands in `Cut` too. That is the
    // accepted cost of having no connect budget — see the function's doc comment for the
    // measurement that made a budget worse than this imprecision.
    assert_eq!(
        classify_transport_error("client error (Connect): operation timed out", true),
        ProbeFailureKind::Cut
    );
    // The peer hung up mid-response, without a timeout being involved at all.
    assert_eq!(
        classify_transport_error("connection closed before message completed", false),
        ProbeFailureKind::Cut
    );
    // Anything else the transport says, when it is not a timeout either.
    assert_eq!(
        classify_transport_error("something nobody has seen before", false),
        ProbeFailureKind::Other
    );
}

/// A stalled exchange after the headers is a timeout, and it never reaches the classifier.
///
/// Worth pinning because it is the one case the rule above deliberately does *not* cover: a body
/// that stops part-way has already delivered bytes, so calling it a cut would overstate what is
/// known. `HttpsProbe::probe` builds that verdict itself, from the drain phase, and this asserts
/// the two agree rather than drifting apart.
#[test]
fn a_stalled_body_is_a_timeout_rather_than_a_cut() {
    let response = ProbeResponse::failed(
        ProbeFailureKind::Timeout,
        "the response body did not finish within the probe budget",
        Duration::from_secs(5),
    );
    assert_eq!(classify(&response), ProbeOutcome::Failed);
}

/// A timed-out exchange is a cut, and that is what turns "no network" into "blocked".
///
/// The verdict is the point: with every endpoint stalling, `Error` claims the machine has no
/// usable network while `Unreachable` says the traffic is being interfered with. Only the second
/// is true on a machine whose targets are DPI-blocked, which is the machine this whole subsystem
/// exists for.
#[test]
fn a_fully_blocked_target_set_is_unreachable_rather_than_an_error() {
    let cut = |target: TestTarget| TargetProbe {
        target,
        outcome: classify(&ProbeResponse::failed(
            ProbeFailureKind::Cut,
            "client error (Connect): operation timed out",
            Duration::from_secs(5),
        )),
        status: None,
        bytes: 0,
        elapsed_ms: 5000,
        attempts: 1,
        detail: None,
    };
    let probes: Vec<TargetProbe> = MVP_TARGETS.iter().take(3).copied().map(cut).collect();
    assert_eq!(overall_outcome(&probes, &[]), TestOutcome::Unreachable);

    // The same nine lines, with the reference measured: the controls answered on the machine's
    // own path and nothing answered through the strategy. `Unreachable` and `Harmful` are the
    // same probes and differ only in the second argument, which is the whole reason the second
    // argument exists.
    let baseline: Vec<TargetProbe> = MVP_TARGETS
        .iter()
        .copied()
        .filter(|target| target.control)
        .map(|target| TargetProbe {
            outcome: ProbeOutcome::Answered,
            status: Some(200),
            ..cut(target)
        })
        .collect();
    assert_eq!(overall_outcome(&probes, &baseline), TestOutcome::Harmful);
}

/// The degree counts endpoints and sorts each service into one of **three** states: whole,
/// partly, or nothing.
///
/// All three matter and they fail differently. A count that drifted would rank strategies
/// wrongly; a group list that admitted a partly-answered service to `clear_groups` would claim
/// videos play on a strategy that only unblocked a front page, which is the reading
/// `overall_outcome` already refuses at the strategy level; and a degree that *dropped* a partly
/// answered service would say the same thing about YouTube half-working and YouTube entirely cut.
/// The three states are asserted against one another here because the difference between them is
/// the whole reason `partial_groups` exists.
#[test]
fn the_degree_counts_endpoints_and_only_calls_a_group_clear_when_all_of_it_answered() {
    use ProbeOutcome::{Answered, Cut};
    use std::collections::HashSet;

    let report = |outcomes: &[(usize, ProbeOutcome)]| ZapretTestReport {
        strategy_id: ZapretStrategyId::new(),
        outcome: TestOutcome::Reachable,
        from_cache: false,
        route: Some(ProbeRoute::Host),
        probes: outcomes
            .iter()
            .map(|(index, outcome)| TargetProbe {
                target: MVP_TARGETS[*index],
                outcome: *outcome,
                status: None,
                bytes: 0,
                elapsed_ms: 1,
                attempts: 1,
                detail: None,
            })
            .collect(),
        // No second pass: these reports are built on the host route, which is exactly the one
        // `test()` refuses to re-measure — see the three conditions there.
        http2: Vec::new(),
        baseline: Vec::new(),
        reason: None,
    };

    // Nothing probed: a cached report, whose emptiness is what tells the caller not to persist.
    let empty = report(&[]);
    assert_eq!(empty.degree().total, 0);
    assert!(empty.degree().is_empty());

    // The whole set, everything answered: every group is clear and the ratio is the set size.
    let all: Vec<(usize, ProbeOutcome)> = (0..MVP_TARGETS.len())
        .map(|index| (index, Answered))
        .collect();
    let degree = report(&all).degree();
    assert_eq!(degree.answered, 9);
    assert_eq!(degree.total, 9);
    assert_eq!(degree.ratio(), "9/9");
    assert_eq!(
        degree.clear_groups,
        vec!["Discord", "YouTube", "Google", "Cloudflare"]
    );
    assert!(
        degree.partial_groups.is_empty(),
        "a service that answered in full is whole, not partial"
    );

    // Every YouTube endpoint cut, everything else answered: YouTube is in **neither** list. This
    // is the state a two-state badge could not show and a three-state one must not blur — the
    // numbers are `5/9` here and would be `8/9` for a half-answered YouTube, but only this
    // distinction says whether videos play.
    let youtube_gone: Vec<(usize, ProbeOutcome)> = (0..MVP_TARGETS.len())
        .map(|index| {
            let outcome = if MVP_TARGETS[index].group == "YouTube" {
                Cut
            } else {
                Answered
            };
            (index, outcome)
        })
        .collect();
    let degree = report(&youtube_gone).degree();
    assert_eq!(degree.ratio(), "5/9");
    assert!(
        !degree.clear_groups.iter().any(|group| group == "YouTube"),
        "a service that answered nothing is not whole"
    );
    assert!(
        !degree.partial_groups.iter().any(|group| group == "YouTube"),
        "and it is not partial either — naming it in lowercase would claim half of it worked"
    );

    // One YouTube endpoint cut: the count drops by one *and* YouTube is retracted, because a
    // partial service is not a working service. The groups are compared as sets so the assertion
    // is about membership rather than about target order.
    let partial: Vec<(usize, ProbeOutcome)> = (0..MVP_TARGETS.len())
        .map(|index| {
            let outcome = if MVP_TARGETS[index].key == "youtube-video-redirect" {
                Cut
            } else {
                Answered
            };
            (index, outcome)
        })
        .collect();
    let degree = report(&partial).degree();
    assert_eq!(degree.ratio(), "8/9");
    let clear: HashSet<&str> = degree.clear_groups.iter().map(String::as_str).collect();
    assert!(clear.contains("Discord"));
    assert!(clear.contains("Google"));
    assert!(
        !clear.contains("YouTube"),
        "a service with one endpoint cut is not clear, however many of its others answered"
    );
    // Not clear is not the same as absent: three of YouTube's four endpoints answered, so the
    // group is *partial*, and a degree that dropped it would say the same thing about YouTube
    // half-working and YouTube entirely cut.
    assert_eq!(
        degree.partial_groups,
        vec!["YouTube".to_owned()],
        "the group that lost one endpoint must be reported as partial, not dropped"
    );
    assert!(
        !clear.contains("YouTube") && !degree.partial_groups.iter().any(|group| group == "Discord"),
        "a group is in exactly one of the two lists, or in neither"
    );

    // And the rule is about the whole group, not about the first target seen: a group whose
    // *leading* target fails must be retracted too. Probe order is a configuration detail
    // (§9.4's `targets`) and the verdict must not depend on it.
    let leading: Vec<(usize, ProbeOutcome)> = (0..MVP_TARGETS.len())
        .map(|index| {
            let outcome = if MVP_TARGETS[index].key == "discord-main" {
                Cut
            } else {
                Answered
            };
            (index, outcome)
        })
        .collect();
    let degree = report(&leading).degree();
    assert!(
        !degree.clear_groups.iter().any(|group| group == "Discord"),
        "the first target of a group failing must retract the group: {:?}",
        degree.clear_groups
    );
    assert_eq!(
        degree.partial_groups,
        vec!["Discord".to_owned()],
        "and retracting it from `clear` must move it to `partial`, not lose it"
    );
    assert_eq!(degree.ratio(), "8/9");
}

/// The service suite a WARP node is measured with: one h1 pass, on the caller's route, and the
/// same degree a strategy report would produce from the same probes.
///
/// Three claims, and each is the reason the entry point exists rather than being a thin wrapper
/// around `test()`: it performs **no** strategy work (no cache, no reference, no second pass —
/// the call count and the recorded negotiations are the evidence), it measures **through the
/// route it was given** (a WARP node's whole point is that its traffic leaves by that endpoint),
/// and a cancelled run returns `None` instead of an empty `0/0` that a row could store as a
/// measurement.
#[tokio::test]
async fn the_service_suite_measures_once_on_the_given_route_and_reports_no_observation_when_cancelled()
 {
    let probe = ScriptedProbe::new(vec![answered(); MVP_TARGETS.len()]);
    let tester = ZapretTester::new(probe, config(MVP_TARGETS.len()));
    let route = ProbeRoute::socks(20_813);
    let token = CancellationToken::new();

    let degree = tester
        .service_suite(route, &token)
        .await
        .expect("a completed pass is an observation");
    assert_eq!(degree.ratio(), "9/9");
    assert_eq!(degree.total, 9);
    assert!(
        degree.partial_groups.is_empty(),
        "everything answered, nothing is partial: {:?}",
        degree.partial_groups
    );

    // One request per endpoint, all of them through the tunnel — no reference pass, because
    // there is no direct path to compare a tunnel against.
    assert_eq!(tester.probe.calls(), MVP_TARGETS.len());
    assert!(
        tester.probe.routes().iter().all(|seen| *seen == route),
        "every probe went through the WARP sidecar: {:?}",
        tester.probe.routes()
    );
    assert!(
        tester
            .probe
            .negotiations()
            .iter()
            .all(|seen| *seen == Negotiation::Http1),
        "the suite is a single h1 pass: {:?}",
        tester.probe.negotiations()
    );

    // Cancelled before the pass: `None`, which the caller writes as "no observation" and not as
    // `0/9`. The probe is untouched — a cancelled suite does no I/O.
    let cancelled = CancellationToken::new();
    cancelled.cancel();
    let probe = ScriptedProbe::new(vec![answered(); MVP_TARGETS.len()]);
    let tester = ZapretTester::new(probe, config(MVP_TARGETS.len()));
    assert_eq!(tester.service_suite(route, &cancelled).await, None);
    assert_eq!(tester.probe.calls(), 0);
}

/// A run that never reached the engine has no degree, where a run that reached every endpoint and
/// was cut everywhere has a `0/9` that is a true count.
///
/// The two shapes are one probe marker apart and read completely differently, which is why this is
/// a guard rather than a comment. Every endpoint cut is a strategy that did not do its job:
/// `unreachable`, and `0/9` is an honest measurement of nine endpoints that answered nothing.
/// Every endpoint failing to resolve or to connect is a machine with no usable network: `error`,
/// and there is no measurement to report. `tests4.png` was read as a regression precisely because
/// the second shape was written down as the first — the TUI prints the degree when there is one
/// and the verdict when there is not, so a stored `0/9` reached the reader as a verdict on the
/// strategy. The outcome is taken from [`overall_outcome`] rather than passed in, so the test
/// fails if either half of the pair moves.
///
/// The third shape is ADR-0095's and it is the one that *is* a measurement: every endpoint cut
/// while the controls answered on the machine's own path. It keeps the probes and loses the
/// numbers, because `0/9` is the cell a merely-ineffective strategy gets and the finding here is
/// the opposite of that.
#[test]
fn an_error_has_no_degree_where_an_all_cut_run_has_a_zero_one() {
    let line = |target: TestTarget, outcome: ProbeOutcome| TargetProbe {
        target,
        outcome,
        status: None,
        bytes: 0,
        elapsed_ms: 5000,
        attempts: 1,
        detail: None,
    };
    let report = |kind: ProbeFailureKind, baseline: Vec<TargetProbe>| {
        let probes: Vec<TargetProbe> = MVP_TARGETS
            .iter()
            .map(|target| {
                line(
                    *target,
                    classify(&ProbeResponse::failed(
                        kind,
                        kind.as_str(),
                        Duration::from_secs(5),
                    )),
                )
            })
            .collect();
        ZapretTestReport {
            strategy_id: ZapretStrategyId::new(),
            outcome: overall_outcome(&probes, &baseline),
            from_cache: false,
            route: Some(ProbeRoute::Host),
            probes,
            http2: Vec::new(),
            baseline,
            reason: None,
        }
    };
    // The reference the controls stand for, when it answered.
    let controls_answered: Vec<TargetProbe> = MVP_TARGETS
        .iter()
        .copied()
        .filter(|target| target.control)
        .map(|target| TargetProbe {
            status: Some(200),
            outcome: ProbeOutcome::Answered,
            ..line(target, ProbeOutcome::Answered)
        })
        .collect();

    // Nothing resolved: the probe never left the machine, so there is no verdict on the strategy
    // and no numbers to put beside one.
    let no_dns = report(ProbeFailureKind::Dns, Vec::new());
    assert_eq!(no_dns.outcome, TestOutcome::Error);
    assert_eq!(
        no_dns.probes.len(),
        9,
        "the probes did run, they just failed"
    );
    assert!(
        no_dns.degree().is_empty(),
        "an error is not a measurement: {:?}",
        no_dns.degree()
    );

    // Nothing connected, for the same reason and with the same result.
    let no_connect = report(ProbeFailureKind::Connect, Vec::new());
    assert_eq!(no_connect.outcome, TestOutcome::Error);
    assert!(no_connect.degree().is_empty());

    // Everything connected and everything was cut: this *is* a verdict, and `0/9` is the count it
    // was reached from. Suppressing the degree here would erase a real observation.
    let all_cut = report(ProbeFailureKind::Cut, Vec::new());
    assert_eq!(all_cut.outcome, TestOutcome::Unreachable);
    let degree = all_cut.degree();
    assert_eq!(degree.ratio(), "0/9");
    assert!(!degree.is_empty());
    assert!(degree.clear_groups.is_empty());

    // The same probes with the reference measured: the strategy is why nothing worked, so the
    // row has to read `harmful` — and it can only do that if the degree is empty, because the
    // renderer shows the degree in preference to the verdict whenever there is one.
    let harmful = report(ProbeFailureKind::Cut, controls_answered);
    assert_eq!(harmful.outcome, TestOutcome::Harmful);
    assert_eq!(
        harmful.probes.len(),
        9,
        "the probes did run; the verdict is not about them not running"
    );
    assert!(
        harmful.degree().is_empty(),
        "`0/9` is the cell an ineffective strategy gets, and this one is not that: {:?}",
        harmful.degree()
    );
}

/// The badge the TUI draws abbreviates a clear group by its first letter, so two groups that
/// shared one would be indistinguishable — and the collision would be silent.
///
/// This is the guard rather than a lookup table: a table would be a second copy of the target
/// set that could drift, while this fails the moment a group is added or renamed into a
/// collision and forces the decision to be made deliberately.
#[test]
fn the_target_groups_are_distinct_and_start_with_distinct_letters() {
    // Deduplicated by name first: several targets share a group (`Discord` has three), and the
    // badge is per *group*, so an initial repeated by a second target of the same service is not
    // a collision at all.
    let mut names: Vec<&str> = Vec::new();
    for target in MVP_TARGETS {
        if !names.contains(&target.group) {
            names.push(target.group);
        }
    }
    let mut initials = std::collections::HashSet::new();
    for name in &names {
        let initial = name.chars().next().expect("a group name is never empty");
        assert!(
            initials.insert(initial),
            "two target groups start with {initial:?}; a one-letter badge cannot tell them apart"
        );
    }
    assert_eq!(
        names.len(),
        4,
        "the target set is expected to span four services: {names:?}"
    );
    // A comma in a group name would split into two entries in the persisted list
    // (`neko-store`'s `clear_groups_to_db`), which is why the encoding's guard lives here.
    for name in names {
        assert!(
            !name.contains(','),
            "a group name must not contain a comma: {name:?}"
        );
    }
}

/// Concurrency is bounded by the configuration and the report keeps target order.
#[tokio::test]
async fn probes_run_concurrently_up_to_the_configured_limit() {
    let probe = ConcurrencyProbe::default();
    let mut config = config(MVP_TARGETS.len());
    config.max_parallel = 3;
    let mut tester = ZapretTester::new(probe, config);
    let report = tester
        .test(
            ZapretStrategyId::new(),
            ProbeRoute::Host,
            &CancellationToken::new(),
        )
        .await;

    assert_eq!(report.probes.len(), MVP_TARGETS.len());
    // Sequential would be 1; unbounded would be the whole target set.
    assert_eq!(tester.probe.peak(), 3);
    // `buffered` preserves order, and a report is read line by line against the target list.
    let keys: Vec<&str> = report.probes.iter().map(|probe| probe.target.key).collect();
    let expected: Vec<&str> = MVP_TARGETS.iter().map(|target| target.key).collect();
    assert_eq!(keys, expected);
}

/// A configuration asking for zero concurrency means "one at a time", not "never finish".
#[tokio::test]
async fn a_zero_parallel_limit_still_runs_every_probe() {
    let mut config = config(3);
    config.max_parallel = 0;
    let mut tester = ZapretTester::new(ConcurrencyProbe::default(), config);
    let report = tester
        .test(
            ZapretStrategyId::new(),
            ProbeRoute::Host,
            &CancellationToken::new(),
        )
        .await;
    assert_eq!(report.probes.len(), 3);
    assert_eq!(tester.probe.peak(), 1);
}

/// Jitter stays inside `0..=jitter`, and a zero jitter costs nothing.
#[test]
fn jitter_stays_within_its_bound() {
    assert_eq!(jitter_delay(Duration::ZERO), Duration::ZERO);
    let bound = Duration::from_secs(5);
    for _ in 0..64 {
        assert!(jitter_delay(bound) <= bound);
    }
}

/// The default configuration is §9.4's, and its target set covers the two services the corpus
/// exists for.
#[test]
fn the_default_config_is_the_handbook_one() {
    let config = ZapretTestConfig::default();
    assert_eq!(config.min_interval_per_strategy, Duration::from_secs(60));
    assert_eq!(config.jitter, Duration::from_secs(5));
    assert_eq!(config.range_bytes, 64 * 1024);
    assert_eq!(config.timeout, Duration::from_secs(5));
    // The retry is part of the measurement's definition, not a tuning knob with no default: a
    // configuration that quietly went back to one attempt would put the single-handshake
    // misreport back, which is the defect `ADR-0051` closes.
    assert_eq!(config.attempts_per_target, 2);
    let groups: Vec<&str> = config.targets.iter().map(|target| target.group).collect();
    assert!(groups.contains(&"YouTube"));
    assert!(groups.contains(&"Discord"));
    // A control group is part of the design: a target blocked by an unrelated policy would make
    // the report lie in the other direction.
    assert!(groups.contains(&"Google"));
}

/// The concurrency bound is the reference's, and it is at least the size of the target set.
#[test]
fn the_default_parallelism_covers_the_target_set() {
    let parallel = default_max_parallel();
    assert!((8..=16).contains(&parallel), "{parallel}");
    assert!(
        parallel >= MVP_TARGETS.len().min(16),
        "a target set this small should not queue behind itself: {parallel}"
    );
}
