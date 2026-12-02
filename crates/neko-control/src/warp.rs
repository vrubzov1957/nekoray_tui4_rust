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
//!   (`Wg`/`Masque`), and writes it as one row. The credentials ride inside `spec_json` exactly as
//!   `VlessSpec.uuid` does, so `ConfigBackupV1` carries a working WARP node for free.
//! * **[`WarpEngineHandle`]** — the actor that starts and stops the local sidecar a `WGx`/`MASQUEx` node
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

mod app;

use futures_util::future::join_all;
use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;

use crate::app::{jitter, member_hop, pin_candidate, require_warp_tos, sidecar_keep_set};
use neko_domain::{
    CatalogReason, ChainHop, ChainRoute, DesiredRuntime, Endpoint, ErrorCode, Event, GroupId,
    PublicError, RuntimeConnection, RuntimeSnapshot, ServerId, ServerSpec, WarpDecoy,
    WarpTunnelKind,
};
use neko_platform::{AppConfig, AppPaths};
use neko_runtime::XrayResolver;
use neko_runtime::api_transport::{Manipulation, TransportSettings};
use neko_runtime::sidecar::process::{RunningSidecar, SidecarRuntimePaths, sweep_all};
use neko_runtime::sidecar::{SidecarJob, SidecarResolver, render as render_sidecar};
use neko_runtime::warp::account::AccountStore;
use neko_runtime::warp::profile::{
    WarpSecrets, WireGuardMaterial, attempts_for, without_quic_over_hop,
};
use neko_runtime::warp::profile_store::ProfileStore;
use neko_runtime::warp::sni::{SniInputs, SniSource, auto_candidates, resolve as resolve_sni};
use neko_runtime::warp::spec::render_for;
use neko_runtime::warp::{RegisterOptions, WgRegistration, probe, register, register_wg};
use neko_store::DbHandle;
use serde::{Deserialize, Serialize};
use tokio::sync::{mpsc, oneshot};
use tokio_util::sync::CancellationToken;

/// Handbook §12.2: `mpsc::channel(8)` for the **interactive** lane. A full queue is `RuntimeBusy`,
/// which is the whole of the "a second fast `Enter` does not queue up" rule.
const COMMAND_QUEUE: usize = 8;

/// The bulk lane's queue: the starts and stops a sweep asks for.
///
/// Deeper than the interactive queue on purpose. A sweep hands the actor up to `32` `UpSpec`s in one
/// millisecond, and a queue of eight turned that into per-row `RuntimeBusy` refusals. The global test
/// budget (`ADR-0262`) now keeps the live count at sixteen, but a sweep may still have a batch queued
/// while the actor is finishing a start, so the lane is sized for a whole batch plus its release.
const BULK_QUEUE: usize = 64;

/// How long a **set-wide** command waits for room in its queue before giving up.
///
/// Long enough for a full latency sweep to drain behind one 40-second start budget, short enough
/// that a wedged actor is still reported rather than hung on. Only [`WarpEngineHandle::send_waiting`]
/// uses it; the interactive `try_send` path never waits.
const COMMAND_WAIT: std::time::Duration = std::time::Duration::from_secs(180);

/// How long an **interactive** command waits for room behind a sweep.
///
/// The actor serves the interactive lane first (`biased` select), so this is only reached when a
/// user command has arrived while another user command is running. Fifteen seconds is more than a
/// WARP start's own budget for one variant and short enough that a wedged actor is reported instead
/// of leaving the switch spinning.
const USER_COMMAND_WAIT: std::time::Duration = std::time::Duration::from_secs(15);

/// Handbook §7.2: the whole budget for trying variants, across every one of them.
const UP_BUDGET: std::time::Duration = std::time::Duration::from_secs(40);

/// How many ports one sidecar start may try before the node is reported failed.
///
/// A port is chosen with `bind(0)` and released before the engine can bind it; a latency sweep runs
/// 32 measurements that reserve their own loopback ports at the same moment, so losing that race is
/// `PortBusy` — a fact about this machine, not about the node. Each retry costs a fresh ephemeral
/// port and a re-render, which is microseconds, and three attempts make the race unobservable
/// without hiding a real one: nothing on a normal machine holds three ephemeral ports at once.
const SIDECAR_PORT_ATTEMPTS: usize = 3;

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
/// A struct rather than a parameter list, because the actor is spawned once and the caller should
/// not have to remember which of them may be absent: `release_mode` belongs to the binary, not to
/// the caller.
pub struct WarpEngineContext {
    pub paths: AppPaths,
    /// How `xray` is found — the engine WARP's transports and Xray-required nodes run on
    /// (`ADR-0203`, `ADR-0210`).
    pub xray: XrayResolver,
    pub cfg: AppConfig,
}

impl WarpEngineContext {
    /// The resolver for **every** sidecar engine, not only `xray` (`ADR-0209`).
    ///
    /// Derived from [`Self::xray`] because the two share the installation root and the release flag,
    /// and because every test that builds this context already names that field. The engines it can
    /// answer for are the domain's list, so a new one is a resolver arm and nothing here.
    fn sidecar_resolver(&self) -> SidecarResolver {
        SidecarResolver {
            install_root: self.xray.install_root.clone(),
            release_mode: self.xray.release_mode,
        }
    }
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
/// A live sidecar, as the supervisor needs to see it: its node id, the loopback port it listens on,
/// whether the liveness question must demand Cloudflare's `warp=on|plus` answer (`ADR-0154`), and
/// the session facts the interface shows (`ADR-0219`).
///
/// A named struct rather than a bare tuple, because the same fields are spelled in the actor's
/// reply, in the handle's future and in the supervisor's destructuring — and a tuple written out
/// three times is a tuple three places have to agree about. `requires_warp_probe` is on the record
/// rather than re-derived by the caller for the same reason: the question that **admitted** this
/// sidecar and the question that later **judges** it have to be one question.
#[derive(Debug, Clone)]
pub struct LiveSidecar {
    pub key: String,
    pub port: u16,
    pub requires_warp_probe: bool,
    /// Whether the supervisor should read the edge even when liveness is the generic probe
    /// (`ADR-0224`).
    pub observe_colo: bool,
    /// The attempt that admitted this sidecar — `wg:<address>:<port>`, `h2` or `h3`.
    pub via: String,
    /// `colo=` from the admission trace, when Cloudflare answered one.
    pub colo: Option<String>,
}

pub type LiveSidecarPorts = Vec<LiveSidecar>;

/// Every `WireGuard` endpoint the given live sidecars are dialling — what a TUN must not capture.
///
/// The one place that turns the actor's records into route exclusions, so a caller cannot forget to
/// skip the MASQUE entries: those return `None` from [`LiveSidecar::wireguard_endpoint`], and adding
/// them would exclude an address the account does not own as a `WireGuard` far side.
#[must_use]
pub fn wireguard_endpoints(sidecars: &[LiveSidecar]) -> Vec<Endpoint> {
    sidecars
        .iter()
        .filter_map(LiveSidecar::wireguard_endpoint)
        .collect()
}

impl LiveSidecar {
    /// The `WireGuard` endpoint this live sidecar **actually dials**, when it is a WARP one.
    ///
    /// The record's `via` is the attempt that admitted the sidecar (`wg:<address>:<port>`, `h2` or
    /// `h3`). For a `WireGuard` attempt it is therefore the one address whose UDP transport the TUN
    /// must keep out of its route: the stored `WgWarpSpec.tunnel` is the deterministic address a
    /// sweep *tries first*, not necessarily the anycast endpoint the winning attempt drew
    /// (`ADR-0108`). `ADR-0120` measured that one capture kills the tunnel, so the exclusion has to
    /// name the live attempt and not only the stored one.
    ///
    /// `None` for MASQUE (`h2`/`h3`, whose dial is the account's deterministic endpoint and is
    /// already covered by [`ServerSpec::tun_bypass_endpoints`]) and for anything that is not a WARP
    /// sidecar at all.
    #[must_use]
    pub fn wireguard_endpoint(&self) -> Option<Endpoint> {
        let rest = self.via.strip_prefix("wg:")?;
        let (host, port) = rest.rsplit_once(':')?;
        let port = port.parse::<u16>().ok()?;
        host.parse::<std::net::IpAddr>().ok()?;
        Some(Endpoint {
            host: host.to_owned(),
            port,
        })
    }
}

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
        job: SidecarJob,
        /// The chain hop the sidecar must carry, when a chain is applied (`CD-04`). `None` is the
        /// ordinary mode, and the sidecar's config is then byte-for-byte what it is without chain
        /// mode (`R3`).
        hop: Option<ChainHop>,
        /// The node's own TLS server name, when it has one (`ADR-0203`). The first level of the
        /// priority the actor resolves; `None` leaves the choice to the environment, the
        /// configuration and the default.
        profile_sni: Option<String>,
        /// The sweep that asked for this start (`ADR-0263`).
        ///
        /// A bulk start can sit in the queue for seconds while another engine starts. If the sweep
        /// ends first, the actor must not spend a 40-second WARP budget on a sidecar nobody will
        /// measure — and with sixteen of them queued that tail is what kept a cancelled sweep's
        /// engines and the user's next connect waiting. An interactive start gets a fresh token.
        cancellation: CancellationToken,
        reply: oneshot::Sender<Result<u16, PublicError>>,
    },
    /// Stop every sidecar whose key is not in `keep`.
    Retain {
        keep: Vec<String>,
        reply: oneshot::Sender<Result<(), PublicError>>,
    },
    /// Stop exactly these sidecars, and nothing else (iteration 52, `ADR-0144`).
    ///
    /// The counterpart of `Retain`, and it exists because "keep" and "stop" are not the same
    /// statement: `Retain` kills everything unnamed, which is right for a sweep that knows the whole
    /// plan and wrong for a supervisor that has found **one** sidecar alive with a dead tunnel. It
    /// names what to stop, so a sidecar belonging to a test in flight, or to a node the caller has
    /// not been told about, cannot be caught in the blast radius of a heal.
    Stop {
        keys: Vec<String>,
        reply: oneshot::Sender<Result<(), PublicError>>,
    },
    /// Which of `keys` have a sidecar that has exited (ADR-0134).
    Exited {
        keys: Vec<String>,
        reply: oneshot::Sender<Result<Vec<String>, PublicError>>,
    },
    /// The loopback ports of the sidecars among `keys` that are **still running**.
    ///
    /// `Exited` answers "is the process gone"; this answers "where does the living one listen", and
    /// the two questions are different: a sidecar whose process is alive but whose tunnel has stopped
    /// carrying traffic is invisible to `try_wait`, and that is exactly the state a suspended machine
    /// leaves behind (iteration 52, `ADR-0144`). The port is needed to ask the tunnel itself.
    LivePorts {
        keys: Vec<String>,
        reply: oneshot::Sender<Result<LiveSidecarPorts, PublicError>>,
    },
    /// Record a colo the supervisor has just observed on these live sidecars (`ADR-0224`).
    ///
    /// The 20 s probe already fetched the trace; without this command the record kept the admission
    /// code forever, and `sync_live_sidecars` re-published that stale value. A key with no live
    /// record is ignored: a sidecar that stopped between the probe and this command is not a session
    /// to annotate.
    SetColos {
        entries: Vec<(String, String)>,
        reply: oneshot::Sender<Result<(), PublicError>>,
    },
}

/// Which queue a command belongs to.
///
/// The split exists because a user's `Enter` and a sweep's sixteenth sidecar are not the same kind of
/// work: the first has somebody waiting on the keystroke, the second is batch. One queue made the
/// first wait behind the whole batch, which is the "switching froze while testing" report this
/// iteration fixes (`ADR-0264`). The actor polls the interactive lane first.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SidecarLane {
    /// A user action: connect, switch Primary/AUX, a chain apply.
    Interactive,
    /// A measurement or background reconciliation.
    Bulk,
}

/// The handle the rest of the product holds: two command channels into the actor.
#[derive(Clone)]
pub struct WarpEngineHandle {
    interactive: mpsc::Sender<Command>,
    bulk: mpsc::Sender<Command>,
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
    /// The actor is built **inside** the task, not before it, and that placement is the fix for the
    /// other half of the reported freeze. [`Actor::new`] reconciles: for every sidecar directory it
    /// reads a pid, and for each recorded process that is still alive with a matching identity it
    /// asks it to stop and then waits out `STOP_GRACE` — a **blocking** two-second sleep, because the
    /// escalation it implements is synchronous. That is up to two seconds per orphan, and it used to
    /// run on the caller's thread: `AppService::new` is awaited before the interface exists, so the
    /// whole product waited for a sweep nobody had asked for.
    ///
    /// Nothing is racy about the move. The task takes no command until the actor exists, so a command
    /// sent into the channel meanwhile is buffered and answered afterwards — which preserves exactly
    /// what the old placement was protecting ("the sweep happens once and no caller races it") and
    /// changes only the thread it happens on.
    #[must_use]
    pub fn spawn(ctx: WarpEngineContext) -> Self {
        let (interactive, mut interactive_rx) = mpsc::channel(COMMAND_QUEUE);
        let (bulk, mut bulk_rx) = mpsc::channel(BULK_QUEUE);
        let shared = Arc::new(ctx);
        let actor_ctx = Arc::clone(&shared);
        tokio::spawn(async move {
            let mut actor = Actor::new(actor_ctx);
            let mut interactive_open = true;
            loop {
                // `biased` is the contract: a user's command is taken before another batch start or
                // stop, even when both queues have work. Without it `select!` would pick randomly and
                // a switch could still wait behind half a sweep.
                let command = tokio::select! {
                    biased;
                    maybe = interactive_rx.recv(), if interactive_open => {
                        if let Some(command) = maybe {
                            Some(command)
                        } else {
                            interactive_open = false;
                            continue;
                        }
                    },
                    maybe = bulk_rx.recv() => maybe,
                };
                let Some(command) = command else {
                    break;
                };
                match command {
                    Command::UpSpec {
                        key,
                        job,
                        hop,
                        profile_sni,
                        cancellation,
                        reply,
                    } => {
                        let result = if cancellation.is_cancelled() {
                            Err(PublicError::new(
                                ErrorCode::Cancelled,
                                "sidecar start cancelled before it began",
                            ))
                        } else {
                            actor
                                .up_spec(
                                    &key,
                                    job,
                                    hop.as_ref(),
                                    profile_sni.as_deref(),
                                    cancellation,
                                )
                                .await
                        };
                        let _ = reply.send(result);
                    }
                    Command::Retain { keep, reply } => {
                        let result = actor.retain(&keep).await;
                        let _ = reply.send(result);
                    }
                    Command::Stop { keys, reply } => {
                        let result = actor.stop_keys(&keys).await;
                        let _ = reply.send(result);
                    }
                    Command::Exited { keys, reply } => {
                        let result = actor.exited(&keys);
                        let _ = reply.send(Ok(result));
                    }
                    Command::LivePorts { keys, reply } => {
                        let result: LiveSidecarPorts = actor.live_ports(&keys);
                        let _ = reply.send(Ok(result));
                    }
                    Command::SetColos { entries, reply } => {
                        for (key, colo) in entries {
                            if let Some(live) = actor.running.get_mut(&key) {
                                live.colo = Some(colo);
                            }
                        }
                        let _ = reply.send(Ok(()));
                    }
                }
            }
            // §12.3: the config outlives nothing. `RunningSidecar`'s `Drop` cannot kill a child — it is
            // not async — so the actor's own end is where the child is actually stopped.
            actor.shutdown().await;
        });
        Self {
            interactive,
            bulk,
            ctx: shared,
        }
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
    /// [`ErrorCode::WarpUnreachable`] for a Cloudflare WARP node or
    /// [`ErrorCode::SidecarUnreachable`] for an ordinary WireGuard one when every variant was tried
    /// and none tunnelled.
    pub fn up_spec<'a>(
        &'a self,
        key: &'a str,
        job: SidecarJob,
        hop: Option<ChainHop>,
        profile_sni: Option<String>,
    ) -> BoxFuture<'a, Result<u16, PublicError>> {
        self.up_spec_lane(
            key,
            job,
            hop,
            profile_sni,
            SidecarLane::Interactive,
            CancellationToken::new(),
        )
    }

    /// The measurement lane's start. The same request, behind the batch queue.
    ///
    /// A sweep asks for one sidecar per row; a user's `Enter` must not wait for that batch
    /// (`ADR-0264`). The sidecar itself is identical, so the lane is the only difference.
    pub fn up_spec_bulk<'a>(
        &'a self,
        key: &'a str,
        job: SidecarJob,
        hop: Option<ChainHop>,
        profile_sni: Option<String>,
        cancellation: CancellationToken,
    ) -> BoxFuture<'a, Result<u16, PublicError>> {
        self.up_spec_lane(key, job, hop, profile_sni, SidecarLane::Bulk, cancellation)
    }

    fn up_spec_lane<'a>(
        &'a self,
        key: &'a str,
        job: SidecarJob,
        hop: Option<ChainHop>,
        profile_sni: Option<String>,
        lane: SidecarLane,
        cancellation: CancellationToken,
    ) -> BoxFuture<'a, Result<u16, PublicError>> {
        Box::pin(async move {
            let (reply, answer) = oneshot::channel();
            self.send_waiting(
                Command::UpSpec {
                    key: key.to_owned(),
                    job,
                    hop,
                    profile_sni,
                    cancellation,
                    reply,
                },
                lane,
            )
            .await?;
            answer.await.map_err(|_| actor_gone())?
        })
    }

    /// The node ids, among `keys`, whose sidecar has exited (ADR-0134).
    ///
    /// Answered from the actor's own table. A busy actor answers `RuntimeBusy`, which the caller
    /// reads as "not known yet" rather than as a dead sidecar.
    pub fn exited<'a>(
        &'a self,
        keys: Vec<String>,
    ) -> BoxFuture<'a, Result<Vec<String>, PublicError>> {
        Box::pin(async move {
            let (reply, answer) = oneshot::channel();
            self.send(Command::Exited { keys, reply }, SidecarLane::Bulk)?;
            answer.await.map_err(|_| actor_gone())?
        })
    }

    /// The loopback ports of the sidecars among `keys` that are still running (iteration 52).
    ///
    /// The liveness half of the supervisor: a process that is alive can still be a tunnel that has
    /// stopped carrying traffic, and the port is what lets the caller ask the tunnel itself rather
    /// than the operating system. The third field says whether that question must require
    /// Cloudflare's `warp=on|plus` answer; a plain `WireGuard` link is asked only whether traffic
    /// passes (`ADR-0154`).
    pub fn live_ports(
        &self,
        keys: Vec<String>,
    ) -> BoxFuture<'_, Result<LiveSidecarPorts, PublicError>> {
        Box::pin(async move {
            let (reply, answer) = oneshot::channel();
            self.send(Command::LivePorts { keys, reply }, SidecarLane::Bulk)?;
            answer.await.map_err(|_| actor_gone())?
        })
    }

    /// Record the colo the supervisor's trace just observed on the live sidecars (`ADR-0224`).
    ///
    /// One batch rather than one command per node: a plan can carry several WARP rows, and the
    /// command queue is deliberately small. The batch is sent with [`Self::send_waiting`] because
    /// dropping an observed code would let the next republish revert the row to its admission value.
    /// Entries for keys that are no longer live are ignored by the actor.
    pub fn set_colos(
        &self,
        entries: Vec<(String, String)>,
    ) -> BoxFuture<'_, Result<(), PublicError>> {
        Box::pin(async move {
            let (reply, answer) = oneshot::channel();
            self.send_waiting(Command::SetColos { entries, reply }, SidecarLane::Bulk)
                .await?;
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
            self.send_waiting(Command::Retain { keep, reply }, SidecarLane::Bulk)
                .await?;
            answer.await.map_err(|_| actor_gone())?
        })
    }

    /// Stop exactly `keys`, and nothing else (iteration 52, `ADR-0144`).
    ///
    /// The heal path's half of the liveness fix, and the reason it is not `retain` with a computed
    /// keep-list: a silent sidecar is found **one at a time**, by a probe, and the caller has no
    /// business deciding what else should live. Stopping it is what makes the restart a restart —
    /// [`Self::up_spec`] reuses a live process whose spec still matches, so a sidecar that is alive
    /// with a dead tunnel would otherwise be handed straight back to the apply, unchanged, and would
    /// stay silent for the life of the application.
    ///
    /// A key with nothing running is not a failure: stopping an idle sidecar is the state the caller
    /// asked for.
    pub fn stop_keys(&self, keys: Vec<String>) -> BoxFuture<'_, Result<(), PublicError>> {
        Box::pin(async move {
            let (reply, answer) = oneshot::channel();
            self.send_waiting(Command::Stop { keys, reply }, SidecarLane::Bulk)
                .await?;
            answer.await.map_err(|_| actor_gone())?
        })
    }

    fn lane(&self, lane: SidecarLane) -> &mpsc::Sender<Command> {
        match lane {
            SidecarLane::Interactive => &self.interactive,
            SidecarLane::Bulk => &self.bulk,
        }
    }

    fn send(&self, command: Command, lane: SidecarLane) -> Result<(), PublicError> {
        // `try_send`, not `send`: a full queue means the previous command is still running, and the
        // honest answer to a second `Enter` in that state is `RuntimeBusy` (§12.2) rather than a wait
        // that would put it behind the first one's whole 40-second budget.
        self.lane(lane)
            .try_send(command)
            .map_err(|error| match error {
                mpsc::error::TrySendError::Full(_) => PublicError::new(
                    ErrorCode::RuntimeBusy,
                    "the WARP sidecar engine is already working on a command",
                )
                .detail("wait for the current operation to finish and try again"),
                mpsc::error::TrySendError::Closed(_) => actor_gone(),
            })
    }

    /// Queue a command that **must not be dropped** because the queue happened to be full.
    ///
    /// The `try_send` above is right for a second `Enter`: the interface has one thing to say and
    /// should not stack it behind a 40-second start. It is wrong for the callers that speak for a
    /// **set**, which is why this second door exists:
    ///
    /// * a latency sweep asks for one sidecar per row at once (`buffer_unordered(32)`), so a
    ///   fourteen-node group issues fourteen `UpSpec`s in the same millisecond. With the queue at
    ///   eight, the surplus was refused with `RuntimeBusy` — a row that never started a process and
    ///   was painted `error`, which is a verdict about the queue, not about the node;
    /// * the sweep's closing `Retain` arrives while the last starts are still finishing, and a
    ///   refused `Retain` leaves sidecars alive for the life of the application.
    ///
    /// Waiting for a permit turns that contention into a queue, which is what it is, instead of into
    /// per-row failures. The wait is bounded: a wedged actor answers `RuntimeBusy` after
    /// [`COMMAND_WAIT`] rather than hanging the caller forever.
    async fn send_waiting(&self, command: Command, lane: SidecarLane) -> Result<(), PublicError> {
        // The two lanes have different patience because they have different callers: a sweep may
        // legitimately queue a batch behind a 40-second start, a keystroke may not.
        let wait = match lane {
            SidecarLane::Interactive => USER_COMMAND_WAIT,
            SidecarLane::Bulk => COMMAND_WAIT,
        };
        match tokio::time::timeout(wait, self.lane(lane).reserve()).await {
            Ok(Ok(permit)) => {
                permit.send(command);
                Ok(())
            }
            Ok(Err(_)) => Err(actor_gone()),
            Err(_) => Err(PublicError::new(
                ErrorCode::RuntimeBusy,
                "the WARP sidecar engine did not accept a command in time",
            )
            .detail("the engine is still working on earlier commands; try again once it is free")),
        }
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

/// One node's live sidecar.
///
/// The variant and the port travel with the process because both are per-node facts: the variant is
/// what the engine actually started (it may differ from the first one tried), and the port is what
/// the plan must dial. Neither can be re-derived — the port is OS-chosen and the variant is a
/// measurement — so they are recorded at the moment the probe admits the process.
struct Live {
    process: RunningSidecar,
    variant: String,
    port: u16,
    /// The digest of the spec the process was started from (P0.3). A changed spec restarts it.
    /// Since `CD-24` the digest also covers the chain hop, so a changed `epoch` restarts it too.
    spec: String,
    /// The chain `epoch` this sidecar was started for, when it carries a hop (`CD-09`). `None` is the
    /// ordinary, un-chained mode. Kept so the restart's **reason** can be named in diagnostics.
    epoch: Option<u64>,
    /// Whether this sidecar must answer Cloudflare's `warp=on|plus` question. A plain `WireGuard`
    /// link is only asked whether traffic still passes (`ADR-0154`).
    requires_warp_probe: bool,
    /// Whether this sidecar's edge should be read from the Cloudflare trace even when liveness is
    /// the generic question (`ADR-0224`). True for a WARP registration pinned to one port, false
    /// for a plain `wireguard://` link.
    observe_colo: bool,
    /// The attempt that admitted this sidecar, kept for the live overlay (`ADR-0219`).
    ///
    /// It is the answer to "through which endpoint is this session working", which the saved row
    /// cannot give: the start loop may have fallen back past the saved endpoint.
    via: String,
    /// `colo=` from the last trace Cloudflare answered for this sidecar. The admission probe writes
    /// it; the supervisor's 20 s probe replaces it through `SetColos` (`ADR-0224`).
    colo: Option<String>,
}

/// What [`Actor::new`] does about the WARP runtime directory before it takes its first command.
///
/// The sweep it guards is **destructive**: it kills a recorded process and removes the private key
/// beside it. Its own test for "is this ours?" is a `ProcessIdentity` match on a pid file, and a pid
/// file cannot tell an orphan from the sidecar of a *live sibling* — a daemon, or the TUI this one
/// was started beside. Whoever starts a sidecar writes that record, so the second process to start
/// matches the first one's record and kills a working tunnel. That is the reported "the first connect
/// after a restart leaves no internet even over SOCKS, and switching to another config fixes it":
/// the config that "fixes it" is simply one whose node the sweep did not recognise.
///
/// The owner record is the one fact that separates the two cases, so it is read first — and it is
/// read here, as a value, rather than inline, because "the sweep is skipped when somebody else owns
/// the installation" is the property worth asserting and a `match` buried in a constructor is not
/// something a test can reach.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum StartupReconcile {
    /// Nothing else holds this installation: reconcile the tree with what is running.
    Sweep,
    /// A live process holds it, so the sidecars under the root are **its** and are left alone.
    DeferToLiveOwner {
        /// Named so the log line can say who, which is the first thing a user would ask.
        pid: u32,
    },
    /// The ownership question was not answered — the platform refused to inspect the recorded pid.
    /// A caller about to kill something reads "not answered" as a reason not to.
    DeferUnanswered,
}

/// Ask whether this process may reconcile the WARP runtime directory.
fn startup_reconcile(paths: &AppPaths) -> StartupReconcile {
    match neko_platform::live_owner_excluding(paths, std::process::id()) {
        Ok(None) => StartupReconcile::Sweep,
        Ok(Some(owner)) => StartupReconcile::DeferToLiveOwner { pid: owner.pid },
        Err(_) => StartupReconcile::DeferUnanswered,
    }
}

/// The answer [`Actor::prepare_slot`] gives a start path.
///
/// Two states, not `Option<u16>`: "reuse the live process's port" and "start one on this port" are
/// both successes, and the difference is what the caller must do next.
enum SlotStart {
    /// A live process already carries this exact job at this port.
    Reuse(u16),
    /// Nothing may be reused; start the sidecar on this port.
    Start(u16),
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
    /// Resolved once at start-up, **per engine**: the version probe is a process spawn, and no
    /// connect may pay for one. An entry that is absent is re-resolved on demand, because a binary
    /// that appeared after start-up is a real state and refusing to look again would make an
    /// installation the user just completed require a restart.
    ///
    /// Cached because the probe is a `canonicalize` and a blocking `<engine> version` spawn:
    /// re-running it on *every* `up_spec` would put a process spawn on the keystroke and a blocking
    /// call on a worker thread that is supposed to be running the async runtime.
    ///
    /// A map rather than one field since iteration 78: `xray` and `sing-box-lx` are resolved by the
    /// same code, and each job asks for the one it names (`ADR-0209`).
    engines: std::collections::HashMap<
        neko_domain::SidecarEngineKind,
        neko_runtime::sidecar::resolver::SidecarInfo,
    >,
    /// The variant that last tunnelled, per node — `warp_state.last_ok_variant`, brought back as one
    /// in-memory map instead of the table iteration 39 deleted.
    ///
    /// **Why it is worth having again.** `attempts_for` tries the node's own registered address
    /// first, and that address is sometimes a bad draw; when it is, the probe burns its budget before
    /// the next variant is tried. That is the reported "sometimes five seconds". Remembering the one
    /// that worked puts it first, and a variant that has just tunnelled is the best predictor of the
    /// next connect. A node whose whole table fails has its entry cleared, so a tunnel that stopped
    /// working is retried from the top rather than from a stale preference.
    ///
    /// In-memory, not persisted: the symptom is within a session (switch away from a `WGx` node and
    /// back), the map is bounded by the number of nodes this process brought up, and a restart simply
    /// starts cold — the same place the product is today.
    last_ok: std::collections::HashMap<String, String>,
    /// The TLS server name that last tunnelled, per node (`ADR-0203`).
    ///
    /// The same mechanism as [`Self::last_ok`] and for the same reason: with `auto` configured, the
    /// candidate list is a guess and the name that worked is the best predictor. In-memory for the
    /// same reason too — the symptom is within a session.
    last_ok_sni: std::collections::HashMap<String, String>,
}

/// Whether a failed start lost its port to someone else and may try again on a fresh one.
///
/// Two shapes are the same fact. `PortBusy` is the reservation observing the loss directly. The
/// reservation is released before spawn, so a process that loses the race instead exits with the
/// engine's own `bind: address already in use` line. [`RunningSidecar::start`] reports that as
/// `ExternalProcessFailed`; the line may be in `detail` when the engine wrote it to stdout, but the
/// engine commonly writes it to stderr, which is streamed to the log panel rather than to the file
/// `tail` reads. The reliable shape is therefore "the child exited during startup", and a refused
/// config has the same shape — it is retried a bounded number of times and still ends as `error`
/// with its own detail, so the retry costs time and never hides the refusal.
///
/// Nothing else is retryable: a missing binary fails at spawn, and a bind the OS refuses for another
/// reason fails the same way on every port. Attempts remain bounded so a machine whose ephemeral
/// range is genuinely exhausted still reports the failure instead of looping.
fn is_retryable_port_collision(error: &PublicError, attempt: usize) -> bool {
    if attempt + 1 >= SIDECAR_PORT_ATTEMPTS {
        return false;
    }
    match error.code {
        ErrorCode::PortBusy => true,
        ErrorCode::ExternalProcessFailed => {
            error.message.contains("exited during startup")
                || error.detail.as_deref().is_some_and(|detail| {
                    let detail = detail.to_ascii_lowercase();
                    detail.contains("address already in use") || detail.contains("bind:")
                })
        }
        _ => false,
    }
}

impl Actor {
    fn new(ctx: Arc<WarpEngineContext>) -> Self {
        match startup_reconcile(&ctx.paths) {
            StartupReconcile::Sweep => {
                if let Err(error) = sweep_all(ctx.paths.warp_runtime_dir()) {
                    tracing::warn!(target: "warp", message = %error.message, "the WARP orphan sweep failed");
                }
            }
            StartupReconcile::DeferToLiveOwner { pid } => tracing::info!(
                target: "warp",
                owner_pid = pid,
                "another live runtime owns this installation; its WARP sidecars were left alone and \
                 no orphan sweep ran"
            ),
            // The question was not answered, so the destructive answer is not available either. The
            // sweep's whole purpose is to kill a process it can prove is ours, and "we could not ask"
            // is not that proof.
            StartupReconcile::DeferUnanswered => tracing::warn!(
                target: "warp",
                "the runtime owner could not be read; the WARP orphan sweep was skipped"
            ),
        }
        // Resolved here, not lazily on the first connect: the whole point of the cache is that no
        // connect pays for a process spawn, and a lazy first fill would move that cost onto exactly
        // the keystroke this exists to keep free. Every engine is probed, because one plan may carry
        // a WARP node and an AmneziaWG one at once; a binary that is not installed is simply absent
        // from the map and re-resolved on demand.
        let resolver = ctx.sidecar_resolver();
        let mut engines = std::collections::HashMap::new();
        for engine in neko_domain::SidecarEngineKind::ALL {
            if let Ok(Some(info)) = resolver.resolve_optional(*engine, &ctx.cfg) {
                engines.insert(*engine, info);
            }
        }
        Self {
            ctx,
            running: std::collections::HashMap::new(),
            engines,
            last_ok: std::collections::HashMap::new(),
            last_ok_sni: std::collections::HashMap::new(),
        }
    }

    /// The paths one node's sidecar owns while it runs.
    fn paths_for(&self, key: &str) -> SidecarRuntimePaths {
        SidecarRuntimePaths::sidecar(self.ctx.paths.warp_runtime_dir(), key)
    }

    /// The loopback address one node's sidecar is probed on.
    ///
    /// An associated function rather than a method, because the answer is a function of the port and
    /// nothing else — the actor owns no part of it, and a `&self` here would be a receiver that
    /// exists only to make the call read like the others.
    fn probe_address(port: u16) -> std::net::SocketAddr {
        std::net::SocketAddr::from(([127, 0, 0, 1], port))
    }

    /// The binary for `engine`, re-resolving once so a binary installed after start-up is found.
    ///
    /// The resolver owns the refusal, so the message names the binary and the setting that points at
    /// it — including the explicit "there is no fallback" sentence a missing `sing-box-lx` needs
    /// (`ADR-0209`).
    fn engine_for(
        &mut self,
        engine: neko_domain::SidecarEngineKind,
    ) -> Result<neko_runtime::sidecar::resolver::SidecarInfo, PublicError> {
        if !self.engines.contains_key(&engine) {
            let resolver = self.ctx.sidecar_resolver();
            if let Ok(Some(info)) = resolver.resolve_optional(engine, &self.ctx.cfg) {
                self.engines.insert(engine, info);
            }
        }
        if let Some(info) = self.engines.get(&engine) {
            return Ok(info.clone());
        }
        // Absent from the cache: ask the resolver for its refusal rather than composing a second
        // message here. A resolver that succeeds on this second look may have found a binary the
        // user installed a moment ago.
        let resolver = self.ctx.sidecar_resolver();
        match resolver.resolve_optional(engine, &self.ctx.cfg) {
            Ok(Some(info)) => {
                self.engines.insert(engine, info.clone());
                Ok(info)
            }
            Ok(None) => Err(resolver
                .resolve(engine, &self.ctx.cfg)
                .err()
                .unwrap_or_else(|| {
                    PublicError::new(
                        ErrorCode::SidecarEngineUnavailable,
                        format!("the {} engine is not installed", engine.binary_name()),
                    )
                })),
            Err(error) => Err(error),
        }
    }

    /// Bring one node's sidecar up, dispatching on what the node is (`ADR-0209`).
    ///
    /// `job` is the node, not a secret type: a WARP node tries variants and answers Cloudflare's
    /// probe, an `AmneziaWG` or Xray-required node has exactly one rendering and is asked whether
    /// traffic passes. Both share everything else — the per-key registry, the port, the digest, the
    /// chain hop and the sweep — which is the point of the shared [`SidecarJob`].
    async fn up_spec(
        &mut self,
        key: &str,
        job: SidecarJob,
        hop: Option<&ChainHop>,
        profile_sni: Option<&str>,
        cancellation: CancellationToken,
    ) -> Result<u16, PublicError> {
        match &job {
            SidecarJob::Warp(_) => {
                self.up_warp(key, &job, hop, profile_sni, cancellation)
                    .await
            }
            // A sidecar that is not WARP has no variant table and no SNI: one rendering, one probe.
            // `profile_sni` is ignored rather than refused — the caller does not know which kind it
            // is holding, and a name no renderer reads is not an error.
            _ => self.up_single(key, &job, hop, cancellation).await,
        }
    }

    /// What to do with the record a start found for this node, and where it may bind.
    ///
    /// Shared by both start paths so a reuse, a restart and a held-port decision are one decision:
    /// a WARP restart and an AWG restart differ in what they render, not in when they may keep a
    /// port (`ADR-0118`, `CD-10`).
    async fn prepare_slot(
        &mut self,
        key: &str,
        wanted: &str,
        hop: Option<&ChainHop>,
        what: &str,
    ) -> Result<SlotStart, PublicError> {
        /// What to do with the record the start found for this node.
        enum Disposition {
            /// Alive, and started from the spec in hand: the port is the answer.
            Reuse(u16),
            /// The process has already exited, so the record is dropped.
            Gone,
            /// Alive, but started from a different spec: the process must be stopped.
            Stop,
        }

        // The port the node is **holding**, if it is holding one, and the `epoch` its process was
        // started for. A restart tries the held port first (`CD-10`): the sidecar is stopped before
        // the new one binds, so the port it held is normally free, and the AUX plan that dials it
        // does not have to be rebuilt.
        let held = self.running.get(key).map(|live| live.port);
        let previous_epoch = self.running.get(key).and_then(|live| live.epoch);
        let disposition = match self.running.get_mut(key) {
            None => Disposition::Gone,
            Some(live) if !reusable(&live.spec, wanted) => {
                tracing::info!(target: "warp", node = %key, kind = what, "the sidecar's spec changed; it will be restarted");
                Disposition::Stop
            }
            Some(live) => match live.process.poll_exit() {
                Ok(None) => Disposition::Reuse(live.port),
                Ok(Some(how)) => {
                    tracing::warn!(target: "warp", node = %key, kind = what, message = %how, "the sidecar exited; it will be restarted");
                    Disposition::Gone
                }
                Err(error) => {
                    tracing::warn!(target: "warp", node = %key, kind = what, message = %error.message, "the sidecar cannot be polled; it will be restarted");
                    Disposition::Gone
                }
            },
        };
        match disposition {
            Disposition::Reuse(port) => return Ok(SlotStart::Reuse(port)),
            // Nothing is left to stop: the child is already reaped, and `stop()` on it would only
            // report the same exit through a second path.
            Disposition::Gone => {
                self.running.remove(key);
            }
            Disposition::Stop => self.stop_running(Some(key)).await?,
        }
        let port = match held {
            Some(port) if neko_runtime::ports::is_free(port) => port,
            _ => neko_runtime::sidecar::process::ephemeral_loopback_port()?,
        };
        // Handbook §9's event. Only a **restart** is reported: a first start (`held` is `None`) is
        // not a sidecar that was moved. The reason is `epoch` when the chain `epoch` moved and
        // `spec_hash` otherwise, which is the distinction a reader of the log needs.
        //
        // The name and the target come from `neko_domain`, where §9's six events are listed once
        // (`CHAIN_LOG_EVENTS`). Spelling them out here would work until the day one of the two is
        // renamed, which is the failure the constants exist to make impossible.
        if let (Some(hop), true) = (hop, held.is_some()) {
            let reason = if previous_epoch == Some(hop.epoch) {
                "spec_hash"
            } else {
                "epoch"
            };
            tracing::info!(
                target: neko_domain::CHAIN_LOG_TARGET,
                event = neko_domain::CHAIN_LOG_SIDECAR_RESTARTED,
                node = %key,
                epoch = hop.epoch,
                port,
                port_changed = held != Some(port),
                reason,
                "the chained sidecar was restarted"
            );
        }
        Ok(SlotStart::Start(port))
    }

    /// The WARP start: variant table, SNI candidates, Cloudflare's probe.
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
    /// given. The check on this path is one `try_wait`. The periodic check for a sidecar that the
    /// applied plan still uses is the application's supervisor (ADR-0134), which asks through
    /// [`WarpEngineHandle::exited`].
    ///
    /// A recorded process started from a **different** spec is stopped, not merely forgotten. The
    /// record is the only handle on that child, and [`RunningSidecar`]'s `Drop` deliberately does not
    /// kill it, so dropping the record would leave a live sidecar holding its port with no way to
    /// find it again (`ADR-0118`).
    async fn up_warp(
        &mut self,
        key: &str,
        job: &SidecarJob,
        hop: Option<&ChainHop>,
        profile_sni: Option<&str>,
        cancellation: CancellationToken,
    ) -> Result<u16, PublicError> {
        // The TLS server name is resolved **before** the digest, because a node started with another
        // name is another config: reusing the live process would keep presenting the old SNI and read
        // as "the new name does not pass this network" (`ADR-0203`).
        //
        // A WireGuard profile has no TLS layer at all — Cloudflare WARP included — so it never
        // consults the SNI list. That is not an optimisation: an invalid `warp_masque_sni` is a
        // configuration defect for MASQUE, and a plain WireGuard node must not fail to start because
        // of a setting its renderer will never read.
        let secrets = match job {
            SidecarJob::Warp(secrets) => secrets,
            _ => {
                return Err(PublicError::new(
                    ErrorCode::Internal,
                    "a non-WARP job reached the WARP start",
                ));
            }
        };
        let snis = match &**secrets {
            neko_runtime::warp::WarpSecrets::WireGuard(_) => vec![String::new()],
            neko_runtime::warp::WarpSecrets::Masque(_) => self.snis_for(key, profile_sni)?,
        };
        let wanted = spec_digest(job, hop, &snis.join(","));
        let kind = if secrets.is_cloudflare() {
            "warp"
        } else {
            "wireguard"
        };
        let port = match self.prepare_slot(key, &wanted, hop, kind).await? {
            SlotStart::Reuse(port) => return Ok(port),
            SlotStart::Start(port) => port,
        };
        self.up_inner(key, port, job, &wanted, hop, &snis, cancellation)
            .await?;
        Ok(port)
    }

    /// The single-rendering start: `AmneziaWG` and Xray-required nodes (`ADR-0209`, `ADR-0210`).
    ///
    /// The same registry, port and digest as the WARP path; the differences are that there is one
    /// rendering and that the probe asks whether **traffic passes**, not whether Cloudflare says
    /// `warp=on`. Asking a plain tunnel the WARP question would condemn a working one forever
    /// (`ADR-0154`).
    async fn up_single(
        &mut self,
        key: &str,
        job: &SidecarJob,
        hop: Option<&ChainHop>,
        cancellation: CancellationToken,
    ) -> Result<u16, PublicError> {
        let wanted = spec_digest(job, hop, "");
        let kind = job.label();
        let mut port = match self.prepare_slot(key, &wanted, hop, &kind).await? {
            SlotStart::Reuse(port) => return Ok(port),
            SlotStart::Start(port) => port,
        };
        let engine = self.engine_for(job.engine())?;
        let paths = self.paths_for(key);
        // The port was chosen with a `bind(0)` and released before the engine could take it. A
        // latency sweep runs 32 measurements that reserve their own loopback ports at the same
        // moment, so another process can take this one in that window. `PortBusy` is that case and
        // says nothing about the node: a fresh port is the whole cure, and without the retry a
        // perfectly good row reads `error` because an idle ephemeral port was busy for a moment.
        let mut port_attempts = 0;
        let (running, label) = loop {
            let launch = render_sidecar(job, None, port, &paths.config, hop, "")?;
            tracing::debug!(
                target: "warp",
                node = %key,
                engine = %format!("{} {}", engine.engine.binary_name(), engine.version),
                port,
                "starting the sidecar"
            );
            match RunningSidecar::start(
                &engine.path,
                &launch,
                port,
                paths.clone(),
                cancellation.clone(),
            )
            .await
            {
                Ok(running) => break (running, launch.label),
                Err(error) if is_retryable_port_collision(&error, port_attempts) => {
                    port_attempts += 1;
                    port = neko_runtime::sidecar::process::ephemeral_loopback_port()?;
                    tracing::debug!(
                        target: "warp",
                        node = %key,
                        port,
                        "the selected port was taken before the sidecar could bind; trying another"
                    );
                    continue;
                }
                Err(error) => return Err(error),
            }
        };
        // An ordinary node's sidecar is a **proxy process this product owns**, not a tunnel whose
        // reachability is the product's to claim. `RunningSidecar::start` has already proved the
        // engine accepted the config and bound its listener; whether the node itself answers is
        // exactly what the measurement — or the traffic the user is about to send — is there to
        // find out.
        //
        // Probing here asked that question twice and, worse, turned an unreachable node into a red
        // `error` before any test had been run (iteration 78): a row could not be reported
        // `unavailable` because the sidecar never admitted the process. One measurement, one verdict
        // — so the Xray sidecar is admitted on `start` and the tester owns the answer.
        //
        // `AmneziaWG` is different and keeps the probe: there the sidecar **is** the tunnel, the
        // process hands us its endpoint, and "started but carries nothing" is a fact about this
        // machine's rendering rather than about a remote node.
        //
        // An ordinary lx node (`ADR-0212`) is the same kind of process as the Xray AUX: a proxy to a
        // remote node, not a tunnel this machine owns, so it is admitted on its listener too.
        if matches!(
            job,
            SidecarJob::Xray(_) | SidecarJob::Lx(_) | SidecarJob::Mieru(_)
        ) {
            self.running.insert(
                key.to_owned(),
                Live {
                    process: running,
                    variant: label.clone(),
                    port,
                    spec: wanted,
                    epoch: hop.map(|hop| hop.epoch),
                    requires_warp_probe: false,
                    observe_colo: false,
                    via: label.clone(),
                    colo: None,
                },
            );
            tracing::info!(target: "warp", node = %key, variant = %label, port, "the sidecar is up");
            return Ok(port);
        }
        let socks = Self::probe_address(port);
        let report = neko_runtime::upstream::probe(socks).await;
        if report.is_reachable() {
            self.running.insert(
                key.to_owned(),
                Live {
                    process: running,
                    variant: label.clone(),
                    port,
                    spec: wanted,
                    epoch: hop.map(|hop| hop.epoch),
                    requires_warp_probe: false,
                    observe_colo: false,
                    via: label.clone(),
                    colo: None,
                },
            );
            tracing::info!(target: "warp", node = %key, variant = %label, port, "the sidecar is up");
            return Ok(port);
        }
        let detail = report
            .detail
            .unwrap_or_else(|| "the upstream did not answer".to_owned());
        let _ = running.stop().await;
        tracing::warn!(target: "warp", node = %key, message = %detail, "the sidecar did not carry traffic");
        Err(PublicError::new(
            ErrorCode::SidecarUnreachable,
            format!("the sidecar for node {key} did not reach the tunnel"),
        )
        .detail(detail))
    }

    /// The TLS server names to try for `key`, best first (`ADR-0203`).
    ///
    /// A fixed value yields exactly one name. `auto` yields the candidate list with the name that
    /// tunnelled last time moved to the front, ending with the documented default when the list is
    /// empty. The empty answer is impossible: the default is always present.
    ///
    /// # Errors
    ///
    /// [`ErrorCode::InvalidArgument`] when the value in force is not a DNS name — refused before a
    /// process is started, because the engine could only report it as a failed handshake.
    fn snis_for(&self, key: &str, profile_sni: Option<&str>) -> Result<Vec<String>, PublicError> {
        let choice = resolve_sni(SniInputs {
            profile: profile_sni,
            environment: self.ctx.cfg.warp_masque_sni_env.as_deref(),
            config: self.ctx.cfg.warp_masque_sni.as_deref(),
            last_ok: self.last_ok_sni.get(key).map(String::as_str),
            candidates: &self.ctx.cfg.warp_masque_sni_candidates,
        })?;
        if choice.auto {
            Ok(auto_candidates(
                &self.ctx.cfg.warp_masque_sni_candidates,
                Some(choice.name.as_str()),
            ))
        } else {
            Ok(vec![choice.name])
        }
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
        self.stop_keys(&doomed).await
    }

    /// Stop the named sidecars, and nothing else (iteration 52, `ADR-0144`).
    ///
    /// The one stop loop, shared with [`Self::retain`] rather than written twice: both are "stop a
    /// list of sidecars and report the first failure", and a second copy is how the two would come to
    /// differ about what an unkillable orphan does. The behaviour below is `retain`'s, unchanged — one
    /// failure does not abort the sweep, and stopping something that is not running is not a failure.
    async fn stop_keys(&mut self, keys: &[String]) -> Result<(), PublicError> {
        // Take every process out of the registry and signal **all** of them before waiting for any.
        // The old loop did `stop().await` per process: `SIGTERM`, up to [`STOP_GRACE`], then
        // `SIGKILL`, so a release of N engines cost N × 2 s on the single actor and a connect queued
        // behind it. The waits still run concurrently, but the whole batch costs one grace.
        let mut doomed = Vec::with_capacity(keys.len());
        for id in keys {
            let Some(mut live) = self.running.remove(id) else {
                // Nothing running is not a failure: stopping an idle sidecar is the state the
                // caller asked for.
                continue;
            };
            live.process.begin_kill();
            doomed.push((id.clone(), live.process));
        }
        let results = join_all(
            doomed
                .into_iter()
                .map(|(id, process)| async move { (id, process.wait_killed().await) }),
        )
        .await;
        let mut first_error: Option<PublicError> = None;
        for (id, result) in results {
            if let Err(error) = result {
                tracing::warn!(target: "warp", node = %id, message = %error.message, "the WARP sidecar did not stop");
                first_error.get_or_insert(error);
            }
        }
        match first_error {
            Some(error) => Err(error),
            None => Ok(()),
        }
    }

    /// The shared start loop: a WARP job in, one sidecar out, every attempt measured.
    ///
    /// `wanted` is the job's digest, computed by the caller from the same job and the same SNI list:
    /// computing it twice is how a sidecar would be restarted on every connect.
    #[allow(clippy::too_many_arguments)]
    async fn up_inner(
        &mut self,
        key: &str,
        port: u16,
        job: &SidecarJob,
        wanted: &str,
        hop: Option<&ChainHop>,
        snis: &[String],
        cancellation: CancellationToken,
    ) -> Result<(), PublicError> {
        let SidecarJob::Warp(secrets) = job else {
            return Err(PublicError::new(
                ErrorCode::Internal,
                "a non-WARP job reached the WARP start loop",
            ));
        };
        // Both transports are rendered by Xray (`ADR-0203`); any legacy `mx`/`mu` row reads as the
        // same `Masque` node and takes the same path (`ADR-0236`).
        let engine = self.engine_for(job.engine())?;
        // Which binary this is decides what the sidecar's own errors mean, so it is recorded next to
        // them: a log that says "could not parse config" without saying which engine produced it is
        // half a diagnostic (the same class as `ADR-0094`'s dropped stderr, one layer up).
        tracing::debug!(
            target: "warp",
            node = %key,
            engine = %format!("{} {}", engine.engine.binary_name(), engine.version),
            port,
            "starting the WARP sidecar"
        );
        // No remembered preference any more (`ADR-0118`): the variant that worked last was stored in
        // `warp_state`, which is gone. The order is the transport table's own, and the probe below
        // is what decides.
        // The variant that tunnelled last time is tried first, so a switch away from this node and
        // back does not re-pay for a bad first draw. Absent for a node this process has never brought
        // up, which is the current behaviour and the fallback either way.
        let remembered = self.last_ok.get(key).cloned();
        // The node's own endpoint is the **choice** the acquire panel measured (`ADR-0217`), so it
        // goes first. Before this, the table was the own address followed by random draws and the
        // remembered label only *reordered* what happened to be in it; a node accepted on ARN could
        // therefore start by re-rolling DME.
        let preferred = match &**secrets {
            WarpSecrets::WireGuard(material) => {
                let ports = if material.account.endpoint_ports.is_empty() {
                    neko_runtime::warp::wgconf::REGISTERED_ENDPOINT_PORTS.to_vec()
                } else {
                    material.account.endpoint_ports.clone()
                };
                Some(format!(
                    "wg:{}:{}",
                    material.endpoint,
                    neko_runtime::warp::wgconf::own_endpoint_port(&ports)
                ))
            }
            WarpSecrets::Masque(_) => None,
        };
        let table = attempts_for(secrets, preferred.as_deref(), remembered.as_deref())
            .inspect_err(|_| {
                tracing::info!(target: "warp", node = %key, "no variant to try");
            })?;
        // The hop is TCP, so the QUIC attempt cannot cross it (`ADR-0203` §5).
        let table = without_quic_over_hop(table, hop);
        // Decided once, before the loop: the verdict that admits a variant and the question the
        // supervisor later asks that same sidecar have to be the same question, and asking
        // `secrets` twice is how they could come to disagree. See `ADR-0154`.
        let requires_warp_probe = secrets.requires_warp_probe();
        // The liveness answer stays the link's (`ADR-0154`). A registered device pinned to one port
        // is still a Cloudflare edge to observe, so its trace runs as an auxiliary observation and
        // only the colo is used (`ADR-0224`). The identity is the peer key **and** the registration:
        // an imported WARP `.conf` has no device id but still talks to Cloudflare, while a Proton or
        // plain-server profile has neither and must not be probed for a colo it does not have.
        let observe_colo = requires_warp_probe || secrets.is_cloudflare();
        // A restart is a replacement, not an addition: the old process holds this node's port, so it
        // has to be gone before the new one can bind it.
        self.stop_running(Some(key)).await?;

        let deadline = tokio::time::Instant::now() + UP_BUDGET;
        let paths = self.paths_for(key);
        let mut tried: Vec<String> = Vec::new();
        let mut first_start_error: Option<PublicError> = None;

        let many_names = snis.len() > 1;
        for attempt in table {
            for sni in snis {
                if cancellation.is_cancelled() {
                    break;
                }
                if tokio::time::Instant::now() >= deadline {
                    break;
                }
                let label = attempt.label();
                let described = if many_names {
                    format!("{label}@{sni}")
                } else {
                    label.clone()
                };
                let launch = match render_for(secrets, &attempt, port, &paths.config, hop, sni) {
                    Ok(launch) => launch,
                    Err(error) => {
                        // The same shape as a start that failed: a launch that cannot be rendered
                        // is an attempt that never happened, and it has to appear in the report
                        // or the answer would claim fewer things were tried.
                        first_start_error.get_or_insert_with(|| error.clone());
                        tried.push(format!("{described}: could not be rendered"));
                        continue;
                    }
                };
                match RunningSidecar::start(
                    &engine.path,
                    &launch,
                    port,
                    paths.clone(),
                    cancellation.clone(),
                )
                .await
                {
                    Ok(running) => {
                        let socks = Self::probe_address(port);
                        // A WARP sidecar must prove it is WARP (`warp=on|plus`), not merely that
                        // something answered. A plain WireGuard link has no such answer to give, so
                        // it is asked the generic question instead; using the WARP probe on it would
                        // condemn a working tunnel and restart it forever (`ADR-0154`).
                        //
                        // For MASQUE this probe is also the key-pin check (`ADR-0203`): the handshake
                        // only completes against the pinned endpoint key, so `warp=on` is a statement
                        // that both the name and the pin held.
                        let (carrying, verdict, colo) = if requires_warp_probe {
                            let report = probe(&label, socks, now_ms()).await;
                            (
                                report.is_success(),
                                report.verdict.as_str().to_owned(),
                                report.colo,
                            )
                        } else {
                            // Liveness is the generic question a plain `WireGuard` link can answer
                            // (`ADR-0154`). A registered device pinned to one port is still a
                            // Cloudflare edge, so its trace runs beside the liveness probe and only
                            // its `colo` is used — a `warp=off` answer here is not a dead tunnel
                            // (`ADR-0224`).
                            let (liveness, trace) =
                                tokio::join!(neko_runtime::upstream::probe(socks), async {
                                    if observe_colo {
                                        Some(probe(&label, socks, now_ms()).await)
                                    } else {
                                        None
                                    }
                                });
                            (
                                liveness.is_reachable(),
                                liveness
                                    .detail
                                    .unwrap_or_else(|| "the upstream did not answer".to_owned()),
                                trace.and_then(|report| report.colo),
                            )
                        };
                        if carrying {
                            self.last_ok.insert(key.to_owned(), label.clone());
                            if matches!(&**secrets, WarpSecrets::Masque(_)) {
                                // Remembered for the next start, so `auto` begins with the name that
                                // worked instead of the first candidate every time.
                                self.last_ok_sni.insert(key.to_owned(), sni.clone());
                            }
                            self.running.insert(
                                key.to_owned(),
                                Live {
                                    process: running,
                                    variant: label.clone(),
                                    port,
                                    spec: wanted.to_owned(),
                                    epoch: hop.map(|hop| hop.epoch),
                                    requires_warp_probe,
                                    observe_colo,
                                    via: label,
                                    colo,
                                },
                            );
                            tracing::info!(target: "warp", node = %key, variant = %self.running[key].variant, port, sni = %sni, "the sidecar is up");
                            return Ok(());
                        }
                        // Not tunnelled: this attempt is stopped before the next one is tried, so two
                        // processes never hold the same port.
                        tried.push(format!("{described}: {verdict}"));
                        let _ = running.stop().await;
                    }
                    Err(error) => {
                        first_start_error.get_or_insert_with(|| error.clone());
                        tried.push(format!(
                            "{described}: {}",
                            neko_runtime::warp::redact(&error.message)
                        ));
                    }
                }
            }
        }

        // A variant that never started is a different failure from one that started and did not
        // tunnel, and the difference is what the user has to act on: `unreachable` would send them
        // to look at the network when the answer is "the engine would not run".
        // The noun is the **node's**, not the subsystem's: an imported Proton or plain WireGuard
        // profile is carried by the same Xray sidecar as a WARP device, but calling it "the WARP
        // node" in the one sentence the user sees is wrong and hides the thing to fix.
        let cloudflare = secrets.is_cloudflare();
        let noun = if cloudflare {
            "WARP node"
        } else {
            "WireGuard node"
        };
        let route = if hop.is_some() {
            "through the chain"
        } else {
            "directly"
        };
        let error = match first_start_error {
            Some(error) if tried.iter().all(|line| !line.contains("unreachable")) => error,
            _ => PublicError::new(
                if cloudflare {
                    ErrorCode::WarpUnreachable
                } else {
                    // The generic sibling, and the row's mark depends on it: "WARP unreachable"
                    // written on a Proton or imported server turned a dead peer into a red build
                    // error instead of `unavailable` (`ErrorCode::SidecarUnreachable`'s docs).
                    ErrorCode::SidecarUnreachable
                },
                format!("the {noun} {key} did not reach its peer {route}"),
            )
            .detail(format!("variants tried — {}", tried.join("; "))),
        };
        // The whole table failed, so the remembered preference is stale: drop it and start from the
        // top next time rather than repeating a probe that just proved useless.
        self.last_ok.remove(key);
        self.last_ok_sni.remove(key);
        tracing::warn!(
            target: "warp",
            node = %key,
            kind = if cloudflare { "warp" } else { "wireguard" },
            message = %error.message,
            "the WireGuard sidecar did not come up"
        );
        Err(error)
    }

    /// The node ids among `keys` whose sidecar has exited (ADR-0134).
    ///
    /// A process that is still running is left alone. Its entry stays, so the next `up_spec`
    /// replaces it through the normal path rather than through a second restart route.
    fn exited(&mut self, keys: &[String]) -> Vec<String> {
        let mut dead = Vec::new();
        for key in keys {
            if let Some(live) = self.running.get_mut(key) {
                match live.process.poll_exit() {
                    Ok(None) => {}
                    Ok(Some(_)) | Err(_) => dead.push(key.clone()),
                }
            }
        }
        dead
    }

    /// The ports of the sidecars among `keys` whose process is still running (iteration 52).
    ///
    /// Read-only, and deliberately so: it neither starts nor stops anything, so the caller can ask it
    /// on a timer without changing the system it is inspecting. A sidecar whose process has exited is
    /// simply absent from the answer — `exited` is the question that names it.
    fn live_ports(&mut self, keys: &[String]) -> LiveSidecarPorts {
        let mut live = Vec::new();
        for key in keys {
            if let Some(running) = self.running.get_mut(key)
                && matches!(running.process.poll_exit(), Ok(None))
            {
                live.push(LiveSidecar {
                    key: key.clone(),
                    port: running.port,
                    requires_warp_probe: running.requires_warp_probe,
                    observe_colo: running.observe_colo,
                    via: running.via.clone(),
                    colo: running.colo.clone(),
                });
            }
        }
        live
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
        self.stop_keys(&targets).await
    }

    /// The actor's end: stop every child and sweep. §12.3.
    async fn shutdown(&mut self) {
        if let Err(error) = self.stop_running(None).await {
            tracing::warn!(target: "warp", message = %error.message, "a sidecar would not stop at shutdown");
        }
        // §12.3: the config outlives nothing. `RunningSidecar::stop` sweeps the directory of every
        // sidecar it owned; the walk below is for the ones a crash left behind, and the legacy root
        // is swept because a machine upgraded from the old model can still hold files there.
        SidecarRuntimePaths::under(self.ctx.paths.warp_runtime_dir()).sweep();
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
/// None of these is a subsystem state: there is no phase, no variant and no port, because a WARP
/// node's phase is the plan's and its port is chosen per start. What a caller needs before opening
/// the modal is "is there a group to put a node in, how many are in it, and is the engine this build
/// drives actually installed".
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WarpStatus {
    /// The labelled group, when one exists.
    pub group_id: Option<GroupId>,
    /// How many nodes the labelled group holds.
    pub nodes: usize,
    /// Whether `xray` — the engine behind both transports since `ADR-0203` — resolves here.
    pub wireguard_engine: bool,
    /// Whether the engine a MASQUE node runs under resolves here.
    ///
    /// The same answer as [`Self::wireguard_engine`], because both transports are Xray since
    /// `ADR-0203`. It stays a separate field so a caller asking "can this machine acquire a MASQUE
    /// node" reads one boolean rather than a transport-to-engine mapping.
    pub masque_engine: bool,
    /// The engine a MASQUE node runs under on this machine. Always `xray`; a string rather than an
    /// enum so an older reader can compare it without depending on this crate's types.
    pub masque_engine_kind: String,
    /// The TLS server name a newly started MASQUE node would present (`ADR-0203`).
    pub masque_sni: String,
    /// Which level that name came from: `profile`, `env`, `config` or `default`.
    pub masque_sni_source: String,
    /// A sentence for `doctor` when the name in force is one a hostile network blocks first.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub masque_sni_warning: Option<String>,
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

/// `NEKOTUI_WARP_API_NO_SNI=1` asks Cloudflare's registration to use the same DoH/DoT + no-SNI route
/// as Proton. Off by default: the direct registration is measured working, and this is the switch a
/// network that starts cutting Cloudflare's SNI flips (`ADR-0261`).
pub const WARP_API_NO_SNI_ENV: &str = "NEKOTUI_WARP_API_NO_SNI";

/// What the environment says about WARP's API manipulation.
///
/// Deliberately a value rather than a second request path: `register` already hands every host to the
/// shared transport, so this only chooses `Manipulation::None` (the product) or `NoSni` (the future).
fn warp_manipulation(no_sni: Option<&str>) -> Manipulation {
    let value = no_sni.map_or("", str::trim).to_ascii_lowercase();
    match value.as_str() {
        "1" | "true" | "on" | "yes" => Manipulation::NoSni,
        _ => Manipulation::None,
    }
}

impl WarpAcquire {
    /// The surface over these handles.
    #[must_use]
    pub fn new(paths: AppPaths, db: DbHandle, xray: XrayResolver, cfg: AppConfig) -> Self {
        let accounts = AccountStore::new(paths.warp_account_file());
        let profiles = ProfileStore::new(paths.warp_profiles_dir());
        Self {
            paths,
            db,
            accounts,
            profiles,
            xray,
            cfg,
        }
    }

    /// The registration options every Cloudflare entry point shares.
    ///
    /// The product passes [`Manipulation::None`], which is today's direct HTTPS + `--via` path
    /// unchanged. `NEKOTUI_WARP_API_NO_SNI=1` is the switch a network that starts cutting Cloudflare's
    /// SNI flips; it needs the same Xray the sidecar already uses, so no new dependency appears.
    ///
    /// # Errors
    ///
    /// A configured Xray that is present but unusable — the same refusal the WARP status reports.
    fn register_options(&self, via: Option<&str>) -> Result<RegisterOptions, PublicError> {
        let mut options = RegisterOptions::accepting_tos();
        options.via = via.map(ToOwned::to_owned);
        options.manipulation =
            warp_manipulation(std::env::var(WARP_API_NO_SNI_ENV).ok().as_deref());
        if options.manipulation.is_manipulated() {
            let xray = self.xray.resolve_optional(&self.cfg)?.map(|info| info.path);
            options.transport = Some(TransportSettings::new(
                xray,
                self.paths.api_transport_runtime_dir(),
            ));
        }
        Ok(options)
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
        // One binary for both transports since `ADR-0203`: a MASQUE node is exactly as available as a
        // WireGuard one. The two report fields stay so an older client keeps reading a shape it knows.
        let xray = self
            .xray
            .resolve_optional(&self.cfg)
            .is_ok_and(|found| found.is_some());
        let sni = resolve_sni(SniInputs {
            profile: None,
            environment: self.cfg.warp_masque_sni_env.as_deref(),
            config: self.cfg.warp_masque_sni.as_deref(),
            last_ok: None,
            candidates: &self.cfg.warp_masque_sni_candidates,
        })?;
        Ok(WarpStatus {
            group_id: labelled.map(|group| group.id),
            nodes: labelled.map_or(0, |group| group.server_count as usize),
            wireguard_engine: xray,
            masque_engine: xray,
            masque_engine_kind: neko_domain::SidecarEngineKind::Xray.as_str().to_owned(),
            masque_sni_warning: neko_runtime::warp::sni::is_cloudflare_name(&sni.name).then(|| {
                format!(
                    "the MASQUE SNI {} is a Cloudflare name; many providers cut it. Set \
                     `warp_masque_sni` (or {}) to a name this network lets through",
                    sni.name,
                    neko_platform::config::MASQUE_SNI_ENV
                )
            }),
            masque_sni: sni.name,
            masque_sni_source: sni.source.as_str().to_owned(),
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
        let options = self.register_options(via)?;
        let account = register(&options).await?;
        let device_id = account.device_id.clone();
        let node_id = self
            .write_node(
                "setup",
                &account.device_id.clone(),
                &named_with_device(WARP_LEGACY_PROFILE_NAME, &device_id),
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
        let options = self.register_options(via)?;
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
                let name = named_with_device("WARP (WireGuard)", &key);
                let material = WireGuardMaterial {
                    account,
                    // A registered WireGuard device carries no obfuscation of its own, and a node
                    // without one does not tunnel on a blocked network (measured: the same node with
                    // the recipe answered 6 of 6 where the bare one answered 0). So the built-in QUIC
                    // recipe is attached here rather than left for the user to discover.
                    decoy: WarpDecoy::default_quic(),
                    endpoint: address,
                };
                (WarpSecrets::WireGuard(material), name, key)
            }
            WarpTunnelKind::Masque => {
                let account = register(&options).await?;
                let key = account.device_id.clone();
                let name = named_with_device(WARP_LEGACY_PROFILE_NAME, &key);
                (WarpSecrets::Masque(account), name, key)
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
        // A `.vpn` file is an Amnezia container list, not a `wg-quick` profile. Saying "not a
        // WireGuard configuration" would be true and useless; the user put the right file in the
        // wrong door, and the right door is the smart importer.
        if let Some(error) = vpn_export_refusal(&text) {
            return Err(error);
        }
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

    /// The devices the acquire panel can combine with an endpoint (`ADR-0217`).
    ///
    /// # Errors
    ///
    /// Whatever the database reports.
    pub async fn list_devices(&self) -> Result<Vec<neko_domain::WarpDeviceSummary>, PublicError> {
        self.db.warp_list_devices().await
    }

    /// Register a fresh Cloudflare device and store it, without writing a node.
    ///
    /// The same two registrations [`Self::add_generated`] performs; the difference is the end. A
    /// node is only written when a measured endpoint is accepted, because the endpoint is now a
    /// choice the user makes in the panel (`ADR-0217`).
    ///
    /// # Errors
    ///
    /// Whatever the registration or the store reports.
    pub async fn create_device(
        &self,
        transport: WarpTunnelKind,
        via: Option<&str>,
    ) -> Result<neko_domain::WarpDeviceSummary, PublicError> {
        let options = self.register_options(via)?;
        match transport {
            WarpTunnelKind::WireGuard => {
                let WgRegistration {
                    account,
                    endpoint: _,
                    notes,
                } = register_wg(&options).await?;
                for note in notes {
                    tracing::info!(target: "warp", note = %note, "WARP registration note");
                }
                let name = named_with_device("WARP (WireGuard)", &account.device_id);
                let account_json = serde_json::to_string(&account).map_err(internal)?;
                let decoy_json =
                    serde_json::to_string(&WarpDecoy::default_quic()).map_err(internal)?;
                self.db
                    .warp_create_device(
                        name,
                        WarpTunnelKind::WireGuard,
                        account.device_id,
                        account_json,
                        decoy_json,
                    )
                    .await
            }
            WarpTunnelKind::Masque => {
                let account = register(&options).await?;
                let name = named_with_device(WARP_LEGACY_PROFILE_NAME, &account.device_id);
                let account_json = serde_json::to_string(&account).map_err(internal)?;
                let decoy_json = serde_json::to_string(&WarpDecoy::none()).map_err(internal)?;
                self.db
                    .warp_create_device(
                        name,
                        WarpTunnelKind::Masque,
                        account.device_id,
                        account_json,
                        decoy_json,
                    )
                    .await
            }
        }
    }

    /// Store a device from a `wg-quick`/`AmneziaWG` `.conf`, without writing a node.
    ///
    /// The same parse and the same decoy repair as [`Self::add_import`]; the endpoint in the file
    /// becomes the first measured endpoint the panel offers, because that is where it was dialled
    /// from.
    ///
    /// # Errors
    ///
    /// As [`Self::add_import`], plus the store's.
    pub async fn import_device(
        &self,
        path: &Path,
    ) -> Result<neko_domain::WarpDeviceSummary, PublicError> {
        let text = std::fs::read_to_string(path).map_err(|error| {
            PublicError::new(ErrorCode::IoError, "cannot read the WARP profile file")
                .detail(format!("{}: {error}", path.display()))
        })?;
        if let Some(error) = vpn_export_refusal(&text) {
            return Err(error);
        }
        let import = neko_runtime::warp::wgconf::parse(&text)?;
        let mut decoy = import.decoy;
        if decoy.is_effectively_empty() {
            decoy = WarpDecoy::default_quic();
        }
        let name = path.file_stem().map_or_else(
            || "WARP (imported)".to_owned(),
            |stem| stem.to_string_lossy().into_owned(),
        );
        let account_json = serde_json::to_string(&import.account).map_err(internal)?;
        let decoy_json = serde_json::to_string(&decoy).map_err(internal)?;
        // The imported account may have no Cloudflare device id. Its identity is then the digest of
        // the private key, the same rule the node import uses — and the same function, because the
        // duplicate check has to arrive at the identical string from the node's stored account.
        let device_id = account_identity(
            &import.account.device_id,
            import.account.private_key.expose(),
        );
        let summary = self
            .db
            .warp_create_device(
                name,
                WarpTunnelKind::WireGuard,
                device_id,
                account_json,
                decoy_json,
            )
            .await?;
        // The endpoint the file named is **not** stored: it has not answered a probe, and the panel
        // may only offer rows that did (`ADR-0217`). The first `n` measures the pool, and the file's
        // own address is one of the candidates when the shuffle reaches it.
        Ok(summary)
    }

    /// Delete a device row and its measurements. Nodes are snapshots and are not touched.
    ///
    /// # Errors
    ///
    /// Whatever the store reports; a missing id is `NotFound`.
    pub async fn delete_device(&self, id: &str) -> Result<(), PublicError> {
        self.db.warp_delete_device(id.to_owned()).await
    }

    /// The measured endpoints of one device.
    ///
    /// # Errors
    ///
    /// Whatever the store reports.
    pub async fn endpoints(
        &self,
        device_row_id: &str,
    ) -> Result<Vec<neko_domain::WarpEndpointSummary>, PublicError> {
        let record = self
            .db
            .warp_read_device(device_row_id.to_owned())
            .await?
            .ok_or_else(|| {
                PublicError::new(
                    ErrorCode::NotFound,
                    "the WARP device is not in the catalogue",
                )
            })?;
        self.db.warp_list_endpoints(record.summary.device_id).await
    }

    /// The secrets and engine material behind a device row, for starting a scan tunnel.
    ///
    /// Public to the control crate only: the record carries the private key and the panel must
    /// never see it. Used by [`crate::AppService::warp_scan_endpoints`].
    pub(crate) async fn device_material(
        &self,
        device_row_id: &str,
    ) -> Result<(neko_store::WarpDeviceRecord, WarpSecrets), PublicError> {
        let record = self
            .db
            .warp_read_device(device_row_id.to_owned())
            .await?
            .ok_or_else(|| {
                PublicError::new(
                    ErrorCode::NotFound,
                    "the WARP device is not in the catalogue",
                )
            })?;
        let decoy: WarpDecoy = serde_json::from_str(&record.decoy_json).unwrap_or_default();
        let secrets = match record.summary.kind {
            WarpTunnelKind::WireGuard => {
                let account: neko_domain::WgAccount = serde_json::from_str(&record.account_json)
                    .map_err(|error| {
                        PublicError::new(
                            ErrorCode::Internal,
                            "the device's WireGuard account is unreadable",
                        )
                        .detail(error.to_string())
                    })?;
                WarpSecrets::WireGuard(WireGuardMaterial {
                    account,
                    decoy,
                    endpoint: neko_runtime::warp::wgconf::pool_endpoint(),
                })
            }
            WarpTunnelKind::Masque => {
                let account: neko_domain::MasqueAccount =
                    serde_json::from_str(&record.account_json).map_err(|error| {
                        PublicError::new(
                            ErrorCode::Internal,
                            "the device's MASQUE account is unreadable",
                        )
                        .detail(error.to_string())
                    })?;
                WarpSecrets::Masque(account)
            }
        };
        Ok((record, secrets))
    }

    /// Store the measurements one scan round produced.
    pub(crate) async fn record_measurements(
        &self,
        cloudflare_device_id: &str,
        rows: &[neko_domain::WarpEndpointSummary],
        seed: Option<&str>,
    ) -> Result<(), PublicError> {
        self.db
            .warp_record_endpoints(
                cloudflare_device_id.to_owned(),
                rows.to_vec(),
                seed.map(str::to_owned),
            )
            .await
    }

    /// Forget a device's measured endpoints (the panel's `r`).
    pub(crate) async fn clear_measurements(
        &self,
        cloudflare_device_id: &str,
    ) -> Result<(), PublicError> {
        self.db
            .warp_delete_endpoints(cloudflare_device_id.to_owned())
            .await
    }

    /// Write one node from a device and one measured endpoint.
    ///
    /// # Errors
    ///
    /// [`ErrorCode::WarpEndpointDuplicate`] when the labelled group already holds a node with the
    /// same Cloudflare device id and the same raw `address:port`; everything the store reports.
    pub async fn accept_endpoint(
        &self,
        device_row_id: &str,
        endpoint: &neko_domain::WarpEndpointSummary,
    ) -> Result<WarpProfileAdded, PublicError> {
        let (record, secrets) = self.device_material(device_row_id).await?;
        self.refuse_duplicate(&record, endpoint).await?;
        let secrets = match secrets {
            WarpSecrets::WireGuard(mut material) => {
                material.endpoint.clone_from(&endpoint.address);
                // One port is the documented pin: `attempts_for` returns exactly this endpoint
                // instead of drawing a random table (`ADR-0217`), and `spec_from_secrets` writes
                // this address and this port as the node's tunnel.
                material.account.endpoint_ports = vec![endpoint.port];
                WarpSecrets::WireGuard(material)
            }
            WarpSecrets::Masque(account) => WarpSecrets::Masque(account),
        };
        // The node is named for its **account**, like every other generated WARP row: the device's
        // four-character code and the protocol it tunnels. The colo and the address are facts about
        // the endpoint, and they live in the row's `colo` column and its table columns — a name that
        // repeated them made the row say the same thing three times and the node list impossible to
        // read once one device had several endpoints.
        let base = match record.summary.kind {
            WarpTunnelKind::WireGuard => "WARP (WireGuard)",
            WarpTunnelKind::Masque => WARP_LEGACY_PROFILE_NAME,
        };
        let name = named_with_device(base, &record.summary.device_id);
        let key = format!(
            "{}:{}:{}",
            record.summary.device_id, endpoint.address, endpoint.port
        );
        let server_id = self.write_node("scan", &key, &name, &secrets).await?;
        // The scan measured this endpoint's colo before the node existed (`ADR-0218`), so the row
        // starts with the real code instead of a dash until the first tester run. Best effort: the
        // node is written, and failing the accept over a decoration would report a failure for a
        // create that succeeded — and the retry would then be refused as a duplicate.
        if let Some(colo) = endpoint.colo.as_deref() {
            if let Err(error) = self.db.patch_colo(server_id, Some(colo.to_owned())).await {
                tracing::warn!(
                    target: "warp",
                    node = %server_id,
                    message = %error.message,
                    "the measured colo could not be written onto the new node"
                );
            }
        }
        let _ = self.db.warp_touch_device(device_row_id.to_owned()).await;
        tracing::info!(target: "warp", node = %server_id, device = %record.summary.device_id, endpoint = %endpoint.label(), "a WARP node was created from a scanned endpoint");
        Ok(WarpProfileAdded {
            id: server_id.to_string(),
            name,
        })
    }

    async fn refuse_duplicate(
        &self,
        record: &neko_store::WarpDeviceRecord,
        endpoint: &neko_domain::WarpEndpointSummary,
    ) -> Result<(), PublicError> {
        let Some(group) = self
            .db
            .list_groups()
            .await?
            .into_iter()
            .find(|group| group.warp_label)
        else {
            return Ok(());
        };
        let summaries = self.db.list_summaries(group.id).await?.1;
        for summary in summaries {
            let Some(stored) = self.db.get_server(summary.id).await? else {
                continue;
            };
            let duplicate = match secrets_from_spec(&stored.spec) {
                Some(WarpSecrets::WireGuard(material)) => {
                    account_identity(
                        &material.account.device_id,
                        material.account.private_key.expose(),
                    ) == record.summary.device_id
                        && summary.address.as_ref() == endpoint.address.as_str()
                        && summary.port == endpoint.port
                }
                Some(WarpSecrets::Masque(account)) => {
                    account.device_id == record.summary.device_id
                        && summary.address.as_ref() == endpoint.address.as_str()
                        && summary.port == endpoint.port
                }
                None => false,
            };
            if duplicate {
                return Err(PublicError::new(
                    ErrorCode::WarpEndpointDuplicate,
                    "this device and endpoint already have a WARP node",
                )
                .detail(format!(
                    "{} × {} is the row `{}`; choose another endpoint, or another device",
                    record.summary.name,
                    endpoint.label(),
                    summary.name
                )));
            }
        }
        Ok(())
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
            let (spec, dedupe_key) = spec_from_secrets("fold", &row.id, &secrets, None);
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
                None,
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
        // The name is resolved once, here, for a MASQUE node (`ADR-0203`): the daemon's own config is
        // read at start, so the node has to carry the name it was made for. A WireGuard node has no
        // TLS layer and resolves nothing.
        let masque_sni = match secrets {
            WarpSecrets::Masque(_) => sni_for_new_node(&self.cfg)?,
            WarpSecrets::WireGuard(_) => None,
        };
        let (spec, dedupe_key) = spec_from_secrets(kind, key, secrets, masque_sni.as_deref());
        self.db
            .warp_insert_node(group, revision, name.to_owned(), dedupe_key, spec)
            .await
    }
}

/// The one Proton row write, shared by the acquire surface and the WARP facade.
///
/// A free function rather than a method on [`WarpAcquire`] because the Proton service owns no
/// resolver or WARP configuration; building a whole `WarpAcquire` to reach a database insert would
/// make the Proton path depend on the WARP engine's construction for nothing.
pub(crate) async fn insert_proton_node(
    db: &DbHandle,
    key: &str,
    name: &str,
    material: &neko_runtime::warp::WireGuardMaterial,
) -> Result<ServerId, PublicError> {
    let group = db.warp_ensure_group(WARP_GROUP_NAME.to_owned()).await?;
    let revision = db
        .list_groups()
        .await?
        .iter()
        .find(|summary| summary.id == group)
        .map_or(0, |summary| summary.revision);
    let port = material
        .account
        .endpoint_ports
        .first()
        .copied()
        .unwrap_or(neko_domain::PROTON_DEFAULT_PORT);
    let spec = neko_domain::ServerSpec::Wg(neko_domain::WgWarpSpec {
        tunnel: neko_domain::Endpoint {
            host: material.endpoint.clone(),
            port,
        },
        account: material.account.clone(),
        decoy: material.decoy.clone(),
        source: neko_domain::SourceMeta {
            source_kind: neko_domain::SourceKind::Proton,
            source_name: Some("ProtonVPN (free)".to_owned()),
            imported_at_ms: now_ms(),
            original_format: neko_domain::ImportFormat::ProtonWg,
        },
    });
    db.warp_insert_node(
        group,
        revision,
        name.to_owned(),
        format!("proton:{key}"),
        spec,
    )
    .await
}

/// The TLS name a newly written node should carry, if a level above the default names one
/// (`ADR-0203`).
///
/// This is the acquire side of the priority in [`neko_runtime::warp::sni`]: the same four levels,
/// resolved **once, when the node is created**, and written into `MasqueWarpSpec::masque_sni`. The
/// reason is architectural rather than cosmetic — a daemon reads `config-v1.json` at its own start,
/// so a value that lived only in the configuration would be invisible to a registration performed by
/// a daemon launched before the edit, and an environment variable set in the TUI's terminal would
/// never reach that daemon at all. Writing the resolved name onto the node makes the *node* the
/// carrier, which is exactly how `ADR-0117` keeps every other part of WARP self-contained.
///
/// Two states are deliberately **not** written:
/// * the documented default, so a future release can change it for old rows;
/// * `auto`, because the node has to keep walking the candidate list (with the name that tunnelled
///   last moved to the front) rather than being pinned to today's first guess.
///
/// A value that is not a DNS name is an error here, before the registration is made: a node that
/// cannot start is worse than a create that explains why.
fn sni_for_new_node(cfg: &AppConfig) -> Result<Option<String>, PublicError> {
    let choice = resolve_sni(SniInputs {
        profile: None,
        environment: cfg.warp_masque_sni_env.as_deref(),
        config: cfg.warp_masque_sni.as_deref(),
        last_ok: None,
        candidates: &cfg.warp_masque_sni_candidates,
    })?;
    Ok((choice.source != SniSource::Default && !choice.auto).then_some(choice.name))
}

/// The digest of one sidecar's spec: every secret and recipe it is started with, plus the chain hop
/// it carries (P0.3, `CD-24`).
///
/// The **sidecar's own** port is not part of it, because the port is chosen by the OS on every start
/// (ADR-0118). The hole the hop fills is different from the plumbing: the hop's port, password and
/// `epoch` are what the `WireGuard` outbound dials, and a changed `epoch` is exactly what the
/// handbook says must restart the sidecar (`CD-09`). The spec is serialised rather than hashed field
/// by field, so a field added to `WarpSecrets` joins the digest without a second list to keep in
/// step. The digest lives in memory only.
fn spec_digest<T: serde::Serialize + ?Sized>(
    spec: &T,
    hop: Option<&ChainHop>,
    sni: &str,
) -> String {
    use sha2::{Digest as _, Sha256};
    let mut hasher = Sha256::new();
    match serde_json::to_vec(spec) {
        Ok(bytes) => hasher.update(&bytes),
        // Serialising these types does not fail. An empty digest matches nothing (`reusable`), so a
        // failure can only restart a sidecar, never keep a stale one.
        Err(_) => return String::new(),
    }
    // The TLS name is part of what the process is: another name is another config, and reusing the
    // live sidecar would keep presenting the old one (`ADR-0203`).
    hasher.update(sni.as_bytes());
    if let Some(hop) = hop {
        // Hashing the secret is not a leak: the digest lives in memory only and is never shown.
        hasher.update(hop.port.to_be_bytes());
        hasher.update(hop.epoch.to_be_bytes());
        hasher.update(hop.password.expose().as_bytes());
    }
    format!("{:x}", hasher.finalize())
}

/// Whether a running sidecar recorded under `recorded` may serve a spec whose digest is `wanted`.
fn reusable(recorded: &str, wanted: &str) -> bool {
    !wanted.is_empty() && recorded == wanted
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
/// The WARP group's import reads a `wg-quick` file; an Amnezia `vpn://` export is not one.
fn vpn_export_refusal(text: &str) -> Option<PublicError> {
    let trimmed = text.trim_start();
    let lower = trimmed.get(..12).unwrap_or(trimmed).to_ascii_lowercase();
    if !(lower.starts_with("vpn://") || lower.starts_with("amnezia://")) {
        return None;
    }
    Some(
        PublicError::new(
            ErrorCode::WarpProfileImportRejected,
            "this is an Amnezia `vpn://` export, not a `wg-quick` profile",
        )
        .detail(
            "the WARP group's import reads a `.conf`. An Amnezia export is a container list: import \
             it with the smart importer (`p`) while an ordinary group is selected. The preview says \
             whether it is a client connection or only a server installation.",
        ),
    )
}

/// The identity a device is deduped by: Cloudflare's `device_id` when the account has one, and the
/// private key's digest when it does not.
///
/// One function for both sides of the duplicate check — the catalogue row and the node's stored
/// account — because a `.conf` import keeps its account as parsed (an empty `device_id`) while the
/// catalogue row has to invent one. Two spellings of "who is this device" would let the same pair be
/// accepted twice (`ADR-0217`).
fn account_identity(device_id: &str, private_key: &str) -> String {
    if device_id.trim().is_empty() {
        format!("import:{}", key_digest(private_key))
    } else {
        device_id.to_owned()
    }
}

fn key_digest(private_key: &str) -> String {
    use sha2::{Digest as _, Sha256};
    let digest = Sha256::digest(private_key.as_bytes());
    let hex = format!("{digest:x}");
    hex.chars().take(16).collect()
}

/// The four-character code that tells two generated WARP devices of one transport apart.
///
/// Every generated `WGx` row used to be called `WARP (WireGuard)` and every MASQUE row `WARP (MASQUE)`,
/// so a user with several obtained configs saw a list of identical names. Cloudflare's device id is
/// a UUID (a `wg-quick` import carries none), and the first four alphanumeric characters are a
/// stable, human-sized fragment of it — lowercased so the same device reads the same whatever case
/// the API answered with. An empty id yields an empty code, and the caller then writes the plain
/// name rather than a name with a dangling suffix.
fn device_code(device_id: &str) -> String {
    // An imported device has no Cloudflare id; its identity is `import:<key digest>` (`ADR-0217`).
    // The branch word is not part of the code, so it is skipped and the digest's first characters
    // name the device — otherwise every imported device would be called `impo`.
    let id = device_id.strip_prefix("import:").unwrap_or(device_id);
    id.chars()
        .filter(char::is_ascii_alphanumeric)
        .take(4)
        .collect::<String>()
        .to_lowercase()
}

/// `WARP 8f3d (WireGuard)` when the device id names a code, else `base` unchanged.
///
/// The code goes **before** the parenthesised transport, which keeps the transport the last word of
/// the name and the device the sortable fragment: `${prefix} ${code} (${rest})`. A `base` that does
/// not carry a parenthesised transport simply gets ` <code>` appended.
fn internal(error: impl std::fmt::Display) -> PublicError {
    PublicError::new(
        ErrorCode::Internal,
        "a WARP device record could not be serialized",
    )
    .detail(error.to_string())
}

fn named_with_device(base: &str, device_id: &str) -> String {
    let code = device_code(device_id);
    if code.is_empty() {
        return base.to_owned();
    }
    match base.split_once(" (") {
        Some((prefix, rest)) => format!("{prefix} {code} ({rest}"),
        None => format!("{base} {code}"),
    }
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
/// A **move**, not a translation: both sides speak the same credential types, because `neko_domain`
/// owns them (the spec embeds them) and iteration 39's cleanup deleted the field-for-field copies
/// this function used to carry. The one thing worth knowing is what is *not* filled in — a `WireGuard`
/// node whose registration advertised no ports leaves `endpoint_ports` empty, and
/// [`neko_runtime::warp::profile::attempts_for`] falls back to `REGISTERED_ENDPOINT_PORTS`, which is
/// where that default lives now instead of being written into the account on the way past.
/// The sidecar job a node needs, if any (`ADR-0209`, `ADR-0210`, `ADR-0212`).
///
/// This is the **one** place a spec is classified into a sidecar:
///
/// * a WireGuard/MASQUE tunnel (`WGx`/`MASQUEx`) — the spec owns its own key (and, for WireGuard, a
///   decoy recipe), so the plan cannot carry it as an ordinary outbound: it dials a loopback SOCKS
///   listener and the Xray sidecar talks to the peer. **Cloudflare WARP is one member of this
///   family, not the definition**: a Proton profile and an imported server `.conf` arrive with the
///   same shape and take the same route, while only Cloudflare's peer key/registration is a WARP
///   service (`WarpSecrets::is_cloudflare` in `neko_runtime`);
/// * an `AmneziaWG` node — stock sing-box and Xray both cannot render it, so the lx sidecar carries it;
/// * an ordinary node whose **stored** backend needs an engine **and is not the Primary on Xray** —
///   the Primary's Xray is started by the coordinator, and a second process for it would be a second
///   tunnel. A Primary on `sing-box-lx` is a sidecar like AWG, because the coordinator has no lx
///   slot.
///
/// `stored_backend` is the row's `runtime_backend`, not `spec.required_backend()`. The two agree for
/// a fresh import; they deliberately differ for a compatibility row, and the stored value is the
/// contract (`ADR-0213`): an XHTTP row imported before iteration 79 keeps the Xray engine that already
/// works for it until the migration can prove Xray cannot render it.
///
/// `None` means the node is compiled straight into the plan's own sing-box config, which is every
/// ordinary protocol and remains the default.
#[must_use]
pub fn sidecar_job_for(
    spec: &neko_domain::ServerSpec,
    stored_backend: neko_domain::RequiredBackend,
    is_primary: bool,
) -> Option<neko_runtime::sidecar::SidecarJob> {
    use neko_domain::RequiredBackend;
    use neko_runtime::sidecar::SidecarJob;
    match spec {
        // The sidecar job is named `Warp` for historical reasons; it carries every Xray
        // WireGuard/MASQUE profile, and the Cloudflare-specific branches ask
        // `WarpSecrets::is_cloudflare` rather than this match.
        neko_domain::ServerSpec::Wg(_) | neko_domain::ServerSpec::Masque(_) => {
            secrets_from_spec(spec).map(|secrets| SidecarJob::Warp(Box::new(secrets)))
        }
        neko_domain::ServerSpec::Awg(node) => Some(SidecarJob::Awg(node.clone())),
        // A `mieru` node is **always** a sidecar, Primary included (`ADR-0251`): the plan's own
        // binary has no such outbound, and the profile is the engine's own JSON. This is the same
        // answer `Lx` gives a Primary, and it is why the coordinator needs no `mieru` slot.
        neko_domain::ServerSpec::Mieru(profile) => {
            Some(SidecarJob::Mieru(Box::new(profile.clone())))
        }
        _ => match stored_backend {
            RequiredBackend::SingBoxLx => Some(SidecarJob::Lx(Box::new(spec.clone()))),
            RequiredBackend::Xray if !is_primary => Some(SidecarJob::Xray(Box::new(spec.clone()))),
            // A stored `mieru` backend belongs to a `Mieru` spec, which is matched above. A row
            // whose column and spec disagree is a storage inconsistency, not a job.
            RequiredBackend::Mieru | RequiredBackend::Xray | RequiredBackend::SingBox => None,
        },
    }
}

#[must_use]
pub fn secrets_from_spec(spec: &neko_domain::ServerSpec) -> Option<WarpSecrets> {
    match spec {
        neko_domain::ServerSpec::Wg(v) => {
            let mut account = v.account.clone();
            // A row imported before the parser learned to keep the file's port (task 6) carries an
            // empty list while its `tunnel` already names the right port. Fill it **only** for a
            // non-WARP peer: a WARP registration deliberately keeps the four advertised ports and a
            // synthetic single port would turn its Cloudflare probe off (`ADR-0154`).
            if account.endpoint_ports.is_empty()
                && account.peer_public_key != neko_domain::WARP_PEER_PUBLIC_KEY
                && v.tunnel.port != 0
            {
                account.endpoint_ports = vec![v.tunnel.port];
            }
            Some(WarpSecrets::WireGuard(WireGuardMaterial {
                account,
                decoy: v.decoy.clone(),
                endpoint: v.tunnel.host.clone(),
            }))
        }
        neko_domain::ServerSpec::Masque(v) => Some(WarpSecrets::Masque(v.account.clone())),
        _ => None,
    }
}

/// The node's own TLS server name, when it carries one (`ADR-0203`).
///
/// A separate reader from [`secrets_from_spec`] because the name is not a secret and is not part of
/// the engine's credential shape: it is a *choice about the network*, and the actor resolves the
/// remaining three levels itself.
#[must_use]
pub fn sni_from_spec(spec: &neko_domain::ServerSpec) -> Option<String> {
    match spec {
        neko_domain::ServerSpec::Masque(v) => v.masque_sni.clone(),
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
    masque_sni: Option<&str>,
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
                .unwrap_or_else(|| neko_runtime::warp::wgconf::own_endpoint_port(&[]));
            let spec = neko_domain::ServerSpec::Wg(neko_domain::WgWarpSpec {
                tunnel: neko_domain::Endpoint {
                    host: material.endpoint.clone(),
                    port,
                },
                account: material.account.clone(),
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
            let spec = neko_domain::ServerSpec::Masque(neko_domain::MasqueWarpSpec {
                tunnel: neko_domain::Endpoint {
                    host,
                    port: neko_runtime::warp::profile::MASQUE_DIAL_PORT,
                },
                account: account.clone(),
                decoy: neko_domain::WarpDecoy::none(),
                // The acquire resolves the name and writes it here (`sni_for_new_node`): a node made
                // while `warp_masque_sni = "yandex.ru"` keeps presenting that name even after the
                // daemon is restarted with a different configuration. The fold passes `None` because
                // the retired catalogue never carried a name; the start-time levels still apply.
                masque_sni: masque_sni.map(str::to_owned),
                source,
            });
            (spec, dedupe_key)
        }
    }
}

const WARP_GROUP_NAME: &str = neko_domain::WARP_GROUP_NAME;
const WARP_LEGACY_PROFILE_NAME: &str = neko_domain::WARP_LEGACY_PROFILE_NAME;

#[cfg(test)]
mod tests {
    use super::*;
    use neko_platform::owner_lock::OwnerKind;

    /// The live record names the attempt that admitted the sidecar, and only a `wg:` one is a
    /// `WireGuard` endpoint the TUN has to exclude. The anycast address is what the sidecar really
    /// dials; the stored `tunnel` is only the sweep's first try (`ADR-0108`, `ADR-0256`).
    #[test]
    fn only_a_wireguard_attempt_answers_a_live_endpoint() {
        let live = |via: &str| LiveSidecar {
            key: "node".into(),
            port: 1234,
            requires_warp_probe: false,
            observe_colo: false,
            via: via.to_owned(),
            colo: None,
        };

        let endpoint = live("wg:8.34.146.44:1074")
            .wireguard_endpoint()
            .expect("a WireGuard attempt names an endpoint");
        assert_eq!(endpoint.host, "8.34.146.44");
        assert_eq!(endpoint.port, 1074);

        assert!(live("h2").wireguard_endpoint().is_none());
        assert!(live("h3").wireguard_endpoint().is_none());
        assert!(
            live("wg:not-an-address:1074")
                .wireguard_endpoint()
                .is_none()
        );
        assert!(
            live("wg:8.34.146.44:not-a-port")
                .wireguard_endpoint()
                .is_none()
        );
        assert!(live("wg:8.34.146.44").wireguard_endpoint().is_none());
        assert!(live("external").wireguard_endpoint().is_none());

        // The list a TUN consumes keeps only the WireGuard records: a MASQUE sidecar's dial is the
        // account's deterministic endpoint and is already covered by `tun_bypass_endpoints`.
        let listed = wireguard_endpoints(&[
            live("wg:8.34.146.44:1074"),
            live("h2"),
            live("external"),
            live("wg:162.159.195.7:2408"),
        ]);
        assert_eq!(listed.len(), 2);
        assert_eq!(listed[0].host, "8.34.146.44");
        assert_eq!(listed[1].port, 2408);
    }

    /// A scratch installation whose runtime directory exists, so `owner_file()` has somewhere to go.
    fn scratch_paths(label: &str) -> (AppPaths, std::path::PathBuf) {
        let root =
            std::env::temp_dir().join(format!("nekotui-warp-{label}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let paths = AppPaths {
            config_dir: root.join("config"),
            data_dir: root.join("data"),
            state_dir: root.join("state"),
            runtime_dir: root.join("runtime"),
            log_dir: root.join("logs"),
        };
        std::fs::create_dir_all(&paths.runtime_dir).expect("create the runtime directory");
        (paths, root)
    }

    fn write_owner(paths: &AppPaths, pid: u32, start_id: &str) {
        let record = neko_platform::OwnerRecord {
            schema: 1,
            instance_id: neko_domain::InstanceId::new(),
            pid,
            process_start_id: start_id.to_owned(),
            owner: OwnerKind::EmbeddedTui,
            started_at_ms: 0,
        };
        std::fs::write(
            paths.owner_file(),
            serde_json::to_vec(&record).expect("serialize the owner record"),
        )
        .expect("write the owner record");
    }

    /// **The invariant this guard must not break.** With nothing else holding the installation the
    /// sweep still runs — an orphan from a crash is a process holding this installation's ports and a
    /// private key on disk, and the common case for a start-up sweep is exactly this one.
    #[test]
    fn a_free_installation_is_reconciled() {
        let (paths, root) = scratch_paths("free");
        assert_eq!(startup_reconcile(&paths), StartupReconcile::Sweep);
        let _ = std::fs::remove_dir_all(root);
    }

    /// An Amnezia export in the WARP group is refused by name and pointed at the right door: the
    /// WARP import reads a `wg-quick` file, and a `vpn://` container list is a different format.
    #[test]
    fn an_amnezia_export_is_not_a_wg_quick_file() {
        let error = vpn_export_refusal("vpn://AAAOvnjatVdtc5s4EP6eX9Hhc")
            .expect("an Amnezia export is refused");
        assert!(
            error.message.contains("not a `wg-quick` profile"),
            "{}",
            error.message
        );
        let detail = error.detail.unwrap_or_default();
        assert!(detail.contains("smart importer"), "{detail}");
        assert!(vpn_export_refusal("[Interface]\nPrivateKey = x\n").is_none());
    }

    /// The caller's **own** record is not somebody else's, so it must not stop the sweep. This is the
    /// arm that would turn a correct guard into a leak: a process that defers to its own owner record
    /// never cleans up after its own crash.
    #[test]
    fn the_callers_own_record_does_not_stop_the_sweep() {
        let (paths, root) = scratch_paths("own");
        write_owner(&paths, std::process::id(), "a start id nobody can match");
        assert_eq!(startup_reconcile(&paths), StartupReconcile::Sweep);
        let _ = std::fs::remove_dir_all(root);
    }

    /// A record this build cannot read is treated as absent — the same reading `OwnerLock::acquire`
    /// already gives the same bytes, and for the same reason: it is a stale file, not a refusal.
    #[test]
    fn an_unreadable_record_does_not_stop_the_sweep() {
        let (paths, root) = scratch_paths("unreadable");
        std::fs::write(paths.owner_file(), b"not json").expect("write");
        assert_eq!(startup_reconcile(&paths), StartupReconcile::Sweep);
        let _ = std::fs::remove_dir_all(root);
    }

    /// A generated node's name carries a four-character device code, so several obtained configs are
    /// distinguishable; an import with no device id keeps the plain name (`ADR-0117`).
    #[test]
    fn a_generated_name_carries_the_device_code() {
        assert_eq!(
            named_with_device("WARP (WireGuard)", "8f3d0b12-0000-4000-8000-000000000001"),
            "WARP 8f3d (WireGuard)"
        );
        assert_eq!(
            named_with_device("WARP (MASQUE)", "dev-0001"),
            "WARP dev0 (MASQUE)"
        );
        // Case is normalised, so the same device reads the same however the API spelled it.
        assert_eq!(device_code("A1B2C3"), "a1b2");
        // A `wg-quick` import carries no device id, so the plain name survives untouched.
        assert_eq!(
            named_with_device("WARP (WireGuard)", ""),
            "WARP (WireGuard)"
        );
        // An imported **device** has the synthetic `import:<digest>` identity: the branch word is
        // not a code, so the name takes the digest's first characters.
        assert_eq!(device_code("import:a1b2c3d4e5f60718"), "a1b2");
        assert_eq!(
            named_with_device("WARP (WireGuard)", "import:a1b2c3d4e5f60718"),
            "WARP a1b2 (WireGuard)"
        );
    }

    /// Cloudflare is deliberately off today: the switch exists so a blocked network changes a value,
    /// not the request path (`ADR-0261`).
    #[test]
    fn cloudflare_manipulation_is_off_unless_the_switch_says_on() {
        for value in [
            None,
            Some("0"),
            Some("false"),
            Some("off"),
            Some("no"),
            Some(""),
        ] {
            assert_eq!(warp_manipulation(value), Manipulation::None, "{value:?}");
        }
        for value in ["1", "true", "on", "yes", " ON "] {
            assert_eq!(
                warp_manipulation(Some(value)),
                Manipulation::NoSni,
                "{value}"
            );
        }
    }
}

#[cfg(test)]
mod spec_key_tests;
