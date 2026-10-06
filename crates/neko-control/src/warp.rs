//! The WARP subsystem's control layer (handbook §5 W-3, §7.2, §7.3, §11.2, §12; `ADR-0080`).
//!
//! # What this file is
//!
//! W-1 and W-2 built the half that touches a process or a secret. This is the half that makes the
//! feature *reachable*: the group and the SOCKS row a user can select, the `w`/Primary algorithm,
//! the stored state that lets an `OFF` put the previous Primary back, and the actor that owns the
//! sidecar's lifetime while the interface does something else.
//!
//! # The two seams, and why there are two
//!
//! * [`TunnelEngine`] is what this service asks to bring a tunnel up and take it down. The production
//!   implementation is [`WarpEngineHandle`], a tokio actor over `neko_runtime::warp::RunningWarp`.
//! * [`PrimarySwitch`] is how this service reads and moves the Primary role. The production
//!   implementation is `AppService`, and it delegates to the two **public** methods — nothing else
//!   (rule §22.14).
//!
//! Both exist for one measured reason, recorded in `ADR-0080`: §5 W-3's own criterion — the sequence
//! Primary A → `w` → Primary WARP → `w` → Primary A — needs an engine that **succeeds**, and no
//! environmental engine can be made to succeed on demand. The algorithm is therefore written against
//! these two traits, and its tests drive it with an engine that succeeds. That is the same move
//! iteration 24 made, and it weakens nothing: the production path is still asserted separately.
//!
//! Since `ADR-0083` the variant table lists the engine's two transports, so `up` no longer refuses on
//! an empty table; what it still refuses on — and what the production gate asserts — is a sidecar
//! that starts and does not tunnel. Either way **nothing is created** on the way to refusing.
//!
//! # The rules this file exists to hold
//!
//! * **`OFF` puts the Primary back before it stops the sidecar** (§7.3 п.2–3, rule §22.16). If the
//!   restore fails the sidecar keeps running and the user stays on a working WARP with an error on
//!   screen; the alternative is removing the emergency channel from under the only path to the
//!   internet.
//! * **`Failed` never moves the Primary** (§7.2, rule §22.17). A dead emergency channel that quietly
//!   reverted the user to another server would hide the failure that matters.
//! * **`Up` means alive *and* probed** (rule §22.18). The actor publishes `Up` only after a probe
//!   answered `warp=on|plus`; a bound port is `Starting`.
//! * **No secret leaves this file.** The account stays in `account.json`; [`WarpSnapshot`] is the
//!   type the interface sees and it cannot hold one (rule §22.11).

use std::sync::Arc;
use std::time::Duration;

use neko_domain::warp::{
    WARP_GROUP_NAME, WarpIncident, WarpPhase, WarpProbeReport, WarpSnapshot, WarpVerdict,
};
use neko_domain::{ErrorCode, GroupId, GroupKind, PublicError, ServerId};
use neko_platform::{AppConfig, AppPaths};
use neko_runtime::coordinator::RuntimeHandle;
use neko_runtime::warp::account::{AccountStore, WarpAccount};
use neko_runtime::warp::engine::{RunningWarp, WarpRuntimePaths, sweep_orphans};
use neko_runtime::warp::resolver::{UsqueInfo, UsqueResolver};
use neko_runtime::warp::variants::variants_for;
use neko_runtime::warp::{RegisterOptions, probe, register};
use neko_store::{DbHandle, WarpPersistedState};
use serde::{Deserialize, Serialize};
use tokio::sync::{mpsc, oneshot, watch};
use tokio_util::sync::CancellationToken;

/// Handbook §12.2: `mpsc::channel(8)`. A full channel is `RuntimeBusy`, which is the whole of the
/// "a second fast `w` does not queue up" rule — the interface sends a command and returns, so this
/// queue is the only place a double press could pile up.
const COMMAND_QUEUE: usize = 8;

/// Handbook §7.2: the probe interval while `Up`.
const PROBE_INTERVAL: Duration = Duration::from_secs(60);

/// Handbook §7.2: the whole budget for trying variants, across every one of them.
const UP_BUDGET: Duration = Duration::from_secs(40);

/// Handbook §7.2: two consecutive probe failures while `Up` make the subsystem `Failed`.
///
/// Two, not one: WARP under load is uneven, and a single failed probe tearing down the user's only
/// route to the internet would be the subsystem deciding on one sample.
const PROBE_FAILURES_BEFORE_FAILED: u32 = 2;

/// How often the actor notices that the sidecar died. Half a second is inside the two seconds §5
/// W-2 set for that transition, and is not a busy loop.
const HEALTH_TICK: Duration = Duration::from_millis(500);

/// A boxed future, because both seams below are used as trait objects.
///
/// `async fn` in a trait is not dyn-compatible, and adding `async-trait` for it would be a new
/// dependency (rule §22.23). One alias and three boxed returns is the cheaper answer, and it is the
/// same shape `HostEngine` already uses for the same reason.
pub type BoxFuture<'a, T> = std::pin::Pin<Box<dyn std::future::Future<Output = T> + Send + 'a>>;

/// What this service asks of the thing that owns the process.
pub trait TunnelEngine: Send + Sync {
    /// The latest published snapshot.
    ///
    /// Never fails: the header draws on every frame, and a status line that can fail is a status line
    /// every caller has to handle.
    fn snapshot(&self) -> WarpSnapshot;

    /// Whether the engine binary is installed and usable, as far as this implementation knows.
    ///
    /// Asked by the service before it creates anything (§7.3 п.1), and asked of the **engine**
    /// rather than of a resolver the service holds: "is there something to start" is the engine's
    /// own question, and a second search for it in the control layer is a second answer that can
    /// disagree with the first.
    fn engine_available(&self) -> bool;

    /// Recompose the snapshot **now** and publish it, so the next [`TunnelEngine::snapshot`] reads
    /// the files as they are.
    ///
    /// The snapshot is the actor's published fact and the account file is one of its inputs, so a
    /// service method that writes (`setup`) or deletes (`forget`) that file has invalidated the
    /// value it is about to read. Without this, `forget` returned `registered: true` beside an
    /// `account.json` it had just removed: the health tick that repairs the staleness is a
    /// background interval, and "eventually" is not an answer a one-shot `nekotui warp forget` can
    /// print. An implementation that composes on every read may answer immediately.
    ///
    /// # Errors
    ///
    /// [`ErrorCode::Internal`] when the actor is gone, which is the same answer `up`/`down` give for
    /// a closed channel: the engine is no longer publishing, so nothing can promise a fresh read.
    fn refresh(&self) -> BoxFuture<'_, Result<(), PublicError>>;

    /// Bring the tunnel up and reach `Up`, or say why not.
    ///
    /// `wanted` names a variant; `None` means "the preference, then the one that worked last, then
    /// the rest" (handbook §7.2).
    ///
    /// # Errors
    ///
    /// [`ErrorCode::WarpNotRegistered`] when there is no usable `account.json`,
    /// [`ErrorCode::WarpEngineUnavailable`] when `usque` cannot be found or run, and
    /// [`ErrorCode::WarpUnreachable`] when every variant was tried and none tunnelled. On every one
    /// of them the sidecar is stopped and the runtime directory is left clean.
    fn up<'a>(&'a self, wanted: Option<&'a str>) -> BoxFuture<'a, Result<(), PublicError>>;

    /// Stop the sidecar: `SIGTERM`, a grace period, then kill, then sweep.
    ///
    /// # Errors
    ///
    /// [`ErrorCode::IoError`] when the process cannot be polled at all. The config and the pid file
    /// are removed regardless — the secret does not wait for the error.
    fn down(&self) -> BoxFuture<'_, Result<(), PublicError>>;

    /// Probe **every** variant in turn, starting and stopping each one, without touching Primary.
    ///
    /// §11.2: this is the operation that fills `VARIANTS`, and it is the only one that runs while the
    /// subsystem is idle.
    ///
    /// # Errors
    ///
    /// [`ErrorCode::WarpEngineUnavailable`] when there is no engine, and the empty-table
    /// [`ErrorCode::WarpUnreachable`] when this build knows no variant.
    fn test(&self) -> BoxFuture<'_, Result<Vec<WarpProbeReport>, PublicError>>;
}

/// How the WARP algorithm reads and moves the Primary role.
///
/// A trait rather than an `AppService` field because the two would own each other: `AppService`
/// builds this service from its handles, and a service holding the application it was built from is a
/// cycle with no way to construct either half. The production implementation is on `AppService` and
/// calls nothing but `connect_primary`/`disconnect_primary` — so rule §22.14 is a property of one
/// `impl` rather than a promise in review.
pub trait PrimarySwitch: Send + Sync {
    /// The server that currently holds the Primary role, if any.
    fn current_primary(&self) -> Option<ServerId>;

    /// Make `server_id` the Primary.
    ///
    /// # Errors
    ///
    /// Whatever the runtime reports — including a stale revision, which is the ordinary answer when
    /// something else changed in between.
    fn connect_primary(&self, server_id: ServerId) -> BoxFuture<'_, Result<(), PublicError>>;

    /// Drop the Primary role, leaving an AUX-only or empty plan (ADR-0064 allows it).
    ///
    /// # Errors
    ///
    /// Whatever the runtime reports.
    fn disconnect_primary(&self) -> BoxFuture<'_, Result<(), PublicError>>;
}

// ─────────────────────────────────────────────────────────────────────────────────────────────────
// the actor
// ─────────────────────────────────────────────────────────────────────────────────────────────────

/// What the actor needs that is not the process it owns.
///
/// A struct rather than eight parameters, because the actor is spawned once and the caller should not
/// have to remember which of them may be absent: `runtime` is `None` for a client with no coordinator,
/// and `release_mode` belongs to the binary, not to the caller.
pub struct WarpEngineContext {
    pub paths: AppPaths,
    pub db: DbHandle,
    pub runtime: Option<RuntimeHandle>,
    pub accounts: AccountStore,
    pub resolver: UsqueResolver,
    pub cfg: AppConfig,
    /// `ports::warp_port(base)` (rule §22.19) — computed by the caller, which is the one place that
    /// knows the base port this process was started with.
    pub port: u16,
}

impl std::fmt::Debug for WarpEngineContext {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("WarpEngineContext")
            .field("warp_dir", &self.paths.warp_data_dir())
            .field("has_runtime", &self.runtime.is_some())
            .field("port", &self.port)
            .finish_non_exhaustive()
    }
}

/// A command sent to the actor. Private: the handle's methods are the vocabulary.
#[derive(Debug)]
enum Command {
    Up {
        wanted: Option<String>,
        reply: oneshot::Sender<Result<(), PublicError>>,
    },
    Down {
        reply: oneshot::Sender<Result<(), PublicError>>,
    },
    Test {
        reply: oneshot::Sender<Result<Vec<WarpProbeReport>, PublicError>>,
    },
    /// Recompose and publish without changing anything. See [`TunnelEngine::refresh`].
    Refresh {
        reply: oneshot::Sender<Result<(), PublicError>>,
    },
}

/// The handle the rest of the product holds: a command channel and a snapshot receiver.
#[derive(Clone)]
pub struct WarpEngineHandle {
    tx: mpsc::Sender<Command>,
    snapshot: watch::Receiver<WarpSnapshot>,
    ctx: Arc<WarpEngineContext>,
}

impl std::fmt::Debug for WarpEngineHandle {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("WarpEngineHandle")
            .field("phase", &self.snapshot.borrow().phase)
            .finish_non_exhaustive()
    }
}

impl WarpEngineHandle {
    /// Start the actor: **one per process**, spawned once (`ADR-0080` decision 2).
    ///
    /// It sweeps orphans before it takes its first command, so a sidecar left behind by a crash is
    /// gone before anything else happens — and the sweep kills a recorded process **only** when its
    /// `ProcessIdentity` still matches, because a recycled pid belongs to somebody else.
    #[must_use]
    pub fn spawn(ctx: WarpEngineContext) -> Self {
        let (tx, mut rx) = mpsc::channel(COMMAND_QUEUE);
        let shared = Arc::new(ctx);
        // The actor is built **before** the channel exists, so the first snapshot a caller reads is a
        // real one and not a placeholder. `Actor::new` is synchronous on purpose: it sweeps orphans,
        // resolves the binary and reads the account file, and `warp up`'s very first precondition is
        // "is an engine installed" — answered by this snapshot. Building the actor inside the task
        // would make that first answer a race, and a race that usually says "no engine" is the kind
        // that gets reported as "WARP is broken".
        let mut actor = Actor::new(Arc::clone(&shared));
        let (snapshot_tx, snapshot_rx) = watch::channel(actor.initial_snapshot());
        tokio::spawn(async move {
            actor.publish(&snapshot_tx).await;
            let mut health = tokio::time::interval(HEALTH_TICK);
            health.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
            let mut probe_tick = tokio::time::interval(PROBE_INTERVAL);
            probe_tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
            loop {
                let mut needs_publish = false;
                tokio::select! {
                    command = rx.recv() => {
                        let Some(command) = command else { break };
                        match command {
                            Command::Up { wanted, reply } => {
                                let result = actor.up(wanted.as_deref(), &snapshot_tx).await;
                                let _ = reply.send(result);
                            }
                            Command::Down { reply } => {
                                let result = actor.down().await;
                                let _ = reply.send(result);
                            }
                            Command::Test { reply } => {
                                let result = actor.test(&snapshot_tx).await;
                                let _ = reply.send(result);
                            }
                            Command::Refresh { reply } => {
                                // Publish directly, not through `needs_publish`: the caller's whole
                                // point is to read the result of the publish it just asked for.
                                actor.publish(&snapshot_tx).await;
                                let _ = reply.send(Ok(()));
                            }
                        }
                    }
                    _ = health.tick() => {
                        needs_publish = actor.tick() || actor.republish_if_changed(&snapshot_tx).await;
                    }
                    _ = probe_tick.tick() => {
                        needs_publish = actor.background_probe().await;
                    }
                }
                if needs_publish {
                    actor.publish(&snapshot_tx).await;
                }
            }
            // §12.3: the config outlives nothing. `RunningWarp`'s `Drop` cannot kill a child — it is
            // not async — so the actor's own end is where the child is actually stopped.
            actor.shutdown().await;
        });
        Self {
            tx,
            snapshot: snapshot_rx,
            ctx: shared,
        }
    }

    /// A receiver that follows every published snapshot (handbook §12.2, the `EventHub` bridge).
    #[must_use]
    pub fn subscribe(&self) -> watch::Receiver<WarpSnapshot> {
        self.snapshot.clone()
    }

    /// Where `usque` is and what it says it is.
    ///
    /// Asked of the resolver on demand rather than read from the snapshot, because the version probe
    /// is a **process spawn** and a snapshot is read on every frame.
    #[must_use]
    pub fn engine_info(&self) -> Option<UsqueInfo> {
        self.ctx
            .resolver
            .resolve_optional(&self.ctx.cfg)
            .ok()
            .flatten()
    }

    /// The account store this engine reads, for `setup` and `forget`.
    #[must_use]
    pub fn accounts(&self) -> &AccountStore {
        &self.ctx.accounts
    }

    fn send(&self, command: Command) -> Result<(), PublicError> {
        // `try_send`, not `send`: a full queue means the previous command is still running, and the
        // honest answer to a second `w` in that state is `RuntimeBusy` (§12.2) rather than a wait
        // that would put it behind the first one's whole 40-second budget.
        self.tx.try_send(command).map_err(|error| match error {
            mpsc::error::TrySendError::Full(_) => PublicError::new(
                ErrorCode::RuntimeBusy,
                "the WARP subsystem is already working on a command",
            )
            .detail("wait for the current operation to finish and try again"),
            mpsc::error::TrySendError::Closed(_) => actor_gone(),
        })
    }
}

impl TunnelEngine for WarpEngineHandle {
    fn snapshot(&self) -> WarpSnapshot {
        self.snapshot.borrow().clone()
    }

    fn engine_available(&self) -> bool {
        // The actor resolves the binary once at start-up and publishes the answer in every
        // snapshot, so this is a field read rather than a second process spawn.
        self.snapshot.borrow().engine_available
    }

    fn refresh(&self) -> BoxFuture<'_, Result<(), PublicError>> {
        Box::pin(async move {
            let (reply, answer) = oneshot::channel();
            self.send(Command::Refresh { reply })?;
            answer.await.map_err(|_| actor_gone())?
        })
    }

    fn up<'a>(&'a self, wanted: Option<&'a str>) -> BoxFuture<'a, Result<(), PublicError>> {
        Box::pin(async move {
            let (reply, answer) = oneshot::channel();
            self.send(Command::Up {
                wanted: wanted.map(ToOwned::to_owned),
                reply,
            })?;
            answer.await.map_err(|_| actor_gone())?
        })
    }

    fn down(&self) -> BoxFuture<'_, Result<(), PublicError>> {
        Box::pin(async move {
            let (reply, answer) = oneshot::channel();
            self.send(Command::Down { reply })?;
            answer.await.map_err(|_| actor_gone())?
        })
    }

    fn test(&self) -> BoxFuture<'_, Result<Vec<WarpProbeReport>, PublicError>> {
        Box::pin(async move {
            let (reply, answer) = oneshot::channel();
            self.send(Command::Test { reply })?;
            answer.await.map_err(|_| actor_gone())?
        })
    }
}

/// The actor's answer when its channel is gone: the runtime it belonged to has stopped.
fn actor_gone() -> PublicError {
    PublicError::new(
        ErrorCode::RuntimeOwnedElsewhere,
        "the WARP engine is not running in this process",
    )
    .detail("another runtime owns the sidecar, or this one is shutting down")
}

/// The actor's own state.
struct Actor {
    ctx: Arc<WarpEngineContext>,
    running: Option<RunningWarp>,
    phase: WarpPhase,
    variant: Option<String>,
    last_probe: Option<WarpProbeReport>,
    incident: Option<WarpIncident>,
    generation: u64,
    /// Consecutive background probes that did not tunnel (§7.2).
    probe_failures: u32,
    /// Resolved once at start-up: the version probe is a process spawn, and no snapshot may pay for
    /// one. Re-resolved when a start fails, because a binary that appeared later is a real state.
    binary: Option<UsqueInfo>,
}

impl Actor {
    fn new(ctx: Arc<WarpEngineContext>) -> Self {
        let paths = WarpRuntimePaths::under(ctx.paths.warp_runtime_dir());
        // Before anything else: an orphan from a crash is a process holding this installation's WARP
        // port and a `config.json` carrying the private key on disk.
        if let Err(error) = sweep_orphans(&paths) {
            tracing::warn!(target: "warp", message = %error.message, "the WARP orphan sweep failed");
        }
        let binary = ctx.resolver.resolve_optional(&ctx.cfg).ok().flatten();
        let phase = if ctx.accounts.exists() {
            WarpPhase::Idle
        } else {
            WarpPhase::Absent
        };
        Self {
            ctx,
            running: None,
            phase,
            variant: None,
            last_probe: None,
            incident: None,
            generation: 0,
            probe_failures: 0,
            binary,
        }
    }

    /// The paths this subsystem owns while it runs.
    fn paths(&self) -> WarpRuntimePaths {
        WarpRuntimePaths::under(self.ctx.paths.warp_runtime_dir())
    }

    fn runtime_paths(&self) -> std::net::SocketAddr {
        std::net::SocketAddr::from(([127, 0, 0, 1], self.ctx.port))
    }

    /// The snapshot a freshly spawned actor starts from, composed without touching the database.
    ///
    /// Everything here is a filesystem fact or a value the constructor already has, which is why it
    /// can be synchronous: the row's id and the stored TOS are the two fields a caller cannot have
    /// yet, and both are corrected by the actor's first publish, which runs as soon as the task is
    /// scheduled.
    fn initial_snapshot(&self) -> WarpSnapshot {
        WarpSnapshot {
            generation: 0,
            phase: self.phase,
            registered: self.ctx.accounts.exists(),
            tos_accepted: false,
            engine_available: self.binary.is_some(),
            port: self.ctx.port,
            variant: self.variant.clone(),
            server_id: None,
            primary_held: false,
            last_probe: self.last_probe.clone(),
            incident: self.incident.clone(),
        }
    }

    /// Republish when a composed fact differs from the one readers last saw.
    ///
    /// Two facts live outside the actor and can change without it being told: the account file (a
    /// `setup` or a `forget` elsewhere) and the stored row. Without this, `registered` and
    /// `server_id` would go stale until the next command — and a snapshot that says `Idle` after
    /// `forget` is exactly the kind of lie rule §22.18 exists to prevent.
    ///
    /// The comparison ignores `generation`, because that field counts *published transitions*: were
    /// it part of the comparison, every tick would look like a change and the counter would become a
    /// heartbeat.
    async fn republish_if_changed(&mut self, tx: &watch::Sender<WarpSnapshot>) -> bool {
        let mut composed = self.compose().await;
        let current = tx.borrow().clone();
        let same = current.generation == composed.generation.saturating_sub(1)
            && current.phase == composed.phase
            && current.registered == composed.registered
            && current.tos_accepted == composed.tos_accepted
            && current.engine_available == composed.engine_available
            && current.variant == composed.variant
            && current.server_id == composed.server_id
            && current.primary_held == composed.primary_held
            && current.last_probe == composed.last_probe
            && current.incident == composed.incident;
        if same {
            return false;
        }
        composed.generation = current.generation.saturating_add(1);
        tx.send_replace(composed);
        true
    }

    /// The snapshot the interface sees, read from the files and the row.
    async fn compose(&mut self) -> WarpSnapshot {
        let state = self.ctx.db.load_warp_state().await.unwrap_or_default();
        let registered = self.ctx.accounts.exists();
        let primary = self.current_primary();
        let primary_held = state.warp_server_id.is_some() && primary == state.warp_server_id;
        let row_live = match state.warp_server_id {
            Some(id) if !primary_held => self.row_exists(id).await,
            Some(_) => true,
            None => false,
        };
        // The **file** decides `Absent` (§8.3), never the stored column: a backup restored onto another
        // machine carries `registered_at` and still has no account file. The other direction matters
        // too — a file that *appears* is a registration, and an actor that was sitting in `Absent`
        // because of it would keep reporting `Absent` for a machine that is now registered. `Idle` is
        // the honest answer there, and it is the phase `setup` leaves behind: registered, stopped,
        // claiming nothing about reachability.
        self.phase = match (registered, self.phase) {
            (false, _) => WarpPhase::Absent,
            (true, WarpPhase::Absent) => WarpPhase::Idle,
            (_, phase) => phase,
        };
        WarpSnapshot {
            generation: self.generation.saturating_add(1),
            phase: self.phase,
            registered,
            tos_accepted: state.tos_accepted_at.is_some(),
            engine_available: self.binary.is_some(),
            port: self.ctx.port,
            variant: self.variant.clone(),
            server_id: row_live.then_some(state.warp_server_id).flatten(),
            primary_held,
            last_probe: self.last_probe.clone(),
            incident: self.incident.clone(),
        }
    }

    /// Compose the snapshot the interface sees, and send it outward.
    ///
    /// One function publishes every fact, so `watch` can never carry a snapshot that says `Up` while
    /// the row has been deleted, or `Absent` next to a running process. The four observations are
    /// independent by design (see `WarpSnapshot`'s own docs): a file can be gone while a process still
    /// runs, and that is a reportable state rather than a contradiction to smooth over.
    async fn publish(&mut self, tx: &watch::Sender<WarpSnapshot>) {
        let composed = self.compose().await;
        tx.send_replace(composed);
    }

    /// Whether a row id is still in the catalog.
    async fn row_exists(&self, id: ServerId) -> bool {
        self.ctx
            .db
            .warp_row_survives(vec![id])
            .await
            .unwrap_or(false)
    }

    fn current_primary(&self) -> Option<ServerId> {
        self.ctx.runtime.as_ref().and_then(|runtime| {
            runtime
                .snapshot()
                .desired
                .as_ref()
                .and_then(|desired| desired.primary())
                .map(|connection| connection.server_id)
        })
    }

    /// The account, or the refusal that says there is none.
    fn account(&self) -> Result<WarpAccount, PublicError> {
        self.ctx.accounts.load()
    }

    /// The engine binary, re-resolving once so a binary installed after start-up is found.
    fn binary(&mut self) -> Result<UsqueInfo, PublicError> {
        if self.binary.is_none() {
            self.binary = self
                .ctx
                .resolver
                .resolve_optional(&self.ctx.cfg)
                .ok()
                .flatten();
        }
        self.binary.clone().ok_or_else(|| {
            PublicError::new(
                ErrorCode::WarpEngineUnavailable,
                "the WARP engine (usque) is not installed",
            )
            .detail(
                "the release ships it as bin/usque; for a development build run `just usque`, or \
                 point `usque_path` at it in the configuration",
            )
        })
    }

    /// One health tick. Returns whether the snapshot changed.
    fn tick(&mut self) -> bool {
        let Some(running) = self.running.as_mut() else {
            return false;
        };
        match running.poll_exit() {
            // Alive. Claiming `Up` here would be rule §22.18's violation: a live process is one of
            // the two conditions, not both.
            Ok(None) => false,
            Ok(Some(how)) => {
                // `poll_exit` already swept the secret-bearing files on the way out.
                self.running = None;
                self.phase = WarpPhase::Failed;
                self.variant = None;
                self.probe_failures = 0;
                self.incident = Some(WarpIncident {
                    code: ErrorCode::ExternalProcessFailed,
                    message: format!("WARP: the sidecar exited ({how})"),
                    per_variant: self.last_probe.clone().into_iter().collect(),
                });
                tracing::warn!(target: "warp", message = %how, "the WARP sidecar exited");
                true
            }
            Err(error) => {
                self.running = None;
                self.phase = WarpPhase::Failed;
                self.variant = None;
                self.incident = Some(WarpIncident {
                    code: error.code,
                    message: error.message.clone(),
                    per_variant: Vec::new(),
                });
                true
            }
        }
    }

    /// The periodic probe while `Up` (§7.2).
    ///
    /// Returns whether the snapshot changed. Two consecutive failures make the subsystem `Failed`
    /// **and stop the process** — §11.3's "a listener that does not tunnel is not a channel": leaving
    /// it bound would mean the interface keeps painting a tunnel that carries nothing.
    async fn background_probe(&mut self) -> bool {
        if self.phase != WarpPhase::Up || self.variant.is_none() {
            return false;
        }
        let variant = self.variant.clone().unwrap_or_default();
        let report = probe(&variant, self.runtime_paths(), now_ms()).await;
        self.last_probe = Some(report.clone());
        if report.is_success() {
            self.probe_failures = 0;
            return true;
        }
        self.probe_failures = self.probe_failures.saturating_add(1);
        tracing::info!(
            target: "warp",
            variant = %variant,
            verdict = report.verdict.as_str(),
            failures = self.probe_failures,
            "the WARP background probe did not tunnel"
        );
        if self.probe_failures < PROBE_FAILURES_BEFORE_FAILED {
            return true;
        }
        // §11.3: a listener that does not tunnel is stopped, not merely reported. A stop that fails is
        // put in the incident rather than swallowed: the phase says `Failed` either way, and a user
        // who is told "stopped" when a process is still holding the port would believe the machine is
        // in a state it is not.
        let stopped = self.stop_running().await;
        self.phase = WarpPhase::Failed;
        self.variant = None;
        self.probe_failures = 0;
        let message = match &stopped {
            Ok(()) => {
                "WARP: two probes in a row did not tunnel; the sidecar was stopped".to_owned()
            }
            Err(error) => format!(
                "WARP: two probes in a row did not tunnel, and the sidecar could not be stopped \
                 ({}); a process may still be holding port {}",
                error.message, self.ctx.port
            ),
        };
        self.incident = Some(WarpIncident {
            code: ErrorCode::WarpUnreachable,
            message,
            per_variant: vec![report],
        });
        if let Err(error) = stopped {
            tracing::error!(target: "warp", message = %error.message, "the WARP sidecar did not stop");
        }
        true
    }

    /// Bring the tunnel up, trying variants in the order §7.2 prescribes.
    async fn up(
        &mut self,
        wanted: Option<&str>,
        tx: &watch::Sender<WarpSnapshot>,
    ) -> Result<(), PublicError> {
        self.phase = WarpPhase::Starting;
        self.incident = None;
        self.publish(tx).await;

        let account = self.account()?;
        let binary = self.binary()?;
        let state = self.ctx.db.load_warp_state().await.unwrap_or_default();
        let table = variants_for(
            &account,
            wanted.or(state.preferred_variant.as_deref()),
            state.last_ok_variant.as_deref(),
        )
        .inspect_err(|_| {
            // §11.3: an empty table produces `WarpUnreachable` with the incident that says *nothing
            // was tried*. The phase goes back to `Idle`, not to `Failed`: there was no attempt to
            // fail.
            self.phase = WarpPhase::Idle;
        })?;
        let deadline = tokio::time::Instant::now() + UP_BUDGET;
        let mut attempts: Vec<WarpProbeReport> = Vec::new();
        let mut first_start_error: Option<PublicError> = None;

        for variant in table {
            if tokio::time::Instant::now() >= deadline {
                break;
            }
            let cancellation = CancellationToken::new();
            match RunningWarp::start(
                &binary.path,
                &account,
                &variant,
                self.ctx.port,
                self.paths(),
                cancellation,
            )
            .await
            {
                Ok(running) => {
                    let report = probe(variant.id, self.runtime_paths(), now_ms()).await;
                    self.last_probe = Some(report.clone());
                    if report.is_success() {
                        self.variant = Some(variant.id.to_owned());
                        self.running = Some(running);
                        self.phase = WarpPhase::Up;
                        self.probe_failures = 0;
                        self.incident = None;
                        self.remember_success(&state, &report).await;
                        self.publish(tx).await;
                        return Ok(());
                    }
                    // Not tunnelled: this variant is stopped before the next one is tried, so two
                    // processes never hold the same port and only one is ever left running.
                    attempts.push(report);
                    self.publish(tx).await;
                    let _ = running.stop().await;
                }
                Err(error) => {
                    first_start_error.get_or_insert_with(|| error.clone());
                    attempts.push(WarpProbeReport {
                        variant: variant.id.to_owned(),
                        at_ms: now_ms(),
                        verdict: WarpVerdict::Unreachable,
                        latency_ms: None,
                        detail: Some(neko_runtime::warp::redact(&error.message)),
                    });
                    self.publish(tx).await;
                }
            }
        }

        self.phase = WarpPhase::Failed;
        self.variant = None;
        self.remember_attempts(&attempts).await;
        // A variant that never started is a different failure from one that started and did not
        // tunnel, and the difference is what the user has to act on: `unreachable` would send them
        // to look at the network when the answer is "the engine would not run".
        let error = match (
            attempts.iter().all(|a| a.detail.is_some()),
            first_start_error,
        ) {
            (true, Some(error)) => error,
            _ => probe::unreachable(attempts.clone()),
        };
        self.incident = Some(WarpIncident {
            code: error.code,
            message: error.message.clone(),
            per_variant: attempts,
        });
        self.publish(tx).await;
        Err(error)
    }

    /// Stop the sidecar and return to `Idle`.
    async fn down(&mut self) -> Result<(), PublicError> {
        self.phase = WarpPhase::Idle;
        self.variant = None;
        self.incident = None;
        self.probe_failures = 0;
        self.stop_running().await
    }

    async fn stop_running(&mut self) -> Result<(), PublicError> {
        match self.running.take() {
            Some(running) => running.stop().await,
            // Nothing running is not a failure: `warp down` on an idle subsystem is the state the
            // caller asked for.
            None => Ok(()),
        }
    }

    /// Probe every variant, starting and stopping each (§11.2's `test`).
    ///
    /// Primary is not touched, and the table is left in `warp_state.preferred_variant` — the one
    /// place a measurement is allowed to write, because the next `up` reads it.
    async fn test(
        &mut self,
        tx: &watch::Sender<WarpSnapshot>,
    ) -> Result<Vec<WarpProbeReport>, PublicError> {
        let account = self.account()?;
        let binary = self.binary()?;
        let state = self.ctx.db.load_warp_state().await.unwrap_or_default();
        let table = variants_for(&account, None, state.last_ok_variant.as_deref())?;
        let previous = self.running.take();
        self.phase = WarpPhase::Starting;
        self.publish(tx).await;

        let mut reports = Vec::with_capacity(table.len());
        for variant in table {
            let cancellation = CancellationToken::new();
            let running = match RunningWarp::start(
                &binary.path,
                &account,
                &variant,
                self.ctx.port,
                self.paths(),
                cancellation,
            )
            .await
            {
                Ok(running) => running,
                Err(error) => {
                    reports.push(WarpProbeReport {
                        variant: variant.id.to_owned(),
                        at_ms: now_ms(),
                        verdict: WarpVerdict::Unreachable,
                        latency_ms: None,
                        detail: Some(neko_runtime::warp::redact(&error.message)),
                    });
                    continue;
                }
            };
            let report = probe(variant.id, self.runtime_paths(), now_ms()).await;
            reports.push(report);
            let _ = running.stop().await;
        }

        // The best is the tunnelled one with the lowest reported round trip. `preferred_variant` is
        // written even when nothing tunnelled — as NULL, which says "none is known good" rather than
        // leaving a stale preference that no longer works.
        let was_running = previous.is_some();
        let running_variant = previous
            .as_ref()
            .map(RunningWarp::variant)
            .map(ToOwned::to_owned);
        let best = reports
            .iter()
            .filter(|report| report.is_success())
            .min_by_key(|report| report.latency_ms.unwrap_or(u32::MAX))
            .map(|report| report.variant.clone());
        let mut updated = state.clone();
        updated.generation = state.generation.saturating_add(1);
        updated.preferred_variant = best.clone();
        if let Err(error) = self.ctx.db.save_warp_state(updated).await {
            tracing::warn!(target: "warp", message = %error.message, "could not record the preferred variant");
        }

        self.last_probe = reports.last().cloned();
        self.running = previous;
        self.phase = if was_running {
            WarpPhase::Up
        } else if self.ctx.accounts.exists() {
            WarpPhase::Idle
        } else {
            WarpPhase::Absent
        };
        self.variant = running_variant;
        self.publish(tx).await;
        Ok(reports)
    }

    /// The actor's end: stop the child and sweep. §12.3.
    async fn shutdown(&mut self) {
        self.phase = WarpPhase::Idle;
        self.variant = None;
        if let Err(error) = self.stop_running().await {
            tracing::warn!(target: "warp", message = %error.message, "the sidecar would not stop at shutdown");
        }
        self.paths().sweep();
    }

    /// Record the variant that worked, so the next `up` tries it first (§7.2).
    async fn remember_success(&self, state: &WarpPersistedState, report: &WarpProbeReport) {
        let mut updated = state.clone();
        updated.generation = state.generation.saturating_add(1);
        updated.last_ok_variant = Some(report.variant.clone());
        updated.last_probe_json = serde_json::to_string(report).ok();
        if let Err(error) = self.ctx.db.save_warp_state(updated).await {
            tracing::warn!(target: "warp", message = %error.message, "could not record the WARP state");
        }
    }

    /// Record the attempts of a failed `up`. `last_ok_variant` is deliberately left alone: the variant
    /// that worked before may well work again, and forgetting it would make the next `up` try the
    /// untried ones first.
    async fn remember_attempts(&self, attempts: &[WarpProbeReport]) {
        let Ok(state) = self.ctx.db.load_warp_state().await else {
            return;
        };
        let mut updated = state;
        updated.generation = updated.generation.saturating_add(1);
        updated.last_probe_json = serde_json::to_string(&attempts.last().cloned()).ok();
        if let Err(error) = self.ctx.db.save_warp_state(updated).await {
            tracing::warn!(target: "warp", message = %error.message, "could not record the WARP attempts");
        }
    }
}

// ─────────────────────────────────────────────────────────────────────────────────────────────────
// the service
// ─────────────────────────────────────────────────────────────────────────────────────────────────

/// What `warp setup` did, for the interface to report.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WarpSetup {
    /// The non-secret device identifier, truncated for display. Never the token (rule §22.11).
    pub device_id: String,
    /// Where the account file was written.
    pub account_file: String,
    /// Whether the registration went through a proxy (`--via`).
    pub via: Option<String>,
}

/// What `warp doctor` knows, in the order handbook §15.3 asks for.
///
/// More than three booleans on purpose, and the same argument as `WarpSnapshot`'s: they are
/// independent observations about a machine — an account, an acceptance, a binary, a row — not
/// flags of one state. Folding them into an enum would have to invent a state for each combination
/// and would make several of them unreachable, which hides exactly the half-installed cases
/// `doctor` exists to name.
#[allow(clippy::struct_excessive_bools)]
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct WarpDoctor {
    /// The one line the interface shows: available, or unavailable and why (§15.3's last row).
    pub summary: String,
    pub registered: bool,
    pub tos_accepted: bool,
    /// `path` and `version` of `usque`, when it resolved.
    pub engine_path: Option<String>,
    pub engine_version: Option<String>,
    /// How the secret file is protected on this platform: `0600` on unix, an honest sentence about
    /// ACLs on Windows (§13.4). Never the string "0600" on a platform that cannot express it.
    pub secret_file_mode: String,
    /// How many variants this build knows, and one line per last probe.
    pub variants_known: usize,
    pub probes: Vec<WarpProbeReport>,
    /// Whether the SOCKS row exists and whether its port is the computed WARP port (§15.3).
    pub row_present: bool,
    pub row_port_matches: bool,
    pub primary_held: bool,
}

/// The WARP subsystem as the product uses it.
///
/// Built per call from handles, exactly like `DnsService` and `ZapretService`: the service holds no
/// process state, because [`WarpEngineHandle`] does, and an actor per call would be two actors on one
/// port.
///
/// # What it may not do
///
/// It never writes the catalog outside [`ensure_row`], never touches a secret, and never speaks to
/// the coordinator directly — Primary moves through the public `AppService` methods behind
/// [`PrimarySwitch`] (rule §22.14).
pub struct WarpService {
    paths: AppPaths,
    db: DbHandle,
    engine: Arc<dyn TunnelEngine>,
    engine_handle: Option<WarpEngineHandle>,
    accounts: AccountStore,
    resolver: UsqueResolver,
    cfg: AppConfig,
    port: u16,
}

impl std::fmt::Debug for WarpService {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("WarpService")
            .field("warp_dir", &self.paths.warp_data_dir())
            .field("port", &self.port)
            .field("has_handle", &self.engine_handle.is_some())
            .finish_non_exhaustive()
    }
}

impl WarpService {
    /// The service over these handles.
    #[must_use]
    pub fn new(
        paths: AppPaths,
        db: DbHandle,
        engine: Arc<dyn TunnelEngine>,
        engine_handle: Option<WarpEngineHandle>,
        resolver: UsqueResolver,
        cfg: AppConfig,
    ) -> Self {
        let port = neko_domain::ports::warp_port(cfg.socks_port);
        let accounts = AccountStore::new(paths.warp_account_file());
        Self {
            paths,
            db,
            engine,
            engine_handle,
            accounts,
            resolver,
            cfg,
            port,
        }
    }

    /// The port this subsystem's sidecar listens on: `warp_port(base)`, never configured (rule §22.19).
    #[must_use]
    pub const fn port(&self) -> u16 {
        self.port
    }

    /// The snapshot, as the interface reports it.
    #[must_use]
    pub fn status(&self) -> WarpSnapshot {
        Self::overlay(self.engine.snapshot(), None)
    }

    /// The engine's snapshot with the row facts merged in.
    ///
    /// The actor composes `server_id` from the stored row, but it can only do that when it
    /// publishes — and `up` writes `warp_server_id` *after* the engine has already reached `Up`. A
    /// caller that answered `toggle` with the engine's raw snapshot would therefore get `Up` with
    /// **no row**, and the next statement (`connect_primary(row)`) would have nothing to connect.
    ///
    /// `known_row` is the id this call just wrote, when it has one; otherwise the stored id is read
    /// and checked against the catalog, because the user may have deleted that row (§11.3).
    fn overlay(snapshot: WarpSnapshot, known_row: Option<ServerId>) -> WarpSnapshot {
        let mut snapshot = snapshot;
        snapshot.server_id = known_row.or(snapshot.server_id);
        snapshot
    }

    /// [`Self::overlay`] plus the two facts that live in files rather than in the actor.
    fn with_file_facts(
        snapshot: WarpSnapshot,
        registered: bool,
        tos_accepted: bool,
    ) -> WarpSnapshot {
        let mut snapshot = snapshot;
        snapshot.registered = registered;
        snapshot.tos_accepted = tos_accepted;
        snapshot
    }

    /// The answer every public method returns: the engine's snapshot plus the row the database
    /// remembers, so `w`, `down` and `forget` never answer "no row" about a row that exists.
    async fn reported(&self) -> WarpSnapshot {
        let row = self.live_row().await;
        Self::overlay(self.engine.snapshot(), row)
    }

    /// The row the database remembers, if it is still a row.
    ///
    /// Read through the same `warp_row_survives` the actor uses, so "the snapshot names a row" means
    /// the same thing wherever it was composed.
    async fn live_row(&self) -> Option<ServerId> {
        let state = self.load_state().await.ok()?;
        let id = state.warp_server_id?;
        self.db
            .warp_row_survives(vec![id])
            .await
            .ok()?
            .then_some(id)
    }

    /// Register a device and write `account.json` (§11.2).
    ///
    /// # Errors
    ///
    /// [`ErrorCode::WarpTosRequired`] when the terms were not accepted — **before any request leaves
    /// the machine**; [`ErrorCode::Conflict`] when an account already exists, because the remedy is
    /// `forget` and not a second device; whatever [`register`] reports otherwise.
    pub async fn setup(&self, via: Option<&str>) -> Result<WarpSetup, PublicError> {
        if self.accounts.exists() {
            return Err(PublicError::new(
                ErrorCode::Conflict,
                "this machine already has a WARP account",
            )
            .detail("run `warp forget` first if you mean to register again"));
        }
        let mut options = RegisterOptions::accepting_tos();
        options.via = via.map(ToOwned::to_owned);
        let account = register(&options).await?;
        self.accounts.store(&account)?;

        let now = now_ms();
        let mut state = self.load_state().await?;
        state.generation = state.generation.saturating_add(1);
        state.tos_accepted_at = Some(now);
        state.registered_at = Some(now);
        state.device_id = Some(account.device_id.clone());
        self.db.save_warp_state(state).await?;

        tracing::info!(
            target: "warp",
            device = %account.device_id,
            "registered a WARP device"
        );
        // The snapshot composes from the account file and from this row, so a header that was drawing
        // `Absent` would keep drawing it until the next health tick. Publishing here is what makes
        // `warp setup` followed by a status read agree (`TunnelEngine::refresh`).
        self.engine.refresh().await?;
        Ok(WarpSetup {
            device_id: account.device_id.clone(),
            account_file: self.accounts.path().display().to_string(),
            via: via.map(ToOwned::to_owned),
        })
    }

    /// Bring the tunnel up and make sure the row exists (§11.2 `up`, §7.2, §7.3 п.1–3).
    ///
    /// # Errors
    ///
    /// [`ErrorCode::WarpNotRegistered`], [`ErrorCode::WarpTosRequired`] and
    /// [`ErrorCode::WarpEngineUnavailable`] in that order, each **before** anything is created, plus
    /// whatever [`TunnelEngine::up`] reports and whatever [`ensure_row`] reports.
    pub async fn up(&self, variant: Option<&str>) -> Result<WarpSnapshot, PublicError> {
        self.prerequisites().await?;
        // Engine first, row second (§7.3): a `w` that cannot tunnel must not leave a group and a row
        // behind, because the next thing the user would see is a selectable server that goes nowhere.
        self.engine.up(variant).await?;
        let ensured = self.ensure_row().await?;
        self.remember_row(ensured.server_id).await?;
        Ok(Self::overlay(
            self.engine.snapshot(),
            Some(ensured.server_id),
        ))
    }

    /// Take the tunnel down, putting the Primary back first (§7.3 OFF, rule §22.16).
    ///
    /// # Errors
    ///
    /// [`ErrorCode::Conflict`] when the Primary could not be restored. **The sidecar keeps running
    /// in that case** and the caller must report that as "WARP is still on" rather than as a failure
    /// to stop: the user is still pointed at a working emergency channel, and cutting it is the one
    /// outcome §22.16 forbids.
    pub async fn down(&self, primary: &dyn PrimarySwitch) -> Result<WarpSnapshot, PublicError> {
        let state = self.load_state().await?;
        let holding = match state.warp_server_id {
            Some(row) => primary.current_primary() == Some(row),
            None => false,
        };
        if holding {
            self.restore_previous(primary, state.previous_primary)
                .await?;
        }
        // `previous_primary` is cleared either way: §7.3's last paragraph — if the user has since
        // moved Primary by hand, restoring the remembered one would be the algorithm overwriting a
        // decision the user just made.
        self.clear_previous().await?;
        self.engine.down().await?;
        Ok(self.reported().await)
    }

    /// The `w` key (§7.3): the phase decides the direction, not the last press.
    ///
    /// # Errors
    ///
    /// The union of [`Self::up`] and [`Self::down`].
    pub async fn toggle(&self, primary: &dyn PrimarySwitch) -> Result<WarpSnapshot, PublicError> {
        let snapshot = self.status();
        if snapshot.phase == WarpPhase::Up {
            return self.down(primary).await;
        }
        let snapshot = self.up(None).await?;
        let row = snapshot.server_id.ok_or_else(|| {
            PublicError::new(
                ErrorCode::Internal,
                "the WARP tunnel is up but its SOCKS row was not created",
            )
        })?;

        // §7.3 п.4: write-ahead. The previous Primary is written **before** the switch, so a crash
        // between the two leaves a stored row to go back to rather than an unrecorded loss.
        let current = primary.current_primary();
        let mut state = self.load_state().await?;
        state.generation = state.generation.saturating_add(1);
        // §7.3 п.4 is a conditional about what to *write*: the current Primary, when it exists and is
        // not the WARP row. The WARP row is never recorded as the previous Primary — that would make
        // the next `w` OFF restore WARP, which is the state the user is trying to leave. Skipping the
        // write is not the same as erasing what is there, and the difference is what makes `w` work
        // after a `Failed` phase: the user is still on WARP, the machine still remembers A, and the
        // next `w` OFF puts them back on A instead of disconnecting them.
        if !matches!(current, Some(id) if id == row) {
            state.previous_primary = current;
        }
        self.db.save_warp_state(state).await?;

        primary.connect_primary(row).await?;
        Ok(self.reported().await)
    }

    /// Probe every variant (§11.2's `test`), recording the best as the preference.
    ///
    /// # Errors
    ///
    /// [`ErrorCode::WarpNotRegistered`], [`ErrorCode::WarpEngineUnavailable`] and the empty-table
    /// [`ErrorCode::WarpUnreachable`] carrying the incident that says nothing was tried.
    pub async fn test(&self) -> Result<Vec<WarpProbeReport>, PublicError> {
        self.prerequisites().await?;
        self.engine.test().await
    }

    /// Everything `nekotui doctor` says about this subsystem (§15.3).
    pub async fn doctor(&self) -> WarpDoctor {
        let snapshot = self.status();
        let state = self.load_state().await.ok();
        // §15.3 is a point-in-time answer, so the two facts it leads with are read from their sources
        // rather than from a snapshot that is at most one publish old: the file is the registration
        // (§8.3) and the row is the acceptance.
        let registered = self.accounts.exists();
        let tos_accepted = state
            .as_ref()
            .is_some_and(|state| state.tos_accepted_at.is_some());
        let engine = self
            .engine_handle
            .as_ref()
            .and_then(WarpEngineHandle::engine_info);
        let row = state.as_ref().and_then(|state| state.warp_server_id);
        let group = self.warp_group().await;
        let row_port_matches = match (row, group) {
            (Some(id), Some(group)) => self.row_port_matches(group.id, id).await,
            _ => false,
        };
        WarpDoctor {
            // The summary is asked of a snapshot corrected by the same two facts, so the one line and
            // the fields beneath it cannot disagree — a doctor that says "no account" while its own
            // `registered` says true is worse than no doctor.
            summary: WarpService::with_file_facts(
                Self::overlay(snapshot.clone(), None),
                registered,
                tos_accepted,
            )
            .emergency_channel_summary(),
            registered,
            tos_accepted,
            engine_path: engine.as_ref().map(|info| info.path.display().to_string()),
            engine_version: engine.as_ref().map(|info| info.version.clone()),
            // §13.4: Windows cannot express 0600, and `doctor` must say so rather than print the
            // unix mode on a platform that does not have it.
            secret_file_mode: secret_file_mode(),
            variants_known: neko_runtime::warp::variants::VARIANTS.len(),
            probes: snapshot.last_probe.clone().into_iter().collect::<Vec<_>>(),
            row_present: row.is_some(),
            row_port_matches,
            primary_held: snapshot.primary_held,
        }
    }

    /// Forget this machine's WARP device (§11.2).
    ///
    /// The order is the one §11.2 names and the one rule §22.16 requires: put the Primary back, stop
    /// the sidecar, delete `account.json`, clear the row. Nothing is deleted if the first step fails —
    /// a `forget` that left a running tunnel behind an invisible row would be the worst of both.
    ///
    /// # Errors
    ///
    /// [`ErrorCode::Conflict`] when the Primary could not be restored, in which case **nothing** is
    /// deleted; [`ErrorCode::IoError`] when the account file cannot be removed.
    pub async fn forget(&self, primary: &dyn PrimarySwitch) -> Result<WarpSnapshot, PublicError> {
        let state = self.load_state().await?;
        let holding = match state.warp_server_id {
            Some(row) => primary.current_primary() == Some(row),
            None => false,
        };
        if holding {
            self.restore_previous(primary, state.previous_primary)
                .await?;
        }
        self.clear_previous().await?;
        self.engine.down().await?;
        self.accounts.remove()?;
        // The SOCKS row stays (§11.2): it is an ordinary row in an ordinary group, and the next
        // `warp up` on this machine — or on the next one this backup is restored to — heals it.
        let generation = state.generation.saturating_add(1);
        self.db.clear_warp_state(generation).await?;
        // The account file and the row are two of the snapshot's inputs, and both were just changed:
        // publish before reading, or this returns `registered: true` next to a file that no longer
        // exists (`TunnelEngine::refresh`).
        self.engine.refresh().await?;
        Ok(self.reported().await)
    }

    // ── the pieces ────────────────────────────────────────────────────────────────────────────────

    /// §7.3 п.1, in order. Each refusal is its own code so the notice can say what to do.
    ///
    /// Checked **before** anything is created, in the handbook's order, because the three problems
    /// have three different fixes and a user told the wrong one loses another attempt. The TOS check
    /// reads the stored row rather than the process-global environment, because acceptance is a fact
    /// about this installation.
    async fn prerequisites(&self) -> Result<(), PublicError> {
        if !self.accounts.exists() {
            return Err(PublicError::new(
                ErrorCode::WarpNotRegistered,
                "this machine has no WARP account",
            )
            .detail("run `nekotui warp setup` (and accept Cloudflare's terms) first"));
        }
        if self.load_state().await?.tos_accepted_at.is_none() {
            return Err(PublicError::new(
                ErrorCode::WarpTosRequired,
                "Cloudflare's terms have not been accepted",
            ));
        }
        // `resolve_optional` answering `Err` is a *configured* path that does not exist, which is a
        // user mistake worth naming; the engine's own answer is the ordinary "not installed" case.
        self.resolver.resolve_optional(&self.cfg)?;
        if self.engine.engine_available() {
            return Ok(());
        }
        Err(PublicError::new(
            ErrorCode::WarpEngineUnavailable,
            "the WARP engine (usque) is not installed",
        )
        .detail(
            "the release ships it as bin/usque; for a development build run `just usque`, or \
             point `usque_path` at it in the configuration",
        ))
    }

    /// §7.3 п.3 and §11.3: the `WARP` group and its one row, brought to the contract.
    async fn ensure_row(&self) -> Result<neko_store::WarpRowEnsure, PublicError> {
        // A revision conflict is the ordinary answer when something else edited the catalog between
        // the read and the write, so it is retried — exactly as every other write in the product does.
        for attempt in 0..3 {
            let group = self.ensure_group().await?;
            match self
                .db
                .warp_ensure_row(group.id, group.revision, self.port)
                .await
            {
                Ok(ensured) => return Ok(ensured),
                Err(error) if error.code == ErrorCode::StaleRevision && attempt < 2 => {
                    tracing::debug!(
                        target: "warp",
                        attempt,
                        "the WARP group changed while the row was being ensured; retrying"
                    );
                }
                Err(error) => return Err(error),
            }
        }
        Err(PublicError::new(
            ErrorCode::Conflict,
            "the WARP group keeps changing while the row is being created",
        )
        .detail("three attempts were made; try again in a moment"))
    }

    /// The `WARP` group, created on first `up` (handbook §6.2's `WARP_GROUP_NAME`).
    async fn ensure_group(&self) -> Result<GroupRow, PublicError> {
        let groups = self.db.list_groups().await?;
        if let Some(existing) = groups.iter().find(|group| group.name == WARP_GROUP_NAME) {
            if !matches!(existing.kind, GroupKind::Manual) {
                return Err(PublicError::new(
                    ErrorCode::InvalidArgument,
                    format!("the group {WARP_GROUP_NAME:?} exists and is not a manual group"),
                )
                .detail(format!(
                    "its kind is {:?}; rename it, and `warp up` will create its own",
                    existing.kind
                )));
            }
            return Ok(GroupRow {
                id: existing.id,
                revision: existing.revision,
            });
        }
        let created = self
            .db
            .create_group(WARP_GROUP_NAME.to_owned(), GroupKind::Manual, None)
            .await?;
        Ok(GroupRow {
            id: created.id,
            revision: created.revision,
        })
    }

    async fn warp_group(&self) -> Option<GroupRow> {
        let groups = self.db.list_groups().await.ok()?;
        groups
            .iter()
            .find(|group| group.name == WARP_GROUP_NAME)
            .map(|group| GroupRow {
                id: group.id,
                revision: group.revision,
            })
    }

    /// Whether the stored row still points at the computed WARP port (§15.3's last check).
    ///
    /// Answers `false` when there is no row at all, which is the same as "it does not match" from
    /// `doctor`'s point of view: there is nothing to point anywhere.
    async fn row_port_matches(&self, group_id: GroupId, row: ServerId) -> bool {
        let Ok(catalog) = self.db.list_summaries(group_id).await else {
            return false;
        };
        let (_, servers) = catalog;
        servers
            .iter()
            .find(|summary| summary.id == row)
            .is_some_and(|summary| {
                summary.address.as_ref() == "127.0.0.1" && summary.port == self.port
            })
    }

    async fn remember_row(&self, server_id: ServerId) -> Result<(), PublicError> {
        let mut state = self.load_state().await?;
        if state.warp_server_id == Some(server_id) {
            return Ok(());
        }
        state.generation = state.generation.saturating_add(1);
        state.warp_server_id = Some(server_id);
        self.db.save_warp_state(state).await?;
        Ok(())
    }

    async fn clear_previous(&self) -> Result<(), PublicError> {
        let mut state = self.load_state().await?;
        if state.previous_primary.is_none() {
            return Ok(());
        }
        state.generation = state.generation.saturating_add(1);
        state.previous_primary = None;
        self.db.save_warp_state(state).await?;
        Ok(())
    }

    /// §7.3 OFF п.1: put the previous Primary back, or drop the role.
    ///
    /// The stored id is checked against the live catalog first: it is deliberately not a foreign key
    /// (§8.2), because the user may delete the WARP row — and may equally have deleted the server
    /// that was Primary before it. Restoring an id that no longer exists would hand the runtime a plan
    /// it cannot satisfy.
    async fn restore_previous(
        &self,
        primary: &dyn PrimarySwitch,
        previous: Option<ServerId>,
    ) -> Result<(), PublicError> {
        match previous {
            Some(id) => {
                let survives = self.db.warp_row_survives(vec![id]).await.unwrap_or(false);
                if survives {
                    primary
                        .connect_primary(id)
                        .await
                        .map_err(|error| conflict_off(&error, id))?;
                } else {
                    tracing::info!(
                        target: "warp",
                        previous = %id,
                        "the previous Primary is gone; disconnecting instead of restoring it"
                    );
                    primary
                        .disconnect_primary()
                        .await
                        .map_err(|error| conflict_off(&error, id))?;
                }
            }
            // No previous Primary means the plan was WARP-only. `disconnect_primary` is the honest
            // answer, and ADR-0064 already allows a plan with no Primary.
            None => primary
                .disconnect_primary()
                .await
                .map_err(|error| conflict_off(&error, ServerId::default()))?,
        }
        Ok(())
    }

    async fn load_state(&self) -> Result<WarpPersistedState, PublicError> {
        self.db.load_warp_state().await
    }
}

/// The error `down`/`forget` answer when the Primary could not be restored.
///
/// Wrapped rather than passed through because the caller's next action differs: a raw apply error
/// reads as "the switch failed", and what actually happened is "WARP is still the Primary and the
/// sidecar is still running" — which is a fact the user needs before they press anything else.
fn conflict_off(cause: &PublicError, previous: ServerId) -> PublicError {
    PublicError::new(
        ErrorCode::Conflict,
        "the previous Primary could not be restored; WARP is still the Primary and the sidecar is still running",
    )
    .detail(format!(
        "the sidecar was NOT stopped: cutting it while the user is pointed at it would remove the \
         only path to the internet (rule §22.16). Cause: {}. Previous Primary: {}",
        cause.message, previous
    ))
}

/// A group id with the revision the caller read it at.
struct GroupRow {
    id: GroupId,
    revision: u64,
}

/// How this platform protects the secret files (§13.4).
fn secret_file_mode() -> String {
    #[cfg(unix)]
    {
        "0600 (unix)".to_owned()
    }
    #[cfg(not(unix))]
    {
        "ACL по умолчанию (Windows)".to_owned()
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
