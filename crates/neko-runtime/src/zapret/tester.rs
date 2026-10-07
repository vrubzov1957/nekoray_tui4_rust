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
//! # Where a probe's bytes have to go, and why that changed
//!
//! A verdict is only about a strategy if the request actually met the engine running it, and for as
//! long as the engine was a host process that was free: `winws` and a host `nfqws` intercept the
//! machine's own traffic, so an ordinary HTTPS request from this process traversed the strategy
//! under test. The container placement (ADR-0044) removed that, silently. An exit's `nfqws` and its
//! nftables rule live inside the container's network namespace, so nothing on the host steers, and a
//! plain request never meets an engine whatever the caller believes is running — every strategy then
//! scores the *direct* path's result under its own name.
//!
//! [`ProbeRoute`] is that fact made explicit: a probe is told where to send its bytes, and the
//! SOCKS route sends them into the exit's namespace, where the rule and the engine are. The route is
//! a parameter of the run rather than a property of the probe because the same probe measures both
//! placements.
//!
//! # Why the network call is behind a trait
//!
//! Every gate in this repository runs without a network, and a test that needs `YouTube` to pass is
//! a test that fails on a plane. [`ZapretProbe`] is the seam: the real [`HttpsProbe`] is one
//! implementation, and the classification, caching, jitter and rate-limit logic — which is all of
//! the logic that can be wrong in an interesting way — is exercised by scripted probes instead.

use neko_domain::{PublicError, TestOutcome, ZapretStrategyId, ZapretTestDegree};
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

/// How long one probe may take, end to end — DNS, connect, TLS, headers and the body read.
///
/// **5 s is the reference tester's value, not a round number.** `Flowseal/zapret-discord-youtube`
/// runs two suites and this probe is shaped like the second one: a `Range` request that expects a
/// real transfer, rather than the first suite's bare `-I`. The second suite budgets
/// `$dpiTimeoutSeconds = 5`, the first `$standardCurlTimeout = 4`, and the larger of the two is the
/// right one here because a false "unreachable" is the failure mode this tester must not produce.
///
/// It is one budget for the **whole** exchange, which is what the reference's `-m` is. Its separate
/// `--connect-timeout` is deliberately **not** mirrored, and that is a measured decision rather than
/// an omission: `reqwest`'s `connect_timeout` also bounds the TLS handshake, because the handshake
/// happens inside its connector, so a 3 s budget there killed a `gateway.discord.gg` handshake that
/// normally takes 350 ms and reported a working host as cut. curl's `--connect-timeout` covers the
/// TCP connect only, so there is no faithful way to copy the flag — and the desync this tester
/// exists to observe is precisely what makes a handshake slow.
pub const PROBE_TIMEOUT: Duration = Duration::from_secs(5);

/// How many body bytes a probe asks for, as `Range: bytes=0-<this - 1>`.
///
/// 64 KiB, matching the upstream tester's `MONITOR_RANGE` default. Large enough that a middlebox
/// resetting after a fixed number of bytes is caught, small enough that nine probes over a metered
/// connection are not a problem.
pub const PROBE_RANGE_BYTES: u32 = 64 * 1024;

/// How many times an endpoint that did not answer is tried again, including the first attempt.
///
/// **This is the reference tester's accuracy mechanism, expressed with the tools this crate has.**
/// `Flowseal/zapret-discord-youtube` probes every host **three times** — `--http1.1`, `--tlsv1.2` and
/// `--tlsv1.3` — and treats a host as `OK` when **any** variant answered; its own README counts a
/// configuration as working on that basis. The variants are not three measurements of three
/// questions: they are three independent handshakes, and the reason there are three is that a single
/// handshake through a desync engine is a coin flip. `--dpi-desync-fake` and `hostfakesplit` insert
/// packets whose acceptance depends on a race with the DPI's own reassembly, so a working strategy
/// still loses an endpoint now and then — measured here, a strategy that answered 9 of 9 in twelve
/// consecutive runs answered 7 of 9 in the thirteenth.
///
/// One sample therefore answers the wrong question about one run in ten, which is exactly the class
/// of wrong answer the user reported (`alt9` marked broken while `YouTube` loaded through it). A
/// second attempt on the endpoints that did not answer removes most of it: an endpoint is reported
/// `cut` only when **every** attempt was cut.
///
/// `reqwest` cannot pin a TLS version or an HTTP version per request, so the reference's three
/// variants are not expressible here and a repeat of the same request is what stands in for them.
/// That is a real divergence and it is recorded in `ADR-0051`; the statistical effect is the same,
/// because what defeats the flakiness is the number of independent handshakes, not their variety.
///
/// Two rather than three because the second attempt already answers the question the first one got
/// wrong: at a measured per-attempt failure rate near 0.1 the residual is about 1%, and a third
/// attempt costs another full [`PROBE_TIMEOUT`] on every endpoint a blocked strategy has — which is
/// the common case for the strategies a sweep exists to rank.
///
/// The two attempts are issued in **separate waves**, not back to back inside one target's future;
/// see [`ZapretTester::probe_all`]. That matters because the failures are correlated: the measured
/// per-run failure rate is far above what independent samples would give, and a retry fired into the
/// same burst repeats the first attempt's conditions. What makes a second attempt worth a second
/// budget is that it is a second *sample*, and a wave is what makes it one.
pub const ATTEMPTS_PER_TARGET: u32 = 2;

/// How many probes may be in flight at once, when the caller does not say.
///
/// The reference runs every target through a runspace pool sized
/// `min(16, max(8, ProcessorCount * 2))`, and the shape matters more than the number: the targets
/// are independent, so running them one at a time makes the report cost the **sum** of their
/// budgets. With [`PROBE_TIMEOUT`] at 5 s and nine targets that is 45 s of waiting for an answer
/// that a parallel run delivers in one budget — and the reference's own endpoint list is larger
/// still.
///
/// The floor of 8 is the reference's, and it is not arbitrary either: the target set is nine
/// endpoints, so anything below that leaves part of the set queued behind another probe for no
/// reason on a machine that has cores to spare.
#[must_use]
pub fn default_max_parallel() -> usize {
    let cores = std::thread::available_parallelism().map_or(1, std::num::NonZeroUsize::get);
    cores.saturating_mul(2).clamp(8, 16)
}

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
    /// How many times an endpoint that did not answer is tried again, first attempt included. Zero
    /// and one both mean "one attempt". See [`ATTEMPTS_PER_TARGET`].
    pub attempts_per_target: u32,
    /// How many probes may be in flight at once. Zero is treated as one.
    pub max_parallel: usize,
}

impl Default for ZapretTestConfig {
    fn default() -> Self {
        Self {
            targets: MVP_TARGETS.to_vec(),
            min_interval_per_strategy: MIN_INTERVAL_PER_STRATEGY,
            jitter: JITTER,
            timeout: PROBE_TIMEOUT,
            range_bytes: PROBE_RANGE_BYTES,
            attempts_per_target: ATTEMPTS_PER_TARGET,
            max_parallel: default_max_parallel(),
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
    ///
    /// A request that spent its whole budget **after** the connection was established lands here
    /// too: that is the same thing the middlebox does, observed a different way, and it is what the
    /// reference tester calls `LIKELY_BLOCKED`. See [`classify_reqwest_error`].
    Cut,
    /// The request ran out of time in a way that says nothing about the path: the peer was never
    /// reached (that is [`Self::Connect`]), or a response arrived and its body then stalled.
    ///
    /// Deliberately **not** where a stalled exchange lands — a bare timeout used to be classified
    /// here, which made "the strategy did not unblock this" indistinguishable from "this machine's
    /// network is broken".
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

// =============================================================================================
// How a probe reaches the engine
// =============================================================================================

/// Where a probe's bytes are sent — the fact that decides whether they meet an engine at all.
///
/// See the module documentation for why this exists. In one line: the container placement moved the
/// engine into a network namespace, so a probe has to be *routed* into that namespace rather than
/// hoping to share a stack with it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProbeRoute {
    /// The host's own network stack — where the deprecated per-platform engine steers.
    ///
    /// Still a real route rather than a legacy afterthought. It is the placement the raw tier falls
    /// back to on a machine with no container runtime, and its whole mechanism is intercepting this
    /// process's traffic, so this is the route that measures it. It is also the route a machine with
    /// nothing steering takes, which reports the direct path: an honest answer to "what does this
    /// machine do right now", and one the outcome vocabulary already separates from "a strategy
    /// failed" (`Error` rather than `Unreachable`).
    Host,
    /// The SOCKS5 listener a container exit publishes on `127.0.0.1:<port>`.
    ///
    /// The **port** rather than a formatted address, because the published port is the exit's
    /// identity everywhere else in this subsystem and a route carrying a string would be a second
    /// place for the `127.0.0.1` spelling to drift out of step with `ZapretExit::endpoint`.
    Socks(u16),
}

impl ProbeRoute {
    /// The route through the exit published on `port`.
    #[must_use]
    pub const fn socks(port: u16) -> Self {
        Self::Socks(port)
    }

    /// The loopback address a client dials, or `None` on the host route.
    #[must_use]
    pub fn endpoint(self) -> Option<String> {
        match self {
            Self::Host => None,
            Self::Socks(port) => Some(format!("127.0.0.1:{port}")),
        }
    }

    /// The proxy URL this route configures a client with, or `None` on the host route.
    ///
    /// `socks5h` and not `socks5`, and the `h` is load-bearing: it makes the **proxy** resolve the
    /// name, so the DNS query is issued inside the container's namespace and travels the path the
    /// connection does. `socks5` would resolve the name here, on the host, and hand the exit an
    /// address — leaking the query onto exactly the path this subsystem exists to repair, and
    /// possibly resolving to an address the exit would not have chosen. The exit is given a resolver
    /// of its own (`exit::ExitRun::resolver`) for the same reason.
    #[must_use]
    pub fn proxy_url(self) -> Option<String> {
        self.endpoint()
            .map(|endpoint| format!("socks5h://{endpoint}"))
    }

    /// One line naming where a verdict was measured, for a report that has to be read honestly.
    ///
    /// The same argument [`HttpsProbe::DESCRIPTION`] makes about the TLS stack: a verdict is a
    /// verdict about a path as well as a client, and a user comparing two strategies needs to know
    /// which path produced the numbers. This is what a caller puts on the report.
    #[must_use]
    pub fn describe(self) -> String {
        match self {
            Self::Host => "the host's own stack".to_owned(),
            Self::Socks(port) => format!("the exit at 127.0.0.1:{port}"),
        }
    }
}

/// Performs one probe. See the module documentation for why this is a seam.
#[allow(async_fn_in_trait)]
pub trait ZapretProbe: Send + Sync {
    /// Request `url` with `Range: bytes=0-<range_bytes - 1>` **through `route`**, and report what
    /// happened.
    ///
    /// The route is a parameter rather than a property of the implementation because it is a
    /// property of the *run*: one probe measures a container exit and a host engine, and which of
    /// the two is in play is a decision the caller makes per test. See [`ProbeRoute`].
    async fn probe(
        &self,
        route: ProbeRoute,
        url: &str,
        range_bytes: u32,
        timeout: Duration,
    ) -> ProbeResponse;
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
    /// How many attempts this endpoint took, first one included.
    ///
    /// Carried rather than left implicit because it is part of what the verdict *is*: `answered` on
    /// the second attempt and `answered` on the first are different observations about the path, and
    /// an endpoint reported `cut` only after every attempt failed is a stronger claim than one that
    /// failed once. A report that showed the numbers without the attempt count would make the two
    /// indistinguishable — see [`ATTEMPTS_PER_TARGET`].
    ///
    /// The `status`, `bytes` and `elapsed_ms` beside it describe the attempt that **produced the
    /// verdict**, which is the answering one when there is one. A retried endpoint therefore reports
    /// the time of the attempt that worked, not the time the endpoint cost.
    pub attempts: u32,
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
    /// Where the probes were sent, or `None` when none ran.
    ///
    /// Carried on the report rather than left to the caller because it is half of what a verdict
    /// *means*: "this strategy scores 2 of 9" and "this strategy scores 2 of 9 measured through the
    /// exit at `127.0.0.1:2081`" are different claims, and the second is the one a user comparing
    /// strategies needs. `None` exactly when `from_cache` is set or the run was cancelled — the
    /// states in which no probe was issued and naming a path would be inventing one.
    pub route: Option<ProbeRoute>,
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

    /// The measurement behind [`Self::outcome`], in the shape a row and a database column need.
    ///
    /// Derived here rather than in each caller because "which groups came back whole" is a rule
    /// about *this* target set, and a caller that recomputed it would be a second source of truth
    /// for a question the report can already answer. A cached report performed no probe, so its
    /// degree is empty by construction — the caller that skips persisting a cached observation must
    /// skip persisting its degree too, which is why this returns a value rather than an `Option`:
    /// the emptiness is visible at the call site instead of hidden behind a `None` that reads like
    /// "no measurement exists".
    ///
    /// A group counts as clear only when **every** one of its targets answered — the same rule
    /// [`overall_outcome`] applies to the strategy as a whole, and the only reading under which the
    /// label means what a user takes it to mean. The check is deliberately order-independent: the
    /// probe order is a configuration detail, and a verdict that changed when `targets` was
    /// reordered would be a verdict about the configuration rather than about the network.
    ///
    /// A group that answered **some** of its targets lands in `partial_groups` instead. Three states
    /// rather than two, because the measurement has three: a group that came back half-way is a
    /// different observation from one that did not come back at all, and the badge built from these
    /// two lists is the only place that difference reaches a user. A group whose targets all failed
    /// appears in neither list.
    ///
    /// Both lists are built in one pass over the probes so that the disjointness is structural: each
    /// group is classified once, by a `match` whose arms are the three cases, rather than by two
    /// independent filters that a later edit could make overlap.
    ///
    /// A report whose verdict is [`TestOutcome::Error`] has an **empty** degree, whatever the probes
    /// counted. `Error` means every probe failed without any of them being cut — see
    /// [`overall_outcome`] — which is a run that never reached the engine and therefore measured
    /// nothing about the strategy. Returning `0/9` for it would put a number where the honest answer
    /// is "no measurement happened": `9` claims nine endpoints were exercised, and the row then
    /// reads as a strategy that blocks everything, which is a verdict nobody reached. The empty
    /// degree is also what makes the store drop the column (it reads `test_total == 0` as "no
    /// observation") and the TUI fall back to the verdict, so `error` is what a reader sees.
    #[must_use]
    pub fn degree(&self) -> ZapretTestDegree {
        if self.outcome == TestOutcome::Error {
            return ZapretTestDegree {
                answered: 0,
                total: 0,
                clear_groups: Vec::new(),
                partial_groups: Vec::new(),
            };
        }
        let mut groups: Vec<&str> = Vec::new();
        for probe in &self.probes {
            if !groups.contains(&probe.target.group) {
                groups.push(probe.target.group);
            }
        }
        let mut clear_groups: Vec<String> = Vec::new();
        let mut partial_groups: Vec<String> = Vec::new();
        for group in groups {
            let answered = self
                .probes
                .iter()
                .filter(|probe| probe.target.group == group)
                .filter(|probe| probe.outcome == ProbeOutcome::Answered)
                .count();
            let total = self
                .probes
                .iter()
                .filter(|probe| probe.target.group == group)
                .count();
            match (answered, total) {
                // A group with no probe at all cannot happen — `groups` was built from the probes —
                // so the arm is unreachable rather than defensive, and classifying it as neither
                // clear nor partial is the only reading that invents nothing.
                (0, _) => {}
                (answered, total) if answered == total => clear_groups.push(group.to_owned()),
                _ => partial_groups.push(group.to_owned()),
            }
        }
        ZapretTestDegree {
            answered: u32::try_from(self.answered()).unwrap_or(u32::MAX),
            total: u32::try_from(self.probes.len()).unwrap_or(u32::MAX),
            clear_groups,
            partial_groups,
        }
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

    /// The report §9.4's rate-limit produces: the remembered outcome, no probes, no I/O.
    ///
    /// Public, and separate from [`Self::test`], because a caller may have **side effects it must
    /// not incur for a cached answer**. The service that drives this tester starts a container exit
    /// before a real probe — that is where the engine is — and starting one to measure nothing is
    /// the opposite of what §9.4's window means. Such a caller asks [`Self::cached`] first and
    /// builds the report with this, which keeps the shape of a cached report in one place instead of
    /// letting each caller assemble one and drift.
    #[must_use]
    pub fn cached_report(&self, id: ZapretStrategyId, outcome: TestOutcome) -> ZapretTestReport {
        ZapretTestReport {
            strategy_id: id,
            outcome,
            from_cache: true,
            // No probe ran, so there is no path to name. `from_cache` already says why.
            route: None,
            probes: Vec::new(),
        }
    }

    /// Test one strategy through `route`, honouring §9.4's rate-limit.
    ///
    /// A test inside the window returns the cached outcome with an empty probe list and no network
    /// I/O at all — §9.4 requires the cached *outcome*, not a suppressed-but-still-probing request.
    /// `route` is therefore not consulted on that path; it decides where the probes go when they do
    /// run, and appears on the report as the path the verdict is about.
    ///
    /// The first probe of a real run is delayed by a random `0..=config.jitter`; the delay is
    /// cancellable, and a cancelled run returns an empty report classified as
    /// [`TestOutcome::Unknown`] rather than inventing a verdict.
    ///
    /// The probes themselves run **concurrently**, up to `config.max_parallel` at a time, because
    /// the targets are independent and running them in sequence makes the report cost the sum of
    /// their budgets — see [`default_max_parallel`]. `buffered` is used rather than
    /// `buffer_unordered` so the report keeps `config.targets` order: a user comparing two
    /// strategies reads the same line in the same place.
    pub async fn test(
        &mut self,
        id: ZapretStrategyId,
        route: ProbeRoute,
        cancellation: &CancellationToken,
    ) -> ZapretTestReport {
        if let Some(outcome) = self.cached(id) {
            return self.cached_report(id, outcome);
        }
        if !self.settle(cancellation).await {
            return cancelled(id);
        }
        let probes = self.probe_all(route, cancellation).await;
        // A run cancelled part-way reports no verdict. The probes already in flight are allowed to
        // finish rather than being dropped mid-request: dropping them would leave their connections
        // half-closed, and one budget is the whole cost of waiting.
        if cancellation.is_cancelled() {
            return cancelled(id);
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
            route: Some(route),
            probes,
        }
    }

    /// Run every target's probe through `route`, in **waves**, and retry the ones that did not
    /// answer in a wave of their own — see [`ATTEMPTS_PER_TARGET`].
    ///
    /// The first wave is every target, at most `max_parallel` at a time, in target order. A second
    /// wave is then made of exactly the endpoints whose first attempt did not answer, and it starts
    /// only after the first wave has drained.
    ///
    /// ## Why the retry is a wave and not a loop inside one endpoint's future
    ///
    /// It used to be a loop, which meant attempt 2 ran **while the other eight first attempts were
    /// still in flight** — and that is the wrong moment to re-try anything, because the thing it is
    /// re-trying is a handshake through a container exit whose engine is injecting fake packets on
    /// every connection. The failures are correlated, not independent: `2:general ALT` measured on
    /// 2026-10-07 lost `discord-gateway`, `youtube-video-redirect` **and** `cloudflare-web` on the
    /// same attempt and recovered all three on the next one, which is a burst, not three coins. A
    /// retry issued into the same burst is the same coin.
    ///
    /// A wave buys two things a loop does not. The retry runs against a quiet exit, so it is a
    /// second sample rather than a repeat of the first one's conditions; and the wave boundary makes
    /// "the retry happened after the rest finished" a property the run has, instead of a hope about
    /// scheduling. It costs nothing that the loop did not: a healthy endpoint is still probed once,
    /// and the extra budget is still paid only by endpoints that did not answer.
    async fn probe_all(
        &self,
        route: ProbeRoute,
        cancellation: &CancellationToken,
    ) -> Vec<TargetProbe> {
        let attempts = self.config.attempts_per_target.max(1);
        let mut settled = self
            .probe_wave(&self.config.targets, route, cancellation)
            .await;

        for attempt in 2..=attempts {
            let pending: Vec<TestTarget> = settled
                .iter()
                .filter(|line| line.outcome != ProbeOutcome::Answered)
                .map(|line| line.target)
                .collect();
            if pending.is_empty() {
                break;
            }
            for line in self.probe_wave(&pending, route, cancellation).await {
                // Replaced in place so the report keeps target order, and the attempt count is the
                // one that produced this line. A cancelled retry contributes no line at all, so the
                // previous attempt's verdict stands rather than being overwritten by nothing.
                if let Some(slot) = settled
                    .iter_mut()
                    .find(|slot| slot.target.key == line.target.key)
                {
                    *slot = TargetProbe {
                        attempts: attempt,
                        ..line
                    };
                }
            }
        }
        settled
    }

    /// Probe every target in `targets` once, at most `max_parallel` at a time, in target order.
    ///
    /// A target whose probe never ran — the run was cancelled first — contributes no line, and the
    /// caller keeps whatever it already had for that target. A probe that never ran is not a probe
    /// that failed, and inventing a verdict for it is what [`fn cancelled`] exists to prevent.
    async fn probe_wave(
        &self,
        targets: &[TestTarget],
        route: ProbeRoute,
        cancellation: &CancellationToken,
    ) -> Vec<TargetProbe> {
        use futures_util::StreamExt;

        // `max(1)`: a configuration asking for zero concurrency means "one at a time", not "never
        // finish". A zero would make `buffered` panic, which is not a failure a config field should
        // be able to cause.
        let parallel = self.config.max_parallel.max(1);
        let mut stream = futures_util::stream::iter(targets.iter().copied().map(|target| {
            let cancellation = cancellation;
            async move { self.probe_once(target, route, cancellation).await }
        }))
        .buffered(parallel);
        let mut lines = Vec::with_capacity(targets.len());
        while let Some(line) = stream.next().await {
            if let Some(line) = line {
                lines.push(line);
            }
        }
        lines
    }

    /// Probe one target exactly once. `None` means the run was cancelled before the request went out.
    ///
    /// Every failure kind is retried, and that is deliberate: the rule is "an endpoint that did not
    /// answer is tried again", and carving out exceptions would make the retry a judgement about
    /// *why* it did not answer — a judgement the classification deliberately refuses to make where it
    /// cannot (see [`classify_transport_error`]). Retrying costs one budget; it cannot turn a failure
    /// into a success, because only an answered response is an answer.
    async fn probe_once(
        &self,
        target: TestTarget,
        route: ProbeRoute,
        cancellation: &CancellationToken,
    ) -> Option<TargetProbe> {
        if cancellation.is_cancelled() {
            return None;
        }
        let response = self
            .probe
            .probe(
                route,
                target.url,
                self.config.range_bytes,
                self.config.timeout,
            )
            .await;
        Some(into_target_probe(target, &response, 1))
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
        // A cancelled run may have issued some probes before the token was set, but it reports no
        // verdict at all, so naming the route would attach a path to an answer that does not exist.
        route: None,
        probes: Vec::new(),
    }
}

/// Turn a raw response into a report line.
fn into_target_probe(target: TestTarget, response: &ProbeResponse, attempts: u32) -> TargetProbe {
    TargetProbe {
        target,
        outcome: classify(response),
        status: response.status,
        bytes: response.bytes,
        elapsed_ms: u64::try_from(response.elapsed.as_millis()).unwrap_or(u64::MAX),
        attempts,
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

/// The TLS stack this build's probe uses, named for a report.
///
/// Three constants rather than one string because the name is a fact about the *build*, and a report
/// that named the wrong stack would be the kind of claim ADR-0037 keeps out of this subsystem: a user
/// comparing two strategies is entitled to know which client produced the numbers, and the whole
/// reason `ADR-0050` swapped the backend is that the client decides the answer on the desynced path.
/// `reqwest` is configured with `native-tls` (`Cargo.toml`), so the stack is the platform's — the
/// same family `curl` uses on each platform.
const PLATFORM_TLS_DESCRIPTION: &str = if cfg!(target_os = "macos") {
    "platform TLS client (SecureTransport), HTTP/1.1"
} else if cfg!(target_os = "windows") {
    "platform TLS client (SChannel), HTTP/1.1"
} else {
    "platform TLS client (OpenSSL), HTTP/1.1"
};

/// The HTTPS probe a real run uses.
#[derive(Debug, Clone)]
pub struct HttpsProbe {
    /// The client for [`ProbeRoute::Host`], built once: that route is the default and nothing about
    /// it can vary between runs.
    host: reqwest::Client,
}

impl HttpsProbe {
    /// What a real probe is, in one line, for a report that has to be read honestly.
    ///
    /// The TLS stack is named because it is load-bearing and not visible from a report: the desync a
    /// raw-tier strategy applies is tuned against a browser's `ClientHello`, and a client whose
    /// handshake differs can be blocked where a browser is not. That is not a theoretical concern —
    /// it is the defect `ADR-0050` closes, and it was measured twice on this machine. A probe built
    /// on `rustls` reported `www.youtube.com`, `youtu.be` and `redirector.googlevideo.com` as `cut`
    /// on **every** run of a strategy that answers all nine endpoints through the same exit with
    /// `curl`, with `python ssl` and with the platform stack; the desync (`hostfakesplit`) finds the
    /// hostname in the `ClientHello` and cuts at it, and the cut it makes is not the cut a `rustls`
    /// `ClientHello` needs.
    ///
    /// A verdict from this probe is therefore a verdict about *this* client as well as about the
    /// path, and naming the client is cheaper than letting a user conclude that the strategy is
    /// broken. See `docs/architecture/zapret-open-work.md` §3.1 (now resolved) and
    /// `docs/zapret-dev-runbook.md`.
    pub const DESCRIPTION: &'static str = PLATFORM_TLS_DESCRIPTION;

    /// Build the probe.
    ///
    /// # Errors
    ///
    /// Returns [`neko_domain::ErrorCode::Internal`] when the TLS backend cannot be initialised,
    /// which is a defect in the build rather than anything about the network.
    pub fn new() -> Result<Self, PublicError> {
        Ok(Self {
            host: build_client(None)?,
        })
    }

    /// The client a probe through `route` is issued with.
    ///
    /// A SOCKS client is built **per probe rather than memoised**, and the reason is not laziness.
    /// An exit's published port is an identity that gets *re-pointed*: a sweep walks strategies
    /// through the same port, replacing the container behind it each step. A cached `reqwest::Client`
    /// keyed by port would hold a keep-alive pool pointing at a container that no longer exists, and
    /// a pooled connection handed out just as its container dies is a spurious failure filed against
    /// a strategy that may be fine. Nine client constructions per run, against a rate-limit of one
    /// run per minute, is not worth that hazard — and a fresh client also means a fresh TLS session,
    /// which is what a test of a `ClientHello`-tuned desync actually wants.
    ///
    /// # Errors
    ///
    /// [`neko_domain::ErrorCode::Internal`] when the client cannot be built, which is a defect in
    /// the build or in the route string rather than a fact about the network.
    fn client_for(&self, route: ProbeRoute) -> Result<reqwest::Client, PublicError> {
        match route.proxy_url() {
            None => Ok(self.host.clone()),
            Some(proxy) => build_client(Some(proxy)),
        }
    }
}

/// Build a probe client, optionally through an explicit proxy.
///
/// Three settings are load-bearing and none is the default:
///
/// * `no_proxy()`. `reqwest` honours `HTTP_PROXY`/`HTTPS_PROXY` from the environment, and this
///   tester measures the *machine's* datapath — the one a raw-tier strategy rewrites. A probe that
///   quietly travelled through a proxy would report the proxy's health and call it the strategy's.
///   This is not hypothetical: a developer shell routinely has `HTTPS_PROXY` set, and every `curl`
///   run from it then reports a fully blocked machine as healthy. In `reqwest` 0.13 this call
///   *clears* the list rather than vetoing it, so it is the right thing to do before adding the one
///   proxy this tester does want: the environment stays ignored on both routes.
/// * the explicit proxy, when the route has one. `Proxy::all` and not a per-scheme proxy, because an
///   exit carries both halves of the probe's traffic — the name resolution and the connection — and
///   a route that proxied only `https` would leave the DNS query on the host. See
///   [`ProbeRoute::proxy_url`] for why the scheme is `socks5h`.
/// * a **refusal to follow redirects**. A `3xx` is a complete response, so it already proves the
///   thing this tester exists to establish, and following it would make one endpoint's verdict a
///   claim about *another* host's path. That is not hypothetical: `https://youtu.be` answers `303`
///   with `location: https://www.youtube.com/?feature=youtu.be`, so a following probe reported the
///   `youtube-short` row from `www.youtube.com`'s path — the same path `youtube-web` already
///   measures, counted twice, and reported as `cut` whenever the redirect target was cut even though
///   `youtu.be` itself had answered. The reference tester does not follow redirects either: it runs
///   `curl` without `-L`. The `Location` header is still reachable from the report through `status`.
///
/// There is deliberately **no `connect_timeout`**; see [`PROBE_TIMEOUT`] for the measurement that
/// decided it.
fn build_client(proxy: Option<String>) -> Result<reqwest::Client, PublicError> {
    let mut builder = reqwest::Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none());
    if let Some(proxy) = proxy {
        let configured = reqwest::Proxy::all(&proxy).map_err(|error| {
            PublicError::new(
                neko_domain::ErrorCode::Internal,
                "the zapret tester could not configure its exit route",
            )
            .detail(format!("{proxy}: {error}"))
        })?;
        builder = builder.proxy(configured);
    }
    builder.build().map_err(|error| {
        PublicError::new(
            neko_domain::ErrorCode::Internal,
            "the zapret tester could not build its HTTP client",
        )
        .detail(error.to_string())
    })
}

impl ZapretProbe for HttpsProbe {
    async fn probe(
        &self,
        route: ProbeRoute,
        url: &str,
        range_bytes: u32,
        timeout: Duration,
    ) -> ProbeResponse {
        let started = Instant::now();
        let client = match self.client_for(route) {
            Ok(client) => client,
            // `Other`, never `Cut`: a client that cannot be built says nothing about the path, and
            // reporting it as the DPI signature would blame a strategy for a configuration defect.
            Err(error) => {
                return ProbeResponse::failed(
                    ProbeFailureKind::Other,
                    error.to_string(),
                    started.elapsed(),
                );
            }
        };
        let range = format!("bytes=0-{}", range_bytes.saturating_sub(1));
        let request = client
            .get(url)
            .header(reqwest::header::RANGE, range)
            .timeout(timeout)
            .send();
        let response = match request.await {
            Ok(response) => response,
            Err(error) => {
                let kind = classify_reqwest_error(&error);
                return ProbeResponse::failed(kind, error_chain(&error), started.elapsed());
            }
        };
        let status = response.status().as_u16();
        // The body is drained inside what is **left** of the budget, not inside a fresh one. The
        // reference tester spells this with curl's `-m`, which covers the whole transfer; giving the
        // body its own full budget would make one probe cost twice the documented `timeout`, and
        // that number is what §9.4 and the UI both reason about. A peer that answers the head and
        // then stalls is still a failure rather than a hang — it just has less time to recover.
        let remaining = timeout.saturating_sub(started.elapsed());
        let read = tokio::time::timeout(
            remaining,
            drain(response, u64::from(range_bytes.saturating_add(1))),
        )
        .await;
        match read {
            Ok(Ok(bytes)) => ProbeResponse::answered(status, bytes, started.elapsed()),
            Ok(Err(error)) => {
                ProbeResponse::failed(ProbeFailureKind::Cut, error.to_string(), started.elapsed())
            }
            // A response arrived and *then* stopped, so bytes did cross the connection. That is not
            // the "nothing is being desynchronised" case this tester separates out, and the
            // reference does not call it blocked either: its rule requires a zero-byte download.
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
/// This reads the transport's **own words** rather than trusting `reqwest`'s predicates, and the
/// reason is measured rather than assumed:
///
/// * `reqwest::Error::is_connect()` cannot separate the two cases this function exists to separate.
///   `reqwest` folds connection establishment — including the TLS handshake — into its connector, so
///   a DPI middlebox that accepts the TCP connection and then swallows the `ClientHello` reports a
///   *connect* error, exactly like a host that never answered. Measured on the reference machine:
///   `https://www.youtube.com` (blocked) and `https://10.255.255.1` (black-holed) both answer
///   `is_timeout() == true` and `is_connect() == true`.
/// * What separates the cases this function *can* separate is the connector's own marker. A refused
///   connect leaves `client error (Connect): tcp connect error: Connection refused (os error 61)`,
///   and a name that does not resolve leaves `… dns error: failed to lookup address information …`.
/// * A blocked host leaves `client error (Connect): operation timed out` — no marker, because the
///   socket *was* established and it was the exchange that stalled.
///
/// That last case is the reference tester's `LIKELY_BLOCKED` — its rule is "bytes went out, nothing
/// came back, and the whole budget was spent" — and it is the single most useful thing this
/// classifier can report, because it is the difference between "this strategy did not unblock the
/// target" and "this machine has no usable network".
///
/// **Known limit.** A connect that *hangs* rather than being refused leaves no marker either, so it
/// lands in [`ProbeFailureKind::Cut`] beside a blocked host. Making it distinguishable needs a
/// connect budget, and that was tried and reverted: `reqwest`'s budget also covers the handshake, so
/// 3 s turned a `gateway.discord.gg` handshake that normally takes 350 ms into a reported cut. A
/// slow handshake and a blocked one are not separable on this path, because the desync is what makes
/// the handshake slow in the first place. See [`PROBE_TIMEOUT`].
///
/// A substring match is ugly, and it is the reason this lives in one function instead of being
/// inlined: when `reqwest` grows a predicate that separates these, this is the only thing that
/// changes. The strings above are captured from real runs and are pinned by
/// [`tests::the_connectors_own_words_separate_a_blocked_path_from_a_dead_one`].
fn classify_reqwest_error(error: &reqwest::Error) -> ProbeFailureKind {
    classify_transport_error(&error_chain(error), error.is_timeout())
}

/// [`classify_reqwest_error`]'s rule, over the transport's own words.
///
/// Split out because `reqwest::Error` cannot be constructed outside `reqwest`, so a rule that read
/// the error directly could only ever be exercised by a real request — and the interesting cases are
/// a blocked host, a black-holed address and a DNS failure, which no gate can produce. Over the text
/// and a timeout flag, the rule is a pure function of two values that were captured from real runs.
fn classify_transport_error(text: &str, timed_out: bool) -> ProbeFailureKind {
    let text = text.to_lowercase();
    if text.contains("dns error") || text.contains("failed to lookup") {
        return ProbeFailureKind::Dns;
    }
    // Checked before the timeout branch: a connect that timed out is a *timeout* by `reqwest`'s own
    // reckoning, and calling it a cut would report a dead host as a blocked one.
    if CONNECT_FAILURE_MARKERS
        .iter()
        .any(|needle| text.contains(needle))
    {
        return ProbeFailureKind::Connect;
    }
    if timed_out {
        // A connection was established and the exchange stalled for the whole budget. This is the
        // DPI signature; see the doc comment.
        return ProbeFailureKind::Cut;
    }
    if CUT_MARKERS.iter().any(|needle| text.contains(needle)) {
        return ProbeFailureKind::Cut;
    }
    ProbeFailureKind::Other
}

/// What the connector leaves behind when the peer was never reached.
///
/// `tcp connect error` is the marker that matters and the one `CONNECT_TIMEOUT` exists to produce;
/// the rest are the connector's own spellings for the same outcome on other hosts.
const CONNECT_FAILURE_MARKERS: &[&str] = &[
    "tcp connect error",
    "connection refused",
    "network is unreachable",
    "no route to host",
];

/// What a connection that *was* established leaves behind when the peer hangs up mid-response.
const CUT_MARKERS: &[&str] = &[
    "end of file",
    "unexpected eof",
    "connection reset",
    "connection closed",
    "broken pipe",
    "incomplete message",
    "peer closed",
];

/// The cause chain of `error`, flattened onto one line.
///
/// `reqwest::Error`'s `Display` is only `error sending request for url (…)` — it names no phase and
/// no reason, and the reason lives in `source()`. A report built from `Display` alone cannot be
/// diagnosed: the three failures a user most needs to tell apart (a timeout, a refused connect and
/// a DNS failure) all render as that one sentence.
fn error_chain(error: &reqwest::Error) -> String {
    let mut parts = Vec::new();
    let mut source = std::error::Error::source(error);
    while let Some(next) = source {
        parts.push(next.to_string());
        source = next.source();
    }
    if parts.is_empty() {
        return error.to_string();
    }
    parts.join(": ")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    /// A probe that answers from a script, so no test needs a network.
    struct ScriptedProbe {
        responses: Mutex<Vec<ProbeResponse>>,
        calls: Mutex<Vec<String>>,
        /// The route each call was made through, so a test can assert the tester *forwards* the
        /// route rather than only accepting it.
        routes: Mutex<Vec<ProbeRoute>>,
    }

    impl ScriptedProbe {
        fn new(responses: Vec<ProbeResponse>) -> Self {
            Self {
                responses: Mutex::new(responses),
                calls: Mutex::new(Vec::new()),
                routes: Mutex::new(Vec::new()),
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
        ) -> ProbeResponse {
            if let Ok(mut calls) = self.calls.lock() {
                calls.push(url.to_owned());
            }
            if let Ok(mut routes) = self.routes.lock() {
                routes.push(route);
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
            attempts: 1,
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
    #[tokio::test]
    async fn the_route_reaches_every_probe_and_comes_back_on_the_report() {
        let probe = ScriptedProbe::new(vec![answered(), answered()]);
        let mut tester = ZapretTester::new(probe, config(2));
        let route = ProbeRoute::socks(2081);

        let report = tester
            .test(ZapretStrategyId::new(), route, &CancellationToken::new())
            .await;
        assert_eq!(report.route, Some(route));
        // `max_parallel: 1`, so both probes are issued and both carry the route.
        assert_eq!(tester.probe.routes(), vec![route, route]);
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
        let probes: Vec<TargetProbe> = MVP_TARGETS
            .iter()
            .take(3)
            .map(|target| TargetProbe {
                target: *target,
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
            })
            .collect();
        assert_eq!(overall_outcome(&probes), TestOutcome::Unreachable);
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
            !clear.contains("YouTube")
                && !degree.partial_groups.iter().any(|group| group == "Discord"),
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
    #[test]
    fn an_error_has_no_degree_where_an_all_cut_run_has_a_zero_one() {
        let report = |kind: ProbeFailureKind| {
            let probes: Vec<TargetProbe> = MVP_TARGETS
                .iter()
                .map(|target| TargetProbe {
                    target: *target,
                    outcome: classify(&ProbeResponse::failed(
                        kind,
                        kind.as_str(),
                        Duration::from_secs(5),
                    )),
                    status: None,
                    bytes: 0,
                    elapsed_ms: 5000,
                    attempts: 1,
                    detail: None,
                })
                .collect();
            ZapretTestReport {
                strategy_id: ZapretStrategyId::new(),
                outcome: overall_outcome(&probes),
                from_cache: false,
                route: Some(ProbeRoute::Host),
                probes,
            }
        };

        // Nothing resolved: the probe never left the machine, so there is no verdict on the strategy
        // and no numbers to put beside one.
        let no_dns = report(ProbeFailureKind::Dns);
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
        let no_connect = report(ProbeFailureKind::Connect);
        assert_eq!(no_connect.outcome, TestOutcome::Error);
        assert!(no_connect.degree().is_empty());

        // Everything connected and everything was cut: this *is* a verdict, and `0/9` is the count it
        // was reached from. Suppressing the degree here would erase a real observation.
        let all_cut = report(ProbeFailureKind::Cut);
        assert_eq!(all_cut.outcome, TestOutcome::Unreachable);
        let degree = all_cut.degree();
        assert_eq!(degree.ratio(), "0/9");
        assert!(!degree.is_empty());
        assert!(degree.clear_groups.is_empty());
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
}
