//! WARP in the control layer: the **acquire** surface, and the actor that owns a node's sidecar.
//!
//! # What WARP is, after `ADR-0117`
//!
//! WARP is **not a subsystem**. It is a label on an ordinary group plus a smart `a` modal that
//! writes ordinary WireGuard nodes, and the nodes are ordinary servers that connect, test and delete
//! through the ordinary keys. Everything that used to make it a subsystem of its own — a profile
//! catalogue, a persisted state row, a published snapshot, a `w`-key state machine, a block of
//! dedicated ports — is gone, because every one of them was a second place to say something the
//! `servers` table already said.
//!
//! What is left is two things, and they are genuinely WARP's:
//!
//! * **[`WarpAcquire`]** — the modal's engine. It registers a Cloudflare device or parses a
//!   `wg-quick` file, turns the result into a **self-contained** [`neko_domain::ServerSpec`]
//!   (`Wgx`/`Mu`), and writes it as one row. The credentials ride inside `spec_json` exactly as
//!   `VlessSpec.uuid` does, so `ConfigBackupV1` carries a working WARP node for free.
//! * **[`WarpEngineHandle`]** — the actor that starts and stops the local sidecar a `WGx`/`Mu` node
//!   dials. This is the same sidecar the `xhttp` transport has always used; a WARP node is simply
//!   another thing that needs a loopback SOCKS listener it does not itself provide.
//!
//! # The sidecar is a transparent prerequisite, never a mode
//!
//! `AppService::ensure_sidecar_for` runs on every connect and every test, starts the node's sidecar
//! if it is not already up, and hands the plan a loopback address to dial. Nothing in the interface
//! knows this happened: `Enter`, `+`, `shift+<n>` and `l`/`s` contain no WARP branch anywhere,
//! because the only thing they call is the ordinary connect path.
//!
//! # The port is chosen by the operating system, per node (`ADR-0118`)
//!
//! A sidecar binds `127.0.0.1:0` and reports the port it got — the same move `RunningXray` makes —
//! so two nodes can never collide and a stale process can never make a fresh connect fail. The
//! registry below remembers the port **per key** (a node's id), which is what makes `up_spec`
//! idempotent: a second call on a live node answers the address it is already listening on instead
//! of restarting a tunnel the user is holding.
//!
//! # Nothing is published, and nothing is persisted
//!
//! There is no `watch` channel and no event: the state of WARP is the `servers` table, which the
//! catalogue already broadcasts as [`neko_domain::Event::CatalogInvalidated`]. There is no
//! `warp_state` row either — the terms gate is enforced per call (`require_warp_tos`), so a
//! remembered timestamp would be a fact nothing reads.

use std::path::Path;
use std::sync::Arc;

use neko_domain::{ErrorCode, GroupId, PublicError, ServerId, WarpDecoy, WarpTunnelKind};
use neko_platform::{AppConfig, AppPaths};
use neko_runtime::warp::account::AccountStore;
use neko_runtime::warp::engine::{RunningWarp, WarpRuntimePaths, sweep_all};
use neko_runtime::warp::profile::{WarpSecrets, WireGuardMaterial, attempts_for};
use neko_runtime::warp::profile_store::ProfileStore;
use neko_runtime::warp::resolver::{UsqueInfo, UsqueResolver};
use neko_runtime::warp::spec::render_for;
use neko_runtime::warp::{RegisterOptions, WgRegistration, probe, register, register_wg};
use neko_runtime::{XrayInfo, XrayResolver};
use neko_store::DbHandle;
use serde::{Deserialize, Serialize};
use tokio::sync::{mpsc, oneshot};
use tokio_util::sync::CancellationToken;

/// Handbook §12.2: `mpsc::channel(8)`. A full channel is `RuntimeBusy`, which is the whole of the
/// "a second fast `Enter` does not queue up" rule — the interface sends a command and returns, so
/// this queue is the only place a double press could pile up.
const COMMAND_QUEUE: usize = 8;

/// Handbook §7.2: the whole budget for trying variants, across every one of them.
const UP_BUDGET: std::time::Duration = std::time::Duration::from_secs(40);

/// A boxed future, because the handle's spec-driven methods are used behind `dyn` in tests.
///
/// `async fn` in a trait is not dyn-compatible, and adding `async-trait` for it would be a new
/// dependency (rule §22.23). One alias and three boxed returns is the cheaper answer, and it is the
/// same shape `HostEngine` already uses for the same reason.
pub type BoxFuture<'a, T> = std::pin::Pin<Box<dyn std::future::Future<Output = T> + Send + 'a>>;

// ─────────────────────────────────────────────────────────────────────────────────────────────────
// the actor
// ─────────────────────────────────────────────────────────────────────────────────────────────────

/// What the actor needs that is not the process it owns.
///
/// A struct rather than four parameters, because the actor is spawned once and the caller should not
/// have to remember which of them may be absent: `release_mode` belongs to the binary, not to the
/// caller.
pub struct WarpEngineContext {
    pub paths: AppPaths,
    /// How `usque` is found: the MASQUE engine.
    pub resolver: UsqueResolver,
    /// How `xray` is found: the WireGuard engine (`ADR-0099`).
    ///
    /// Both are here because a node's transport decides which one runs, and the actor is what starts
    /// it — so the actor, not a caller, must be able to resolve either.
    pub xray: XrayResolver,
    pub cfg: AppConfig,
}

impl std::fmt::Debug for WarpEngineContext {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("WarpEngineContext")
            .field("warp_dir", &self.paths.warp_data_dir())
            .finish_non_exhaustive()
    }
}

/// A command sent to the actor. Private: the handle's methods are the vocabulary.
///
/// Every command **names a node** (`key` is its id), because the actor owns one sidecar per node
/// rather than one per installation. The port does **not** travel with the command: since `ADR-0118`
/// it is chosen by the operating system inside the actor and reported back.
#[derive(Debug)]
enum Command {
    /// Start one sidecar from **spec-carried** secrets (`ADR-0117`); `key` is the node's id.
    ///
    /// The reply carries the port the sidecar bound: it is chosen here, by the OS, and the caller
    /// needs it to compile the plan that dials it.
    UpSpec {
        key: String,
        secrets: WarpSecrets,
        reply: oneshot::Sender<Result<u16, PublicError>>,
    },
    /// Stop every sidecar whose key is not in `keep`.
    Retain {
        keep: Vec<String>,
        reply: oneshot::Sender<Result<(), PublicError>>,
    },
}

/// The handle the rest of the product holds: a command channel into the actor.
#[derive(Clone)]
pub struct WarpEngineHandle {
    tx: mpsc::Sender<Command>,
    ctx: Arc<WarpEngineContext>,
}

impl std::fmt::Debug for WarpEngineHandle {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("WarpEngineHandle")
            .field("warp_dir", &self.ctx.paths.warp_data_dir())
            .finish_non_exhaustive()
    }
}

/// The spec-driven start surface (`ADR-0117`), outside any trait: nodes are keyed by id and carry
/// their own secrets.
impl WarpEngineHandle {
    /// Start the actor: **one per process**, spawned once (`ADR-0080` decision 2).
    ///
    /// It sweeps orphans before it takes its first command, so a sidecar left behind by a crash is
    /// gone before anything else happens — and the sweep kills a recorded process **only** when its
    /// `ProcessIdentity` still matches, because a recycled pid belongs to somebody else.
    ///
    /// The actor is built before the channel exists, so the sweep and the binary resolution happen
    /// exactly once and no caller races them.
    #[must_use]
    pub fn spawn(ctx: WarpEngineContext) -> Self {
        let (tx, mut rx) = mpsc::channel(COMMAND_QUEUE);
        let shared = Arc::new(ctx);
        let mut actor = Actor::new(Arc::clone(&shared));
        tokio::spawn(async move {
            while let Some(command) = rx.recv().await {
                match command {
                    Command::UpSpec {
                        key,
                        secrets,
                        reply,
                    } => {
                        let result = actor.up_spec(&key, secrets).await;
                        let _ = reply.send(result);
                    }
                    Command::Retain { keep, reply } => {
                        let result = actor.retain(&keep).await;
                        let _ = reply.send(result);
                    }
                }
            }
            // §12.3: the config outlives nothing. `RunningWarp`'s `Drop` cannot kill a child — it is
            // not async — so the actor's own end is where the child is actually stopped.
            actor.shutdown().await;
        });
        Self { tx, ctx: shared }
    }

    /// Where `usque` is and what it says it is.
    ///
    /// Asked of the resolver on demand rather than cached, because the version probe is a **process
    /// spawn** and the acquire surface asks for it once per command.
    #[must_use]
    pub fn engine_info(&self) -> Option<UsqueInfo> {
        self.ctx
            .resolver
            .resolve_optional(&self.ctx.cfg)
            .ok()
            .flatten()
    }

    /// Bring one node's sidecar up and answer **the port it bound**.
    ///
    /// The port is the actor's answer, not the caller's, and that is the fix of `ADR-0118`: a node's
    /// sidecar listens on an OS-chosen loopback port, so the caller cannot name it in advance. A live
    /// sidecar under the same key is reused and its port is returned unchanged, which is what makes
    /// this call usable as a prerequisite on every connect without dropping a working tunnel.
    ///
    /// # Errors
    ///
    /// [`ErrorCode::WarpEngineUnavailable`] when the node's engine is not installed,
    /// [`ErrorCode::PortBusy`] when the OS-chosen port was taken between the probe and the bind, and
    /// [`ErrorCode::WarpUnreachable`] when every variant was tried and none tunnelled.
    pub fn up_spec<'a>(
        &'a self,
        key: &'a str,
        secrets: WarpSecrets,
    ) -> BoxFuture<'a, Result<u16, PublicError>> {
        Box::pin(async move {
            let (reply, answer) = oneshot::channel();
            self.send(Command::UpSpec {
                key: key.to_owned(),
                secrets,
                reply,
            })?;
            answer.await.map_err(|_| actor_gone())?
        })
    }

    /// Stop every sidecar whose key is **not** in `keep`.
    ///
    /// The lifecycle half of `ADR-0118`: a sidecar exists for a node the plan is using (or a node a
    /// test is measuring right now), and nothing else. Without this, a latency or speed test on node
    /// A leaves A's process alive for the life of the application — which is how a fixed port used
    /// to become "already in use" for node B.
    ///
    /// An empty `keep` stops everything, which is what tearing the runtime down wants.
    pub fn retain<'a>(&'a self, keep: Vec<String>) -> BoxFuture<'a, Result<(), PublicError>> {
        Box::pin(async move {
            let (reply, answer) = oneshot::channel();
            self.send(Command::Retain { keep, reply })?;
            answer.await.map_err(|_| actor_gone())?
        })
    }

    fn send(&self, command: Command) -> Result<(), PublicError> {
        // `try_send`, not `send`: a full queue means the previous command is still running, and the
        // honest answer to a second `Enter` in that state is `RuntimeBusy` (§12.2) rather than a wait
        // that would put it behind the first one's whole 40-second budget.
        self.tx.try_send(command).map_err(|error| match error {
            mpsc::error::TrySendError::Full(_) => PublicError::new(
                ErrorCode::RuntimeBusy,
                "the WARP sidecar engine is already working on a command",
            )
            .detail("wait for the current operation to finish and try again"),
            mpsc::error::TrySendError::Closed(_) => actor_gone(),
        })
    }
}

/// The actor's answer when its channel is gone: the runtime it belonged to has stopped.
fn actor_gone() -> PublicError {
    PublicError::new(
        ErrorCode::RuntimeOwnedElsewhere,
        "the WARP sidecar engine is not running in this process",
    )
    .detail("another runtime owns the sidecar, or this one is shutting down")
}

/// One of the two engine binaries, resolved and ready to be spawned.
///
/// A small enum rather than a `PathBuf` because the version is worth keeping in a log line: "the
/// WireGuard engine is 26.3.27" is a sentence that only means something with both halves.
#[derive(Debug, Clone)]
enum BinaryInfo {
    Usque(UsqueInfo),
    Xray(XrayInfo),
}

impl BinaryInfo {
    fn path(&self) -> &Path {
        match self {
            Self::Usque(info) => &info.path,
            Self::Xray(info) => &info.path,
        }
    }

    fn describe(&self) -> String {
        match self {
            Self::Usque(info) => format!("usque {}", info.version),
            Self::Xray(info) => format!("xray {}", info.version),
        }
    }
}

/// One node's live sidecar.
///
/// The variant and the port travel with the process because both are per-node facts: the variant is
/// what the engine actually started (it may differ from the first one tried), and the port is what
/// the plan must dial. Neither can be re-derived — the port is OS-chosen and the variant is a
/// measurement — so they are recorded at the moment the probe admits the process.
struct Live {
    process: RunningWarp,
    variant: String,
    port: u16,
}

/// The actor's own state.
struct Actor {
    ctx: Arc<WarpEngineContext>,
    /// One sidecar per node (`ADR-0117`), keyed by the node's id.
    ///
    /// The map is the whole of the model: a WARP node is an ordinary server row whose peer happens
    /// to be a process this product owns, and a plan that carries several WARP rows therefore needs
    /// several sidecars. The size is bounded by the plan rather than by a policy.
    ///
    /// **An entry exists here only after a probe admitted it.** A sidecar that is bound but has not
    /// tunnelled is absent, which is what keeps "the map says a node is up" and "traffic goes
    /// through" the same statement (rule §22.18).
    running: std::collections::HashMap<String, Live>,
    /// Resolved once at start-up: the version probe is a process spawn, and no connect may pay for
    /// one. Re-resolved when a start fails, because a binary that appeared later is a real state.
    binary: Option<UsqueInfo>,
}

impl Actor {
    fn new(ctx: Arc<WarpEngineContext>) -> Self {
        // Before anything else: an orphan from a crash is a process holding this installation's
        // ports and a `config.json` carrying a private key on disk. The sweep walks the whole tree,
        // because the actor cannot name the nodes before it has read the database.
        if let Err(error) = sweep_all(ctx.paths.warp_runtime_dir()) {
            tracing::warn!(target: "warp", message = %error.message, "the WARP orphan sweep failed");
        }
        let binary = ctx.resolver.resolve_optional(&ctx.cfg).ok().flatten();
        Self {
            ctx,
            running: std::collections::HashMap::new(),
            binary,
        }
    }

    /// The paths one node's sidecar owns while it runs.
    fn paths_for(&self, key: &str) -> WarpRuntimePaths {
        WarpRuntimePaths::sidecar(self.ctx.paths.warp_runtime_dir(), key)
    }

    /// The loopback address one node's sidecar is probed on.
    ///
    /// An associated function rather than a method, because the answer is a function of the port and
    /// nothing else — the actor owns no part of it, and a `&self` here would be a receiver that
    /// exists only to make the call read like the others.
    fn probe_address(port: u16) -> std::net::SocketAddr {
        std::net::SocketAddr::from(([127, 0, 0, 1], port))
    }

    /// The engine binary for `engine`, re-resolving once so a binary installed after start-up is
    /// found.
    ///
    /// Which binary that is depends on the node's transport (`ADR-0099`): `usque` for MASQUE, `xray`
    /// for WireGuard. Resolving them from one cache would answer the second question with the first
    /// one's binary, and the failure would surface as a port that never binds.
    fn binary(&mut self, engine: neko_domain::WarpEngineKind) -> Result<BinaryInfo, PublicError> {
        match engine {
            neko_domain::WarpEngineKind::Usque => {
                if self.binary.is_none() {
                    self.binary = self
                        .ctx
                        .resolver
                        .resolve_optional(&self.ctx.cfg)
                        .ok()
                        .flatten();
                }
                self.binary.clone().map(BinaryInfo::Usque).ok_or_else(|| {
                    PublicError::new(
                        ErrorCode::WarpEngineUnavailable,
                        "the WARP engine (usque) is not installed",
                    )
                    .detail(
                        "the release ships it as bin/usque; for a development build run `just \
                         usque`, or point `usque_path` at it in the configuration",
                    )
                })
            }
            neko_domain::WarpEngineKind::Xray => self
                .ctx
                .xray
                .resolve_optional(&self.ctx.cfg)
                .ok()
                .flatten()
                .map(BinaryInfo::Xray)
                .ok_or_else(|| {
                    PublicError::new(
                        ErrorCode::WarpEngineUnavailable,
                        "the WireGuard engine (xray) is not installed",
                    )
                    .detail(
                        "a WARP node registered as WireGuard runs through bin/xray; install the \
                         release bundle, or point `xray_path` at the binary in the configuration",
                    )
                }),
        }
    }

    /// Bring one node's sidecar up, trying variants in the order §7.2 prescribes.
    ///
    /// # Already up is a no-op
    ///
    /// When the node already has an admitted sidecar this returns its port without touching the
    /// process. That is what makes the call usable as a **prerequisite** (`AppService::connect_primary`
    /// runs it before every connect): restarting a working tunnel on each `Enter` would drop the
    /// connection the user is holding.
    ///
    /// A recorded process that has since died is replaced rather than reported: the entry exists to
    /// answer "where do I dial", and a port nobody listens on is the one answer that must never be
    /// given. This is why there is no health tick — the check costs one `try_wait` on the path that
    /// was going to use the answer anyway.
    async fn up_spec(&mut self, key: &str, secrets: WarpSecrets) -> Result<u16, PublicError> {
        if let Some(live) = self.running.get_mut(key) {
            match live.process.poll_exit() {
                Ok(None) => return Ok(live.port),
                Ok(Some(how)) => {
                    tracing::warn!(target: "warp", node = %key, message = %how, "the WARP sidecar exited; it will be restarted");
                }
                Err(error) => {
                    tracing::warn!(target: "warp", node = %key, message = %error.message, "the WARP sidecar cannot be polled; it will be restarted");
                }
            }
            self.running.remove(key);
        }
        let port = neko_runtime::warp::ephemeral_loopback_port()?;
        self.up_inner(key, port, &secrets).await?;
        Ok(port)
    }

    /// Stop every sidecar whose key is **not** in `keep` (`ADR-0118`).
    ///
    /// The other half of the per-node lifecycle: a node's sidecar is kept for as long as the plan (or
    /// a running test) needs it, and released the moment the plan is recompiled without it. A release
    /// that fails is reported rather than swallowed — a process still holding a port the user
    /// believes is gone is the failure this whole change exists to end — but it does not abort the
    /// sweep: one unkillable orphan must not keep the rest alive.
    async fn retain(&mut self, keep: &[String]) -> Result<(), PublicError> {
        let doomed: Vec<String> = self
            .running
            .keys()
            .filter(|key| !keep.iter().any(|kept| kept == *key))
            .cloned()
            .collect();
        let mut failure: Option<PublicError> = None;
        for key in doomed {
            if let Err(error) = self.stop_running(Some(&key)).await {
                tracing::warn!(
                    target: "warp",
                    node = %key,
                    message = %error.message,
                    "a WARP sidecar outside the plan did not stop"
                );
                failure.get_or_insert(error);
            }
        }
        match failure {
            Some(error) => Err(error),
            None => Ok(()),
        }
    }

    /// The shared start loop: secrets in, one sidecar out, every attempt measured.
    async fn up_inner(
        &mut self,
        key: &str,
        port: u16,
        secrets: &WarpSecrets,
    ) -> Result<(), PublicError> {
        let binary = self.binary(secrets.engine())?;
        // Which binary this is decides what the sidecar's own errors mean, so it is recorded next to
        // them: a log that says "could not parse config" without saying which engine produced it is
        // half a diagnostic (the same class as `ADR-0094`'s dropped stderr, one layer up).
        tracing::debug!(
            target: "warp",
            node = %key,
            engine = %binary.describe(),
            port,
            "starting the WARP sidecar"
        );
        // No remembered preference any more (`ADR-0118`): the variant that worked last was stored in
        // `warp_state`, which is gone. The order is the transport table's own, and the probe below
        // is what decides.
        let table = attempts_for(secrets, None, None).inspect_err(|_| {
            tracing::info!(target: "warp", node = %key, "no variant to try");
        })?;
        // A restart is a replacement, not an addition: the old process holds this node's port, so it
        // has to be gone before the new one can bind it.
        self.stop_running(Some(key)).await?;

        let deadline = tokio::time::Instant::now() + UP_BUDGET;
        let paths = self.paths_for(key);
        let mut tried: Vec<String> = Vec::new();
        let mut first_start_error: Option<PublicError> = None;

        for attempt in table {
            if tokio::time::Instant::now() >= deadline {
                break;
            }
            let label = attempt.label();
            let launch = match render_for(secrets, &attempt, port, &paths.config) {
                Ok(launch) => launch,
                Err(error) => {
                    // The same shape as a start that failed: a launch that cannot be rendered is an
                    // attempt that never happened, and it has to appear in the report or the answer
                    // would claim fewer things were tried.
                    first_start_error.get_or_insert_with(|| error.clone());
                    tried.push(format!("{label}: could not be rendered"));
                    continue;
                }
            };
            let cancellation = CancellationToken::new();
            match RunningWarp::start(binary.path(), &launch, port, paths.clone(), cancellation)
                .await
            {
                Ok(running) => {
                    let report = probe(&label, Self::probe_address(port), now_ms()).await;
                    if report.is_success() {
                        self.running.insert(
                            key.to_owned(),
                            Live {
                                process: running,
                                variant: label,
                                port,
                            },
                        );
                        tracing::info!(target: "warp", node = %key, variant = %self.running[key].variant, port, "the WARP sidecar is up");
                        return Ok(());
                    }
                    // Not tunnelled: this variant is stopped before the next one is tried, so two
                    // processes never hold the same port.
                    tried.push(format!("{label}: {}", report.verdict.as_str()));
                    let _ = running.stop().await;
                }
                Err(error) => {
                    first_start_error.get_or_insert_with(|| error.clone());
                    tried.push(format!(
                        "{label}: {}",
                        neko_runtime::warp::redact(&error.message)
                    ));
                }
            }
        }

        // A variant that never started is a different failure from one that started and did not
        // tunnel, and the difference is what the user has to act on: `unreachable` would send them
        // to look at the network when the answer is "the engine would not run".
        let error = match first_start_error {
            Some(error) if tried.iter().all(|line| !line.contains("unreachable")) => error,
            _ => PublicError::new(
                ErrorCode::WarpUnreachable,
                format!("the WARP node {key} did not reach the tunnel"),
            )
            .detail(format!("variants tried — {}", tried.join("; "))),
        };
        tracing::warn!(target: "warp", node = %key, message = %error.message, "the WARP sidecar did not come up");
        Err(error)
    }

    /// Stop the named sidecar, or all of them when `key` is `None`.
    ///
    /// Every process is attempted even when one refuses to stop: a stop that gave up on the first
    /// failure would leave the rest of the ports held, and the caller's error is about the first
    /// failure rather than about the last success.
    async fn stop_running(&mut self, key: Option<&str>) -> Result<(), PublicError> {
        let targets: Vec<String> = match key {
            Some(id) => self
                .running
                .contains_key(id)
                .then(|| id.to_owned())
                .into_iter()
                .collect(),
            None => self.running.keys().cloned().collect(),
        };
        let mut first_error: Option<PublicError> = None;
        for id in targets {
            // Nothing running is not a failure: stopping an idle sidecar is the state the caller
            // asked for.
            let Some(live) = self.running.remove(&id) else {
                continue;
            };
            if let Err(error) = live.process.stop().await {
                tracing::warn!(target: "warp", node = %id, message = %error.message, "the WARP sidecar did not stop");
                first_error.get_or_insert(error);
            }
        }
        match first_error {
            Some(error) => Err(error),
            None => Ok(()),
        }
    }

    /// The actor's end: stop every child and sweep. §12.3.
    async fn shutdown(&mut self) {
        if let Err(error) = self.stop_running(None).await {
            tracing::warn!(target: "warp", message = %error.message, "a sidecar would not stop at shutdown");
        }
        // §12.3: the config outlives nothing. `RunningWarp::stop` sweeps the directory of every
        // sidecar it owned; the walk below is for the ones a crash left behind, and the legacy root
        // is swept because a machine upgraded from the old model can still hold files there.
        WarpRuntimePaths::under(self.ctx.paths.warp_runtime_dir()).sweep();
        if let Ok(entries) = std::fs::read_dir(self.ctx.paths.warp_runtime_dir().join("sidecars")) {
            for entry in entries.flatten() {
                if let Some(name) = entry.file_name().to_str() {
                    self.paths_for(name).sweep();
                }
            }
        }
    }
}

// ─────────────────────────────────────────────────────────────────────────────────────────────────
// the acquire surface
// ─────────────────────────────────────────────────────────────────────────────────────────────────

/// What the `a` modal's engine did, for the interface to report.
///
/// No secret, and no path to one: the device id is Cloudflare's public identifier for the
/// registration, and the node id is the handle the interface uses to select the row it just wrote.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WarpSetup {
    /// The non-secret device identifier (rule §22.11). Never the token.
    pub device_id: String,
    /// The `servers` row the acquired node was written as.
    pub node_id: String,
    /// Whether the registration went through a proxy (`--via`).
    pub via: Option<String>,
}

/// What adding a node produced, for the interface to report.
///
/// The id is the handle and the name is the label; a caller that needs either reads it from the
/// group's ordinary catalogue, because the node **is** an ordinary row.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WarpProfileAdded {
    pub id: String,
    pub name: String,
}

/// What `GET /v1/warp` reports: whether this machine can acquire, and what it has acquired.
///
/// Four facts, and none of them is a subsystem state: there is no phase, no variant and no port,
/// because a WARP node's phase is the plan's and its port is chosen per start. What a caller needs
/// before opening the modal is "is there a group to put a node in, how many are in it, and are the
/// two engines this build can drive actually installed".
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WarpStatus {
    /// The labelled group, when one exists.
    pub group_id: Option<GroupId>,
    /// How many nodes the labelled group holds.
    pub nodes: usize,
    /// Whether `xray` — the WireGuard engine — resolves on this machine.
    pub wireguard_engine: bool,
    /// Whether `usque` — the MASQUE engine — resolves on this machine.
    pub masque_engine: bool,
}

/// The acquire surface: the `a` modal's engine, and the fold that retires the old model.
///
/// Built per call from handles, exactly like `DnsService` and `ZapretService`: it holds no process
/// state, because [`WarpEngineHandle`] does, and an actor per call would be two actors on one
/// runtime directory.
pub struct WarpAcquire {
    paths: AppPaths,
    db: DbHandle,
    /// The **legacy** single-account file, read only by the fold and the old `setup` path.
    ///
    /// A machine that carried the single-account model into this version still has one, and the fold
    /// is what turns it into an ordinary node. Nothing writes it any more.
    accounts: AccountStore,
    /// The **legacy** per-profile secrets directory, for the same reason and with the same lifetime:
    /// the fold reads it, and then it is deleted.
    profiles: ProfileStore,
    resolver: UsqueResolver,
    xray: XrayResolver,
    cfg: AppConfig,
}

impl std::fmt::Debug for WarpAcquire {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("WarpAcquire")
            .field("warp_dir", &self.paths.warp_data_dir())
            .finish_non_exhaustive()
    }
}

impl WarpAcquire {
    /// The surface over these handles.
    #[must_use]
    pub fn new(
        paths: AppPaths,
        db: DbHandle,
        resolver: UsqueResolver,
        xray: XrayResolver,
        cfg: AppConfig,
    ) -> Self {
        let accounts = AccountStore::new(paths.warp_account_file());
        let profiles = ProfileStore::new(paths.warp_profiles_dir());
        Self {
            paths,
            db,
            accounts,
            profiles,
            resolver,
            xray,
            cfg,
        }
    }

    /// What this machine can acquire, and what it already has.
    ///
    /// # Errors
    ///
    /// Whatever the database reports. An engine that does not resolve is **not** an error: "xray is
    /// not installed" is the answer the caller asked for, not a failure to answer.
    pub async fn status(&self) -> Result<WarpStatus, PublicError> {
        let groups = self.db.list_groups().await?;
        let labelled = groups.iter().find(|group| group.warp_label);
        Ok(WarpStatus {
            group_id: labelled.map(|group| group.id),
            nodes: labelled.map_or(0, |group| group.server_count as usize),
            wireguard_engine: self
                .xray
                .resolve_optional(&self.cfg)
                .is_ok_and(|found| found.is_some()),
            masque_engine: self
                .resolver
                .resolve_optional(&self.cfg)
                .is_ok_and(|found| found.is_some()),
        })
    }

    /// Register a device and write it as an ordinary MASQUE node.
    ///
    /// The old `setup` wrote `account.json` and left the row to a later healing pass; there is no
    /// such pass any more, so this is exactly [`Self::add_generated`] with the transport fixed. The
    /// name is kept because `nekotui warp setup` and `POST /v1/warp/setup` are the documented entry
    /// points and a caller that predates the modal should keep working.
    ///
    /// The terms gate is the caller's (`require_warp_tos` in the service layer): registering a device
    /// accepts Cloudflare's terms, and this function is below the layer that asks.
    ///
    /// # Errors
    ///
    /// As [`Self::add_generated`].
    pub async fn setup(&self, via: Option<&str>) -> Result<WarpSetup, PublicError> {
        let mut options = RegisterOptions::accepting_tos();
        options.via = via.map(ToOwned::to_owned);
        let account = register(&options).await?;
        let device_id = account.device_id.clone();
        let node_id = self
            .write_node(
                "setup",
                &account.device_id.clone(),
                WARP_LEGACY_PROFILE_NAME,
                &WarpSecrets::Masque(account),
            )
            .await?;
        Ok(WarpSetup {
            device_id,
            node_id: node_id.to_string(),
            via: via.map(ToOwned::to_owned),
        })
    }

    /// Generate a node by registering a fresh Cloudflare device (`ADR-0101`).
    ///
    /// One modal, two transports: `WireGuard` stops after step 1 and keeps the X25519 key it made,
    /// MASQUE runs the whole two-step enrolment. Both write **one self-contained row** — credentials
    /// inside `spec_json` — and neither touches a secrets file.
    ///
    /// # Errors
    ///
    /// [`ErrorCode::WarpTosRequired`] before any request (the caller's gate), plus whatever
    /// [`register`]/[`register_wg`] report, plus whatever the row write reports.
    pub async fn add_generated(
        &self,
        transport: WarpTunnelKind,
        via: Option<&str>,
    ) -> Result<WarpProfileAdded, PublicError> {
        let mut options = RegisterOptions::accepting_tos();
        options.via = via.map(ToOwned::to_owned);
        let (secrets, name, key) = match transport {
            WarpTunnelKind::WireGuard => {
                let WgRegistration {
                    account,
                    endpoint: address,
                    notes,
                } = register_wg(&options).await?;
                for note in notes {
                    tracing::info!(target: "warp", note = %note, "WARP registration note");
                }
                let key = account.device_id.clone();
                let material = WireGuardMaterial {
                    account,
                    // A registered WireGuard device carries no obfuscation of its own, and a node
                    // without one does not tunnel on a blocked network (measured: the same node with
                    // the recipe answered 6 of 6 where the bare one answered 0). So the built-in QUIC
                    // recipe is attached here rather than left for the user to discover.
                    decoy: WarpDecoy::default_quic(),
                    endpoint: address,
                };
                (
                    WarpSecrets::WireGuard(material),
                    "WARP (WireGuard)".to_owned(),
                    key,
                )
            }
            WarpTunnelKind::Masque => {
                let account = register(&options).await?;
                let key = account.device_id.clone();
                (
                    WarpSecrets::Masque(account),
                    WARP_LEGACY_PROFILE_NAME.to_owned(),
                    key,
                )
            }
        };
        let server_id = self.write_node("wg", &key, &name, &secrets).await?;
        Ok(WarpProfileAdded {
            id: server_id.to_string(),
            name,
        })
    }

    /// Add a node from a `wg-quick`/`AmneziaWG` `.conf` (supplement D5).
    ///
    /// The endpoint is turned into an **address** here: a file that named
    /// `engage.cloudflareclient.com` gets a pool address instead, because the address form is the one
    /// measured to dial (iteration 35, `warp-w0-findings.md` §12).
    ///
    /// # Errors
    ///
    /// [`ErrorCode::IoError`] when the file cannot be read, [`ErrorCode::ParseFailed`] when it is not
    /// a config at all and [`ErrorCode::WarpProfileImportRejected`] when it is one but not a WARP
    /// profile (a different peer key, or `AmneziaWG` parameters only a server would use).
    pub async fn add_import(&self, path: &Path) -> Result<WarpProfileAdded, PublicError> {
        let text = std::fs::read_to_string(path).map_err(|error| {
            PublicError::new(ErrorCode::IoError, "cannot read the WARP profile file")
                .detail(format!("{}: {error}", path.display()))
        })?;
        let import = neko_runtime::warp::wgconf::parse(&text)?;
        for note in &import.notes {
            tracing::info!(target: "warp", note = %note, "WARP import note");
        }
        let endpoint = import
            .endpoint
            .as_deref()
            .and_then(endpoint_address)
            .unwrap_or_else(neko_runtime::warp::wgconf::pool_endpoint);
        // The same reason the generated path attaches one: a plain `wg-quick` WARP file carries no
        // obfuscation, and a node without one does not tunnel on a blocked network. Refusing the
        // import would hand the user a node that cannot work.
        let mut decoy = import.decoy;
        if decoy.is_effectively_empty() {
            decoy = WarpDecoy::default_quic();
            tracing::info!(
                target: "warp",
                "the imported profile carried no decoy; the built-in QUIC recipe is used"
            );
        }
        let name = path.file_stem().map_or_else(
            || "WARP (imported)".to_owned(),
            |stem| stem.to_string_lossy().into_owned(),
        );
        let material = WireGuardMaterial {
            account: import.account,
            decoy,
            endpoint,
        };
        // The dedupe key is a **digest of the device's own private key**, not the key: the key is
        // stored, and the store's dedupe key is a column a backup carries. Two files that name the
        // same device are one node; two files that name different devices are two, even though every
        // WARP `wg-quick` file carries the same peer key.
        let key = key_digest(material.account.private_key.expose());
        let server_id = self
            .write_node("import", &key, &name, &WarpSecrets::WireGuard(material))
            .await?;
        Ok(WarpProfileAdded {
            id: server_id.to_string(),
            name,
        })
    }

    /// Forget this machine's WARP material: the group, its nodes, and the legacy files.
    ///
    /// The group goes whole rather than node by node, because the group **is** the WARP surface
    /// (`ADR-0117`): leaving it behind would leave a labelled group with nothing in it and an `a`
    /// key that opens a modal for no reason. The account file and the profile directory go with it —
    /// they are the previous model's secret store, and the credentials they held are inside the rows
    /// being deleted.
    ///
    /// # Errors
    ///
    /// Whatever the database reports. A missing account file is not an error: a machine that has
    /// only ever used the modal has none.
    pub async fn forget(&self) -> Result<usize, PublicError> {
        let mut removed = 0usize;
        if let Some(group) = self
            .db
            .list_groups()
            .await?
            .into_iter()
            .find(|group| group.warp_label)
        {
            removed = group.server_count as usize;
            self.db.delete_group(group.id, group.revision).await?;
        }
        let _ = self.accounts.remove();
        let _ = std::fs::remove_dir_all(self.profiles.dir());
        // The retired state row's table, if this installation still has one: `forget` is the last
        // thing that could have read it.
        let _ = self.db.warp_drop_state_table().await;
        tracing::info!(target: "warp", removed, "the WARP group and its nodes were forgotten");
        Ok(removed)
    }

    /// The iteration-39 fold (`ADR-0117`): every old profile becomes a self-contained node.
    ///
    /// Runs once at startup. Three steps, in this order, because each one is what makes the next
    /// safe:
    ///
    /// 1. the **catalogue** (`warp_profiles`) is read and each row's secrets file is turned into a
    ///    self-contained spec and written to the row that profile already owned, or to a new one;
    /// 2. the legacy single `account.json`, if it is still there, becomes one more node;
    /// 3. the catalogue table and the state table are dropped and the secret files are deleted.
    ///
    /// A profile whose secrets file cannot be read is skipped and **not** counted: its table row
    /// survives, so the fold is retried on the next start rather than dropping credentials that a
    /// later run could still have read. A second run finds no table, folds nothing, and answers `0`.
    ///
    /// # Errors
    ///
    /// Whatever the database reports. A failure defers the whole fold to the next start.
    pub async fn fold(&self) -> Result<usize, PublicError> {
        let group = self
            .db
            .warp_ensure_group(WARP_GROUP_NAME.to_owned())
            .await?;
        let legacy = self.db.warp_legacy_profiles().await?;
        let mut folded = 0usize;
        let mut readable = 0usize;
        for row in &legacy {
            let Ok(secrets) = self.profiles.load(&row.id) else {
                tracing::warn!(
                    target: "warp",
                    profile = %row.id,
                    "the fold skipped a profile whose secrets cannot be read"
                );
                continue;
            };
            readable += 1;
            let (spec, dedupe_key) = spec_from_secrets("fold", &row.id, &secrets);
            self.db
                .warp_fold_node(row.server_id, group, row.name.clone(), dedupe_key, spec)
                .await?;
            let _ = self.profiles.remove(&row.id);
            folded += 1;
        }
        // The legacy single account is a profile too, and the machine that has one has never had a
        // catalogue row for it. It is folded on its own key so a second run is a no-op even when the
        // table is still there because another profile could not be read.
        if let Ok(account) = self.accounts.load() {
            let (spec, dedupe_key) = spec_from_secrets(
                "legacy",
                &account.device_id.clone(),
                &WarpSecrets::Masque(account),
            );
            self.db
                .warp_fold_node(
                    None,
                    group,
                    WARP_LEGACY_PROFILE_NAME.to_owned(),
                    dedupe_key,
                    spec,
                )
                .await?;
            let _ = self.accounts.remove();
            folded += 1;
        }
        if readable > 0 || !legacy.is_empty() {
            self.db.warp_drop_profiles_table().await?;
            let _ = std::fs::remove_dir_all(self.profiles.dir());
            tracing::info!(target: "warp", folded, "the WARP catalogue folded into self-contained nodes");
        }
        // Unconditional: the state table's contents are all either derived now or gone with the
        // model, and a start that left it behind would leave a table nothing reads.
        let _ = self.db.warp_drop_state_table().await;
        Ok(folded)
    }

    /// The one write: turn acquired secrets into a self-contained node row.
    ///
    /// The `a` modal's whole write path. Registration or import produced secrets; the secrets become
    /// a [`neko_domain::ServerSpec`] with the credentials inside; the row lands in the labelled group
    /// through the ordinary insert. No catalogue row, no secrets file, no healing pass afterwards.
    async fn write_node(
        &self,
        kind: &str,
        key: &str,
        name: &str,
        secrets: &WarpSecrets,
    ) -> Result<ServerId, PublicError> {
        let group = self
            .db
            .warp_ensure_group(WARP_GROUP_NAME.to_owned())
            .await?;
        let revision = self
            .db
            .list_groups()
            .await?
            .iter()
            .find(|summary| summary.id == group)
            .map_or(0, |summary| summary.revision);
        let (spec, dedupe_key) = spec_from_secrets(kind, key, secrets);
        self.db
            .warp_insert_node(group, revision, name.to_owned(), dedupe_key, spec)
            .await
    }
}

/// Unix milliseconds, from the one clock the rest of the subsystem uses.
fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |elapsed| {
            i64::try_from(elapsed.as_millis()).unwrap_or(i64::MAX)
        })
}

/// The identity an imported `wg-quick` device is deduped by: `sha256` of its private key, hex, cut
/// to sixteen characters.
///
/// The private key itself is never a key: the store's `dedupe_key` is a column, so a raw secret there
/// would ride into every backup and every export (rules §22.11/§22.12). A digest is enough — the
/// question is only "have I seen this device before" — and the truncation is for readability in a
/// log line, at a collision probability that does not matter for a user's own handful of devices.
///
/// The peer key is deliberately **not** the identity: every WARP `wg-quick` file carries the same
/// peer, so deduping by it would merge two genuinely different devices into one node.
fn key_digest(private_key: &str) -> String {
    use sha2::{Digest as _, Sha256};
    let digest = Sha256::digest(private_key.as_bytes());
    let hex = format!("{digest:x}");
    hex.chars().take(16).collect()
}

/// A free function that reads a literal address out of an endpoint that may carry a port.
///
/// `"162.159.195.1:3581"` and `"162.159.195.1"` and `"[2606:4700::1]:2408"` are all addresses; a
/// host name is not, and returns `None` so a caller can replace it with a pool address. Never a DNS
/// resolution: the whole point of the pool is that a literal is what gets dialled.
fn endpoint_address(raw: &str) -> Option<String> {
    let raw = raw.trim();
    if raw.is_empty() {
        return None;
    }
    if let Ok(address) = raw.parse::<std::net::IpAddr>() {
        return Some(address.to_string());
    }
    raw.parse::<std::net::SocketAddr>()
        .ok()
        .map(|socket| socket.ip().to_string())
}

/// The self-contained spec's secrets, in the engine-facing runtime shape (`ADR-0117`).
///
/// The domain owns the node's credential vocabulary and the runtime owns the engine's input; until
/// the two copies merge (working doc §3, B1), this is the one field-by-field bridge. A WireGuard
/// node whose registration advertised no ports dials the tunnel's own port, so the attempt table
/// has exactly one entry per node.
#[must_use]
pub fn secrets_from_spec(spec: &neko_domain::ServerSpec) -> Option<WarpSecrets> {
    match spec {
        neko_domain::ServerSpec::Wgx(v) => {
            let account = neko_runtime::warp::wgconf::WgAccount {
                private_key: v.account.private_key.clone(),
                address_v4: v.account.address_v4.clone(),
                address_v6: v.account.address_v6.clone(),
                peer_public_key: v.account.peer_public_key.clone(),
                mtu: v.account.mtu,
                reserved: v.account.reserved.clone(),
                device_id: v.account.device_id.clone(),
                access_token: v.account.access_token.clone(),
                endpoint_ports: if v.account.endpoint_ports.is_empty() {
                    vec![v.tunnel.port]
                } else {
                    v.account.endpoint_ports.clone()
                },
                created_at_ms: v.account.created_at_ms,
            };
            Some(WarpSecrets::WireGuard(WireGuardMaterial {
                account,
                decoy: v.decoy.clone(),
                endpoint: v.tunnel.host.to_string(),
            }))
        }
        neko_domain::ServerSpec::Mu(v) => Some(WarpSecrets::Masque(
            neko_runtime::warp::account::WarpAccount {
                private_key: v.account.private_key.clone(),
                device_id: v.account.device_id.clone(),
                access_token: v.account.access_token.clone(),
                endpoint_pub_key: v.account.endpoint_pub_key.clone(),
                endpoint_v4: v.account.endpoint_v4.clone(),
                endpoint_v6: v.account.endpoint_v6.clone(),
                endpoint_h2_v4: v.account.endpoint_h2_v4.clone(),
                endpoint_h2_v6: v.account.endpoint_h2_v6.clone(),
                ipv4: v.account.ipv4.clone(),
                ipv6: v.account.ipv6.clone(),
                created_at_ms: v.account.created_at_ms,
            },
        )),
        _ => None,
    }
}

/// The spec a freshly acquired node is written as (`ADR-0117`): credentials inside, the tunnel as
/// the address everything downstream reads, the measured recipe attached.
///
/// The second half of the answer is the **dedupe key**, and it is what makes re-acquiring idempotent:
/// `warp:<kind>:<identity>` where the identity is the device id for a registration and the peer
/// public key for an import. Both are public values — a key that hashed the private key would have to
/// read a secret to compute, and the store's dedupe key is a column a backup carries.
fn spec_from_secrets(
    kind: &str,
    key: &str,
    secrets: &WarpSecrets,
) -> (neko_domain::ServerSpec, String) {
    let source = neko_domain::SourceMeta {
        source_kind: neko_domain::SourceKind::Manual,
        source_name: None,
        imported_at_ms: now_ms(),
        original_format: neko_domain::ImportFormat::Uri,
    };
    let dedupe_key = format!("warp:{kind}:{key}");
    match secrets {
        WarpSecrets::WireGuard(material) => {
            let port = material
                .account
                .endpoint_ports
                .first()
                .copied()
                .unwrap_or(neko_runtime::warp::wgconf::own_endpoint_port(&[]));
            let spec = neko_domain::ServerSpec::Wgx(neko_domain::WgWarpSpec {
                tunnel: neko_domain::Endpoint {
                    host: material.endpoint.clone().into(),
                    port,
                },
                account: neko_domain::WgAccount {
                    private_key: material.account.private_key.clone(),
                    address_v4: material.account.address_v4.clone(),
                    address_v6: material.account.address_v6.clone(),
                    peer_public_key: material.account.peer_public_key.clone(),
                    mtu: material.account.mtu,
                    reserved: material.account.reserved.clone(),
                    device_id: material.account.device_id.clone(),
                    access_token: material.account.access_token.clone(),
                    endpoint_ports: material.account.endpoint_ports.clone(),
                    created_at_ms: material.account.created_at_ms,
                },
                decoy: material.decoy.clone(),
                source,
            });
            (spec, dedupe_key)
        }
        WarpSecrets::Masque(account) => {
            let host = [&account.endpoint_v4, &account.endpoint_h2_v4]
                .into_iter()
                .find(|value| !value.trim().is_empty())
                .cloned()
                .unwrap_or_else(|| account.ipv4.clone());
            let spec = neko_domain::ServerSpec::Mu(neko_domain::MasqueWarpSpec {
                tunnel: neko_domain::Endpoint {
                    host: host.into(),
                    port: neko_runtime::warp::profile::MASQUE_DIAL_PORT,
                },
                account: neko_domain::MasqueAccount {
                    private_key: account.private_key.clone(),
                    device_id: account.device_id.clone(),
                    access_token: account.access_token.clone(),
                    endpoint_pub_key: account.endpoint_pub_key.clone(),
                    endpoint_v4: account.endpoint_v4.clone(),
                    endpoint_v6: account.endpoint_v6.clone(),
                    endpoint_h2_v4: account.endpoint_h2_v4.clone(),
                    endpoint_h2_v6: account.endpoint_h2_v6.clone(),
                    ipv4: account.ipv4.clone(),
                    ipv6: account.ipv6.clone(),
                    created_at_ms: account.created_at_ms,
                },
                decoy: neko_domain::WarpDecoy::none(),
                source,
            });
            (spec, dedupe_key)
        }
    }
}

const WARP_GROUP_NAME: &str = neko_domain::WARP_GROUP_NAME;
const WARP_LEGACY_PROFILE_NAME: &str = neko_domain::WARP_LEGACY_PROFILE_NAME;
