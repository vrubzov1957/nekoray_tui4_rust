//! The resolver's lifecycle and the upstream sweep (§D2, §D7, §D1's narrow trait).
//!
//! # Why the engine is behind a trait
//!
//! §D1 accepts AdGuard Home *conditionally*: it stays "because of the REST API … and the groundwork
//! for ad blocking", and the document says plainly that if gate G2 shows the tunnel tier needs
//! something AdGuard Home cannot do, the answer is to **replace the engine rather than grow the
//! wrapping around it**. [`DnsEngine`] is that sentence as a type: five methods, none of which names
//! a container, a port or a config file, so a replacement is one more implementation rather than a
//! rewrite of the transaction.
//!
//! # What the engine does not decide
//!
//! It does not decide *whether* the resolver should run — that is the user's transaction, and the
//! system resolver is not this module's to touch. It does not decide *which* upstreams — that is
//! [`sweep`] plus the policy in `neko_domain::DnsUpstream`. And it does not decide *whether the
//! machine is pointed at it* — that is observed, never asserted, per ADR-0037/0052.
//!
//! # The sweep, and the asymmetry in it that is deliberate
//!
//! [`sweep`] asks each candidate whether it is reachable, and the two transports are asked in
//! different ways:
//!
//! * **DoH (`https://…`) is asked end to end.** The query is built by
//!   [`neko_platform::dns_probe::build_query`], sent as an `application/dns-message` `POST` by the
//!   same HTTP client the rest of this product already carries, and parsed by
//!   [`neko_platform::dns_probe::parse_response`]. A candidate that passes has really answered a real
//!   question over the real transport.
//! * **DoT (`tls://…`) is asked for reachability only** — a TCP connection to its port. There is no
//!   raw TLS client in this workspace to complete a DoT handshake with, and adding one to answer a
//!   question the resolver will answer anyway is the wrong trade. What the connect *does* prove is the
//!   thing §1 records as actually happening to this transport — networks that block port 853 outright
//!   — and the end-to-end proof for DoT is the canary against the running resolver, which speaks DoT
//!   on our behalf.
//!
//! So a candidate kept by the sweep is "not known to be unreachable", and the *canary* is what
//! establishes that the resolver is serving. Neither is allowed to claim the other's result.

use crate::dns::control::{AghApi, AghStats};
use crate::dns::spec::{self, CONTAINER_NAME, DnsRun};
use crate::zapret::carrier::{Carrier, ContainerState};
use neko_domain::{DnsUpstream, ErrorCode, PublicError};
use neko_platform::dns_host_port::{HostPortState, absent_hint, host_port_state, udp_hint};
use neko_platform::dns_probe::{self, RecordType};
use std::{
    net::{IpAddr, SocketAddr},
    time::Duration,
};

/// How long one candidate is given to answer during a sweep.
///
/// The same order as the guard's own timeout (§D8: "таймаут ~1.5 с"): a resolver that takes longer
/// than this is one a user would notice as slow, and the sweep is a filter rather than a benchmark.
pub const SWEEP_TIMEOUT: Duration = Duration::from_millis(1500);

/// How long a started container is given to become answerable before the start is a failure.
///
/// Generous, because it covers a container the runtime has to create and an in-process resolver that
/// has to read a config and bind two sockets. Polled rather than slept on, because the common case is
/// a fraction of it.
pub const READY_TIMEOUT: Duration = Duration::from_secs(20);

/// The pause between readiness polls.
const READY_INTERVAL: Duration = Duration::from_millis(250);

/// The total a **health observation** may spend waiting for an answer.
///
/// The same as [`SWEEP_TIMEOUT`], and that is the point: the observation this replaces was a single
/// probe with that deadline, so making it several questions must not make it a more expensive one. It
/// runs on the status-refresh path and on every pass of the guard's loop.
const HEALTH_BUDGET: Duration = SWEEP_TIMEOUT;

/// How long one of a health observation's questions waits for its answer.
///
/// Less than the budget on purpose, so that the budget can be spent as **more than one question**.
/// A single lost datagram is the failure being survived (see [`HEALTH_PROBE_PAUSE`]), and the only way
/// to survive it is to ask again — which needs a first question that is allowed to give up.
///
/// It is deliberately not much shorter: the trade is a resolver that is merely *slow*. One that answers
/// in under this much is `Serving` exactly as it was before, and the window this narrows — a local
/// resolver taking more than a second to answer a warm query — is a state the status line should be
/// showing anyway.
const HEALTH_PROBE_SLICE: Duration = Duration::from_millis(1000);

/// The pause between a health observation's questions.
///
/// Measured, not guessed: a published UDP mapping the host has not seen before drops the datagram that
/// creates it, and the next one answers once the runtime's forwarder is up — 50 ms after the first was
/// still too early, 100 ms worked, and 200 ms is what this allows with margin (ADR-0071).
const HEALTH_PROBE_PAUSE: Duration = Duration::from_millis(200);

/// How long the host-port check is given before it gives up and says nothing.
///
/// Short on purpose, and it runs only once a readiness wait has already failed: this is the question
/// asked *after* twenty seconds of silence, so spending another second on it would be spending the
/// user's patience on a diagnosis that is already late.
const HOST_PORT_CHECK_TIMEOUT: Duration = Duration::from_millis(500);

/// What the engine can say about the resolver, and the whole of what it may claim.
///
/// Derived from observation — the runtime's own lifecycle for the container, and a real DNS query for
/// the service — never from what the caller asked for (ADR-0037/0052).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DnsHealth {
    /// The runtime has no container of ours.
    Absent,
    /// The container exists and is not running.
    Stopped,
    /// Running, but a query to it did not produce a usable answer.
    ///
    /// The `detail` is the canary's own sentence, because the difference between "the container is up
    /// and the port is not bound" and "the container is up and its upstreams are being forged" is the
    /// difference between two repairs.
    Unanswered {
        /// What the canary observed.
        detail: String,
    },
    /// Running and answering.
    Serving,
}

impl DnsHealth {
    /// Whether the resolver is serving names.
    #[must_use]
    pub const fn is_serving(&self) -> bool {
        matches!(self, Self::Serving)
    }
}

/// The resolver, as this product needs it: start, stop, observe, configure, count.
///
/// Deliberately five methods and no more. Every one of them is something the *transaction* needs, and
/// a method that only a particular engine could implement would be the wrapping §D1 warns against.
///
/// The `allow` is the same one `ZapretEngineSupervisor` carries, for the same reason: this trait is
/// implemented and called inside this workspace, and an `impl Future` spelling would only buy a
/// `Send` bound nothing here needs.
#[allow(async_fn_in_trait)]
pub trait DnsEngine: Send + Sync {
    /// Start the resolver with `upstreams`, or report why it cannot be started.
    ///
    /// Starting a resolver that is already running is a success: the caller's intent is "it should be
    /// running with these upstreams", and the same call is how a restart after a config change is
    /// expressed.
    ///
    /// # Errors
    ///
    /// Whatever the carrier reports when the runtime refuses, [`ErrorCode::PortBusy`] when the port is
    /// held by something that is not us, and [`ErrorCode::Timeout`] when the resolver does not become
    /// answerable in time.
    async fn start(&self, upstreams: &[DnsUpstream]) -> Result<(), PublicError>;

    /// Stop and remove the resolver.
    ///
    /// # Errors
    ///
    /// Whatever the carrier reports when the runtime refuses. Stopping a resolver that is not running
    /// is a success.
    async fn stop(&self) -> Result<(), PublicError>;

    /// Observe the resolver without changing it.
    async fn health(&self) -> DnsHealth;

    /// Replace the upstream set.
    ///
    /// # Errors
    ///
    /// As [`Self::start`], which is what this reduces to.
    async fn apply_upstreams(&self, upstreams: &[DnsUpstream]) -> Result<(), PublicError>;

    /// The resolver's query counters, or `None` when its interface cannot be asked.
    ///
    /// `None` rather than an error, because every caller is drawing a status line: a counter that
    /// cannot be read is a counter that is not shown, and turning that into a failure would make a
    /// healthy resolver look broken.
    async fn stats(&self) -> Option<AghStats>;
}

/// The engine that runs AdGuard Home in a container (§D4).
#[derive(Debug, Clone)]
pub struct ContainerDnsEngine {
    /// The container runtime, resolved once by the caller's preflight.
    carrier: Carrier,
    /// The container description: paths and the published UI port.
    run: DnsRun,
    /// The account the control interface is protected with.
    user: String,
    /// Its password, held so that a control call can authenticate.
    password: String,
}

impl ContainerDnsEngine {
    /// An engine over `carrier` and `run`, with `password` for the control interface.
    #[must_use]
    pub fn new(carrier: Carrier, run: DnsRun, password: impl Into<String>) -> Self {
        Self {
            carrier,
            run,
            user: spec::UI_USER.to_owned(),
            password: password.into(),
        }
    }

    /// The carrier, for a caller that has to ask the runtime its own questions.
    #[must_use]
    pub fn carrier(&self) -> &Carrier {
        &self.carrier
    }

    /// The container description.
    #[must_use]
    pub fn run(&self) -> &DnsRun {
        &self.run
    }

    /// The endpoint this machine reaches the resolver at, and the one the system resolver is told.
    ///
    /// Taken from the run rather than re-derived, so that the address the port is published on, the
    /// address the readiness wait probes and the address the caller points the system resolver at are
    /// one value that cannot drift (ADR-0071).
    #[must_use]
    pub fn endpoint(&self) -> SocketAddr {
        self.run.endpoint()
    }

    /// The control-interface client, on the port the container publishes.
    #[must_use]
    pub fn api(&self) -> AghApi {
        AghApi::loopback(self.run.ui_host_port, &self.user, &self.password)
    }

    /// Write the seed config for `upstreams`, creating both mounted directories.
    ///
    /// Both directories are created here rather than at startup, because a directory the carrier
    /// cannot share is an **empty** bind mount rather than an error — the silent failure
    /// `zapret::carrier` documents — and a config that was never written is the same failure with a
    /// worse symptom.
    ///
    /// # Errors
    ///
    /// [`ErrorCode::IoError`] when a directory or the file cannot be written.
    pub fn write_config(&self, upstreams: &[DnsUpstream]) -> Result<String, PublicError> {
        let hash = crate::dns::secret::hash_password(&self.password)?;
        let config = spec::seed_config(&hash, upstreams, spec::filtering_from_env());
        for dir in spec::required_dirs(&self.run) {
            std::fs::create_dir_all(dir).map_err(|error| {
                PublicError::new(
                    ErrorCode::IoError,
                    "cannot create the resolver's state directory",
                )
                .detail(format!("{}: {error}", dir.display()))
            })?;
        }
        let path = self.run.conf_file();
        std::fs::write(&path, &config).map_err(|error| {
            PublicError::new(
                ErrorCode::IoError,
                "cannot write the resolver's seed config",
            )
            .detail(format!("{}: {error}", path.display()))
        })?;
        Ok(config)
    }

    /// Wait until the resolver answers a real DNS query, or give up.
    async fn wait_until_ready(&self) -> Result<(), PublicError> {
        let endpoint = self.endpoint();
        let deadline = tokio::time::Instant::now() + READY_TIMEOUT;
        let mut last = String::from("no answer yet");
        while tokio::time::Instant::now() < deadline {
            let outcome = probe_endpoint(endpoint, RecordType::A, SWEEP_TIMEOUT).await;
            if outcome.is_ok() {
                return Ok(());
            }
            last = outcome.err().unwrap_or_default();
            tokio::time::sleep(READY_INTERVAL).await;
        }
        // The canary can only report silence, and silence has two very different repairs. Before
        // this becomes "the resolver is broken", ask the host whether the port it was told to use
        // exists at all: where the container runtime never created the published mapping, the
        // resolver is healthy and that sentence sends the user to look in the wrong place (ADR-0070).
        let state = host_port_state(endpoint, HOST_PORT_CHECK_TIMEOUT);
        Err(readiness_failure(endpoint, state, &last))
    }
}

/// The failure a readiness wait reports, given what the host's port looked like.
///
/// Pure, so that every sentence can be pinned by a test rather than argued about. The branch that
/// earns its keep is [`HostPortState::Absent`]: "the port is not there" and "the resolver is there
/// and silent" are two repairs, and a message that blurred them is the defect this removes.
///
/// `endpoint` is an argument rather than the loopback constant, because on a machine whose runtime is
/// a virtual machine it is that machine's address — and a diagnosis that named the wrong address
/// would send the user to check a port nothing was ever published on (ADR-0071).
fn readiness_failure(endpoint: SocketAddr, state: HostPortState, last: &str) -> PublicError {
    let waited = READY_TIMEOUT.as_secs();
    match state {
        HostPortState::Absent => PublicError::new(
            ErrorCode::Timeout,
            "the resolver's published port is not present on this host",
        )
        .detail(format!(
            "nothing accepts a connection on {endpoint} after {waited}s, so the container's \
             published mapping was never created: {}. Last observation: {last}",
            absent_hint()
        )),
        HostPortState::Listening => PublicError::new(
            ErrorCode::Timeout,
            "the resolver started but did not answer a DNS query in time",
        )
        .detail(format!(
            "waited {waited}s on {endpoint}. Something accepts a connection there, but the query \
             that failed was sent over UDP. {} Last observation: {last}",
            udp_hint()
        )),
        HostPortState::Unknown => PublicError::new(
            ErrorCode::Timeout,
            "the resolver started but did not answer a DNS query in time",
        )
        .detail(format!(
            "waited {waited}s on {endpoint}. The host port could not be classified: a refusal \
             would have proved the mapping absent, and this was neither a refusal nor a \
             connection. Last observation: {last}"
        )),
    }
}

impl DnsEngine for ContainerDnsEngine {
    async fn start(&self, upstreams: &[DnsUpstream]) -> Result<(), PublicError> {
        if upstreams.is_empty() {
            // Refused here rather than by the resolver: a config with no upstream is a resolver that
            // answers `SERVFAIL` to everything, which is indistinguishable from "the subsystem is
            // broken" to every user and every other subsystem.
            return Err(PublicError::new(
                ErrorCode::InvalidArgument,
                "refusing to start a resolver with no upstreams",
            )
            .detail("a sweep produced no reachable candidate; check the network, or run 'nekotui dns doctor'"));
        }
        self.write_config(upstreams)?;
        let spec = self.run.container_run();
        // The open-resolver check runs before the container exists: a spec that would publish the
        // resolver on a wildcard is a bug in `spec`, and the place to stop is here rather than after
        // it is reachable.
        spec::ensure_not_an_open_resolver(&spec)?;

        match self.carrier.state(CONTAINER_NAME).await {
            // A stopped container is started where it is: recreating it would discard nothing useful,
            // but it would also drop the resolver's in-memory query counters for no reason, and the
            // config it was created from is rewritten above anyway.
            ContainerState::Running | ContainerState::Stopped => {
                // The config on disk is new, so the process has to re-read it: a restart, not a start.
                self.carrier.remove(CONTAINER_NAME).await?;
            }
            ContainerState::Absent => {}
        }
        if let Err(error) = self.carrier.run_container(&spec).await {
            // A port someone else owns is a diagnosis, not a Docker sentence: the raw text names no
            // port a user can act on and reads as a broken resolver. See [`publish_failure`].
            return Err(publish_failure(self.endpoint(), error).await);
        }
        self.wait_until_ready().await
    }

    async fn stop(&self) -> Result<(), PublicError> {
        self.carrier.remove(CONTAINER_NAME).await
    }

    async fn health(&self) -> DnsHealth {
        match self.carrier.state(CONTAINER_NAME).await {
            ContainerState::Absent => DnsHealth::Absent,
            ContainerState::Stopped => DnsHealth::Stopped,
            ContainerState::Running => {
                let endpoint = self.endpoint();
                match probe_until_answered(
                    HEALTH_BUDGET,
                    HEALTH_PROBE_SLICE,
                    HEALTH_PROBE_PAUSE,
                    |timeout| probe_endpoint(endpoint, RecordType::A, timeout),
                )
                .await
                {
                    Ok(()) => DnsHealth::Serving,
                    Err(detail) => DnsHealth::Unanswered { detail },
                }
            }
        }
    }

    async fn apply_upstreams(&self, upstreams: &[DnsUpstream]) -> Result<(), PublicError> {
        // Written to the config file and applied by a restart, rather than posted to the control API.
        // The reason is that the file is *ours*: it is what `seed_config` generates and what the
        // golden test pins, and the resolver rewrites the same file itself — so a change made through
        // the API would be a second writer of one document. A restart is the only way to change it
        // that cannot race, and it is what `start` already does.
        self.start(upstreams).await
    }

    async fn stats(&self) -> Option<AghStats> {
        self.api().stats().await.ok()
    }
}

/// Turn a refused `docker run` into the answer a user can act on.
///
/// The raw sentence is "failed to set up container networking: driver failed programming external
/// connectivity on endpoint nekotui-dns (…): failed to bind host port 127.0.0.1:53/tcp: address
/// already in use" — true, and useless: it names Docker's internals rather than the program holding
/// the port or the command that frees it.
///
/// Measured on macOS/Colima: the VM's Ubuntu `dnsmasq` listens on `0.0.0.0:53`, so Docker cannot
/// publish AdGuard on *either* `127.0.0.1:53` or the VM's own `192.168.64.x:53`. Moving that
/// listener to loopback frees the VM address without touching the guest's resolver (it resolves
/// through the gateway). The command is stated rather than executed: it changes a system service,
/// and the guard that owns the machine's DNS must not do that behind the user's back.
async fn publish_failure(endpoint: SocketAddr, error: PublicError) -> PublicError {
    let docker_text = error
        .detail
        .as_deref()
        .filter(|detail| !detail.trim().is_empty())
        .unwrap_or(&error.message);
    let looks_like_port_conflict = docker_text.contains("address already in use")
        || docker_text.contains("port is already allocated")
        || docker_text.contains("failed to bind host port");
    if !looks_like_port_conflict {
        return error;
    }
    // The resolver publishes DNS and a UI port; only the privileged one has a platform story. A UI
    // port collision keeps the generic classification without pretending it is about port 53.
    if endpoint.port() != spec::DNS_PORT || !docker_text.contains(":53") {
        return PublicError::new(
            ErrorCode::PortBusy,
            format!("a port the resolver needs is already in use ({endpoint})"),
        )
        .detail(format!(
            "Docker refused the container: {docker_text}. Free the port, then press Shift+H again."
        ));
    }

    let holder = port_53_holder().await;
    let holder_sentence = holder.as_deref().map_or_else(
        || "The holder was not named by this build's probe.".to_owned(),
        |line| format!("Holder seen in the container runtime: {line}."),
    );
    let fix = if cfg!(target_os = "macos") {
        if endpoint.ip().is_loopback() {
            "The resolver was published on loopback, so this build did not discover Colima's VM \
             address. On macOS the resolver must be published on the VM's own address (ADR-0071): \
             loopback cannot bind a privileged port through the forwarder, and macOS's own resolver \
             already uses port 53. Start Colima and check that `colima status --json` (or \
             `colima list --json`) names an address, then press Shift+H again. If Colima is running \
             and the address is still `127.0.0.1`, the runtime this build is using is not the Colima \
             profile that is up — `docker context show` must name `colima`. If the next attempt uses \
             the VM address and still refuses, the holder is Lima's dnsmasq; this modal will then give \
             the command that moves it."
        } else {
            "On macOS/Colima the VM's own resolver (Lima's dnsmasq) listens on 0.0.0.0:53, so no \
             container can publish port 53 in that VM — not even on the VM's own address, and macOS \
             cannot be pointed at another port. Move that listener to loopback:\n\n  \
             colima ssh -- sudo sh -c 'printf \"bind-interfaces\\nlisten-address=127.0.0.1\\n\" > \
             /etc/dnsmasq.d/nekotui-dns.conf && systemctl restart dnsmasq'\n\nthen press Shift+H \
             again. The guest keeps resolving through the VM gateway, not through this listener, so \
             its DNS is unaffected; to undo, remove /etc/dnsmasq.d/nekotui-dns.conf and restart \
             dnsmasq."
        }
    } else {
        "Find the listener on the machine that runs the container runtime \
         (`ss -lntup | grep :53`) and stop it, then press Shift+H again. Docker Desktop is not a \
         carrier for zapret, but it may still host this resolver where macOS/Windows needs \
         loopback publishing."
    };
    PublicError::new(
        ErrorCode::PortBusy,
        format!("the resolver's port 53 is already in use ({endpoint})"),
    )
    .detail(format!(
        "Docker could not publish the resolver on {endpoint}.\n\nDocker said: {docker_text}\n\n\
         {holder_sentence}\n\n{fix}"
    ))
}

/// The program holding port 53 inside the container runtime, on the one platform where the runtime
/// is a VM this build can ask.
///
/// Best effort and time-bounded: a runtime that is not Colima, a Colima that is not running, or a
/// `ss` that cannot read process names all answer `None`, and the caller falls back to the platform
/// paragraph. It never fails the transaction — the transaction has already failed; this is the
/// explanation.
async fn port_53_holder() -> Option<String> {
    #[cfg(target_os = "macos")]
    {
        for program in [
            "colima",
            "/opt/homebrew/bin/colima",
            "/usr/local/bin/colima",
        ] {
            let Ok(Ok(output)) = tokio::time::timeout(
                Duration::from_secs(3),
                tokio::process::Command::new(program)
                    .args(["ssh", "--", "sudo", "ss", "-lntup"])
                    .output(),
            )
            .await
            else {
                continue;
            };
            if !output.status.success() {
                continue;
            }
            let text = String::from_utf8_lossy(&output.stdout);
            let line = text
                .lines()
                .find(|line| line.contains(":53 ") && line.contains("users:"));
            if let Some(line) = line {
                return Some(line.trim().to_owned());
            }
        }
        None
    }
    #[cfg(not(target_os = "macos"))]
    {
        None
    }
}

/// One DNS query to `endpoint`, with `timeout` for the answer, as `Ok(())` or the sentence saying what
/// came back.
///
/// The query is `example.com`, which is the control §D7 step 4 names: it must resolve everywhere, and
/// a resolver that cannot answer it is not serving whatever the reason. The answer is judged by
/// [`neko_platform::dns_probe`], so a forged `NXDOMAIN` is reported as one rather than as "down".
///
/// It runs on a **blocking** thread, because [`neko_platform::dns_probe`] is deliberately a plain
/// `std` client with no async runtime inside it — the point of it is that it needs no dependency to
/// build a packet. A probe that may wait [`SWEEP_TIMEOUT`] would otherwise hold one of the runtime's
/// worker threads for that long, on the path a status refresh takes.
///
/// The timeout is an argument rather than a constant so that [`probe_until_answered`] can divide its
/// budget into several questions; a readiness wait passes [`SWEEP_TIMEOUT`] for each of its own.
async fn probe_endpoint(
    server: SocketAddr,
    record: RecordType,
    timeout: Duration,
) -> Result<(), String> {
    let outcome = tokio::task::spawn_blocking(move || {
        dns_probe::probe(server, "example.com", record, timeout, true)
    })
    .await;
    match outcome {
        Ok(outcome) if outcome.verdict.is_ok() => Ok(()),
        Ok(outcome) => Err(format!("example.com/{record:?} -> {:?}", outcome.verdict)),
        Err(error) => Err(format!("the probe task did not finish: {error}")),
    }
}

/// Ask the resolver until it answers, or until `budget` is spent.
///
/// # Why a health observation is more than one question
///
/// The first datagram sent through a published UDP mapping the host has not seen before is **lost**,
/// while the runtime brings its own forwarder up for that mapping. Measured on macOS/Colima against a
/// container that had just been recreated: three times out of three the first query from a fresh client
/// timed out and the next one — same client, nothing else changed — answered in 106–204 ms, and 50 ms
/// after the first datagram was still too early while 100 ms worked (ADR-0071).
///
/// It matters because a health observation is not one caller among many: it is the *single* probe
/// behind the status line, which would paint `Degraded`, and behind the guard, which rolls a machine
/// back when we own a setting the resolver "cannot serve". A lost packet must not be read as a dead
/// resolver, and asking again is the only way to tell the two apart.
///
/// `budget` is spent rather than counted, so the loop cannot outlive the single probe it replaces.
/// `slice` is the deadline handed to one question, so the caller decides how its budget is divided and
/// this function only decides when to stop asking. The last failure is what comes back, because it is
/// the most recent observation and the one a diagnosis should quote.
///
/// Generic over `probe` so that the policy is testable without a container: the property under test is
/// "the first silence is not the answer", and a fake states it in three lines, whereas the alternative —
/// a retry welded into [`ContainerDnsEngine::health`] — could only be tested against a live runtime
/// whose first packet is dropped on purpose.
async fn probe_until_answered<P, F>(
    budget: Duration,
    slice: Duration,
    pause: Duration,
    mut probe: P,
) -> Result<(), String>
where
    P: FnMut(Duration) -> F,
    F: std::future::Future<Output = Result<(), String>>,
{
    let deadline = tokio::time::Instant::now() + budget;
    let mut last = String::from("no answer yet");
    loop {
        let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
        if remaining.is_zero() {
            return Err(last);
        }
        match probe(remaining.min(slice)).await {
            Ok(()) => return Ok(()),
            Err(detail) => last = detail,
        }
        // Paused for at most what is left, so that the budget is the only thing that ends the loop and
        // a sleep can never carry it past its own deadline.
        let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
        if remaining.is_zero() {
            return Err(last);
        }
        tokio::time::sleep(pause.min(remaining)).await;
    }
}

/// Which candidates answer, in the order they were offered.
///
/// Keeps the input's order rather than a set, because the caller writes the survivors into the config
/// as a list and the order is what decides which operator is tried first under
/// `upstream_mode: parallel` — see [`crate::dns::presets`].
///
/// # The two transports are asked differently, on purpose
///
/// DoH is asked end to end and DoT only for reachability; the module docs carry the reasoning. A
/// candidate that fails both is dropped, and a candidate that passes only the reachability check is
/// kept — because a TCP connect that succeeds proves the port is not blocked, which is the failure
/// this sweep exists to detect, and the end-to-end proof is the canary's.
pub async fn sweep(candidates: &[DnsUpstream]) -> Vec<DnsUpstream> {
    let mut kept = Vec::with_capacity(candidates.len());
    for candidate in candidates {
        if candidate_answers(candidate).await {
            kept.push(candidate.clone());
        }
    }
    kept
}

/// Whether one candidate is reachable over its own transport.
async fn candidate_answers(candidate: &DnsUpstream) -> bool {
    let Ok(address) = candidate.host().parse::<IpAddr>() else {
        // Unreachable in practice — `DnsUpstream::parse` refused anything that is not an IP literal —
        // and `false` rather than a panic, because a candidate that cannot be probed is not one to
        // put in a config.
        return false;
    };
    let endpoint = SocketAddr::new(address, candidate.port());
    match candidate.scheme() {
        "https" => doh_answers(candidate, endpoint).await,
        _ => reachable(endpoint).await,
    }
}

/// Whether a DoH candidate answers a real question over HTTPS.
async fn doh_answers(candidate: &DnsUpstream, endpoint: SocketAddr) -> bool {
    let Ok(query) = dns_probe::build_query(0x4e45, "example.com", RecordType::A.code()) else {
        return false;
    };
    // The URL's host is the IP literal and its path is the one the upstream named, which is exactly
    // the request §D2 requires: no name in the SNI, because there is no name.
    let url = format!("https://{endpoint}{}", candidate.path());
    let Ok(client) = reqwest::Client::builder()
        .timeout(SWEEP_TIMEOUT)
        // The whole point of an IP-literal upstream is that the name is never used, so a redirect to
        // a name is a fact about the server rather than something to follow.
        .redirect(reqwest::redirect::Policy::none())
        .build()
    else {
        return false;
    };
    let Ok(response) = client
        .post(&url)
        .header(reqwest::header::CONTENT_TYPE, "application/dns-message")
        .body(query)
        .send()
        .await
    else {
        return false;
    };
    if !response.status().is_success() {
        return false;
    }
    let Ok(body) = response.bytes().await else {
        return false;
    };
    // Parsed with the same reader the canary uses, so "answered" means the same thing in both places.
    dns_probe::parse_response(&body).is_ok_and(|answer| answer.is_noerror())
}

/// Whether a TCP connection to `endpoint` can be opened.
async fn reachable(endpoint: SocketAddr) -> bool {
    tokio::time::timeout(SWEEP_TIMEOUT, tokio::net::TcpStream::connect(endpoint))
        .await
        .is_ok_and(|connection| connection.is_ok())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A refused publish is reported as a port conflict with the platform repair, not as the raw
    /// Docker sentence. The raw text is still quoted, because it is the only evidence of what the
    /// runtime actually saw.
    #[tokio::test]
    async fn a_refused_port_53_names_the_port_and_the_repair() {
        let endpoint: SocketAddr = "192.168.64.2:53".parse().expect("an address");
        let raw = PublicError::new(ErrorCode::ExternalProcessFailed, "docker run failed").detail(
            "docker: Error response from daemon: driver failed programming external connectivity: \
             failed to bind host port 192.168.64.2:53/tcp: address already in use",
        );
        let refused = publish_failure(endpoint, raw).await;
        assert_eq!(refused.code, ErrorCode::PortBusy);
        let detail = refused.detail.unwrap_or_default();
        assert!(refused.message.contains("port 53"), "{}", refused.message);
        assert!(detail.contains("192.168.64.2:53"), "{detail}");
        assert!(detail.contains("address already in use"), "{detail}");
        #[cfg(target_os = "macos")]
        assert!(
            detail.contains("colima ssh") && detail.contains("dnsmasq"),
            "the macOS repair must name the holder and the command: {detail}"
        );
    }

    /// A loopback publish on macOS is the discovery fallback (ADR-0071), not the dnsmasq story: the
    /// advice must send the user to Colima first.
    #[tokio::test]
    async fn a_loopback_refusal_points_at_colima_discovery() {
        let endpoint: SocketAddr = "127.0.0.1:53".parse().expect("an address");
        let raw = PublicError::new(ErrorCode::ExternalProcessFailed, "docker run failed")
            .detail("failed to bind host port 127.0.0.1:53/tcp: address already in use");
        let refused = publish_failure(endpoint, raw).await;
        assert_eq!(refused.code, ErrorCode::PortBusy);
        let detail = refused.detail.unwrap_or_default();
        #[cfg(target_os = "macos")]
        assert!(
            detail.contains("did not discover Colima") && detail.contains("docker context show"),
            "{detail}"
        );
    }

    /// A failure that is not about a busy port keeps its own sentence: rewriting every `docker run`
    /// error into a port story would send a user to the wrong repair.
    #[tokio::test]
    async fn another_runtime_failure_is_not_relabelled() {
        let endpoint: SocketAddr = "127.0.0.1:53".parse().expect("an address");
        let raw = PublicError::new(ErrorCode::ExternalProcessFailed, "docker run failed")
            .detail("no such image: adguard/adguardhome");
        let untouched = publish_failure(endpoint, raw).await;
        assert_eq!(untouched.code, ErrorCode::ExternalProcessFailed);
        assert!(
            untouched
                .detail
                .unwrap_or_default()
                .contains("no such image")
        );
    }
    use std::sync::atomic::{AtomicU32, Ordering};

    #[test]
    fn health_claims_serving_only_when_it_is_serving() {
        // ADR-0037/0052: the interface may not paint an intent. `Unanswered` is not `Serving`, and the
        // predicate the UI reads has to agree.
        assert!(DnsHealth::Serving.is_serving());
        assert!(!DnsHealth::Absent.is_serving());
        assert!(!DnsHealth::Stopped.is_serving());
        assert!(
            !DnsHealth::Unanswered {
                detail: "NXDOMAIN+aa for example.com".to_owned()
            }
            .is_serving()
        );
    }

    #[test]
    fn a_container_state_knows_whether_it_exists() {
        // The guard's branch: `Stopped` is started where it is, `Absent` has to be created, and
        // collapsing them is what makes a guard recreate a container it could have started.
        assert!(ContainerState::Stopped.exists());
        assert!(ContainerState::Running.exists());
        assert!(!ContainerState::Absent.exists());
    }

    #[tokio::test]
    async fn a_first_question_that_was_lost_is_not_the_answer() {
        // ADR-0071's measured case: the first datagram through a published UDP mapping the host has not
        // seen before is lost while the runtime brings its own forwarder up, and the next query answers
        // in ~100 ms. A health observation that took that first silence as its answer would report a
        // healthy resolver as `Unanswered` — and `Unanswered` is what the guard rolls a working resolver
        // back for.
        let questions = AtomicU32::new(0);
        let outcome = probe_until_answered(
            Duration::from_millis(1500),
            Duration::from_millis(1000),
            Duration::from_millis(1),
            |_| {
                let question = questions.fetch_add(1, Ordering::SeqCst) + 1;
                async move {
                    if question == 1 {
                        Err("example.com/A -> Timeout (the first datagram was dropped)".to_owned())
                    } else {
                        Ok(())
                    }
                }
            },
        )
        .await;
        assert!(outcome.is_ok(), "{outcome:?}");
        assert_eq!(questions.load(Ordering::SeqCst), 2, "one retry, not more");

        // The slice is what the caller's budget is divided into, and the budget is what ends the loop:
        // a resolver that never answers costs the budget and not more, and the sentence reported is the
        // **last** observation rather than the first.
        let started = tokio::time::Instant::now();
        let outcome = probe_until_answered(
            Duration::from_millis(300),
            Duration::from_millis(100),
            Duration::from_millis(50),
            |_| async { Err("example.com/A -> Timeout".to_owned()) },
        )
        .await;
        let spent = started.elapsed();
        assert_eq!(outcome, Err("example.com/A -> Timeout".to_owned()));
        assert!(
            spent >= Duration::from_millis(300) && spent < Duration::from_millis(700),
            "a silent resolver must cost its budget ({spent:?} against 300 ms)"
        );

        // And a budget smaller than one slice still buys a question rather than silence that was never
        // listened for (ADR-0037).
        let questions = AtomicU32::new(0);
        let outcome = probe_until_answered(
            Duration::from_millis(1),
            Duration::from_millis(1000),
            Duration::from_millis(50),
            |_| {
                questions.fetch_add(1, Ordering::SeqCst);
                async { Ok(()) }
            },
        )
        .await;
        assert!(outcome.is_ok());
        assert_eq!(questions.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn the_engine_points_its_control_client_at_the_port_it_publishes() {
        // The client is built from the *run*, so a resolver moved to a different UI port is reached at
        // the new one without a second place to keep in step.
        let engine = ContainerDnsEngine::new(
            Carrier::described_for_tests("adguard/adguardhome:v0.107.79"),
            DnsRun {
                conf_dir: std::path::PathBuf::from("/state/dns/conf"),
                work_dir: std::path::PathBuf::from("/state/dns/work"),
                ui_host_port: 3333,
                dns_host: neko_domain::DNS_LOOPBACK,
            },
            "pw",
        );
        assert_eq!(engine.api().base(), "http://127.0.0.1:3333");
        assert_eq!(engine.run().ui_host_port, 3333);
        assert_eq!(
            engine.endpoint(),
            neko_domain::loopback_endpoint(),
            "the endpoint the readiness wait probes is the one the run publishes on"
        );
        // And the carrier it was given is the one it will run containers with.
        assert_eq!(engine.carrier().image(), "adguard/adguardhome:v0.107.79");
    }

    #[tokio::test]
    async fn starting_without_upstreams_is_refused_by_name() {
        // A resolver with no upstream answers `SERVFAIL` to everything, which reads as "the subsystem
        // is broken" to every user and every other subsystem — so the refusal is here, before a
        // container exists and before any file is written.
        let engine = ContainerDnsEngine::new(
            Carrier::described_for_tests("img"),
            DnsRun {
                conf_dir: std::path::PathBuf::from("/nonexistent/nekotui-dns/conf"),
                work_dir: std::path::PathBuf::from("/nonexistent/nekotui-dns/work"),
                ui_host_port: 3000,
                dns_host: neko_domain::DNS_LOOPBACK,
            },
            "pw",
        );
        let error = engine
            .start(&[])
            .await
            .expect_err("an empty upstream set must be refused");
        assert_eq!(error.code, ErrorCode::InvalidArgument);
    }

    /// The two silences are told apart, and the absent one carries this platform's own repair.
    ///
    /// This is the whole point of the host-port check (ADR-0070). The sentence a user actually saw —
    /// "the resolver started but did not answer a DNS query in time" — was true on a machine whose
    /// container runtime had never created the published mapping, and it pointed at the resolver
    /// instead of at the runtime. The test pins the branch that removes that ambiguity.
    ///
    /// It also pins the address. On a machine whose runtime is a virtual machine the endpoint is that
    /// machine's address and not loopback (ADR-0071), and a diagnosis that named loopback would send
    /// the user to check a port nothing was ever published on — so every branch has to carry the
    /// endpoint it was actually given.
    #[test]
    fn an_absent_host_port_is_reported_as_a_runtime_problem_not_a_resolver_one() {
        // `detail` is optional on the type, so it is read once through a helper rather than
        // unwrapped at every assertion — a missing detail here is a failure of the branch under
        // test, and an empty string makes the `contains` assertions say so.
        let detail = |error: &PublicError| error.detail.clone().unwrap_or_default();
        // A runtime's own address, which is the case loopback-only wording got wrong.
        let endpoint: SocketAddr = "192.168.64.2:53".parse().expect("an address");

        let absent = readiness_failure(endpoint, HostPortState::Absent, "example.com/A -> Timeout");
        assert_eq!(absent.code, ErrorCode::Timeout);
        assert!(
            absent.message.contains("published port"),
            "the message must name the port, not the resolver: {}",
            absent.message
        );
        assert!(
            detail(&absent).contains(absent_hint()),
            "the absent branch must carry this platform's repair"
        );
        assert!(
            detail(&absent).contains("example.com/A -> Timeout"),
            "the canary's own observation must survive into the diagnosis"
        );
        assert!(
            detail(&absent).contains(&endpoint.to_string()),
            "the diagnosis must name the address it actually used: {}",
            detail(&absent)
        );

        // A port that exists is a different repair: the mapping is there, so the resolver — or the
        // transport — is what to look at, and the sentence must not claim the port is missing.
        let listening = readiness_failure(
            endpoint,
            HostPortState::Listening,
            "example.com/A -> Timeout",
        );
        assert_eq!(listening.code, ErrorCode::Timeout);
        assert!(
            !detail(&listening).contains(absent_hint()),
            "a port that accepts a connection must not be reported as absent"
        );
        assert!(
            detail(&listening).contains("UDP"),
            "the TCP-carried-but-UDP-dropped case is the thing worth saying here"
        );
        assert!(
            detail(&listening).contains(udp_hint()),
            "and it must carry this platform's own repair, not just the observation"
        );
        assert!(
            !detail(&listening).contains("the container is reachable"),
            "a connection being accepted is not proof the container is the thing behind it: on macOS \
             the system's own mDNSResponder holds a wildcard listener on port 53, so this sentence \
             was true and pointed at the wrong component (ADR-0071)"
        );

        // And "no evidence" must not be dressed up as evidence either way.
        let unknown =
            readiness_failure(endpoint, HostPortState::Unknown, "example.com/A -> Timeout");
        assert!(!detail(&unknown).contains(absent_hint()));
        assert_ne!(detail(&unknown), detail(&listening));
    }
}
