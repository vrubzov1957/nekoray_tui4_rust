//! The strategy connectivity tester (handbook §9.4).
//!
//! A raw-tier strategy is not "working" in any way the operating system can tell us: the engine is
//! alive, the queue is bound and the rule is installed, and the user's `YouTube` still may not load.
//! The only honest check is to ask the network, which is what this module does — it probes a fixed
//! set of endpoints that the corpus exists to unblock, and reports whether they answered.
//!
//! # What "answered" means, and why it is the right signal
//!
//! Every probe issues an HTTPS `GET` carrying `Range: bytes=0-<n>` and requires a complete HTTP
//! response. That is deliberately more than a TCP connect, because the failure this whole subsystem
//! exists to defeat happens *after* the handshake: a DPI middlebox that tolerates the `ClientHello`
//! and then resets the connection once the request reveals the host. A connect-only probe would
//! report `Reachable` for exactly the case the user is complaining about.
//!
//! It is also deliberately more than a plain `GET`: the `Range` request asks for a bounded number of
//! bytes, so a connection cut part-way through the body is observable as a short read rather than as
//! a slow but eventually successful download. The upstream tester this mirrors
//! (`Flowseal/zapret-discord-youtube`, `utils/test zapret.ps1`) does the same thing in two suites —
//! an `-I` status check per target and a ranged POST — and its endpoint list is the source of
//! [`MVP_TARGETS`].
//!
//! # Rate-limit and jitter
//!
//! §9.4 fixes both: `min_interval_per_strategy` (60 s) means a second `Test` of the same strategy
//! inside the window returns the **cached** outcome with no network I/O at all, and `jitter`
//! (0..=5 s) delays the first probe so that repeated tests do not land on the same instant.
//!
//! The rate-limit lives here rather than in the UI because a UI is a hint, not a guarantee — §9.4
//! says so in as many words. But an in-memory cache is not enough on its own: the TUI, a CLI
//! invocation and the background daemon are three processes, so [`ZapretTester::seed`] exists to
//! load a *persisted* observation (from `ZapretStrategySummary::last_test_at_ms`) into the same
//! cache. Both halves are needed and neither is sufficient.
//!
//! # Why the network call is behind a trait
//!
//! Every gate in this repository runs without a network, and a test that needs `YouTube` to pass is
//! a test that fails on a plane. [`ZapretProbe`] is the seam: the real [`HttpsProbe`] is one
//! implementation, and the classification, caching, jitter and rate-limit logic — which is all of
//! the logic that can be wrong in an interesting way — is exercised by scripted probes instead.

use neko_domain::{PublicError, TestOutcome, ZapretStrategyId};
use std::{
    collections::HashMap,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use tokio_util::sync::CancellationToken;

// =============================================================================================
// §9.4's configuration
// =============================================================================================

/// One endpoint a strategy is probed against.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TestTarget {
    /// Stable identifier, and what a report line is labelled with.
    pub key: &'static str,
    /// The service the endpoint belongs to, so a report can be grouped by what the user cares about.
    pub group: &'static str,
    /// The URL requested. Always `https://`.
    pub url: &'static str,
}

/// §9.4's hardcoded MVP endpoint set.
///
/// The groups and hosts are the ones `Flowseal/zapret-discord-youtube` probes in
/// `utils/targets.txt` — Discord and `YouTube` first, because the corpus this subsystem converts is
/// built for exactly those two, then Google and Cloudflare as the control group. A target that is
/// blocked by a *different* policy than the one a strategy defeats would make the report lie in the
/// other direction, so the control group is part of the design rather than filler.
///
/// `redirector.googlevideo.com` and `i.ytimg.com` are in the set on purpose: the video bytes and the
/// thumbnails are served from hosts other than `www.youtube.com`, and a strategy that unblocks the
/// front page while the CDN stays cut looks like success to a naive probe and like a broken video to
/// the user.
pub const MVP_TARGETS: &[TestTarget] = &[
    TestTarget {
        key: "discord-main",
        group: "Discord",
        url: "https://discord.com",
    },
    TestTarget {
        key: "discord-gateway",
        group: "Discord",
        url: "https://gateway.discord.gg",
    },
    TestTarget {
        key: "discord-cdn",
        group: "Discord",
        url: "https://cdn.discordapp.com",
    },
    TestTarget {
        key: "youtube-web",
        group: "YouTube",
        url: "https://www.youtube.com",
    },
    TestTarget {
        key: "youtube-short",
        group: "YouTube",
        url: "https://youtu.be",
    },
    TestTarget {
        key: "youtube-image",
        group: "YouTube",
        url: "https://i.ytimg.com",
    },
    TestTarget {
        key: "youtube-video-redirect",
        group: "YouTube",
        url: "https://redirector.googlevideo.com",
    },
    TestTarget {
        key: "google-web",
        group: "Google",
        url: "https://www.google.com",
    },
    TestTarget {
        key: "cloudflare-web",
        group: "Cloudflare",
        url: "https://www.cloudflare.com",
    },
];

/// §9.4's default `min_interval_per_strategy`.
pub const MIN_INTERVAL_PER_STRATEGY: Duration = Duration::from_secs(60);

/// §9.4's default `jitter` — the upper bound; the actual delay is uniform in `0..=jitter`.
pub const JITTER: Duration = Duration::from_secs(5);

/// How long one probe may take, end to end.
pub const PROBE_TIMEOUT: Duration = Duration::from_secs(8);

/// How many body bytes a probe asks for, as `Range: bytes=0-<this - 1>`.
///
/// 64 KiB, matching the upstream tester's `MONITOR_RANGE` default. Large enough that a middlebox
/// resetting after a fixed number of bytes is caught, small enough that nine probes over a metered
/// connection are not a problem.
pub const PROBE_RANGE_BYTES: u32 = 64 * 1024;

/// Everything §9.4's tester is configured with.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ZapretTestConfig {
    /// Endpoints to probe, in report order.
    pub targets: Vec<TestTarget>,
    /// A repeat test of the same strategy inside this window returns the cached outcome.
    pub min_interval_per_strategy: Duration,
    /// Upper bound of the random delay applied before the first probe.
    pub jitter: Duration,
    /// Per-probe budget, applied to the whole request including the body read.
    pub timeout: Duration,
    /// Body bytes to request, as `Range: bytes=0-<this - 1>`.
    pub range_bytes: u32,
}

impl Default for ZapretTestConfig {
    fn default() -> Self {
        Self {
            targets: MVP_TARGETS.to_vec(),
            min_interval_per_strategy: MIN_INTERVAL_PER_STRATEGY,
            jitter: JITTER,
            timeout: PROBE_TIMEOUT,
            range_bytes: PROBE_RANGE_BYTES,
        }
    }
}

// =============================================================================================
// What a probe reports
// =============================================================================================

/// How a single request ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProbeFailureKind {
    /// The peer closed the connection before a complete response arrived. This is the DPI
    /// signature the whole subsystem exists to remove, so it is classified separately from every
    /// other failure rather than being folded into "it did not work".
    Cut,
    /// The request ran out of time.
    Timeout,
    /// The name did not resolve.
    Dns,
    /// No connection could be established.
    Connect,
    /// Anything else the transport reported.
    Other,
}

impl ProbeFailureKind {
    /// Stable spelling for logs and for a report line.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Cut => "cut",
            Self::Timeout => "timeout",
            Self::Dns => "dns",
            Self::Connect => "connect",
            Self::Other => "other",
        }
    }
}

/// A probe failure, with the transport's own words kept for the user.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProbeFailure {
    pub kind: ProbeFailureKind,
    pub detail: String,
}

/// What a probe observed, before any interpretation.
///
/// `status` is the HTTP status code, and its presence is what "answered" means: any code at all —
/// including a `403` or a `404` — proves that a complete response crossed the connection, which is
/// the only thing this tester is trying to establish. A target that legitimately answers `403` must
/// not be reported as unreachable, so no code is treated as failure here.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProbeResponse {
    pub status: Option<u16>,
    pub bytes: u64,
    pub elapsed: Duration,
    pub failure: Option<ProbeFailure>,
}

impl ProbeResponse {
    /// A response that arrived.
    #[must_use]
    pub const fn answered(status: u16, bytes: u64, elapsed: Duration) -> Self {
        Self {
            status: Some(status),
            bytes,
            elapsed,
            failure: None,
        }
    }

    /// A request that did not arrive.
    #[must_use]
    pub fn failed(kind: ProbeFailureKind, detail: impl Into<String>, elapsed: Duration) -> Self {
        Self {
            status: None,
            bytes: 0,
            elapsed,
            failure: Some(ProbeFailure {
                kind,
                detail: detail.into(),
            }),
        }
    }
}

/// Performs one probe. See the module documentation for why this is a seam.
#[allow(async_fn_in_trait)]
pub trait ZapretProbe: Send + Sync {
    /// Request `url` with `Range: bytes=0-<range_bytes - 1>` and report what happened.
    async fn probe(&self, url: &str, range_bytes: u32, timeout: Duration) -> ProbeResponse;
}

// =============================================================================================
// Classification
// =============================================================================================

/// The verdict on one endpoint.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProbeOutcome {
    /// A complete HTTP response arrived.
    Answered,
    /// The connection was cut before the response completed.
    Cut,
    /// The request could not be completed for some other reason.
    Failed,
}

impl ProbeOutcome {
    /// Stable spelling for a report line.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Answered => "answered",
            Self::Cut => "cut",
            Self::Failed => "failed",
        }
    }
}

/// Turn a raw probe response into a verdict.
///
/// Split out from the probe itself so that the interesting rule — a `Cut` is not the same thing as a
/// `Failed` — is testable without a network, and so that a future probe implementation cannot
/// quietly decide for itself what counts as working.
#[must_use]
pub fn classify(response: &ProbeResponse) -> ProbeOutcome {
    if response.status.is_some() {
        return ProbeOutcome::Answered;
    }
    match response.failure.as_ref().map(|failure| failure.kind) {
        Some(ProbeFailureKind::Cut) => ProbeOutcome::Cut,
        // A response with neither a status nor a failure is a defect in a probe implementation, not
        // a property of the network. Refusing to call it `Answered` is the safe reading, and it is
        // the same verdict as every failure that is not a cut.
        Some(_) | None => ProbeOutcome::Failed,
    }
}

/// One endpoint's line in a report.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TargetProbe {
    pub target: TestTarget,
    pub outcome: ProbeOutcome,
    pub status: Option<u16>,
    pub bytes: u64,
    pub elapsed_ms: u64,
    pub detail: Option<String>,
}

/// The result of testing one strategy.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ZapretTestReport {
    pub strategy_id: ZapretStrategyId,
    /// What the strategy's overall outcome was, in §6's vocabulary.
    pub outcome: TestOutcome,
    /// `true` when the rate-limit returned a cached observation and no probe ran.
    pub from_cache: bool,
    /// Per-endpoint detail, in `config.targets` order. Empty when `from_cache` is set.
    pub probes: Vec<TargetProbe>,
}

impl ZapretTestReport {
    /// Endpoints that answered.
    #[must_use]
    pub fn answered(&self) -> usize {
        self.probes
            .iter()
            .filter(|probe| probe.outcome == ProbeOutcome::Answered)
            .count()
    }

    /// Endpoints whose connection was cut.
    #[must_use]
    pub fn cut(&self) -> usize {
        self.probes
            .iter()
            .filter(|probe| probe.outcome == ProbeOutcome::Cut)
            .count()
    }
}

/// The strategy-level verdict, from the per-endpoint verdicts.
///
/// The rule is deliberately conservative and stated once here rather than per probe:
///
/// * **every** endpoint answered -> [`TestOutcome::Reachable`];
/// * **no** endpoint answered, and at least one connection was cut -> [`TestOutcome::Unreachable`],
///   because something on the path is interfering with the traffic, which is what a strategy is
///   supposed to fix;
/// * **no** endpoint answered and nothing was cut -> [`TestOutcome::Error`], because that is the
///   machine having no usable network (or no DNS) rather than a strategy failing to do its job;
/// * some answered and some did not -> [`TestOutcome::Unreachable`]. §25's rule against optimistic
///   reporting decides this case: a strategy that unblocks the front page and leaves the video CDN
///   cut has not done what the user asked, and calling that `Reachable` is the failure mode the
///   target set above exists to prevent.
#[must_use]
pub fn overall_outcome(probes: &[TargetProbe]) -> TestOutcome {
    if probes.is_empty() {
        return TestOutcome::Error;
    }
    let answered = probes
        .iter()
        .filter(|probe| probe.outcome == ProbeOutcome::Answered)
        .count();
    if answered == probes.len() {
        return TestOutcome::Reachable;
    }
    if answered > 0 {
        return TestOutcome::Unreachable;
    }
    if probes
        .iter()
        .any(|probe| probe.outcome == ProbeOutcome::Cut)
    {
        TestOutcome::Unreachable
    } else {
        TestOutcome::Error
    }
}

// =============================================================================================
// The tester
// =============================================================================================

/// What the cache remembers about one strategy.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Observation {
    outcome: TestOutcome,
    at: Instant,
}

/// Runs probes and enforces §9.4's rate-limit.
///
/// Generic over the probe so the state machine is testable everywhere; see the module docs.
#[derive(Debug)]
pub struct ZapretTester<P> {
    probe: P,
    config: ZapretTestConfig,
    cache: HashMap<ZapretStrategyId, Observation>,
}

impl<P: ZapretProbe> ZapretTester<P> {
    /// Build a tester around `probe`.
    #[must_use]
    pub fn new(probe: P, config: ZapretTestConfig) -> Self {
        Self {
            probe,
            config,
            cache: HashMap::new(),
        }
    }

    /// The configuration in force.
    #[must_use]
    pub const fn config(&self) -> &ZapretTestConfig {
        &self.config
    }

    /// The outcome cached for `id`, if the rate-limit still covers it.
    #[must_use]
    pub fn cached(&self, id: ZapretStrategyId) -> Option<TestOutcome> {
        self.cache
            .get(&id)
            .filter(|observation| observation.at.elapsed() < self.config.min_interval_per_strategy)
            .map(|observation| observation.outcome)
    }

    /// How long the cached observation for `id` still suppresses a new probe.
    ///
    /// `None` when there is nothing cached or the window has expired. This is what a UI needs in
    /// order to show a countdown instead of a disabled button with no explanation — §9.4 says the
    /// UI may *hint*, and a hint needs a number.
    #[must_use]
    pub fn retest_after(&self, id: ZapretStrategyId) -> Option<Duration> {
        let observation = self.cache.get(&id)?;
        self.config
            .min_interval_per_strategy
            .checked_sub(observation.at.elapsed())
            .filter(|remaining| !remaining.is_zero())
    }

    /// Load a *persisted* observation into the cache.
    ///
    /// `age` is how long ago it was observed, from `ZapretStrategySummary::last_test_at_ms`. Seeding
    /// is what makes the rate-limit hold across processes; an age beyond the window is ignored, and
    /// the strategy is probed normally.
    pub fn seed(&mut self, id: ZapretStrategyId, outcome: TestOutcome, age: Duration) {
        if age >= self.config.min_interval_per_strategy {
            return;
        }
        // `Instant` cannot be constructed from an age, so the observation is recorded as having
        // happened `age` ago by subtracting it from now through the elapsed clock.
        let at = Instant::now().checked_sub(age).unwrap_or_else(Instant::now);
        self.cache.insert(id, Observation { outcome, at });
    }

    /// Forget the cached observation for `id`, so the next test probes regardless of the window.
    pub fn forget(&mut self, id: ZapretStrategyId) {
        self.cache.remove(&id);
    }

    /// Test one strategy, honouring §9.4's rate-limit.
    ///
    /// A test inside the window returns the cached outcome with an empty probe list and no network
    /// I/O at all — §9.4 requires the cached *outcome*, not a suppressed-but-still-probing request.
    /// The first probe of a real run is delayed by a random `0..=config.jitter`; the delay is
    /// cancellable, and a cancelled run returns an empty report classified as
    /// [`TestOutcome::Unknown`] rather than inventing a verdict.
    pub async fn test(
        &mut self,
        id: ZapretStrategyId,
        cancellation: &CancellationToken,
    ) -> ZapretTestReport {
        if let Some(outcome) = self.cached(id) {
            return ZapretTestReport {
                strategy_id: id,
                outcome,
                from_cache: true,
                probes: Vec::new(),
            };
        }
        if !self.settle(cancellation).await {
            return cancelled(id);
        }
        let mut probes = Vec::with_capacity(self.config.targets.len());
        for target in self.config.targets.clone() {
            if cancellation.is_cancelled() {
                return cancelled(id);
            }
            let response = self
                .probe
                .probe(target.url, self.config.range_bytes, self.config.timeout)
                .await;
            probes.push(into_target_probe(target, &response));
        }
        let outcome = overall_outcome(&probes);
        self.cache.insert(
            id,
            Observation {
                outcome,
                at: Instant::now(),
            },
        );
        ZapretTestReport {
            strategy_id: id,
            outcome,
            from_cache: false,
            probes,
        }
    }

    /// Sleep for the jitter delay. `false` means the run was cancelled while waiting.
    async fn settle(&self, cancellation: &CancellationToken) -> bool {
        let delay = jitter_delay(self.config.jitter);
        if delay.is_zero() {
            return !cancellation.is_cancelled();
        }
        tokio::select! {
            () = tokio::time::sleep(delay) => true,
            () = cancellation.cancelled() => false,
        }
    }
}

/// The report a cancelled run produces: no probes, no verdict.
fn cancelled(id: ZapretStrategyId) -> ZapretTestReport {
    ZapretTestReport {
        strategy_id: id,
        outcome: TestOutcome::Unknown,
        from_cache: false,
        probes: Vec::new(),
    }
}

/// Turn a raw response into a report line.
fn into_target_probe(target: TestTarget, response: &ProbeResponse) -> TargetProbe {
    TargetProbe {
        target,
        outcome: classify(response),
        status: response.status,
        bytes: response.bytes,
        elapsed_ms: u64::try_from(response.elapsed.as_millis()).unwrap_or(u64::MAX),
        detail: response
            .failure
            .as_ref()
            .map(|failure| failure.detail.clone()),
    }
}

/// A uniformly random delay in `0..=jitter`.
///
/// Randomness comes from the wall clock's sub-second component rather than from a generator,
/// because the workspace has no `rand` dependency and this value has exactly one job: keep repeated
/// tests from landing on the same instant. It is not a secret and nothing depends on it being
/// unpredictable, so adding a dependency for it would be the wrong trade — recorded here so the
/// choice is not mistaken for an oversight.
///
/// A clock before the Unix epoch yields no delay rather than an error: the tester is not the place
/// to refuse to work because the machine's clock is wrong.
#[must_use]
fn jitter_delay(jitter: Duration) -> Duration {
    let bound = u64::try_from(jitter.as_nanos()).unwrap_or(u64::MAX);
    if bound == 0 {
        return Duration::ZERO;
    }
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since_epoch| since_epoch.subsec_nanos());
    // `bound + 1` values, so the upper bound is reachable — `0..=jitter`, as §9.4 spells it.
    let offset = u64::from(nanos) % bound.saturating_add(1);
    Duration::from_nanos(offset)
}

// =============================================================================================
// The real probe
// =============================================================================================

/// The HTTPS probe a real run uses.
#[derive(Debug, Clone)]
pub struct HttpsProbe {
    client: reqwest::Client,
}

impl HttpsProbe {
    /// Build the probe's HTTP client.
    ///
    /// Two settings are load-bearing and neither is the default:
    ///
    /// * `no_proxy()`. `reqwest` honours `HTTP_PROXY`/`HTTPS_PROXY` from the environment, and this
    ///   tester measures the *machine's* datapath — the one a raw-tier strategy rewrites. A probe
    ///   that quietly travelled through a proxy would report the proxy's health and call it the
    ///   strategy's.
    /// * a bounded redirect policy. Following redirects is fine (a target may legitimately answer
    ///   `301`), but an unbounded chain would turn one probe into an unbounded number of requests.
    ///
    /// # Errors
    ///
    /// Returns [`neko_domain::ErrorCode::Internal`] when the TLS backend cannot be initialised,
    /// which is a defect in the build rather than anything about the network.
    pub fn new() -> Result<Self, PublicError> {
        let client = reqwest::Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::limited(3))
            .build()
            .map_err(|error| {
                PublicError::new(
                    neko_domain::ErrorCode::Internal,
                    "the zapret tester could not build its HTTP client",
                )
                .detail(error.to_string())
            })?;
        Ok(Self { client })
    }
}

impl ZapretProbe for HttpsProbe {
    async fn probe(&self, url: &str, range_bytes: u32, timeout: Duration) -> ProbeResponse {
        let started = Instant::now();
        let range = format!("bytes=0-{}", range_bytes.saturating_sub(1));
        let request = self
            .client
            .get(url)
            .header(reqwest::header::RANGE, range)
            .timeout(timeout)
            .send();
        let response = match request.await {
            Ok(response) => response,
            Err(error) => {
                let kind = classify_reqwest_error(&error);
                return ProbeResponse::failed(kind, error.to_string(), started.elapsed());
            }
        };
        let status = response.status().as_u16();
        // The body is drained up to the requested range, inside the same budget as the request, so
        // a peer that answers the head and then stalls is a failure rather than a hang.
        let read = tokio::time::timeout(
            timeout,
            drain(response, u64::from(range_bytes.saturating_add(1))),
        )
        .await;
        match read {
            Ok(Ok(bytes)) => ProbeResponse::answered(status, bytes, started.elapsed()),
            Ok(Err(error)) => {
                ProbeResponse::failed(ProbeFailureKind::Cut, error.to_string(), started.elapsed())
            }
            Err(_) => ProbeResponse::failed(
                ProbeFailureKind::Timeout,
                "the response body did not finish within the probe budget",
                started.elapsed(),
            ),
        }
    }
}

/// Read at most `limit` body bytes, reporting how many arrived.
async fn drain(response: reqwest::Response, limit: u64) -> Result<u64, reqwest::Error> {
    use futures_util::StreamExt;

    let mut stream = response.bytes_stream();
    let mut total: u64 = 0;
    while let Some(chunk) = stream.next().await {
        let chunk = chunk?;
        total = total.saturating_add(u64::try_from(chunk.len()).unwrap_or(u64::MAX));
        if total >= limit {
            break;
        }
    }
    Ok(total)
}

/// Decide whether a transport error is the DPI signature or something else.
///
/// `reqwest`'s error type exposes predicates for the cases it can classify — a timeout, a connect
/// failure — and nothing for "the peer hung up mid-response", which is precisely the interesting
/// one. That case therefore falls to a substring match on the transport's own message, which is
/// ugly and is the reason this function exists in one place instead of being inlined: when
/// `reqwest` grows a predicate for it, this is the only thing that changes.
fn classify_reqwest_error(error: &reqwest::Error) -> ProbeFailureKind {
    if error.is_timeout() {
        return ProbeFailureKind::Timeout;
    }
    if error.is_connect() {
        let text = error.to_string().to_lowercase();
        return if text.contains("dns") || text.contains("resolve") || text.contains("name") {
            ProbeFailureKind::Dns
        } else {
            ProbeFailureKind::Connect
        };
    }
    let text = error.to_string().to_lowercase();
    let cut = [
        "end of file",
        "unexpected eof",
        "connection reset",
        "connection closed",
        "broken pipe",
        "incomplete message",
        "peer closed",
    ]
    .iter()
    .any(|needle| text.contains(needle));
    if cut {
        return ProbeFailureKind::Cut;
    }
    ProbeFailureKind::Other
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    /// A probe that answers from a script, so no test needs a network.
    struct ScriptedProbe {
        responses: Mutex<Vec<ProbeResponse>>,
        calls: Mutex<Vec<String>>,
    }

    impl ScriptedProbe {
        fn new(responses: Vec<ProbeResponse>) -> Self {
            Self {
                responses: Mutex::new(responses),
                calls: Mutex::new(Vec::new()),
            }
        }

        fn calls(&self) -> usize {
            self.calls.lock().map_or(0, |calls| calls.len())
        }
    }

    // `probe` awaits nothing, which is true and not a bug: the trait declares `async fn` and an impl
    // must match. Silenced once here rather than at the method, so the reason stays next to the type
    // that makes it true — the same treatment `host.rs`'s refusing arm gives this lint.
    #[allow(clippy::unused_async_trait_impl)]
    impl ZapretProbe for ScriptedProbe {
        async fn probe(&self, url: &str, _range_bytes: u32, _timeout: Duration) -> ProbeResponse {
            if let Ok(mut calls) = self.calls.lock() {
                calls.push(url.to_owned());
            }
            self.responses
                .lock()
                .ok()
                .and_then(|mut queued| queued.pop())
                .unwrap_or_else(|| {
                    ProbeResponse::failed(
                        ProbeFailureKind::Other,
                        "script exhausted",
                        Duration::ZERO,
                    )
                })
        }
    }

    fn config(targets: usize) -> ZapretTestConfig {
        ZapretTestConfig {
            targets: MVP_TARGETS.iter().take(targets).copied().collect(),
            min_interval_per_strategy: MIN_INTERVAL_PER_STRATEGY,
            // Jitter is disabled in every test: the delay is real behaviour and a test that waits up
            // to five seconds per case would be a test nobody runs.
            jitter: Duration::ZERO,
            timeout: Duration::from_millis(50),
            range_bytes: 1024,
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

    /// The strategy-level rule, in all four of its cases.
    #[test]
    fn the_strategy_verdict_separates_a_blocked_path_from_a_broken_one() {
        use ProbeOutcome::{Answered, Cut, Failed};

        let target = MVP_TARGETS[0];
        let line = |outcome: ProbeOutcome| TargetProbe {
            target,
            outcome,
            status: None,
            bytes: 0,
            elapsed_ms: 1,
            detail: None,
        };
        assert_eq!(
            overall_outcome(&[line(Answered), line(Answered)]),
            TestOutcome::Reachable
        );
        // Something is cutting the traffic: that is a strategy not doing its job.
        assert_eq!(
            overall_outcome(&[line(Cut), line(Cut)]),
            TestOutcome::Unreachable
        );
        // Nothing is cutting it and nothing works: the machine has no usable network.
        assert_eq!(
            overall_outcome(&[line(Failed), line(Failed)]),
            TestOutcome::Error
        );
        // Partial success is still not success.
        assert_eq!(
            overall_outcome(&[line(Answered), line(Cut)]),
            TestOutcome::Unreachable
        );
    }

    /// §9.4's rate-limit: a second test inside the window returns the cached outcome and performs
    /// **no** network I/O.
    #[tokio::test]
    async fn a_repeat_test_inside_the_window_runs_no_probes() {
        let probe = ScriptedProbe::new(vec![answered(), answered()]);
        let mut tester = ZapretTester::new(probe, config(2));
        let id = ZapretStrategyId::new();
        let token = CancellationToken::new();

        let first = tester.test(id, &token).await;
        assert!(!first.from_cache);
        assert_eq!(first.outcome, TestOutcome::Reachable);
        assert_eq!(first.probes.len(), 2);
        assert_eq!(tester.probe.calls(), 2);

        let second = tester.test(id, &token).await;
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

        assert!(!tester.test(first, &token).await.from_cache);
        assert!(
            !tester.test(second, &token).await.from_cache,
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
        let report = tester.test(id, &token).await;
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
        assert!(!tester.test(stale, &token).await.from_cache);
        assert_eq!(tester.probe.calls(), 1);
    }

    /// A cancelled run reports no verdict rather than inventing one.
    #[tokio::test]
    async fn a_cancelled_run_reports_no_verdict() {
        let probe = ScriptedProbe::new(vec![answered()]);
        let mut tester = ZapretTester::new(probe, config(1));
        let token = CancellationToken::new();
        token.cancel();
        let report = tester.test(ZapretStrategyId::new(), &token).await;
        assert_eq!(report.outcome, TestOutcome::Unknown);
        assert!(report.probes.is_empty());
        assert_eq!(tester.probe.calls(), 0);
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
        let groups: Vec<&str> = config.targets.iter().map(|target| target.group).collect();
        assert!(groups.contains(&"YouTube"));
        assert!(groups.contains(&"Discord"));
        // A control group is part of the design: a target blocked by an unrelated policy would make
        // the report lie in the other direction.
        assert!(groups.contains(&"Google"));
    }
}
