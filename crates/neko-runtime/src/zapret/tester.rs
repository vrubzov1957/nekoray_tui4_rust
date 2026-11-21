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
    /// Whether this endpoint is a **control**: one that answers on the machine's own path, with no
    /// strategy in the way, so that its fate under a strategy says something the blocked endpoints
    /// cannot say on their own.
    ///
    /// It is a property of the target rather than a list of group names held somewhere else, because
    /// the two have to move together: the moment a target stops answering on the direct path it stops
    /// being a control, and the only place that is visible is the target's own line. See
    /// [`overall_outcome`] for what the field is used for and ADR-0095 for why it exists.
    pub control: bool,
}

/// §9.4's hardcoded MVP endpoint set.
///
/// The groups and hosts are the ones `Flowseal/zapret-discord-youtube` probes in
/// `utils/targets.txt` — Discord and `YouTube` first, because the corpus this subsystem converts is
/// built for exactly those two, then Google and Cloudflare as the control group. A target that is
/// blocked by a *different* policy than the one a strategy defeats would make the report lie in the
/// other direction, so the control group is part of the design rather than filler.
///
/// The two control targets carry `control: true` and the other seven do not, and that flag is what
/// [`overall_outcome`] reads to tell "this strategy does not unblock Discord and YouTube here" from
/// "this strategy is why nothing works" (ADR-0095). The set is only useful as a reference while the
/// controls answer on the machine's own path, which is why the tester measures that rather than
/// assuming it — measured on 2026-10-07 from a censored network, `www.google.com` and
/// `www.cloudflare.com` answered in 0.25 s and 1.33 s on the direct path while all seven blocked
/// endpoints timed out at the full budget.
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
        control: false,
    },
    TestTarget {
        key: "discord-gateway",
        group: "Discord",
        url: "https://gateway.discord.gg",
        control: false,
    },
    TestTarget {
        key: "discord-cdn",
        group: "Discord",
        url: "https://cdn.discordapp.com",
        control: false,
    },
    TestTarget {
        key: "youtube-web",
        group: "YouTube",
        url: "https://www.youtube.com",
        control: false,
    },
    TestTarget {
        key: "youtube-short",
        group: "YouTube",
        url: "https://youtu.be",
        control: false,
    },
    TestTarget {
        key: "youtube-image",
        group: "YouTube",
        url: "https://i.ytimg.com",
        control: false,
    },
    TestTarget {
        key: "youtube-video-redirect",
        group: "YouTube",
        url: "https://redirector.googlevideo.com",
        control: false,
    },
    TestTarget {
        key: "google-web",
        group: "Google",
        url: "https://www.google.com",
        control: true,
    },
    TestTarget {
        key: "cloudflare-web",
        group: "Cloudflare",
        url: "https://www.cloudflare.com",
        control: true,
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

/// Which HTTP version a probe asks the server to speak.
///
/// A **second pass over the same endpoints**, not a second kind of target: the run measures everything
/// over HTTP/1.1, and — only when that came back a full house — asks the same nine questions again
/// over HTTP/2. The reason is measured rather than supposed: `general ALT4 [flowseal]` reads `9/9` over
/// HTTP/1.1 and `8/9` over HTTP/2, failing exactly `redirector.googlevideo.com` (`000` after 3.00 s,
/// against `404` in 0.16 s over h1), while `ALT13` and `ALT9` are `9/9` on both. A browser speaks h2 to
/// those hosts, so a `9/9` that only holds over h1 is a strategy that works for the probe and not for
/// the user — the same shape of blindness as reading a score off the wrong engine.
///
/// It is an enum rather than a `bool` because the parameter is the *question* ("which version did you
/// ask for"), and `true` at a call site says nothing about what it is true of.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Negotiation {
    /// HTTP/1.1 — the pass every strategy gets, and the one the `n/9` number counts.
    Http1,
    /// HTTP/2 — the extra pass, run only when h1 answered every endpoint.
    Http2,
}

impl Negotiation {
    /// Stable spelling, for a report line.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Http1 => "h1",
            Self::Http2 => "h2",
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
    ///
    /// The negotiation is a parameter for the same reason and is **required**: an implementation that
    /// silently ignored it would make the h2 pass a copy of the h1 pass, and a filter that silently
    /// does nothing is worse than no filter.
    async fn probe(
        &self,
        route: ProbeRoute,
        url: &str,
        range_bytes: u32,
        timeout: Duration,
        negotiation: Negotiation,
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
    /// The **second pass**: the same endpoints, asked again over HTTP/2.
    ///
    /// Empty means "not measured", and that is the normal case rather than a gap: the pass runs only
    /// when the h1 pass answered every endpoint, so a strategy that answered eight of nine has an
    /// empty list and no verdict is implied by it. See [`Negotiation`] for the measurement behind the
    /// whole idea.
    ///
    /// A separate list rather than a marker on [`Self::probes`], because the two answer different
    /// questions and the *number a user reads* must stay the h1 one: `9/9` beside a lower-case letter
    /// is the whole point — the count is comparable with every previous run and with the database,
    /// and the letter is what says the extra measurement disagreed.
    pub http2: Vec<TargetProbe>,
    /// The **reference**: the control endpoints probed on the machine's own route, with no strategy
    /// in the path.
    ///
    /// Measured only when it can change the verdict — the strategy's probes answered nothing at all
    /// — and only when the strategy's own probes ran through something other than
    /// [`ProbeRoute::Host`]. Empty otherwise, and empty means "not measured": a report whose
    /// `outcome` is [`TestOutcome::Harmful`] always has it, and that is the only verdict that reads
    /// it. See [`overall_outcome`] for what it decides and ADR-0095 for why a run cannot decide that
    /// question by itself.
    ///
    /// It is carried on the report rather than left inside the tester because it is half of what
    /// `harmful` *means*, and a reader who cannot see it cannot check the claim. It is deliberately
    /// **not** part of `probes`: those are the strategy's measurement, these are the machine's, and a
    /// report that mixed them would make `answered()` count an endpoint twice.
    pub baseline: Vec<TargetProbe>,
    /// Why this verdict, when the verdict is not a number.
    ///
    /// Three constructors set it. [`ZapretTester::unusable_report`] carries the engine's own refusal
    /// (`could not mod tls`, a bundle that would not compile); a real run carries the comparison that
    /// decided [`TestOutcome::Harmful`] or [`TestOutcome::Error`], built by [`verdict_reason`] from
    /// the same probes [`overall_outcome`] read. The numeric verdicts leave it `None` — their
    /// explanation *is* their number. `ADR-0190` recorded the column for the first of these;
    /// `ADR-0195` is why the other two are not left blank.
    ///
    /// It rides on the report because the alternative is losing it. The refusal arrives as a
    /// `PublicError`, and the caller that must swallow it (a sweep walks past a strategy it cannot
    /// run — ADR-0094) is the same caller that records the observation; a reason left behind on the
    /// error object would be written to a log that rotates at 10 MB, and the row would keep one word
    /// with nothing behind it. The store's `test_reason` column is where it lands, and the TUI
    /// deliberately does not show it (`ADR-0092`'s one-word row is unchanged).
    pub reason: Option<String>,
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
    /// A report whose verdict is [`TestOutcome::Error`], [`TestOutcome::Unusable`] or
    /// [`TestOutcome::Harmful`] has an **empty** degree, whatever the probes counted — `Error`
    /// because no probe reached an endpoint, `Unusable` because no probe was issued at all, and
    /// `Harmful` because the number is the wrong one to show. `Error` means every probe failed
    /// without any of them being cut — see [`overall_outcome`] — which is a run that never reached
    /// the engine and therefore measured nothing about the strategy. Returning `0/9` for it would put
    /// a number where the honest answer is "no measurement happened": `9` claims nine endpoints were
    /// exercised, and the row then reads as a strategy that blocks everything, which is a verdict
    /// nobody reached. The empty degree is also what makes the store drop the column (it reads
    /// `test_total == 0` as "no observation") and the TUI fall back to the verdict, so `error` is what
    /// a reader sees.
    ///
    /// `Harmful` joins them for the last of those reasons and not the first two. Its probes *did* run,
    /// so `0/9` is arithmetically true — but it is the same cell an all-cut strategy gets, and it
    /// reads as "unblocks nothing" where the finding is "breaks everything". The verdict is the whole
    /// content of this observation, so the row has to show the verdict; suppressing the degree is what
    /// makes it. This is the same trade ADR-0092 made for `Error`, applied to the one other verdict
    /// whose number says something other than what happened.
    #[must_use]
    pub fn degree(&self) -> ZapretTestDegree {
        // `Unusable` joins `Error` here for the same reason: a strategy that could not be put in the
        // path has no probe results to summarise, and `0/9` would claim nine endpoints were exercised
        // against it. The two are kept apart in the *verdict* — see `TestOutcome` — because one says
        // "the network did not answer" and the other says "the run never started".
        if matches!(
            self.outcome,
            TestOutcome::Error | TestOutcome::Unusable | TestOutcome::Harmful
        ) {
            return ZapretTestDegree {
                answered: 0,
                total: 0,
                clear_groups: Vec::new(),
                partial_groups: Vec::new(),
            };
        }
        degree_from_probes(&self.probes, &self.http2)
    }
}

/// The per-service breakdown of one probe pass, from the probes alone.
///
/// Extracted from [`ZapretTestReport::degree`] because the same question is asked by a second
/// consumer: a WARP node is measured with the same target set through its own tunnel, has no
/// strategy verdict, no second pass and no baseline, and still has to render the same badge. A second
/// copy of this classification would be a second answer to "which groups came back whole", and the
/// two would drift the moment the target set changed — so the rule lives here, once, and both callers
/// read it.
///
/// `second_pass` is the h2 pass a strategy report may carry. It can only ever **demote**: a group
/// that answered every endpoint over h1 and lost one over h2 is not clear, because the browser speaks
/// h2. An empty second pass means "not measured" and demotes nothing.
#[must_use]
pub fn degree_from_probes(probes: &[TargetProbe], second_pass: &[TargetProbe]) -> ZapretTestDegree {
    let mut groups: Vec<&str> = Vec::new();
    for probe in probes {
        if !groups.contains(&probe.target.group) {
            groups.push(probe.target.group);
        }
    }
    let mut clear_groups: Vec<String> = Vec::new();
    let mut partial_groups: Vec<String> = Vec::new();
    for group in groups {
        let answered = probes
            .iter()
            .filter(|probe| probe.target.group == group)
            .filter(|probe| probe.outcome == ProbeOutcome::Answered)
            .count();
        let total = probes
            .iter()
            .filter(|probe| probe.target.group == group)
            .count();
        // The second pass, for this group. `total` is zero when it did not run, which is the
        // "not measured" state and must not be read as a disagreement.
        let second: Vec<&TargetProbe> = second_pass
            .iter()
            .filter(|probe| probe.target.group == group)
            .collect();
        let second_answered = second
            .iter()
            .filter(|probe| probe.outcome == ProbeOutcome::Answered)
            .count();
        let second_agrees = second.is_empty() || second_answered == second.len();
        match (answered, total) {
            // A group with no probe at all cannot happen — `groups` was built from the probes —
            // so the arm is unreachable rather than defensive, and classifying it as neither
            // clear nor partial is the only reading that invents nothing.
            (0, _) => {}
            // Clear means "answered in full **and** the extra measurement did not disagree".
            (answered, total) if answered == total && second_agrees => {
                clear_groups.push(group.to_owned());
            }
            _ => partial_groups.push(group.to_owned()),
        }
    }
    ZapretTestDegree {
        answered: u32::try_from(
            probes
                .iter()
                .filter(|probe| probe.outcome == ProbeOutcome::Answered)
                .count(),
        )
        .unwrap_or(u32::MAX),
        total: u32::try_from(probes.len()).unwrap_or(u32::MAX),
        clear_groups,
        partial_groups,
    }
}

/// The strategy-level verdict, from the per-endpoint verdicts.
///
/// The rule is deliberately conservative and stated once here rather than per probe:
///
/// * **every** endpoint answered -> [`TestOutcome::Reachable`];
/// * some answered and some did not -> [`TestOutcome::Unreachable`]. §25's rule against optimistic
///   reporting decides this case: a strategy that unblocks the front page and leaves the video CDN
///   cut has not done what the user asked, and calling that `Reachable` is the failure mode the
///   target set above exists to prevent.
/// * **no** endpoint answered and at least one connection was cut -> [`TestOutcome::Unreachable`],
///   because something on the path is interfering with the traffic, which is what a strategy is
///   supposed to fix;
/// * **no** endpoint answered and nothing was cut -> [`TestOutcome::Error`], because that is the
///   machine having no usable network (or no DNS) rather than a strategy failing to do its job;
/// * **no** endpoint answered, and `baseline` says the control endpoints *do* answer on the machine's
///   own path -> [`TestOutcome::Harmful`]. See below.
///
/// # `baseline`, and the one case a run cannot judge by itself
///
/// Everything above is read off the run's own probes. `Harmful` cannot be, because the two
/// situations it has to separate produce the same nine lines: a strategy that unblocks nothing and a
/// strategy that breaks everything both show `0/9` with every endpoint failing. The endpoints that
/// tell them apart are the two that carry [`TestTarget::control`] — they answer with no strategy in
/// the way — but "no endpoint answered" already includes them, so the run alone can say only that
/// they failed, never *whether they were expected to succeed*.
///
/// `baseline` is that expectation, measured: the same control endpoints, probed on
/// [`ProbeRoute::Host`] in the same run. So the claim `Harmful` makes is a comparison of two
/// measurements taken moments apart — the controls answered on the machine's own path and did not
/// answer through the strategy — and not an inference from the shape of the failure. When the
/// baseline is empty (the strategy itself ran on the host route, so there is nothing to compare
/// against) or the controls did not all answer on it, the verdict falls back to the two above, and a
/// machine whose own path cannot reach the controls never produces `Harmful` at all.
///
/// Measured on 2026-10-07: `2:general ALT11 [flowseal]` and `2:general ALT7 [flowseal]` time out all
/// nine endpoints, Google and Cloudflare included, while `www.google.com` answers in 0.25 s and
/// `www.cloudflare.com` in 1.33 s on the same machine at the same instant and `2:general ALT4
/// [flowseal]` reaches 8 of 9 through an exit on the same port. The mechanism is in the strategy:
/// its last TCP profile is filtered **only** by `--ipset-exclude`, so it claims every flow the
/// earlier profiles did not, and its recipe (`fake:blob=tls_max:…:tcp_ts=-600000`) is one this
/// project measured as fatal to unblocked traffic. Reporting that as `0/9` said "unblocks nothing"
/// about a strategy whose actual effect is "breaks everything".
#[must_use]
pub fn overall_outcome(probes: &[TargetProbe], baseline: &[TargetProbe]) -> TestOutcome {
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
    // Nothing answered, so the controls failed too — the question is only whether they were expected
    // not to. `controls_answered_directly` is that expectation, and it is false whenever the baseline
    // was not measured, which keeps this arm from firing on a run that has no reference.
    if controls_answered_directly(baseline) {
        return TestOutcome::Harmful;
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

/// Whether the reference run reached **every** control endpoint on the machine's own path.
///
/// `all` rather than `any`: the claim this licenses is "the endpoints that need no bypass were
/// reachable without one and are not reachable with this strategy", and a control that did not answer
/// on the direct path was never evidence of anything. An empty baseline answers `false`, which is
/// what makes "not measured" and "measured and unfavourable" the same verdict rather than two — see
/// [`overall_outcome`].
#[must_use]
pub fn controls_answered_directly(baseline: &[TargetProbe]) -> bool {
    !baseline.is_empty()
        && baseline
            .iter()
            .all(|probe| probe.outcome == ProbeOutcome::Answered)
}

/// The sentence a verdict with no numbers needs in order to mean anything in the database.
///
/// [`ZapretTestReport::degree`] deliberately returns an **empty** degree for `Error`, `Unusable` and
/// `Harmful` (`ADR-0092`): a number beside those verdicts says something other than what happened.
/// `Unusable` carries the engine's own refusal from [`ZapretTester::unusable_report`]; the two
/// verdicts a **run** decides are explained here, in words, with the counts the row no longer shows.
/// Nothing is invented — both sentences are built from the same probes [`overall_outcome`] read, and
/// `harmful` names both halves of the comparison (`ADR-0095`) rather than just asserting the result.
///
/// Numeric verdicts return `None`: repeating their numbers beside `9/9` would be a second answer to
/// a question the row already answered. The store writes the column on every observation anyway
/// (`ADR-0190`), so `None` is what clears yesterday's reason from a row that works today.
fn verdict_reason(
    probes: &[TargetProbe],
    baseline: &[TargetProbe],
    outcome: TestOutcome,
) -> Option<String> {
    let answered = probes
        .iter()
        .filter(|probe| probe.outcome == ProbeOutcome::Answered)
        .count();
    let total = probes.len();
    let controls_answered = baseline
        .iter()
        .filter(|probe| probe.outcome == ProbeOutcome::Answered)
        .count();
    match outcome {
        TestOutcome::Harmful => Some(format!(
            "{answered}/{total} endpoints answered through the strategy, while \
             {controls_answered}/{} control endpoints answered on the machine's own path with no \
             strategy in the way: the strategy breaks traffic that works without it (ADR-0095)",
            baseline.len()
        )),
        TestOutcome::Error => Some(format!(
            "{answered}/{total} endpoints answered and none was cut: no probe reached an endpoint, \
             so the run measured nothing of the strategy"
        )),
        _ => None,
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
            // No second pass either, for the same reason as `probes`.
            http2: Vec::new(),
            // And no reference was measured: a cached answer is not a run, and `harmful` is never
            // reachable from this constructor because a cached outcome was decided by a run that had
            // its own baseline.
            baseline: Vec::new(),
            // A cached answer carries no reason: the reason belongs to the run that produced the
            // verdict, it was recorded with that run, and the row still holds it. Inventing one here
            // would be a second answer to "why" that no observation backs.
            reason: None,
        }
    }

    /// A report for a strategy that could not be put in the path at all.
    ///
    /// `from_cache` is **false** on purpose, and it is the whole reason this is not
    /// [`Self::cached_report`]: a rate-limited answer must not be written back over the row it came
    /// from, while this one must be — the refusal is a fresh conclusion about the strategy, and a row
    /// left reading `unknown` is exactly what a user could not tell apart from "never tried"
    /// (ADR-0094).
    ///
    /// `reason` is the refusal's own words — `could not mod tls`, `could not read
    /// bin/tls_clienthello_1.bin`, a bundle that would not compile. It is carried on the report rather
    /// than left in the caller's `PublicError` because the caller is about to *swallow* that error
    /// (a sweep must walk past a strategy it cannot run), and a reason that is not on the observation
    /// is a reason nobody can record. See [`Self::reason`] for where it ends up.
    #[must_use]
    pub fn unusable_report(&self, id: ZapretStrategyId, reason: String) -> ZapretTestReport {
        ZapretTestReport {
            strategy_id: id,
            outcome: TestOutcome::Unusable,
            from_cache: false,
            // Nothing was started, so there is no path and no probe.
            route: None,
            probes: Vec::new(),
            http2: Vec::new(),
            // Nothing was started, so there is nothing to compare against either.
            baseline: Vec::new(),
            reason: Some(reason),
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
        let probes = self
            .probe_all(route, Negotiation::Http1, cancellation)
            .await;
        // A run cancelled part-way reports no verdict. The probes already in flight are allowed to
        // finish rather than being dropped mid-request: dropping them would leave their connections
        // half-closed, and one budget is the whole cost of waiting.
        if cancellation.is_cancelled() {
            return cancelled(id);
        }
        let baseline = self.probe_baseline(route, &probes, cancellation).await;
        let outcome = overall_outcome(&probes, &baseline);
        // Built here, while both halves of the comparison are still in hand, and from the same
        // probes the verdict was decided on. The store clears `test_reason` on every observation,
        // so a verdict whose explanation is not a number must put it on the report *in this run* —
        // a later reader has neither the baseline nor the counts (`ADR-0195`).
        let reason = verdict_reason(&probes, &baseline, outcome);
        // The second pass, and the three conditions that keep it cheap and attributable.
        //
        // **Only on a full house.** A strategy that answered eight of nine has a lower-case letter
        // already; asking nine more questions of it would double the cost of the 125 rows in a
        // sweep that are broken, to learn nothing the h1 count did not already say.
        //
        // **Only over h1's own route, moments later.** That is what makes a failure attributable: the
        // same host answered over h1 in this run, so an h2 failure is about the version and not about
        // the endpoint having gone away. A fresh session is what the client already gives — see
        // `HttpsProbe::client_for`.
        //
        // **Never on the host route.** `ProbeRoute::Host` means no strategy is in the path, so the
        // second pass would be measuring the machine twice; the h1 pass already answered, and a
        // disagreement there would be a fact about the network, not about a strategy.
        let http2 = if outcome == TestOutcome::Reachable
            && route != ProbeRoute::Host
            && !cancellation.is_cancelled()
        {
            self.probe_all(route, Negotiation::Http2, cancellation)
                .await
        } else {
            Vec::new()
        };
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
            http2,
            baseline,
            // `None` for the numeric verdicts, the measured comparison for `harmful`/`error`.
            // `unusable` is decided before any probe is issued and gets its reason from the other
            // constructor.
            reason,
        }
    }

    /// Run the service suite once through `route`, for a consumer that is **not** a strategy.
    ///
    /// The zapret tester asks "does this strategy unblock what the corpus exists for", and answers it
    /// with a verdict, a cache, a rate limit and a second pass that can demote a group. A WARP node
    /// asks a narrower question — "what does this endpoint carry right now" — and has no strategy
    /// verdict to compute, no `ZapretStrategyId` to key a cache on and no baseline to compare against
    /// (the tunnel *is* the path; there is no direct reference to subtract).
    ///
    /// So this runs exactly the h1 pass of the same target set over the same probe implementation and
    /// returns the same degree a strategy report would. Nothing about it is cached: the answer is
    /// about a live tunnel, and a WARP endpoint's routing can differ between two connections.
    ///
    /// `None` means no measurement happened — cancelled before or during the pass — and a caller must
    /// read it as "no observation", not as "nothing answered": the two are different claims and only
    /// the second belongs in a row.
    pub async fn service_suite(
        &self,
        route: ProbeRoute,
        cancellation: &CancellationToken,
    ) -> Option<ZapretTestDegree> {
        let probes = self
            .probe_all(route, Negotiation::Http1, cancellation)
            .await;
        if probes.is_empty() || cancellation.is_cancelled() {
            return None;
        }
        Some(degree_from_probes(&probes, &[]))
    }

    /// Measure the reference the control endpoints stand for, when it could change the verdict.
    ///
    /// Three conditions, and each is what keeps this from being two extra probes on every strategy in
    /// a sweep of nearly two hundred:
    ///
    /// * **the strategy's probes answered nothing.** If anything answered, `overall_outcome` has
    ///   already decided from the probes alone and the reference cannot move it. This is the common
    ///   case and it costs nothing.
    /// * **the strategy's probes did not run on the host's own route.** If they did, the reference
    ///   *is* the measurement — probing the same endpoints twice through the same path would compare
    ///   a thing with itself, and `harmful` would be unclaimable in the only situation where it would
    ///   be meaningless anyway.
    /// * **the configuration has controls at all.** A target set without them cannot make this claim,
    ///   and the empty result says so rather than inventing one.
    ///
    /// The reference is probed **once per endpoint**, with no retry. [`ATTEMPTS_PER_TARGET`] exists
    /// because a strategy's desync makes a handshake a coin flip; nothing is in the path here, so a
    /// control that did not answer on the first attempt is a fact about the machine and repeating the
    /// question would only cost another budget. That asymmetry is deliberate and it is the reason this
    /// is a separate function rather than a call to [`Self::probe_all`] with a different target list.
    async fn probe_baseline(
        &self,
        route: ProbeRoute,
        probes: &[TargetProbe],
        cancellation: &CancellationToken,
    ) -> Vec<TargetProbe> {
        if route == ProbeRoute::Host || cancellation.is_cancelled() {
            return Vec::new();
        }
        if probes
            .iter()
            .any(|probe| probe.outcome == ProbeOutcome::Answered)
        {
            return Vec::new();
        }
        let controls: Vec<TestTarget> = self
            .config
            .targets
            .iter()
            .copied()
            .filter(|target| target.control)
            .collect();
        if controls.is_empty() {
            return Vec::new();
        }
        let mut baseline = Vec::with_capacity(controls.len());
        for target in controls {
            if let Some(line) = self
                .probe_once(target, ProbeRoute::Host, Negotiation::Http1, cancellation)
                .await
            {
                baseline.push(line);
            }
        }
        baseline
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
        negotiation: Negotiation,
        cancellation: &CancellationToken,
    ) -> Vec<TargetProbe> {
        let attempts = self.config.attempts_per_target.max(1);
        let mut settled = self
            .probe_wave(&self.config.targets, route, negotiation, cancellation)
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
            for line in self
                .probe_wave(&pending, route, negotiation, cancellation)
                .await
            {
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
        negotiation: Negotiation,
        cancellation: &CancellationToken,
    ) -> Vec<TargetProbe> {
        use futures_util::StreamExt;

        // `max(1)`: a configuration asking for zero concurrency means "one at a time", not "never
        // finish". A zero would make `buffered` panic, which is not a failure a config field should
        // be able to cause.
        let parallel = self.config.max_parallel.max(1);
        let mut stream = futures_util::stream::iter(targets.iter().copied().map(|target| {
            let cancellation = cancellation;
            async move {
                self.probe_once(target, route, negotiation, cancellation)
                    .await
            }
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
        negotiation: Negotiation,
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
                negotiation,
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
        http2: Vec::new(),
        baseline: Vec::new(),
        // A cancelled run reached no verdict, so it has nothing to explain — and the caller must not
        // write this report back over a row anyway (`from_cache` is false only because a run did
        // start; `outcome` is `Unknown`, which the recording path skips).
        reason: None,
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
///
/// The version field names **both** passes rather than only h1. The line is the report's answer to
/// "what produced these numbers", and a run whose second pass asked over HTTP/2 produced two of them;
/// leaving it at `HTTP/1.1` would describe the h1 pass and quietly omit the measurement that can
/// demote a full house. It stays a single line because it is a description of the client, not a
/// summary of the run — the `h2` line above is where the second pass reports itself.
const PLATFORM_TLS_DESCRIPTION: &str = if cfg!(target_os = "macos") {
    "platform TLS client (SecureTransport), HTTP/1.1 + HTTP/2"
} else if cfg!(target_os = "windows") {
    "platform TLS client (SChannel), HTTP/1.1 + HTTP/2"
} else {
    "platform TLS client (OpenSSL), HTTP/1.1 + HTTP/2"
};

/// The HTTPS probe a real run uses.
#[derive(Debug, Clone)]
pub struct HttpsProbe {
    /// The client for [`ProbeRoute::Host`], built once: that route is the default and nothing about
    /// it can vary between runs.
    host: reqwest::Client,
    /// The same, for the HTTP/2 pass. A second client rather than a per-request option, because the
    /// protocol is a property of the TLS session: `reqwest` decides it when the client is built
    /// (`http2_prior_knowledge` offers only `h2` in ALPN), so "ask again over h2" is necessarily
    /// "build another client".
    host_http2: reqwest::Client,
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
            host: build_client(None, Negotiation::Http1)?,
            host_http2: build_client(None, Negotiation::Http2)?,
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
    fn client_for(
        &self,
        route: ProbeRoute,
        negotiation: Negotiation,
    ) -> Result<reqwest::Client, PublicError> {
        match (route.proxy_url(), negotiation) {
            (None, Negotiation::Http1) => Ok(self.host.clone()),
            (None, Negotiation::Http2) => Ok(self.host_http2.clone()),
            (Some(proxy), negotiation) => build_client(Some(proxy), negotiation),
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
fn build_client(
    proxy: Option<String>,
    negotiation: Negotiation,
) -> Result<reqwest::Client, PublicError> {
    let mut builder = reqwest::Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none());
    // The second pass offers **only** `h2` in ALPN. That is the measurement: a server or a middlebox
    // that will not speak h2 fails the handshake, and the failure is the signal. Asking politely
    // (h2 preferred, h1 accepted) would fall back to h1 and the pass would agree with the first one
    // by construction — a check that cannot fail.
    if negotiation == Negotiation::Http2 {
        builder = builder.http2_prior_knowledge();
    }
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
        negotiation: Negotiation,
    ) -> ProbeResponse {
        let started = Instant::now();
        let client = match self.client_for(route, negotiation) {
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
        let cut =
            || ProbeResponse::failed(ProbeFailureKind::Cut, "h2 reset", Duration::from_millis(9));
        let probe = ScriptedProbe::new(vec![answered(), answered()])
            .with_second_pass(vec![answered(), cut()]);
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
}
