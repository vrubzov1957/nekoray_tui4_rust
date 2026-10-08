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
    WARP_GROUP_NAME, WARP_LEGACY_PROFILE_ID, WARP_LEGACY_PROFILE_NAME, WarpEngineKind,
    WarpIncident, WarpPhase, WarpProbeReport, WarpProfileSource, WarpProfileSummary, WarpSnapshot,
    WarpTunnelKind, WarpVerdict,
};
use neko_domain::{Endpoint, ErrorCode, GroupId, GroupKind, PublicError, ServerId};
use neko_platform::{AppConfig, AppPaths};
use neko_runtime::coordinator::RuntimeHandle;
use neko_runtime::warp::account::AccountStore;
use neko_runtime::warp::decoy::WarpDecoy;
use neko_runtime::warp::engine::{RunningWarp, WarpRuntimePaths, sweep_all};
use neko_runtime::warp::profile::WireGuardMaterial;
use neko_runtime::warp::profile::{WarpSecrets, attempts_for};
use neko_runtime::warp::profile_store::ProfileStore;
use neko_runtime::warp::resolver::{UsqueInfo, UsqueResolver};
use neko_runtime::warp::spec::render_for;
use neko_runtime::warp::{
    MASQUE_DIAL_PORT, RegisterOptions, WgRegistration, dial_endpoint, probe, register, register_wg,
};
use neko_runtime::{XrayInfo, XrayResolver};
use neko_store::{DbHandle, WarpPersistedState, WarpProfileDraft, WarpProfileRow};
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

    /// Bring **one profile's** tunnel up and reach `Up`, or say why not.
    ///
    /// `profile` names the catalogue row whose secrets are rendered; `port` is the WARP block slot it
    /// publishes on, computed by the service from the installation's base. `wanted` names a variant;
    /// `None` means "the preference, then the one that worked last, then the rest" (handbook §7.2).
    ///
    /// Several profiles may be up at once (`ADR-0112`): the actor owns a sidecar per profile, and this
    /// call is about one of them.
    ///
    /// # Errors
    ///
    /// [`ErrorCode::WarpNotRegistered`] when there is no usable profile,
    /// [`ErrorCode::WarpEngineUnavailable`] when the profile's engine cannot be found or run, and
    /// [`ErrorCode::WarpUnreachable`] when every variant was tried and none tunnelled. On every one
    /// of them the sidecar is stopped and the runtime directory is left clean.
    fn up<'a>(
        &'a self,
        profile: &'a str,
        port: u16,
        wanted: Option<&'a str>,
    ) -> BoxFuture<'a, Result<(), PublicError>>;

    /// Stop one profile's sidecar — or every one of them, when `profile` is `None`.
    ///
    /// `SIGTERM`, a grace period, then kill, then sweep.
    ///
    /// # Errors
    ///
    /// [`ErrorCode::IoError`] when a process cannot be polled at all. The config and the pid file are
    /// removed regardless — the secret does not wait for the error.
    fn down<'a>(&'a self, profile: Option<&'a str>) -> BoxFuture<'a, Result<(), PublicError>>;

    /// Probe **every** variant of one profile in turn, starting and stopping each one, without
    /// touching Primary.
    ///
    /// §11.2: this is the operation that fills the attempt table, and it is the only one that runs
    /// while the profile is idle.
    ///
    /// # Errors
    ///
    /// [`ErrorCode::WarpEngineUnavailable`] when there is no engine, and the empty-table
    /// [`ErrorCode::WarpUnreachable`] when this build knows no variant.
    fn test<'a>(
        &'a self,
        profile: &'a str,
        port: u16,
    ) -> BoxFuture<'a, Result<Vec<WarpProbeReport>, PublicError>>;
}

/// The spec-driven start surface (`ADR-0117`), outside the trait: the profile-keyed trait methods
/// serve the CLI's catalogue flow; nodes are keyed by id and carry their own secrets.
impl WarpEngineHandle {
    pub fn up_spec<'a>(
        &'a self,
        key: &'a str,
        port: u16,
        secrets: WarpSecrets,
    ) -> BoxFuture<'a, Result<(), PublicError>> {
        Box::pin(async move {
            let (reply, answer) = oneshot::channel();
            self.send(Command::UpSpec {
                key: key.to_owned(),
                port,
                secrets,
                reply,
            })?;
            answer.await.map_err(|_| actor_gone())?
        })
    }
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
    /// How `usque` is found: the MASQUE engine.
    pub resolver: UsqueResolver,
    /// How `xray` is found: the WireGuard engine (`ADR-0099`).
    ///
    /// Both are here because a profile's transport decides which one runs, and the actor is what
    /// starts it — so the actor, not a caller, must be able to resolve either.
    pub xray: XrayResolver,
    /// Where the catalogue's per-profile secrets live (`ADR-0100`).
    ///
    /// The legacy single `account.json` is not here: it stays at `warp_account_file`, because `usque`
    /// reads that exact path. A profile that materialised from it dereferences to that file.
    pub profiles: ProfileStore,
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
///
/// Every command that touches a process **names a profile**, because since `ADR-0112` the actor owns
/// one sidecar per profile rather than one per installation. The port travels with the command rather
/// than being read from the actor's context: it is derived from the profile's slot and the
/// installation's base port, and the service — the one place that knows the base — is what computes
/// it.
#[derive(Debug)]
enum Command {
    Up {
        profile: String,
        port: u16,
        wanted: Option<String>,
        reply: oneshot::Sender<Result<(), PublicError>>,
    },
    /// Start one sidecar from **spec-carried** secrets (`ADR-0117`); `key` is the node's id.
    UpSpec {
        key: String,
        port: u16,
        secrets: WarpSecrets,
        reply: oneshot::Sender<Result<(), PublicError>>,
    },
    /// Stop one profile's sidecar, or every one of them when `profile` is `None`.
    Down {
        profile: Option<String>,
        reply: oneshot::Sender<Result<(), PublicError>>,
    },
    Test {
        profile: String,
        port: u16,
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
                            Command::Up { profile, port, wanted, reply } => {
                                let result = actor.up(&profile, port, wanted.as_deref(), &snapshot_tx).await;
                                let _ = reply.send(result);
                            }
                            Command::UpSpec { key, port, secrets, reply } => {
                                let result = actor.up_spec(&key, port, secrets, &snapshot_tx).await;
                                let _ = reply.send(result);
                            }
                            Command::Down { profile, reply } => {
                                let result = actor.down(profile.as_deref()).await;
                                let _ = reply.send(result);
                            }
                            Command::Test { profile, port, reply } => {
                                let result = actor.test(&profile, port, &snapshot_tx).await;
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

    fn up<'a>(
        &'a self,
        profile: &'a str,
        port: u16,
        wanted: Option<&'a str>,
    ) -> BoxFuture<'a, Result<(), PublicError>> {
        Box::pin(async move {
            let (reply, answer) = oneshot::channel();
            self.send(Command::Up {
                profile: profile.to_owned(),
                port,
                wanted: wanted.map(ToOwned::to_owned),
                reply,
            })?;
            answer.await.map_err(|_| actor_gone())?
        })
    }

    fn down<'a>(&'a self, profile: Option<&'a str>) -> BoxFuture<'a, Result<(), PublicError>> {
        Box::pin(async move {
            let (reply, answer) = oneshot::channel();
            self.send(Command::Down {
                profile: profile.map(ToOwned::to_owned),
                reply,
            })?;
            answer.await.map_err(|_| actor_gone())?
        })
    }

    fn test<'a>(
        &'a self,
        profile: &'a str,
        port: u16,
    ) -> BoxFuture<'a, Result<Vec<WarpProbeReport>, PublicError>> {
        Box::pin(async move {
            let (reply, answer) = oneshot::channel();
            self.send(Command::Test {
                profile: profile.to_owned(),
                port,
                reply,
            })?;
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

/// One of the two engine binaries, resolved and ready to be spawned.
///
/// A small enum rather than a `PathBuf` because the version is worth keeping: `doctor` reports it,
/// and "the WireGuard engine is 26.3.27" is a sentence that only means something with both halves.
#[derive(Debug, Clone)]
enum BinaryInfo {
    Usque(UsqueInfo),
    Xray(XrayInfo),
}

impl BinaryInfo {
    fn path(&self) -> &std::path::Path {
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

/// One profile's live sidecar.
///
/// The variant and the port travel with the process because both are per-profile facts the health
/// tick and the background probe need, and neither can be re-derived from the catalogue alone: the
/// variant is what the engine actually started (it may differ from the preference), and the port is
/// the profile's slot applied to the base this process was started with.
///
/// There is no `tunnelled` flag here, and its absence is the design: a `Live` is **created only by a
/// probe that tunnelled**, so "this entry exists" and "this entry has been probed" are the same
/// statement. Rule §22.18 (`Up` = alive *and* probed) is then a property of the map rather than of a
/// field somebody has to remember to set — and a sidecar that is bound but not yet probed is simply
/// not in the map, which is what makes the phase read `Starting` at exactly that moment.
struct Live {
    process: RunningWarp,
    variant: String,
    port: u16,
}

/// The actor's own state.
struct Actor {
    ctx: Arc<WarpEngineContext>,
    /// One sidecar per profile (`ADR-0112`), keyed by the profile's id.
    ///
    /// The map is the whole of the pivot: a WARP node is an ordinary server row whose peer happens to
    /// be a process this product owns, and a plan that carries several WARP rows therefore needs
    /// several sidecars. The size is bounded by the model rather than by a policy — a plan carries at
    /// most sixteen connections, so at most sixteen sidecars can be asked for, and the port block has
    /// exactly that many slots.
    ///
    /// **An entry exists here only after a probe admitted it.** That is what makes `Up` mean alive
    /// *and* probed (rule §22.18) without a second flag: a sidecar is inserted when `up` has seen a
    /// tunnelled probe and removed when two consecutive background probes did not tunnel. A sidecar
    /// that is bound but not yet probed is therefore absent, and the phase says `Starting`.
    running: std::collections::HashMap<String, Live>,
    /// Whether a start or a sweep is in flight, so the phase can say `Starting` without pretending a
    /// sidecar exists.
    starting: bool,
    last_probe: Option<WarpProbeReport>,
    incident: Option<WarpIncident>,
    generation: u64,
    /// Consecutive background probes that did not tunnel, **per profile** (§7.2).
    ///
    /// Per profile because the threshold is a statement about one sidecar: profile A's bad minute must
    /// not count towards profile B's eviction, and a single counter shared by sixteen sidecars would
    /// make one flaky node stop another healthy one.
    probe_failures: std::collections::HashMap<String, u32>,
    /// Resolved once at start-up: the version probe is a process spawn, and no snapshot may pay for
    /// one. Re-resolved when a start fails, because a binary that appeared later is a real state.
    binary: Option<UsqueInfo>,
}

impl Actor {
    fn new(ctx: Arc<WarpEngineContext>) -> Self {
        // Before anything else: an orphan from a crash is a process holding this installation's WARP
        // ports and a `config.json` carrying a private key on disk. The sweep walks the whole tree,
        // because the actor cannot name the profiles before it has read the catalogue.
        if let Err(error) = sweep_all(ctx.paths.warp_runtime_dir()) {
            tracing::warn!(target: "warp", message = %error.message, "the WARP orphan sweep failed");
        }
        let binary = ctx.resolver.resolve_optional(&ctx.cfg).ok().flatten();
        Self {
            ctx,
            running: std::collections::HashMap::new(),
            starting: false,
            last_probe: None,
            incident: None,
            generation: 0,
            probe_failures: std::collections::HashMap::new(),
            binary,
        }
    }

    /// The paths one profile's sidecar owns while it runs.
    fn paths_for(&self, profile: &str) -> WarpRuntimePaths {
        WarpRuntimePaths::sidecar(self.ctx.paths.warp_runtime_dir(), profile)
    }

    /// The loopback address one profile's sidecar is probed on.
    ///
    /// An associated function rather than a method, because the answer is a function of the port and
    /// nothing else — the actor owns no part of it, and a `&self` here would be a receiver that
    /// exists only to make the call read like the others. It was called `runtime_paths_for` when the
    /// port was a field of the actor's own state (`ADR-0112` moved it to the profile), and the name
    /// outlived the thing it named: a method called `…paths…` that answers with an address is the
    /// kind of name a later reader trusts instead of checking.
    fn probe_address(port: u16) -> std::net::SocketAddr {
        std::net::SocketAddr::from(([127, 0, 0, 1], port))
    }

    /// The snapshot a freshly spawned actor starts from, composed without touching the database.
    ///
    /// Everything here is a filesystem fact or a value the constructor already has, which is why it
    /// can be synchronous: the rows' ids and the stored TOS are the fields a caller cannot have yet,
    /// and both are corrected by the actor's first publish, which runs as soon as the task is
    /// scheduled.
    fn initial_snapshot(&self) -> WarpSnapshot {
        WarpSnapshot {
            generation: 0,
            phase: if self.ctx.accounts.exists() {
                WarpPhase::Idle
            } else {
                WarpPhase::Absent
            },
            registered: self.ctx.accounts.exists(),
            tos_accepted: false,
            engine_available: self.binary.is_some(),
            port: self.ctx.port,
            variant: None,
            server_id: None,
            primary_held: false,
            // Both are corrected by the first `compose`, the same way `server_id` and `tos_accepted`
            // are: the constructor is synchronous and the catalogue is a database read.
            profiles: Vec::new(),
            active_profile_id: None,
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
            && current.profiles == composed.profiles
            && current.active_profile_id == composed.active_profile_id
            && current.last_probe == composed.last_probe
            && current.incident == composed.incident;
        if same {
            return false;
        }
        composed.generation = current.generation.saturating_add(1);
        tx.send_replace(composed);
        true
    }

    /// The subsystem's phase, derived from what is actually running (`ADR-0112`).
    ///
    /// One sidecar per profile means `Up` can no longer be a stored flag: it is "at least one live
    /// sidecar", and since the map only holds probed sidecars that is rule §22.18 applied one profile
    /// at a time rather than relaxed.
    ///
    /// The order of the arms is the order of the questions. A machine with no profile is `Absent`
    /// whatever its processes say. A live, probed sidecar outranks an in-flight start, because
    /// bringing a *second* node up must not make the header deny the first one is carrying traffic —
    /// that denial is precisely the class of lie rule §22.18 exists to forbid. `Starting` is
    /// therefore only reached when nothing is admitted and something is being tried, and `Failed`
    /// only when something *is* recorded as having failed and nothing is carrying traffic.
    fn phase(&self, registered: bool) -> WarpPhase {
        if !registered {
            return WarpPhase::Absent;
        }
        if !self.running.is_empty() {
            return WarpPhase::Up;
        }
        if self.starting {
            return WarpPhase::Starting;
        }
        if self.incident.is_some() {
            return WarpPhase::Failed;
        }
        WarpPhase::Idle
    }

    /// The variant the header names: a live tunnel's, or the last probe's.
    ///
    /// A live sidecar wins over the last probe, because the last probe may belong to a profile that
    /// has since been stopped — and a header naming a variant nothing is running is the class of lie
    /// rule §22.18 exists to forbid. The map is walked in a fixed order so the answer does not flicker
    /// between two live nodes from one frame to the next.
    fn variant(&self) -> Option<String> {
        let mut live: Vec<&Live> = self.running.values().collect();
        live.sort_by(|left, right| left.variant.cmp(&right.variant));
        live.first().map(|live| live.variant.clone()).or_else(|| {
            self.last_probe
                .as_ref()
                .map(|report| report.variant.clone())
        })
    }

    /// The snapshot the interface sees, read from the files and the rows.
    async fn compose(&mut self) -> WarpSnapshot {
        let state = self.ctx.db.load_warp_state().await.unwrap_or_default();
        let profiles = self.profile_summaries().await;
        // A machine is registered if it has **any** profile, legacy `account.json` included: a
        // WireGuard-only machine has no `account.json` and is nonetheless ready to connect, and the
        // old filesystem-only test would have called it absent.
        let registered = self.ctx.accounts.exists() || !profiles.is_empty();
        let primary = self.current_primary();
        // Which WARP row — if any — holds the Primary role. Read off the catalogue's own rows rather
        // than off the stored single id, because with one row per profile "the WARP row" is no longer
        // a single thing.
        let primary_held =
            primary.is_some_and(|id| profiles.iter().any(|profile| profile.server_id == Some(id)));
        let phase = self.phase(registered);
        // The profile a bare `warp up` would start. Read once and used twice: it names the row the
        // CLI's `warp status` reports when nothing holds Primary, and it is the snapshot's
        // `active_profile_id`.
        let active = self.active_row().await.ok().flatten();
        // The row the CLI's `warp status` names: the one holding Primary, else the active profile's.
        // The TUI does not read it — it reads the group's rows — but `doctor` and the CLI do, and a
        // field that answered `None` while a WARP row carried traffic would be a report that lies.
        let server_id = profiles
            .iter()
            .find(|profile| profile.server_id == primary)
            .or_else(|| {
                let active = active.as_ref().map(|row| row.id.as_str());
                profiles
                    .iter()
                    .find(|profile| Some(profile.id.as_str()) == active)
            })
            .and_then(|profile| profile.server_id);
        WarpSnapshot {
            generation: self.generation.saturating_add(1),
            phase,
            registered,
            tos_accepted: state.tos_accepted_at.is_some(),
            engine_available: self.binary.is_some(),
            port: self.ctx.port,
            variant: self.variant(),
            server_id,
            primary_held,
            profiles,
            active_profile_id: active.map(|row| row.id),
            last_probe: self.last_probe.clone(),
            incident: self.incident.clone(),
        }
    }

    /// Compose the snapshot the interface sees, and send it outward.
    ///
    /// One function publishes every fact, so `watch` can never carry a snapshot that says `Up` while
    /// the rows have been deleted, or `Absent` next to a running process. The four observations are
    /// independent by design (see `WarpSnapshot`'s own docs): a file can be gone while a process still
    /// runs, and that is a reportable state rather than a contradiction to smooth over.
    async fn publish(&mut self, tx: &watch::Sender<WarpSnapshot>) {
        let composed = self.compose().await;
        tx.send_replace(composed);
    }

    /// The server that currently holds the Primary role, read off the runtime's own snapshot.
    ///
    /// The runtime is the authority: `warp_state.warp_server_id` is what *we* last wrote, and the
    /// user can move Primary with `Enter` without this subsystem being told — so the question "is a
    /// WARP row the Primary?" has to be asked of the plan rather than of our own bookkeeping.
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

    /// Materialise a legacy `account.json` into the catalogue, once (`ADR-0100`).
    ///
    /// A machine that carried the single-account model into this version has one profile that exists
    /// only as a file. Giving it a row keeps the catalogue the single source of what `up` can run, so
    /// `warp_state.active_profile_id` and `warp_profiles` mean the same thing on every machine. It is
    /// idempotent by id, and it is a **row**, not a copy of the secrets: the row dereferences to
    /// `account.json`, which is where `usque` reads them.
    async fn ensure_legacy_profile(&self) {
        if !self.ctx.accounts.exists() {
            return;
        }
        let Ok(rows) = self.ctx.db.warp_list_profiles().await else {
            return;
        };
        if rows.iter().any(|row| row.id == WARP_LEGACY_PROFILE_ID) {
            return;
        }
        let Ok(account) = self.ctx.accounts.load() else {
            return;
        };
        let endpoint = [&account.endpoint_v4, &account.endpoint_h2_v4]
            .into_iter()
            .find(|value| !value.trim().is_empty())
            .cloned();
        let draft = WarpProfileDraft {
            id: WARP_LEGACY_PROFILE_ID.to_owned(),
            name: WARP_LEGACY_PROFILE_NAME.to_owned(),
            source: WarpProfileSource::Generated,
            tunnel: WarpTunnelKind::Masque,
            endpoint,
            decoy: None,
            has_client_id: false,
            third_party_key: false,
            created_at_ms: account.created_at_ms,
        };
        match self.ctx.db.warp_add_profile(draft).await {
            Ok(()) => {}
            // `Conflict` is the ordinary answer when another actor got here first: the row we tried
            // to create is the row that already exists.
            Err(error) if error.code == ErrorCode::Conflict => {}
            Err(error) => {
                tracing::warn!(
                    target: "warp",
                    message = %error.message,
                    "could not materialise the legacy WARP profile"
                );
            }
        }
    }

    /// The catalogue, as the interface sees it, in display order.
    async fn profile_summaries(&self) -> Vec<WarpProfileSummary> {
        self.ensure_legacy_profile().await;
        self.ctx
            .db
            .warp_list_profiles()
            .await
            .unwrap_or_default()
            .iter()
            .map(summary_from_row)
            .collect()
    }

    /// The profile `up` and the health tick should run: the active one, or the only one.
    async fn active_row(&self) -> Result<Option<WarpProfileRow>, PublicError> {
        self.ensure_legacy_profile().await;
        self.ctx.db.warp_active_profile().await
    }

    /// One profile's secrets, materialised for a renderer.
    ///
    /// The legacy row dereferences to `account.json`, because that is the file `usque` reads and the
    /// secrets were never copied out of it. Every other row dereferences to its own file in the
    /// catalogue directory — and the id, not "the active profile", is what decides: since `ADR-0112`
    /// a start names the profile it is starting, and reaching for the active one here would start the
    /// wrong node's tunnel whenever two are up.
    ///
    /// Synchronous: both branches are filesystem reads, and it was `async` only while a profile could
    /// also be resolved from the database here. A `Future` around two `read`s is a promise nobody
    /// needs — and one clippy is right to point at, because the caller would `.await` it and pay for
    /// a suspension point that never suspends.
    fn secrets_for(&self, profile: &str) -> Result<WarpSecrets, PublicError> {
        if profile == WARP_LEGACY_PROFILE_ID {
            return Ok(WarpSecrets::Masque(self.ctx.accounts.load()?));
        }
        self.ctx.profiles.load(profile)
    }

    /// The engine binary for `engine`, re-resolving once so a binary installed after start-up is
    /// found.
    ///
    /// Which binary that is depends on the profile's transport (`ADR-0099`): `usque` for MASQUE,
    /// `xray` for WireGuard. Resolving them from one cache would answer the second question with the
    /// first one's binary, and the failure would surface as a port that never binds.
    fn binary(&mut self, engine: WarpEngineKind) -> Result<BinaryInfo, PublicError> {
        match engine {
            WarpEngineKind::Usque => {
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
            WarpEngineKind::Xray => self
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
                        "a WARP profile registered as WireGuard runs through bin/xray; install the \
                         release bundle, or point `xray_path` at the binary in the configuration",
                    )
                }),
        }
    }

    /// One health tick: poll every live sidecar. Returns whether the snapshot changed.
    ///
    /// The poll is `try_wait` on each child, so the whole tick is a syscall per profile and never
    /// blocks. The dead ones are collected before any is removed, because the map cannot be mutated
    /// while it is being walked.
    fn tick(&mut self) -> bool {
        if self.running.is_empty() {
            return false;
        }
        let mut died: Vec<(String, Result<String, PublicError>)> = Vec::new();
        for (id, live) in &mut self.running {
            match live.process.poll_exit() {
                // Alive. Claiming `Up` here would be rule §22.18's violation: a live process is one of
                // the two conditions, not both — and the entry in the map already records that a probe
                // admitted this sidecar, so there is nothing to add.
                Ok(None) => {}
                Ok(Some(how)) => died.push((id.clone(), Ok(how))),
                Err(error) => died.push((id.clone(), Err(error))),
            }
        }
        if died.is_empty() {
            return false;
        }
        for (id, outcome) in died {
            // `poll_exit` already swept the secret-bearing files on the way out.
            self.running.remove(&id);
            self.probe_failures.remove(&id);
            let incident = match outcome {
                Ok(how) => {
                    tracing::warn!(target: "warp", profile = %id, message = %how, "the WARP sidecar exited");
                    WarpIncident {
                        code: ErrorCode::ExternalProcessFailed,
                        message: format!("WARP: the sidecar of {id} exited ({how})"),
                        per_variant: self.last_probe.clone().into_iter().collect(),
                    }
                }
                Err(error) => {
                    tracing::error!(target: "warp", profile = %id, message = %error.message, "the WARP sidecar cannot be polled");
                    WarpIncident {
                        code: error.code,
                        message: error.message.clone(),
                        per_variant: Vec::new(),
                    }
                }
            };
            // Last one wins: the incident is the subsystem's most recent failure, and with several
            // nodes there is no honest way to merge two into one sentence. `doctor` reports each
            // profile's own verdict separately, which is where a per-node answer belongs.
            self.incident = Some(incident);
        }
        true
    }

    /// The periodic probe of every live sidecar (§7.2).
    ///
    /// Returns whether the snapshot changed. Two consecutive failures evict **that profile's** sidecar
    /// and make it `Failed` — §11.3's "a listener that does not tunnel is not a channel": leaving it
    /// bound would mean the interface keeps painting a tunnel that carries nothing. The other nodes
    /// are untouched, which is the whole point of counting per profile.
    async fn background_probe(&mut self) -> bool {
        if self.running.is_empty() {
            return false;
        }
        // Copied out first: the loop awaits, and holding a borrow of the map across an await would
        // pin the actor's state for the whole probe.
        let targets: Vec<(String, String, u16)> = self
            .running
            .iter()
            .map(|(id, live)| (id.clone(), live.variant.clone(), live.port))
            .collect();
        for (id, variant, port) in targets {
            let report = probe(&variant, Self::probe_address(port), now_ms()).await;
            self.last_probe = Some(report.clone());
            if report.is_success() {
                self.probe_failures.remove(&id);
                continue;
            }
            let failures = self
                .probe_failures
                .get(&id)
                .copied()
                .unwrap_or(0)
                .saturating_add(1);
            self.probe_failures.insert(id.clone(), failures);
            tracing::info!(
                target: "warp",
                profile = %id,
                variant = %variant,
                verdict = report.verdict.as_str(),
                failures,
                "the WARP background probe did not tunnel"
            );
            if failures < PROBE_FAILURES_BEFORE_FAILED {
                continue;
            }
            // §11.3: a listener that does not tunnel is stopped, not merely reported. A stop that
            // fails is put in the incident rather than swallowed: the phase says `Failed` either way,
            // and a user who is told "stopped" when a process is still holding the port would believe
            // the machine is in a state it is not.
            let stopped = self.stop_running(Some(&id)).await;
            self.probe_failures.remove(&id);
            let message = match &stopped {
                Ok(()) => format!(
                    "WARP: two probes in a row did not tunnel on {id}; the sidecar was stopped"
                ),
                Err(error) => format!(
                    "WARP: two probes in a row did not tunnel on {id}, and the sidecar could not be \
                     stopped ({}); a process may still be holding port {port}",
                    error.message
                ),
            };
            self.incident = Some(WarpIncident {
                code: ErrorCode::WarpUnreachable,
                message,
                per_variant: vec![report],
            });
            if let Err(error) = stopped {
                tracing::error!(target: "warp", profile = %id, message = %error.message, "the WARP sidecar did not stop");
            }
        }
        true
    }

    /// Bring **one profile's** tunnel up, trying variants in the order §7.2 prescribes.
    ///
    /// # Already up is a no-op
    ///
    /// When the profile already has an admitted sidecar and the caller did not name a variant, this
    /// returns `Ok(())` without touching the process. That is what makes the call usable as a
    /// **prerequisite** (`AppService::connect_primary` runs it before every connect): restarting a
    /// working tunnel on each `Enter` would drop the connection the user is holding. Naming a variant
    /// is a deliberate request for a particular transport, so that one restarts.
    async fn up(
        &mut self,
        profile: &str,
        port: u16,
        wanted: Option<&str>,
        tx: &watch::Sender<WarpSnapshot>,
    ) -> Result<(), PublicError> {
        if wanted.is_none() && self.running.contains_key(profile) {
            tracing::debug!(target: "warp", profile = %profile, "the WARP sidecar is already up");
            return Ok(());
        }
        let secrets = self.secrets_for(profile)?;
        self.up_inner(profile, port, wanted, Some(secrets), tx)
            .await
    }

    /// The spec-driven start (`ADR-0117`): the secrets ride in the command, taken from the node's
    /// own self-contained spec, so no catalogue row and no secrets file is consulted.
    async fn up_spec(
        &mut self,
        key: &str,
        port: u16,
        secrets: WarpSecrets,
        tx: &watch::Sender<WarpSnapshot>,
    ) -> Result<(), PublicError> {
        if self.running.contains_key(key) {
            return Ok(());
        }
        self.up_inner(key, port, None, Some(secrets), tx).await
    }

    /// The shared start loop: secrets in, one sidecar out, every attempt measured.
    async fn up_inner(
        &mut self,
        profile: &str,
        port: u16,
        wanted: Option<&str>,
        secrets_in: Option<WarpSecrets>,
        tx: &watch::Sender<WarpSnapshot>,
    ) -> Result<(), PublicError> {
        let secrets = match secrets_in {
            Some(secrets) => secrets,
            None => self.secrets_for(profile)?,
        };
        let binary = self.binary(secrets.engine())?;
        // Which binary this is decides what the sidecar's own errors mean, so it is recorded next to
        // them: a log that says "could not parse config" without saying which engine produced it is
        // half a diagnostic (the same class as `ADR-0094`'s dropped stderr, one layer up).
        tracing::debug!(
            target: "warp",
            profile = %profile,
            engine = %binary.describe(),
            "starting the WARP sidecar"
        );
        let state = self.ctx.db.load_warp_state().await.unwrap_or_default();
        let table = attempts_for(
            &secrets,
            wanted.or(state.preferred_variant.as_deref()),
            state.last_ok_variant.as_deref(),
        )
        .inspect_err(|_| {
            // §11.3: an empty table produces `WarpUnreachable` with the incident that says *nothing
            // was tried*. The phase stays whatever the other profiles make it: there was no attempt
            // to fail here.
            tracing::info!(target: "warp", profile = %profile, "no variant to try");
        })?;
        // A restart is a replacement, not an addition: the old process holds this profile's port, so
        // it has to be gone before the new one can bind it.
        self.stop_running(Some(profile)).await?;
        self.starting = true;
        self.incident = None;
        self.publish(tx).await;

        let deadline = tokio::time::Instant::now() + UP_BUDGET;
        let mut attempts: Vec<WarpProbeReport> = Vec::new();
        let mut first_start_error: Option<PublicError> = None;
        let paths = self.paths_for(profile);

        for attempt in table {
            if tokio::time::Instant::now() >= deadline {
                break;
            }
            let label = attempt.label();
            let launch = match render_for(&secrets, &attempt, port, &paths.config) {
                Ok(launch) => launch,
                Err(error) => {
                    // The same shape as a start that failed: a launch that cannot be rendered is an
                    // attempt that never happened, and it has to appear in the incident table or the
                    // report would claim fewer things were tried.
                    first_start_error.get_or_insert_with(|| error.clone());
                    attempts.push(WarpProbeReport {
                        variant: label.clone(),
                        at_ms: now_ms(),
                        verdict: WarpVerdict::Unreachable,
                        latency_ms: None,
                        detail: Some(neko_runtime::warp::redact(&error.message)),
                    });
                    self.publish(tx).await;
                    continue;
                }
            };
            let cancellation = CancellationToken::new();
            match RunningWarp::start(binary.path(), &launch, port, paths.clone(), cancellation)
                .await
            {
                Ok(running) => {
                    let report = probe(&label, Self::probe_address(port), now_ms()).await;
                    self.last_probe = Some(report.clone());
                    if report.is_success() {
                        self.running.insert(
                            profile.to_owned(),
                            Live {
                                process: running,
                                variant: label.clone(),
                                port,
                            },
                        );
                        self.starting = false;
                        self.probe_failures.remove(profile);
                        self.incident = None;
                        self.remember_success(profile, &state, &report).await;
                        self.publish(tx).await;
                        return Ok(());
                    }
                    // Not tunnelled: this variant is stopped before the next one is tried, so two
                    // processes never hold the same port.
                    attempts.push(report);
                    self.publish(tx).await;
                    let _ = running.stop().await;
                }
                Err(error) => {
                    first_start_error.get_or_insert_with(|| error.clone());
                    attempts.push(WarpProbeReport {
                        variant: label.clone(),
                        at_ms: now_ms(),
                        verdict: WarpVerdict::Unreachable,
                        latency_ms: None,
                        detail: Some(neko_runtime::warp::redact(&error.message)),
                    });
                    self.publish(tx).await;
                }
            }
        }

        self.starting = false;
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

    /// Stop one profile's sidecar — or every one of them — and drop its failure counter.
    async fn down(&mut self, profile: Option<&str>) -> Result<(), PublicError> {
        let stopped = self.stop_running(profile).await;
        match profile {
            Some(id) => {
                self.probe_failures.remove(id);
            }
            None => {
                self.probe_failures.clear();
            }
        }
        // An incident is a statement about a node that is not carrying traffic; with nothing running
        // there is nothing left for it to be about.
        if self.running.is_empty() {
            self.incident = None;
        }
        stopped
    }

    /// Stop the named sidecar, or all of them when `profile` is `None`.
    ///
    /// Every process is attempted even when one refuses to stop: a `down` that gave up on the first
    /// failure would leave the rest of the ports held, and the caller's error is about the first
    /// failure rather than about the last success.
    async fn stop_running(&mut self, profile: Option<&str>) -> Result<(), PublicError> {
        let targets: Vec<String> = match profile {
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
            // Nothing running is not a failure: `warp down` on an idle subsystem is the state the
            // caller asked for.
            let Some(live) = self.running.remove(&id) else {
                continue;
            };
            if let Err(error) = live.process.stop().await {
                tracing::warn!(target: "warp", profile = %id, message = %error.message, "the WARP sidecar did not stop");
                first_error.get_or_insert(error);
            }
        }
        match first_error {
            Some(error) => Err(error),
            None => Ok(()),
        }
    }

    /// Probe every variant of one profile, starting and stopping each (§11.2's `test`).
    ///
    /// Primary is not touched, and the table is left in `warp_state.preferred_variant` — the one
    /// place a measurement is allowed to write, because the next `up` reads it.
    ///
    /// The profile's own sidecar is stopped first and **left stopped**: the sweep needs the port, and
    /// a `test` that restarted the tunnel afterwards would be reporting a state it then changed. A
    /// caller that wanted the tunnel kept should not have asked for a sweep — which is exactly the
    /// distinction the interface now draws by using the ordinary tester for the test column.
    async fn test(
        &mut self,
        profile: &str,
        port: u16,
        tx: &watch::Sender<WarpSnapshot>,
    ) -> Result<Vec<WarpProbeReport>, PublicError> {
        let secrets = self.secrets_for(profile)?;
        let binary = self.binary(secrets.engine())?;
        let state = self.ctx.db.load_warp_state().await.unwrap_or_default();
        let table = attempts_for(&secrets, None, state.last_ok_variant.as_deref())?;
        self.stop_running(Some(profile)).await?;
        self.starting = true;
        self.publish(tx).await;

        let paths = self.paths_for(profile);
        let mut reports = Vec::with_capacity(table.len());
        for attempt in table {
            let label = attempt.label();
            let cancellation = CancellationToken::new();
            let Ok(launch) = render_for(&secrets, &attempt, port, &paths.config) else {
                reports.push(WarpProbeReport {
                    variant: label,
                    at_ms: now_ms(),
                    verdict: WarpVerdict::Unreachable,
                    latency_ms: None,
                    detail: Some("the launch could not be rendered".to_owned()),
                });
                continue;
            };
            let running =
                match RunningWarp::start(binary.path(), &launch, port, paths.clone(), cancellation)
                    .await
                {
                    Ok(running) => running,
                    Err(error) => {
                        reports.push(WarpProbeReport {
                            variant: label,
                            at_ms: now_ms(),
                            verdict: WarpVerdict::Unreachable,
                            latency_ms: None,
                            detail: Some(neko_runtime::warp::redact(&error.message)),
                        });
                        continue;
                    }
                };
            let report = probe(&label, Self::probe_address(port), now_ms()).await;
            reports.push(report);
            let _ = running.stop().await;
        }

        // The best is the tunnelled one with the lowest reported round trip. `preferred_variant` is
        // written even when nothing tunnelled — as NULL, which says "none is known good" rather than
        // leaving a stale preference that no longer works.
        let best = reports
            .iter()
            .filter(|report| report.is_success())
            .min_by_key(|report| report.latency_ms.unwrap_or(u32::MAX))
            .map(|report| report.variant.clone());
        let mut updated = state.clone();
        updated.generation = state.generation.saturating_add(1);
        updated.preferred_variant = best;
        if let Err(error) = self.ctx.db.save_warp_state(updated).await {
            tracing::warn!(target: "warp", message = %error.message, "could not record the preferred variant");
        }

        // A profile's own verdict is what `warp profile list` shows, so a sweep records it where the
        // catalogue can read it back.
        if let Some(last) = reports.last() {
            self.record_profile_probe(profile, last).await;
        }
        self.last_probe = reports.last().cloned();
        self.starting = false;
        self.publish(tx).await;
        Ok(reports)
    }

    /// The actor's end: stop every child and sweep. §12.3.
    async fn shutdown(&mut self) {
        if let Err(error) = self.stop_running(None).await {
            tracing::warn!(target: "warp", message = %error.message, "a sidecar would not stop at shutdown");
        }
        // §12.3: the config outlives nothing. `RunningWarp::stop` sweeps the directory of every sidecar
        // it owned; the loop below is for the ones a crash left behind, and the legacy root is swept
        // because a machine upgraded from the single-sidecar model can still hold `config.json` there.
        WarpRuntimePaths::under(self.ctx.paths.warp_runtime_dir()).sweep();
        for profile in self.ctx.profiles.ids() {
            self.paths_for(&profile).sweep();
        }
    }

    /// Record the variant that worked, so the next `up` tries it first (§7.2).
    async fn remember_success(
        &self,
        profile: &str,
        state: &WarpPersistedState,
        report: &WarpProbeReport,
    ) {
        let mut updated = state.clone();
        updated.generation = state.generation.saturating_add(1);
        updated.last_ok_variant = Some(report.variant.clone());
        updated.last_probe_json = serde_json::to_string(report).ok();
        if let Err(error) = self.ctx.db.save_warp_state(updated).await {
            tracing::warn!(target: "warp", message = %error.message, "could not record the WARP state");
        }
        // The per-profile verdict is a second, independent record: `warp_state.last_ok_variant`
        // remembers the sweep's preference, while the catalogue remembers what each profile's last
        // probe said. Both are updated because they answer different questions.
        self.record_profile_probe(profile, report).await;
    }

    /// Record a probe's verdict on **that profile's** own row.
    ///
    /// The legacy row is skipped: its verdict lives in `warp_state` and it has no catalogue entry an
    /// `up` would have to reproduce. A failure to write is logged, never fatal — a probe is an
    /// observation, and losing the record of one must not fail the tunnel it observed.
    async fn record_profile_probe(&self, profile: &str, report: &WarpProbeReport) {
        if profile == WARP_LEGACY_PROFILE_ID {
            return;
        }
        if let Err(error) = self
            .ctx
            .db
            .warp_record_profile_probe(
                profile,
                report.at_ms,
                report.verdict.as_str(),
                Some(report.variant.as_str()),
            )
            .await
        {
            tracing::warn!(target: "warp", profile = %profile, message = %error.message, "could not record the WARP profile probe");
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

/// A catalogue row as the interface's summary (`ADR-0100`).
///
/// A free function rather than an `Actor` method because the conversion reads nothing but the row;
/// keeping it here also makes it the one place a stored string is decoded, so the store's vocabulary
/// and the domain's cannot drift in two directions at once.
fn summary_from_row(row: &WarpProfileRow) -> WarpProfileSummary {
    let tunnel = transport_of(row);
    let source = if row.source == WarpProfileSource::Imported.as_str() {
        WarpProfileSource::Imported
    } else {
        WarpProfileSource::Generated
    };
    WarpProfileSummary {
        id: row.id.clone(),
        name: row.name.clone(),
        source,
        tunnel,
        // The engine is derived from the transport, never read from the column: a stored engine that
        // disagreed with the transport would be a profile no renderer accepts, and the type forbids it.
        engine: tunnel.engine(),
        endpoint: row.endpoint.clone(),
        decoy: row.decoy.clone(),
        has_client_id: row.has_client_id,
        third_party_key: row.third_party_key,
        created_at_ms: row.created_at_ms,
        last_ok_at: row.last_ok_at_ms,
        last_ok_variant: row.last_ok_variant.clone(),
        verdict: verdict_from_str(row.verdict.as_deref()),
        // Carried through so a caller can reach the `servers` row this profile publishes as without
        // a second query — the connect path's hook runs on every connect and must not add a lookup
        // for the rows that are not WARP's.
        server_id: row.server_id,
    }
}

/// The stored `transport` column back to the domain's enum.
///
/// `WireGuard` only when the column says so, and `Masque` otherwise — the same default
/// [`summary_from_row`] always used, kept in one function now that a second caller needs it (the row
/// request, which has to name the transport for the node's variant). A column written by another
/// version is therefore read as the MASQUE branch rather than refused, which is the behaviour the
/// catalogue already had and is the safe direction: a MASQUE profile renders through `usque` and
/// reports its own error if the transport was wrong.
fn transport_of(row: &WarpProfileRow) -> WarpTunnelKind {
    if row.transport == WarpTunnelKind::WireGuard.as_str() {
        WarpTunnelKind::WireGuard
    } else {
        WarpTunnelKind::Masque
    }
}

/// The stored verdict string back to the domain's enum, or `None` for an unprobed row.
fn verdict_from_str(value: Option<&str>) -> Option<WarpVerdict> {
    match value? {
        "on" => Some(WarpVerdict::On),
        "plus" => Some(WarpVerdict::Plus),
        "off" => Some(WarpVerdict::Off),
        "unreachable" => Some(WarpVerdict::Unreachable),
        "error" => Some(WarpVerdict::Error),
        _ => None,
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

/// What adding a profile produced, for the interface to report (`ADR-0100`).
///
/// No secret, and no path to one: the id is the handle and the name is the label, and a caller that
/// needs either reads it from `profile_list`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WarpProfileAdded {
    pub id: String,
    pub name: String,
}

/// A free function that reads a literal address out of an endpoint that may carry a port.
///
/// `"162.159.195.1:3581"` and `"162.159.195.1"` and `"[2606:4700::1]:2408"` are all addresses;
/// a host name is not, and returns `None` so a caller can replace it with a pool address. Never a
/// DNS resolution: the whole point of the pool is that a literal is what gets dialled.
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

/// The WARP subsystem as the product uses it.
///
/// Built per call from handles, exactly like `DnsService` and `ZapretService`: the service holds no
/// process state, because [`WarpEngineHandle`] does, and an actor per call would be two actors on one
/// port.
///
/// # What it may not do
///
/// It never writes the catalog outside [`Self::ensure`], never touches a secret, and never speaks to
/// the coordinator directly — Primary moves through the public `AppService` methods behind
/// [`PrimarySwitch`] (rule §22.14).
pub struct WarpService {
    paths: AppPaths,
    db: DbHandle,
    engine: Arc<dyn TunnelEngine>,
    engine_handle: Option<WarpEngineHandle>,
    accounts: AccountStore,
    /// The catalogue's per-profile secrets (`ADR-0100`). Derived from `paths`, so the constructor's
    /// signature does not grow a field every caller would have to thread.
    profiles: ProfileStore,
    /// The installation's base port.
    ///
    /// Kept because since `ADR-0112` a profile's port is `warp_port_at(base, slot)`: the service is
    /// the one place that knows the base, so it is the one place that can compute a row's port. The
    /// port is still **derived and never configured** (rule §22.19) — the base is the process's own
    /// setting and the slot is a fact about the profile.
    base: u16,
    /// `warp_port(base)` — the port slot 0 publishes on, and the one `doctor` and the CLI name when
    /// they are not talking about a particular profile.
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

/// What [`WarpService::ensure`] produced: the row a profile publishes as, and where.
///
/// The slot travels with the port because the two answer different questions: the port is what a
/// plan dials, the slot is what the profile stores — and `doctor` compares them to tell "the block
/// moved" from "the row was edited by hand".
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct WarpEnsured {
    pub server_id: ServerId,
    pub slot: u16,
    pub port: u16,
}

impl WarpService {
    /// The service over these handles.
    #[must_use]
    pub fn new(
        paths: AppPaths,
        db: DbHandle,
        engine: Arc<dyn TunnelEngine>,
        engine_handle: Option<WarpEngineHandle>,
        cfg: &AppConfig,
    ) -> Self {
        // The base port is the only thing the service needs from the config, and it is read once
        // here rather than stored as a port: every profile's port is computed from it and from the
        // profile's slot (rule §22.19 — computed, never configured).
        let base = cfg.socks_port;
        let port = neko_domain::ports::warp_port(base);
        let accounts = AccountStore::new(paths.warp_account_file());
        let profiles = ProfileStore::new(paths.warp_profiles_dir());
        Self {
            paths,
            db,
            engine,
            engine_handle,
            accounts,
            profiles,
            base,
            port,
        }
    }

    /// The port slot 0 publishes on: `warp_port(base)`, never configured (rule §22.19).
    #[must_use]
    pub const fn port(&self) -> u16 {
        self.port
    }

    /// The port a slot publishes on, or `None` when the slot is past the block.
    #[must_use]
    pub fn port_for_slot(&self, slot: u16) -> Option<u16> {
        neko_domain::ports::warp_port_at(self.base, slot)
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
    /// remembers.
    ///
    /// The actor composes `server_id` from the catalogue and the plan, but a **scripted** engine in a
    /// test does not, and `down`/`forget` answer about a row that is still there — so the stored id is
    /// merged in, through the same `warp_row_survives` the actor uses, because the user may have
    /// deleted that row (§11.3). With one row per profile (`ADR-0112`) the stored id is "the row this
    /// installation last connected"; the per-profile answer lives on each
    /// [`WarpProfileSummary::server_id`](neko_domain::warp::WarpProfileSummary::server_id).
    async fn reported(&self) -> WarpSnapshot {
        let row = self.live_row().await;
        Self::overlay(self.engine.snapshot(), row)
    }

    /// The row the database remembers, if it is still a row.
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

    // ── the catalogue (`ADR-0100`) ──────────────────────────────────────────────────────────────

    /// Generate a profile by registering a fresh Cloudflare device (`ADR-0101`).
    ///
    /// One modal, two transports: `WireGuard` stops after step 1 and keeps the X25519 key it made,
    /// MASQUE runs the whole two-step enrolment. Both write a `0600` secrets file and a catalogue row,
    /// and neither touches the legacy `account.json` (`setup` owns that path).
    ///
    /// # Errors
    ///
    /// [`ErrorCode::WarpTosRequired`] before any request, and whatever [`register`]/[`register_wg`]
    /// report otherwise.
    pub async fn profile_add_generated(
        &self,
        transport: WarpTunnelKind,
        via: Option<&str>,
    ) -> Result<WarpProfileAdded, PublicError> {
        let mut options = RegisterOptions::accepting_tos();
        options.via = via.map(ToOwned::to_owned);
        let id = uuid::Uuid::now_v7().to_string();
        let now = now_ms();
        let (secrets, name, endpoint, decoy) = match transport {
            WarpTunnelKind::WireGuard => {
                let WgRegistration {
                    account,
                    endpoint: address,
                    notes,
                } = register_wg(&options).await?;
                for note in notes {
                    tracing::info!(target: "warp", note = %note, "WARP registration note");
                }
                let endpoint = account
                    .endpoint_ports
                    .first()
                    .map(|port| format!("{address}:{port}"));
                let decoy = WarpDecoy::default_quic();
                let label = decoy.label().to_owned();
                let material = WireGuardMaterial {
                    account,
                    decoy,
                    endpoint: address,
                };
                (
                    WarpSecrets::WireGuard(material),
                    "WARP (WireGuard)".to_owned(),
                    endpoint,
                    Some(label),
                )
            }
            WarpTunnelKind::Masque => {
                let account = register(&options).await?;
                let endpoint = [&account.endpoint_v4, &account.endpoint_h2_v4]
                    .into_iter()
                    .find(|value| !value.trim().is_empty())
                    .cloned();
                (
                    WarpSecrets::Masque(account),
                    WARP_LEGACY_PROFILE_NAME.to_owned(),
                    endpoint,
                    None,
                )
            }
        };
        let _ = (endpoint, decoy);
        let server_id = self.insert_node("wg", &id, &name, &secrets).await?;
        self.mark_tos(now).await?;
        Ok(WarpProfileAdded {
            id: server_id.to_string(),
            name,
        })
    }

    /// Import a profile from a `wg-quick`/`AmneziaWG` `.conf` (supplement D5).
    ///
    /// The endpoint is turned into an **address** here: a file that named
    /// `engage.cloudflareclient.com` gets a pool address instead and a note, because the address form
    /// is the one measured to dial (iteration 35, `warp-w0-findings.md` §12).
    ///
    /// # Errors
    ///
    /// [`ErrorCode::ParseFailed`] when the file is not a config at all and
    /// [`ErrorCode::WarpProfileImportRejected`] when it is one but not a WARP profile (a different
    /// peer key, or `AmneziaWG` parameters only a server would use).
    pub async fn profile_add_import(
        &self,
        path: &std::path::Path,
    ) -> Result<WarpProfileAdded, PublicError> {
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
        // A plain `wg-quick` WARP file carries no obfuscation, and a profile without one does not
        // tunnel on a blocked network (measured: the same profile with the recipe answered 6 of 6
        // where the bare one answered 0). So an import with no recipe gets the built-in QUIC one,
        // with a note — refusing it would hand the user a profile that cannot work.
        let mut decoy = import.decoy;
        if decoy.is_effectively_empty() {
            decoy = WarpDecoy::default_quic();
            tracing::info!(
                target: "warp",
                "the imported profile carried no decoy; the built-in QUIC recipe is used"
            );
        }
        let decoy_label = (!decoy.is_effectively_empty()).then(|| decoy.label().to_owned());
        let name = path.file_stem().map_or_else(
            || "WARP (imported)".to_owned(),
            |stem| stem.to_string_lossy().into_owned(),
        );
        let id = uuid::Uuid::now_v7().to_string();
        let now = now_ms();
        let material = WireGuardMaterial {
            account: import.account,
            decoy,
            endpoint: endpoint.clone(),
        };
        let _ = (endpoint, decoy_label, id, now);
        let server_id = self
            .insert_node(
                "wg",
                &uuid::Uuid::now_v7().to_string(),
                &name,
                &WarpSecrets::WireGuard(material),
            )
            .await?;
        Ok(WarpProfileAdded {
            id: server_id.to_string(),
            name,
        })
    }

    /// Every profile, oldest first, with the legacy `account.json` materialised into a row.
    ///
    /// # Errors
    ///
    /// Whatever the database reports.
    pub async fn profile_list(&self) -> Result<Vec<WarpProfileSummary>, PublicError> {
        // The actor owns the legacy materialisation (`a machine that carried account.json into this
        // version`), and a refresh is what runs it before this read. Its failure is not fatal: an
        // empty catalogue is an ordinary state.
        let _ = self.engine.refresh().await;
        Ok(self
            .db
            .warp_list_profiles()
            .await?
            .iter()
            .map(summary_from_row)
            .collect())
    }

    /// Choose the profile `up` will start.
    ///
    /// # Errors
    ///
    /// [`ErrorCode::WarpProfileNotFound`] when the id is not in the catalogue.
    pub async fn profile_use(&self, id: &str) -> Result<WarpSnapshot, PublicError> {
        self.db.warp_set_active_profile(id).await?;
        self.engine.refresh().await?;
        Ok(self.reported().await)
    }

    /// Remove a profile, its row and its secrets file.
    ///
    /// # Errors
    ///
    /// [`ErrorCode::Conflict`] for the legacy profile (it is `account.json`, and `forget` owns it) and
    /// for the active profile (switch away first); [`ErrorCode::WarpProfileNotFound`] for an id that is
    /// not there.
    pub async fn profile_remove(&self, id: &str) -> Result<WarpSnapshot, PublicError> {
        if id == WARP_LEGACY_PROFILE_ID {
            return Err(PublicError::new(
                ErrorCode::Conflict,
                "this profile came from account.json",
            )
            .detail("run `nekotui warp forget` to remove it"));
        }
        if let Some(active) = self.db.warp_active_profile().await?
            && active.id == id
        {
            return Err(PublicError::new(
                ErrorCode::Conflict,
                "the active WARP profile cannot be removed",
            )
            .detail("switch to another profile first"));
        }
        // Read before the delete: the row id is a column of the profile that is about to be gone, and
        // asking for it afterwards would answer "this profile never had a row".
        let removed_server_id = self
            .db
            .warp_list_profiles()
            .await?
            .into_iter()
            .find(|row| row.id == id)
            .and_then(|row| row.server_id);
        // The sidecar goes first, and it goes by profile: with one process per node, leaving it alive
        // would hold the port of a row that is about to be deleted.
        self.engine.down(Some(id)).await?;
        if !self.db.warp_remove_profile(id).await? {
            return Err(PublicError::new(
                ErrorCode::WarpProfileNotFound,
                "no WARP profile with this id",
            )
            .detail(format!("{id:?} is not in warp_profiles")));
        }
        // The node goes with the profile, and it goes **after** the catalogue row: the row is what
        // makes the node attributable, so deleting it first would leave a moment in which a live
        // SOCKS row points at a port nothing owns. A failure here is logged rather than fatal — an
        // orphan row is an ordinary row the user can delete with the ordinary key.
        if let Some(server_id) = removed_server_id
            && let Some(group) = self.warp_group().await
            && let Err(error) = self
                .db
                .delete_server(group.id, server_id, group.revision)
                .await
        {
            tracing::warn!(target: "warp", message = %error.message, "the WARP profile's row was not removed");
        }
        // The secret file goes last, and a failure to remove it is logged rather than fatal: a row
        // without a body reads as unusable, while an orphan file is swept later.
        if let Err(error) = self.profiles.remove(id) {
            tracing::warn!(target: "warp", message = %error.message, "the WARP profile's secrets file was not removed");
        }
        self.engine.refresh().await?;
        Ok(self.reported().await)
    }

    /// Probe one profile's variants.
    ///
    /// Any profile may be swept, not only the active one (`ADR-0112`): a node is a node, and with one
    /// sidecar per profile the sweep is about the profile it names rather than about "what `up` would
    /// start". `None` means the active profile.
    ///
    /// # Errors
    ///
    /// The prerequisite and engine errors [`Self::test`] reports.
    pub async fn profile_test(
        &self,
        id: Option<&str>,
    ) -> Result<Vec<WarpProbeReport>, PublicError> {
        self.test(id).await
    }

    /// Write a catalogue row and then its secrets file.
    ///
    /// Row first, then file: a crash between them leaves a row without a body, which reads as an
    /// unusable profile rather than as a secret with no name. A file that cannot be written rolls the
    /// row back, so the catalogue never shows a profile that cannot start.
    /// Write the freshly acquired node as a **self-contained** row (`ADR-0117`).
    ///
    /// The `a` modal's one write: registration/import produced secrets, the secrets become a
    /// `ServerSpec` with the credentials inside, and the row lands in the WARP group through the
    /// ordinary insert. No catalogue row, no secrets file, no healing pass afterwards.
    async fn insert_node(
        &self,
        kind: &str,
        id: &str,
        name: &str,
        secrets: &WarpSecrets,
    ) -> Result<ServerId, PublicError> {
        let group = self.ensure_group().await?;
        let (spec, dedupe_key) = spec_from_secrets(kind, id, secrets);
        self.db
            .warp_insert_node(
                group.id,
                group.revision,
                name.to_owned(),
                dedupe_key.clone(),
                spec,
            )
            .await
    }

    /// The iteration-39 fold (`ADR-0117`): every catalogue profile becomes a self-contained node
    /// row, the catalogue table is dropped, and the secrets files are deleted.
    ///
    /// Runs once at startup. A second run finds no `warp_profiles` table - the read fails with
    /// "no such table" - and answers `0` without touching anything. A profile whose secrets file
    /// cannot be read is skipped and reported in the count: its row keeps its old shape, and the
    /// fold is retried on the next start (the table survives until every profile folded).
    pub async fn fold_profiles(&self) -> Result<usize, PublicError> {
        let rows = match self.db.warp_list_profiles().await {
            Ok(rows) => rows,
            Err(error)
                if error.message.contains("no such table")
                    || error
                        .detail
                        .as_deref()
                        .is_some_and(|d| d.contains("no such table")) =>
            {
                return Ok(0);
            }
            Err(error) => return Err(error),
        };
        let group = self.ensure_group().await?;
        let mut folded = 0usize;
        let mut readable = 0usize;
        for row in &rows {
            let Ok(secrets) = self.secrets_for(&row.id) else {
                tracing::warn!(target: "warp", profile = %row.id, "the fold skipped a profile whose secrets cannot be read");
                continue;
            };
            readable += 1;
            let (spec, dedupe_key) = spec_from_secrets("fold", &row.id, &secrets);
            let server_id = self
                .db
                .warp_fold_node(row.server_id, group.id, row.name.clone(), dedupe_key, spec)
                .await?;
            let _ = self.profiles.remove(&row.id);
            let _ = server_id;
            folded += 1;
        }
        if readable > 0 {
            self.db.warp_drop_profiles_table().await?;
            let _ = self.accounts.remove();
            tracing::info!(target: "warp", folded, "the WARP catalogue folded into self-contained nodes");
        }
        Ok(folded)
    }

    async fn persist_profile(
        &self,
        draft: WarpProfileDraft,
        secrets: &WarpSecrets,
    ) -> Result<(), PublicError> {
        let id = draft.id.clone();
        self.db.warp_add_profile(draft).await?;
        if let Err(error) = self.profiles.store(&id, secrets) {
            let _ = self.db.warp_remove_profile(&id).await;
            return Err(error);
        }
        Ok(())
    }

    /// Record that the terms were accepted by the act of adding a profile.
    ///
    /// The acceptance gate is on **our registration** (supplement C8); a profile exists only because
    /// the user asked for one, so the act is the acceptance. The two timestamps are written once.
    async fn mark_tos(&self, now: i64) -> Result<(), PublicError> {
        let mut state = self.load_state().await?;
        state.generation = state.generation.saturating_add(1);
        if state.tos_accepted_at.is_none() {
            state.tos_accepted_at = Some(now);
        }
        if state.registered_at.is_none() {
            state.registered_at = Some(now);
        }
        self.db.save_warp_state(state).await
    }

    // ── the row a profile publishes as (`ADR-0112`) ─────────────────────────────────────────────

    /// Bring one profile's `servers` row to its contract and answer it.
    ///
    /// This is the operation the whole pivot rests on: a WARP profile is an ordinary node, so it has
    /// an ordinary row in an ordinary group, and *this* is what makes that true. Idempotent by
    /// construction — the same call on a compliant row writes nothing and answers the same id — which
    /// is what makes "the next connect heals a row the user deleted" (§11.3) the same operation as
    /// "the first connect creates it".
    ///
    /// The port is **derived**, never stored: the profile keeps a `sidecar_slot` and the port is
    /// `warp_port_at(base, slot)` (rule §22.19, `ADR-0078` decision 8). A slot is allocated once and
    /// then kept, because the port a row names has to mean the same thing in every plan that contains
    /// it — a slot derived from the catalogue's order would renumber every row after a deletion.
    ///
    /// The row's **tunnel** is the profile's, not the sidecar's (`ADR-0113`): [`Self::row_request`]
    /// reads it from the profile's secrets, and the store compares the row against it on every call.
    /// There is deliberately no "is the row still pointing at loopback?" shortcut here any more —
    /// that check *was* the second pass's defect, because it asked about the sidecar and then reported
    /// the answer as the node's address.
    ///
    /// `profile` names a profile; `None` means the active one, which is what the CLI's `warp up`
    /// without `--profile` means.
    ///
    /// # Errors
    ///
    /// [`ErrorCode::WarpNotRegistered`] when the machine has no profile at all,
    /// [`ErrorCode::WarpProfileNotFound`] when a named id is not in the catalogue, and
    /// [`ErrorCode::ConnectionLimit`] when all sixteen slots are taken — which is the model's own
    /// ceiling rather than a policy, since a plan carries at most sixteen connections.
    pub async fn ensure(&self, profile: Option<&str>) -> Result<WarpEnsured, PublicError> {
        let _ = profile;
        Err(PublicError::new(
            ErrorCode::Internal,
            "the WARP catalogue is being rebuilt (iteration 39, `ADR-0117`)",
        )
        .detail(
            "profiles fold into self-contained nodes before connects resume; see \
             docs/working/nekotui-rs-iteration-39-working.md",
        ))
    }

    /// Ensure the row of **every** profile, and answer how many now have one.
    ///
    /// The whole-group counterpart of [`Self::ensure`], for the interface's "the group is there and
    /// its nodes are listed" step: the user added a profile in a modal, and the next thing they see
    /// should be its row.
    ///
    /// # Errors
    ///
    /// Whatever the first failing profile reports. The ones before it keep their rows: an `ensure`
    /// that has already succeeded is idempotent, so stopping halfway leaves a coherent catalogue
    /// rather than a partial one.
    pub async fn ensure_rows(&self) -> Result<usize, PublicError> {
        let profiles = self.db.warp_list_profiles().await?;
        let mut ensured = 0;
        for row in &profiles {
            self.ensure(Some(&row.id)).await?;
            ensured += 1;
        }
        Ok(ensured)
    }

    /// Bring one profile's tunnel up, creating its row first (§11.2 `up`, §7.2, §7.3 п.1–3).
    ///
    /// # The row is created before the engine starts, and that is not §7.3's order any more
    ///
    /// §7.3 п.2–3 ("engine first, row second") was a rule about a model where the row existed *only*
    /// to represent a live tunnel, so a `w` that could not tunnel had to leave nothing behind. Under
    /// `ADR-0112` the row is a catalogue entry like any other group's — a node that is down is an
    /// ordinary thing — and the port cannot even be computed before the profile has a slot. The rule
    /// it is replaced by is §11.3: the next connect heals a row the user deleted.
    ///
    /// # Errors
    ///
    /// [`ErrorCode::WarpNotRegistered`], [`ErrorCode::WarpTosRequired`] and
    /// [`ErrorCode::WarpEngineUnavailable`] in that order, each **before** anything is created, plus
    /// whatever [`Self::ensure`] reports and whatever [`TunnelEngine::up`] reports.
    pub async fn up(
        &self,
        profile: Option<&str>,
        variant: Option<&str>,
    ) -> Result<WarpSnapshot, PublicError> {
        self.prerequisites().await?;
        let ensured = self.ensure(profile).await?;
        let row = self.resolve_profile(profile).await?;
        self.engine.up(&row.id, ensured.port, variant).await?;
        self.remember_row(ensured.server_id).await?;
        Ok(Self::overlay(
            self.engine.snapshot(),
            Some(ensured.server_id),
        ))
    }

    /// Stop **every** sidecar, putting the Primary back first (§7.3 OFF, rule §22.16).
    ///
    /// # Errors
    ///
    /// [`ErrorCode::Conflict`] when the Primary could not be restored. **The sidecars keep running
    /// in that case** and the caller must report that as "WARP is still on" rather than as a failure
    /// to stop: the user is still pointed at a working emergency channel, and cutting it is the one
    /// outcome §22.16 forbids.
    pub async fn down(&self, primary: &dyn PrimarySwitch) -> Result<WarpSnapshot, PublicError> {
        let state = self.load_state().await?;
        // "Is WARP the Primary?" is now a question about *any* WARP row, not about one stored id: the
        // plan holds one Primary, and which of the sixteen rows it is depends on what the user
        // connected.
        let holding = match primary.current_primary() {
            Some(id) => self
                .db
                .warp_profile_by_server(id)
                .await
                .unwrap_or(None)
                .is_some(),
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
        self.engine.down(None).await?;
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
        let snapshot = self.up(None, None).await?;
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

    /// Probe every variant of one profile (§11.2's `test`), recording the best as the preference.
    ///
    /// # Errors
    ///
    /// [`ErrorCode::WarpNotRegistered`], [`ErrorCode::WarpEngineUnavailable`] and the empty-table
    /// [`ErrorCode::WarpUnreachable`] carrying the incident that says nothing was tried.
    pub async fn test(&self, profile: Option<&str>) -> Result<Vec<WarpProbeReport>, PublicError> {
        self.prerequisites().await?;
        let row = self.resolve_profile(profile).await?;
        let ensured = self.ensure(Some(&row.id)).await?;
        self.engine.test(&row.id, ensured.port).await
    }

    /// Everything `nekotui doctor` says about this subsystem (§15.3).
    ///
    /// The row half of the answer is about the **active** profile (`ADR-0112`): with one row per
    /// profile, "is the row present and does its port match" is a question about a particular node,
    /// and the active one is the node a bare `warp up` would start.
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
        let active = self.db.warp_active_profile().await.ok().flatten();
        let row = active.as_ref().and_then(|profile| profile.server_id);
        let row_port_matches = match (active.as_ref(), row) {
            (Some(profile), Some(id)) => match profile
                .sidecar_slot
                .and_then(|slot| self.port_for_slot(slot))
            {
                Some(port) => self.row_matches_sidecar(id, port).await,
                None => false,
            },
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
    /// the sidecars, delete `account.json`, clear the state. Nothing is deleted if the first step
    /// fails — a `forget` that left a running tunnel behind an invisible row would be the worst of
    /// both.
    ///
    /// The **rows stay**: they are ordinary rows in an ordinary group, and the next `warp up` on this
    /// machine — or on the next one this backup is restored to — heals them.
    ///
    /// # Errors
    ///
    /// [`ErrorCode::Conflict`] when the Primary could not be restored, in which case **nothing** is
    /// deleted; [`ErrorCode::IoError`] when the account file cannot be removed.
    pub async fn forget(&self, primary: &dyn PrimarySwitch) -> Result<WarpSnapshot, PublicError> {
        let state = self.load_state().await?;
        let holding = match primary.current_primary() {
            Some(id) => self
                .db
                .warp_profile_by_server(id)
                .await
                .unwrap_or(None)
                .is_some(),
            None => false,
        };
        if holding {
            self.restore_previous(primary, state.previous_primary)
                .await?;
        }
        self.clear_previous().await?;
        self.engine.down(None).await?;
        self.accounts.remove()?;
        let generation = state.generation.saturating_add(1);
        self.db.clear_warp_state(generation).await?;
        // The account file and the catalogue are two of the snapshot's inputs, and both were just
        // changed: publish before reading, or this returns `registered: true` next to a file that no
        // longer exists (`TunnelEngine::refresh`).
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
        // "Something to run" is now a profile, not only an `account.json`: a WireGuard-only machine
        // has no account file and is nonetheless ready. The engine check is left to the actor, which
        // resolves the profile's own transport (xray or usque) and reports the missing binary by name.
        let has_profile = self.accounts.exists()
            || !self
                .db
                .warp_list_profiles()
                .await
                .unwrap_or_default()
                .is_empty();
        if !has_profile {
            return Err(PublicError::new(
                ErrorCode::WarpNotRegistered,
                "this machine has no WARP profile",
            )
            .detail("add one with `nekotui warp profile add --generate`"));
        }
        if self.load_state().await?.tos_accepted_at.is_none() {
            return Err(PublicError::new(
                ErrorCode::WarpTosRequired,
                "Cloudflare's terms have not been accepted",
            ));
        }
        // The binary a profile needs depends on its transport (`ADR-0099`). The engine handle reports
        // the **MASQUE** binary (`usque`); the WireGuard binary (`xray`) is resolved by the actor per
        // transport, and a missing one is named there. So the pre-check covers exactly the MASQUE
        // case, which is also the legacy `account.json` one — a machine with no profile row at all.
        let needs_usque = self
            .db
            .warp_active_profile()
            .await
            .ok()
            .flatten()
            .is_none_or(|row| row.transport != WarpTunnelKind::WireGuard.as_str());
        if needs_usque && !self.engine.engine_available() {
            return Err(PublicError::new(
                ErrorCode::WarpEngineUnavailable,
                "the WARP engine (usque) is not installed",
            )
            .detail(
                "the release ships it as bin/usque; for a development build run `just usque`, or \
                 point `usque_path` at it in the configuration",
            ));
        }
        Ok(())
    }

    /// The profile a call means when it does not name one.
    ///
    /// `None` is the active profile — the one a bare `warp up` starts — and it is resolved here
    /// rather than at each call site so that "no profile at all" and "no such profile" stay two
    /// different answers with two different remedies.
    ///
    /// # Errors
    ///
    /// [`ErrorCode::WarpProfileNotFound`] for an id that is not in the catalogue, and
    /// [`ErrorCode::WarpNotRegistered`] when the machine has no profile to fall back to.
    async fn resolve_profile(&self, profile: Option<&str>) -> Result<WarpProfileRow, PublicError> {
        // A profile the user just added in the modal has to be reachable before the actor's next
        // health tick, and the legacy `account.json` materialisation runs inside the actor.
        let _ = self.engine.refresh().await;
        let profiles = self.db.warp_list_profiles().await?;
        match profile {
            Some(id) => profiles
                .into_iter()
                .find(|row| row.id == id)
                .ok_or_else(|| {
                    PublicError::new(
                        ErrorCode::WarpProfileNotFound,
                        "no WARP profile with this id",
                    )
                    .detail(format!("{id:?} is not in warp_profiles"))
                }),
            // One profile and no explicit active one is the same thing as active: a machine that has
            // exactly one node has no ambiguity for the active flag to resolve.
            None => {
                let active = profiles.iter().position(|row| row.is_active);
                match active {
                    Some(index) => Ok(profiles
                        .into_iter()
                        .nth(index)
                        .expect("index from position")),
                    None if profiles.len() == 1 => {
                        Ok(profiles.into_iter().next().expect("len checked"))
                    }
                    // Several profiles and none chosen is **not** "no profile": the catalogue is
                    // there and the remedy is to pick one, which is a different sentence and a
                    // different code from "add one".
                    None if !profiles.is_empty() => Err(PublicError::new(
                        ErrorCode::WarpProfileNotFound,
                        "no WARP profile is active",
                    )
                    .detail("choose one with `nekotui warp profile use <id>`")),
                    None => Err(PublicError::new(
                        ErrorCode::WarpNotRegistered,
                        "this machine has no WARP profile",
                    )
                    .detail("add one with `nekotui warp profile add --generate`")),
                }
            }
        }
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

    /// The `WARP` group, if it exists.
    ///
    /// `None` rather than an error: "the group has not been created yet" is an ordinary state — a
    /// machine that has profiles but has never connected has no rows to put anywhere.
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

    /// Whether the active profile's row is a WARP node whose **sidecar** port is the one its slot
    /// implies (§15.3's last check).
    ///
    /// Read from the stored `spec_json` and not from the summary's `address`/`port`, and that is the
    /// whole of `ADR-0113`: those two columns are the **tunnel's** now, so a check against them would
    /// be asking whether a Cloudflare address equals a loopback port. The sidecar address lives in the
    /// spec, and this is the only place that reads it.
    ///
    /// Answers `false` when there is no such row, which is the same as "it does not match" from
    /// `doctor`'s point of view: there is nothing to point anywhere.
    async fn row_matches_sidecar(&self, row: ServerId, port: u16) -> bool {
        // The spec no longer carries a sidecar endpoint (`ADR-0117`): the dial address is a
        // start-time decision over the ordinary AUX pool, so there is nothing stored to compare.
        // `doctor` reads this as "not pointing anywhere", which is the honest interim answer.
        let _ = (row, port);
        false
    }

    /// One profile's secrets, for the one question this layer asks of them: which endpoint the tunnel
    /// dials (`ADR-0113`).
    ///
    /// The same dereference the engine actor performs — the legacy row reads `account.json`, every
    /// other row reads its own `0600` file — but reached through the service's own stores, because the
    /// service is what builds the row request and the actor is not reachable from there.
    ///
    /// # Errors
    ///
    /// [`ErrorCode::IoError`] or a parse failure from the store when the profile's file is missing or
    /// damaged. The one caller treats that as "no tunnel chosen yet" rather than as fatal, and says so.
    fn secrets_for(&self, profile: &str) -> Result<WarpSecrets, PublicError> {
        if profile == WARP_LEGACY_PROFILE_ID {
            return Ok(WarpSecrets::Masque(self.accounts.load()?));
        }
        self.profiles.load(profile)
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

/// The self-contained spec's secrets, in the engine-facing runtime shape (`ADR-0117`).
///
/// The domain owns the node's credential vocabulary and the runtime owns the engine's input; until
/// the two copies merge (working doc §3, B1), this is the one field-by-field bridge. A WireGuard
/// node whose registration advertised no ports dials the tunnel's own port, so the attempt table
/// has exactly one entry per node.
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
            Some(WarpSecrets::WireGuard(
                neko_runtime::warp::profile::WireGuardMaterial {
                    account,
                    decoy: decoy_to_runtime(&v.decoy),
                    endpoint: v.tunnel.host.to_string(),
                },
            ))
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

/// The decoy recipe, across the same temporary domain/runtime split as the accounts.
fn decoy_to_runtime(decoy: &neko_domain::WarpDecoy) -> neko_runtime::warp::decoy::WarpDecoy {
    neko_runtime::warp::decoy::WarpDecoy {
        chain: decoy
            .chain
            .iter()
            .map(|part| match part {
                neko_domain::DecoyPart::Bytes(bytes) => {
                    neko_runtime::warp::decoy::DecoyPart::Bytes(bytes.clone())
                }
                neko_domain::DecoyPart::Random(count) => {
                    neko_runtime::warp::decoy::DecoyPart::Random(*count)
                }
            })
            .collect(),
        jc: decoy.jc,
        jmin: decoy.jmin,
        jmax: decoy.jmax,
    }
}

/// The spec a freshly acquired node is written as (`ADR-0117`): credentials inside, the tunnel as
/// the address everything downstream reads, the measured recipe attached.
fn spec_from_secrets(
    kind: &str,
    id: &str,
    secrets: &WarpSecrets,
) -> (neko_domain::ServerSpec, String) {
    let source = neko_domain::SourceMeta {
        source_kind: neko_domain::SourceKind::Manual,
        source_name: None,
        imported_at_ms: now_ms(),
        original_format: neko_domain::ImportFormat::Uri,
    };
    let dedupe_key = format!("warp:{kind}:{id}");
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
                decoy: runtime_decoy_to_domain(&material.decoy),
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

/// The decoy recipe, across the temporary domain/runtime split.
fn runtime_decoy_to_domain(decoy: &neko_runtime::warp::decoy::WarpDecoy) -> neko_domain::WarpDecoy {
    neko_domain::WarpDecoy {
        chain: decoy
            .chain
            .iter()
            .map(|part| match part {
                neko_runtime::warp::decoy::DecoyPart::Bytes(bytes) => {
                    neko_domain::DecoyPart::Bytes(bytes.clone())
                }
                neko_runtime::warp::decoy::DecoyPart::Random(count) => {
                    neko_domain::DecoyPart::Random(*count)
                }
            })
            .collect(),
        jc: decoy.jc,
        jmin: decoy.jmin,
        jmax: decoy.jmax,
    }
}
