use crate::{
    backup::{
        BACKUP_APP, BACKUP_FORMAT, BACKUP_SCHEMA, BACKUP_VERSION, BackupGroup, BackupProfile,
        BackupServer, BackupSubscription, ConfigBackupV1, RestoreDocument, parse_restore,
    },
    catalog::CatalogHandle,
    dns::DnsGuardAction,
    event_hub::EventHub,
    import_registry::ImportRegistry,
    operation_registry::OperationRegistry,
    subscription_service,
    test_scheduler::TestScheduler,
    zapret::{ZapretCatalog, ZapretExitTarget},
};
use futures_util::{StreamExt, stream};
use neko_domain::{
    AppliedConnection, AuxKeyIntent, BackendMode, BootstrapSnapshot, CatalogReason,
    CatalogSnapshot, ConfigImportResult, DesiredRuntime, DiagnosticsSnapshot, Endpoint, ErrorCode,
    Event, GroupId, GroupKind, GroupSummary, ImportWarning, InfoSnapshot, InstanceId,
    MegaKeyIntent, OperationId, OperationKind, OperationSnapshot, OperationState, Profile,
    ProfileId, PublicError, RuntimeCompatibility, RuntimeConnection, RuntimeFlowSummary,
    RuntimeSlot, RuntimeSnapshot, RuntimeStatus, ServerDetails, ServerId, ServerPatch,
    ServiceAction, ServiceSnapshot, SourceKind, SourceMeta, SplitRule, StatusSnapshot,
    SystemProxySnapshot, SystemProxyStatus, TestOrder, TestProgressSummary, TestStatus,
    TrafficPoint, TrafficScope, ZapretStrategyId, ZapretStrategySummary,
};
// `ServerSpec` is named by `ensure_sidecar_for`'s signature and by the WARP bridge, so it is imported
// once here rather than written as a fully-qualified path at the uses.
use neko_domain::{ChainHop, ChainRoute, ServerSpec};
use neko_import::{preview_text, source::SourceLimits};
use neko_platform::{AppConfig, AppPaths, NativeSystemProxy, ProxySnapshot, SystemProxyBackend};
use neko_runtime::{RuntimeHandle, ServerTestMode, ports};
use neko_store::{DbHandle, SpeedSample, StoredServer, SystemProxyPersistedState};

// The WARP engine handle this file owns for the life of the process (`ADR-0080` decision 2). The
// acquire surface and the `impl AppService` methods that drive it live in `warp.rs` since iteration
// 100's stage 2a.
use crate::warp::{WarpEngineContext, WarpEngineHandle};
use neko_runtime::warp::profile::WarpSecrets;
use sha2::{Digest, Sha256};
use std::{
    collections::{HashMap, HashSet},
    net::{IpAddr, Ipv4Addr, SocketAddr},
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU8, Ordering},
    },
    time::{Duration, Instant},
};
use tokio::sync::{Mutex, Semaphore};
use tokio_util::sync::CancellationToken;

const LATENCY_TEST_PARALLELISM: usize = 32;

/// Where a snapshot restore is, for the two questions that depend on it (snapshot handbook §11.1).
///
/// # Why this is not just a `bool`
///
/// The interesting boundary is not "is a restore running" but "may it still be cancelled": up to
/// `T5` the transaction has only *stopped* things it can put back, and after `T6` it has begun an
/// apply the coordinator owns. A single flag would answer the first question and force the cancel
/// path to re-derive the second — and the derivation is exactly the rule (`§9.2a`) that must not
/// live in two places.
///
/// `Done` is where the value rests outside a restore, so "no restore is running" is a stage rather
/// than a `None`: a reader asks `stage() != Done` and never has to handle an absent value.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub(crate) enum LayerStage {
    /// No restore is running. The resting state.
    Done = 0,
    /// Fact-gathering and rollback snapshotting — nothing has been applied yet.
    Planning = 1,
    /// The zapret preparation (`T4`) and the target build (`T5`) — still cancellable.
    Stopping = 2,
    /// `apply_runtime` has been called (`T6`); a cancel is refused (`§9.2a`).
    Applying = 3,
}

impl LayerStage {
    pub(crate) const fn from_u8(raw: u8) -> Self {
        match raw {
            1 => Self::Planning,
            2 => Self::Stopping,
            3 => Self::Applying,
            _ => Self::Done,
        }
    }

    /// Whether a restore in this stage may still be cancelled (`§9.2a`).
    pub(crate) const fn is_cancellable(self) -> bool {
        matches!(self, Self::Planning | Self::Stopping)
    }
}
const SPEED_TEST_PARALLELISM: usize = 3;
const TEST_PROGRESS_BATCH: u64 = 32;
const TEST_PROGRESS_MAX_DELAY: Duration = Duration::from_millis(100);
/// How long a sweep may go without **one** probe finishing before it is treated as wedged.
///
/// Every probe is bounded by its own budgets (sidecar start at most 40 s, a latency probe 11 s, a
/// speed session 12 s), but a future can still be dropped or parked by a bug in a dependency. The
/// watchdog is the difference between a sweep that reports "interrupted" and one that leaves the
/// footer at `0` and the rows at `testing…` forever — the failure mode reported in iteration 106.
/// It is deliberately generous: with the global budget, a whole batch of sixteen probes shares the
/// same window, and a WARP start can spend most of a minute before its first verdict.
const TEST_STALL_TIMEOUT: Duration = Duration::from_secs(150);

/// Whether an observed live colo is a new value this process has not written yet (`ADR-0219`).
///
/// `None` means "nothing written by this process yet", so the first observation is always stored.
/// The comparison is the whole load gate: the same code must cost no database write on the 20 s
/// supervision pass, and a code that actually changed must be written once.
fn live_colo_changed(known: Option<&str>, observed: &str) -> bool {
    known != Some(observed)
}

/// The colo a supervisor report may publish (`ADR-0224`).
///
/// Only a trace that says the request came through the tunnel names the tunnel's egress. A
/// `warp=off` body is a good HTTP answer from some other path, and publishing its edge would put a
/// code on the row that the tunnel never exited through — the same rule `record_warp_colo` applies.
fn observed_colo(report: &neko_domain::WarpProbeReport) -> Option<String> {
    report.is_success().then(|| report.colo.clone()).flatten()
}

/// The scope a zapret sweep is busy on, for [`OperationRegistry::begin_test`]'s mutual exclusion.
///
/// One scope for the whole machine rather than one per group, because the raw tier is one per
/// machine: two sweeps over two groups would still be restarting the same engine under each other,
/// so scoping this per group would let exactly the interference through that the scope exists to
/// prevent.
/// One probe's ownership of a global measurement slot and of a node key (`ADR-0262`).
///
/// The guard is the lifecycle, not a comment: acquiring it waits for the process-wide budget, marks
/// the node as measured by a live probe, and dropping it gives the slot back and releases the node's
/// sidecar when this was the last owner. That is what makes the release correct on **every** exit —
/// a normal verdict, an early `return`, a cancellation, and a panic — without every branch of a
/// 300-line probe remembering to do it.
///
/// The engine of a node is needed only while its probe runs. Keeping it until the whole sweep ends is
/// what once left up to 390 `xray`/`sing-box-lx` processes running at once (`ADR-0244`); keeping it
/// after a panic is how a cancelled sweep left 32 test proxies and 22 sidecars behind (iteration 106).
pub(crate) struct ProbeLease {
    app: AppService,
    id: ServerId,
    /// The slot is held for the whole probe: the sidecar start, the test proxy and the measurement.
    _permit: tokio::sync::OwnedSemaphorePermit,
}

impl ProbeLease {
    /// Wait for a global slot and claim `id` for this probe.
    pub(crate) async fn acquire(app: &AppService, id: ServerId) -> Self {
        let permit = app.inner.tests.acquire().await;
        app.inner.tests.enter(id).await;
        Self {
            app: app.clone(),
            id,
            _permit: permit,
        }
    }
}

impl Drop for ProbeLease {
    fn drop(&mut self) {
        let Ok(handle) = tokio::runtime::Handle::try_current() else {
            return;
        };
        let app = self.app.clone();
        let id = self.id;
        // `Drop` cannot await. A release is one command to the sidecar actor, so handing it to the
        // runtime is exact rather than a best-effort: the task runs before this probe's slot matters
        // to anyone else, and a shutdown that drops the task leaves the startup sweep as the backstop.
        handle.spawn(async move {
            if app.inner.tests.leave(id).await {
                app.release_probe_sidecar(id).await;
            }
        });
    }
}

/// The terminal-state guarantee for one sweep (`ADR-0263`).
///
/// A sweep can leave its loop in four ways: it completes, the user cancels it, a probe exceeds the
/// stall watchdog, or the task unwinds on a panic. Only the first one has a natural place to write
/// the final message, clear the rows the sweep painted `testing…`, and stop the engines it started.
/// The guard makes that code run on the other three as well: dropping it without [`disarm`] asks the
/// service to end the operation and release the sweep's resources.
///
/// This is a guard rather than a `match` around the loop because the early `return`s inside the loop
/// are the bug this iteration removes: `if cancellation.is_cancelled() { return; }` used to skip
/// both the operation's `finish` and every child's stop.
///
/// [`disarm`]: Self::disarm
pub(crate) struct SweepGuard {
    app: AppService,
    operation: OperationId,
    ids: Vec<ServerId>,
    message: String,
    /// The same token every probe and every bulk `UpSpec` of this sweep carries (`ADR-0263`).
    ///
    /// Cancelled only when the sweep ends abnormally: queued starts then answer `Cancelled` before
    /// spending a WARP budget, and an in-progress engine start stops through `RunningSidecar::start`'s
    /// own cancellation check. Without it, sixteen queued WARP starts could keep the actor busy for
    /// minutes after the sweep was already gone.
    cancellation: CancellationToken,
    armed: bool,
}

impl SweepGuard {
    pub(crate) fn new(
        app: &AppService,
        operation: OperationId,
        ids: Vec<ServerId>,
        message: impl Into<String>,
        cancellation: CancellationToken,
    ) -> Self {
        Self {
            app: app.clone(),
            operation,
            ids,
            message: message.into(),
            cancellation,
            armed: true,
        }
    }

    /// The sweep reached its own end and has written its terminal state already.
    pub(crate) fn disarm(mut self) {
        self.armed = false;
    }
}

impl Drop for SweepGuard {
    fn drop(&mut self) {
        if !self.armed {
            return;
        }
        self.cancellation.cancel();
        let Ok(handle) = tokio::runtime::Handle::try_current() else {
            return;
        };
        let app = self.app.clone();
        let operation = self.operation;
        let ids = std::mem::take(&mut self.ids);
        let message = std::mem::take(&mut self.message);
        handle.spawn(async move {
            app.end_interrupted_sweep(operation, ids, message).await;
        });
    }
}

/// An interactive connect's claim on the sidecar it just started (`ADR-0262`).
///
/// [`AppService::connect_primary`] and [`AppService::toggle_aux_locked`] start the engine before the
/// plan that owns it is published. A probe that finishes in that window must not stop the engine the
/// connect is about to dial, so the key is pinned for the whole preparation and dropped on every
/// exit. The pin is also part of [`AppService::plan_sidecar_keys`], which is what the per-probe release
/// and every sweep-end retain consult.
pub(crate) struct SidecarPin {
    app: AppService,
    id: ServerId,
}

impl SidecarPin {
    pub(crate) fn acquire(app: &AppService, id: ServerId) -> Self {
        *app.inner
            .pinned_sidecars
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .entry(id)
            .or_insert(0) += 1;
        Self {
            app: app.clone(),
            id,
        }
    }
}

impl Drop for SidecarPin {
    fn drop(&mut self) {
        let mut pinned = self
            .app
            .inner
            .pinned_sidecars
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        match pinned.get_mut(&self.id) {
            Some(count) if *count > 1 => *count -= 1,
            Some(_) => {
                pinned.remove(&self.id);
            }
            None => {}
        }
    }
}

/// The sidecar keys a per-probe release must keep: the applied plan's own, plus every probe still
/// running (`ADR-0244`).
///
/// Kept as a named function rather than inlined into [`AppService::retain_warp_sidecars`] because it
/// is the one line that decides what survives: dropping a plan key stops a tunnel the user is using,
/// and dropping an in-flight key stops the engine a probe is about to dial. Both are silent until the
/// next failed request, so the union is pinned by a test.
#[must_use]
pub(crate) fn sidecar_keep_set(plan: Vec<String>, in_flight: Vec<String>) -> Vec<String> {
    let mut keep = plan;
    for key in in_flight {
        if !keep.contains(&key) {
            keep.push(key);
        }
    }
    keep
}

pub(crate) const ZAPRET_SWEEP_SCOPE: &str = "zapret:sweep";

/// The strategies a sweep will walk: `start_strategy` and everything after it in catalog order.
///
/// The walk is "from the cursor down" because that is how the user aims it — the rows below the
/// cursor are the ones they have not settled on yet — and it is deliberately **not** "the whole
/// catalog": sweeping 22 strategies restarts the engine 22 times, and the cursor is the only
/// selection the view has.
///
/// Selectors are ids rather than names, and that is not a detail: `ZapretCatalog::duplicated_names`
/// exists because a name can be held by more than one strategy, and a name is refused as a selector
/// in exactly that case. A sweep that built its list from names would fail partway through on a
/// catalog the user can legitimately have.
///
/// # Errors
///
/// [`ErrorCode::NotFound`] when there is nothing to sweep, with the fix in the detail — an empty
/// catalog is a legitimate state, not a broken one, and it is the state a fresh install is in.
pub(crate) fn zapret_sweep_selectors(
    catalog: &ZapretCatalog,
    start_strategy: Option<ZapretStrategyId>,
) -> Result<Vec<String>, PublicError> {
    let strategies = catalog.strategies();
    if strategies.is_empty() {
        return Err(
            PublicError::new(ErrorCode::NotFound, "no zapret strategies to test")
                .detail("the catalog is empty; import one with `nekotui zapret import <file.bat>`"),
        );
    }
    let from = match start_strategy {
        Some(id) => strategies
            .iter()
            .position(|strategy| strategy.id == id)
            .ok_or_else(|| {
                PublicError::new(
                    ErrorCode::NotFound,
                    "that strategy is no longer in the catalog",
                )
                .detail("re-read the list and try again")
            })?,
        None => 0,
    };
    Ok(strategies[from..]
        .iter()
        .map(|strategy| strategy.id.to_string())
        .collect())
}

/// The patch that marks `strategy` as being measured *right now*, before it is measured.
///
/// The strategy-row half of what the latency test does with `TestStatus::Running`, and a free
/// function for the same reason [`zapret_sweep_selectors`] is one: the two things about it that are
/// load-bearing are invisible when they are wrong, and pinning them needs no `AppService`.
///
/// * **The revision is the row's own, not a new one.** Nothing is written here — this is a statement
///   about what this process is doing, not an observation — so moving the revision would make the
///   row claim a change no store made. It also has to be the *current* revision rather than any
///   older one, because `apply_zapret_strategy_patch` refuses a patch older than the row it lands on;
///   an equal revision is accepted, which is what lets an announcement through at all.
/// * **The degree is cleared.** The degree is the numbers a verdict was judged from, and a row
///   showing the previous run's `9/9` next to `testing…` is the disagreement between a verdict and
///   its numbers that the degree exists to remove — arriving through the one event that has none.
pub(crate) fn zapret_testing_patch(strategy: &ZapretStrategySummary) -> Event {
    Event::ZapretStrategyChanged {
        id: strategy.id,
        update_rev: strategy.update_rev,
        outcome: Some(neko_domain::TestOutcome::Testing),
        degree: None,
    }
}

#[derive(Debug, Clone)]
pub struct AppServiceConfig {
    pub mode: BackendMode,
    pub app_version: String,
    pub sing_box_version: Option<String>,
    pub xray_version: Option<String>,
    pub instance_id: InstanceId,
    pub paths: AppPaths,
    /// The configuration the process loaded, including this run's environment overrides.
    ///
    /// It is also where the restore policy lives (`restore_on_start`), deliberately **not** as a
    /// field of its own on this struct: the binary resolves it once in `AppConfig::load_or_create` —
    /// the stored policy, overridden for one run by `NEKOTUI_RESTORE` — and every reader in this
    /// crate takes it from here, so the daemon and the interface cannot answer differently. A copy
    /// on this struct would be a copy that can disagree the moment the install path writes the
    /// policy back.
    pub app_config: AppConfig,
    pub recover_runtime: bool,
    /// The container runtime the exit tier must use, exactly as `NEKOTUI_CTR_RUNTIME` names it, or
    /// `None` to detect one.
    ///
    /// Resolved **once** at the binary's edge and carried here so that the interface, the daemon and
    /// the CLI — three processes built from this one struct — cannot read a single environment
    /// variable at three instants and disagree about which daemon holds the exits; and so a test can
    /// name a runtime that resolves to nothing and see the machine a runtime-free user has, rather
    /// than reaching the developer's live daemon (`ADR-0150`, `Carrier::detect_with`).
    pub zapret_runtime: Option<String>,
    /// How `xray` is found — the engine behind **both** WARP transports (`ADR-0099`, `ADR-0203`).
    ///
    /// Passed in rather than built here for the same reason `RuntimeManager::spawn` takes
    /// `sing_box`/`xray`: the install root and `release_mode` are properties of the **binary**, and a
    /// control layer that re-derived them would be a second source of truth for "is this a release".
    ///
    /// Gated with the rest of the subsystem (`ADR-0084`): a struct whose fields depend on a feature is
    /// the cost of not shipping a resolver for a subsystem that is compiled out.
    pub warp_xray_resolver: neko_runtime::XrayResolver,
}

#[derive(Clone)]
pub struct AppService {
    /// `pub(crate)` so the sibling `layer` module can reach the facts a restore transaction needs
    /// (`snapshot handbook §11.3`). Nothing outside this crate can see it, and no other widening is
    /// permitted by the feature.
    pub(crate) inner: Arc<Inner>,
}

pub(crate) struct Inner {
    pub(crate) cfg: AppServiceConfig,
    pub(crate) db: DbHandle,
    /// `pub(crate)` because the sibling `warp` module's `impl AppService` block reaches for it after
    /// iteration 100 split that block out of `app.rs`. Narrower than the other fields it needs is not
    /// possible: an inherent impl in another module is still outside this module's privacy.
    pub(crate) catalog: CatalogHandle,
    pub(crate) runtime: RuntimeHandle,
    /// The WARP sidecar's owner. One per process, spawned in [`AppService::new`]: an actor built per
    /// call would be two actors on one runtime directory. It is a handle, not the service —
    /// [`WarpAcquire`] is built per call the way every other service here is.
    ///
    /// Gated with the subsystem it owns (`ADR-0084`). Note the asymmetry with [`Inner::cfg`]'s
    /// `warp_xray_resolver`: that one is a *fact the binary resolved*, this one is the *process*.
    pub(crate) warp: WarpEngineHandle,
    pub(crate) events: EventHub,
    imports: ImportRegistry,
    pub(crate) operations: OperationRegistry,
    /// The process-wide measurement budget (`ADR-0262`). One per runtime: the descriptors and child
    /// processes it protects belong to the machine, not to a group.
    pub(crate) tests: TestScheduler,
    /// Sidecars an interactive connect has started but the plan that will own them is not published
    /// yet (`ADR-0262`).
    ///
    /// A connect starts the sidecar **before** it updates `desired`, because the plan apply dials the
    /// row and needs the listener. A probe finishing in that window would otherwise see the node
    /// outside the plan and stop the engine the connect is about to use. The pin is a refcount and is
    /// released by RAII, so every refusal and error path closes it.
    pub(crate) pinned_sidecars: std::sync::Mutex<HashMap<ServerId, usize>>,
    http: reqwest::Client,
    parse_jobs: Arc<Semaphore>,
    /// The host-side publication of LAN-shared exit ports (`ADR-0159`).
    ///
    /// One per process because it owns listening sockets, and a second set would fight the first over
    /// the same address and port. Reconciled from [`AppService::zapret_exits`], which is the read every
    /// surface already makes — so the publication is a function of the exit list rather than another
    /// piece of state that can drift from it.
    pub(crate) exit_lan: neko_runtime::zapret::LanPublisher,
    /// The snapshot layer's mutual exclusion (`§11.2`). One per process, held for the whole of a
    /// capture and for the whole of a restore, and *checked* — never awaited — by every public
    /// runtime mutator. `G-4`: a lock taken with `lock().await` from an HTTP handler or from the
    /// render thread would be the freeze this product has spent three iterations removing.
    pub(crate) layer_gate: Arc<Mutex<()>>,
    /// The restore's stage, so the cancel path and the interface can ask "may this still be
    /// cancelled" without holding the gate.
    pub(crate) layer_stage: Arc<AtomicU8>,
    /// Whether the daemon's own observation of the live state is paused (iteration 63).
    ///
    /// Set for the whole of a graceful teardown, and that is the only writer. Without it the macOS
    /// and Linux shutdown path — SIGTERM → `stop_runtime` → an empty runtime — would rewrite the auto
    /// snapshot to "nothing was connected" on every reboot, and the next boot would have nothing to
    /// bring back; Windows, which skips the graceful stop (`ADR-0163`), would keep it. The same
    /// product behaving differently per platform for a reason nobody chose is exactly what this flag
    /// removes. It is *not* set by a user's disconnect: that is a state the next start must respect.
    pub(crate) auto_capture_suspended: AtomicBool,
    /// The acquire panel's scan cancel flag (`ADR-0217`).
    ///
    /// One flag for the one scan a desktop user can be running. A scan is a user action, not a
    /// background service, so a queue of them would be a feature nobody asked for; a second scan
    /// while one runs is refused by the panel, and the flag is reset at each start. `Esc` on the
    /// panel sets it, and the scan loop checks it between candidates and stops every `scan:` key.
    pub(crate) warp_scan_cancel: Arc<AtomicBool>,
    /// The last live `colo` this process wrote to the row, by node (`ADR-0219`).
    ///
    /// A plain `std` mutex because nothing awaits while it is held: it is read to decide whether a
    /// database write is needed, and written after that write returns. Without it the 20 s supervisor
    /// would rewrite the same code on every pass; with it, the steady state is zero writes and a
    /// connect that observes a new code pays exactly one.
    pub(crate) live_colos: std::sync::Mutex<HashMap<ServerId, String>>,
    /// The read-modify-write gate every **public** runtime move is taken under
    /// (`nekotui-lan-share-implementation-handbook-v1.md` `D-05`, §8.2).
    ///
    /// # Why a gate and not a `try_lock`
    ///
    /// Every move here reads the plan, changes one field and applies it — `desired.share_lan` for the
    /// LAN key, `desired.tun_enabled` for TUN, the connection list for a connect. Two of them running
    /// concurrently read the *same* plan and the second writes a plan that never saw the first's
    /// change, so one of the two user actions is silently lost. `ensure_runtime_free` does not cover
    /// this: it `try_lock`s [`Self::layer_gate`] and drops the guard on the next line, so it answers
    /// "is a snapshot operation running" and nothing else.
    ///
    /// # Why it waits instead of refusing
    ///
    /// A refusal would be visible to the user as a failed keypress for an operation that is merely
    /// queued behind another — and the two moves are ordered by the user's own presses, so the second
    /// is the one they meant to happen second. `D-05` accepts the serialisation cost for that reason.
    ///
    /// # The lock order, and the deadlock it prevents
    ///
    /// `layer_gate` (checked, never held) → `move_gate`. `move_gate` is **never** taken while
    /// `layer_gate` is held: the restore transaction holds `layer_gate` for its whole duration and
    /// calls the internal apply paths directly, so a restore that took this gate would deadlock
    /// against a move that is waiting for the restore to finish. The rule is enforced by construction
    /// rather than by a check — the restore never calls a public move.
    pub(crate) move_gate: Mutex<()>,
}

impl std::fmt::Debug for AppService {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AppService")
            .field("instance_id", &self.inner.cfg.instance_id)
            .finish_non_exhaustive()
    }
}

/// What [`AppService::load_runtime_specs`] produces: the plan's specs, and the tunnel endpoints the
/// capturing TUN must keep out of its own route (`ADR-0120`).
///
/// A named struct rather than a `(map, vec)` pair because the two halves are produced at different
/// moments and mean different things. The endpoints are read off the **stored** specs, which the
/// bridging replaces one line later; the specs are what survives that replacement. A tuple would
/// read as "the same information twice", which is exactly the mistake the ordering exists to avoid.
struct LoadedRuntimeSpecs {
    /// The specs the plan is compiled from — a loopback SOCKS dial for every WARP node (`ADR-0117`).
    specs: HashMap<ServerId, neko_domain::ServerSpec>,
    /// The plan entries that are bridges to a sidecar this process owns (`CD-04`). Empty in a build
    /// without the `warp` feature, where no such bridge can exist, and for a plan of ordinary nodes.
    sidecar_nodes: Vec<ServerId>,
    /// The bridge nodes whose engine forwards a destination name rather than resolving it locally
    /// (`ADR-0251`). Its one reader is the compiler's `action:"resolve"` decision.
    name_forwarding_sidecars: Vec<ServerId>,
    /// The far side of each WARP node's own tunnel, in connection order and **possibly repeating**:
    /// two rows may name one endpoint, and the compiler is where the list is sorted and
    /// deduplicated. Empty for a plan of ordinary servers, which is what keeps the TUN's config
    /// byte-identical to before.
    tun_route_exclude_endpoints: Vec<Endpoint>,
}

/// What a LAN-sharing move is asked to do (`nekotui-lan-share-implementation-handbook-v1.md` `D-02`,
/// `D-03`).
///
/// Two arms rather than a `bool`, because the two callers mean different things by the same field.
/// The modal and the API state an **absolute** intent — "share this" or "stop sharing this" — because
/// they act on the applied state the user is looking at, which may have moved since. The `_` key means
/// "the other one", relative to the plan the daemon holds **right now**, which is the meaning that key
/// has always had.
///
/// `Flip` is resolved inside the move gate against a freshly read plan, and that is the whole reason
/// the arm exists rather than the caller reading `desired` itself: a flip computed outside the gate
/// would be computed against a plan another move is about to replace, which is the lost update the
/// gate exists to prevent.
#[derive(Debug, Clone, Copy)]
enum LanIntent {
    /// An absolute intent: the Share modal, and `POST /v1/runtime/lan/set`.
    Set(bool),
    /// `_`: the other of whatever the plan currently holds.
    Flip,
}

impl AppService {
    pub async fn new(
        cfg: AppServiceConfig,
        db: DbHandle,
        runtime: RuntimeHandle,
    ) -> Result<Self, PublicError> {
        let events = EventHub::spawn(cfg.instance_id);
        // A measurement does not survive the process making it (`ADR-0263`). A crash, a force-quit or
        // a sweep that ended abnormally can leave rows persisted as `running`; on the next start they
        // would read as `testing…` with no operation behind them. Clearing them is a repair, not a
        // verdict: `unknown` means "not measured by this process", which is exactly true.
        match db.reset_running_tests().await {
            Ok(0) => {}
            Ok(count) => {
                events
                    .log(
                        "debug",
                        format!(
                            "cleared {count} stale `running` test status(es) from the previous run"
                        ),
                    )
                    .await;
            }
            Err(error) => {
                events
                    .log(
                        "warn",
                        format!(
                            "stale test statuses could not be cleared: {}",
                            error.message
                        ),
                    )
                    .await;
            }
        }
        // The WARP engine's context needs the paths, the database and the configuration, all of which
        // the caller has already resolved — so it is built here, where the one owner of those facts
        // lives, rather than being re-derived by every service that needs it.
        //
        // One actor per process (`ADR-0254`): it is a handle, not the service — `WarpAcquire` is
        // built per call the way every other service here is.
        let warp = WarpEngineHandle::spawn(WarpEngineContext {
            paths: cfg.paths.clone(),
            xray: cfg.warp_xray_resolver.clone(),
            cfg: cfg.app_config.clone(),
        });
        let this = Self {
            inner: Arc::new(Inner {
                cfg,
                db,
                catalog: CatalogHandle::spawn(),
                runtime,
                warp,
                events,
                imports: ImportRegistry::spawn(),
                operations: OperationRegistry::spawn(),
                tests: TestScheduler::default(),
                http: subscription_service::client()?,
                parse_jobs: Arc::new(Semaphore::new(2)),
                exit_lan: neko_runtime::zapret::LanPublisher::new(),
                layer_gate: Arc::new(Mutex::new(())),
                layer_stage: Arc::new(AtomicU8::new(LayerStage::Done as u8)),
                auto_capture_suspended: AtomicBool::new(false),
                warp_scan_cancel: Arc::new(AtomicBool::new(false)),
                live_colos: std::sync::Mutex::new(HashMap::new()),
                pinned_sidecars: std::sync::Mutex::new(HashMap::new()),
                move_gate: Mutex::new(()),
            }),
        };
        // Subscribe before any recovery/apply work so early sing-box startup output cannot be
        // lost between process spawn and the TUI event subscription.
        this.spawn_runtime_log_bridge();
        this.spawn_runtime_journal_bridge();
        if let Some(group) = this.inner.db.current_group().await? {
            this.reload_catalog(group, CatalogReason::GroupSwitch)
                .await?;
        }
        // Persisted selection and live runtime are intentionally different state. Embedded TUI
        // startup has already terminated stale owned children in `recover_before_runtime_start`;
        // replaying the old desired state here would turn remembered intent into a new live
        // connection and make `+`/`*` indistinguishable to the user. A daemon, by contrast, is a
        // continuity owner and may re-apply persisted desired runtime after safe crash recovery.
        if this.inner.cfg.mode == BackendMode::Embedded
            && let Ok(persisted) = this.inner.db.load_runtime_state().await
            && persisted.desired.is_some()
        {
            this.inner
                .db
                .clear_runtime_desired(persisted.generation)
                .await?;
            this.inner
                        .events
                        .log(
                            "debug",
                            "embedded startup cleared stale desired runtime; persisted server selection is unchanged",
                        )
                        .await;
        }
        // The iteration-39 fold (`ADR-0117`): an old installation's profiles become self-contained
        // nodes before anything else reads the WARP group. Idempotent; failure defers to the next
        // start rather than blocking startup.
        match this.warp_acquire().fold().await {
            Ok(0) => {}
            Ok(count) => {
                this.inner
                    .events
                    .log(
                        "event",
                        format!("WARP fold: {count} profile(s) became self-contained nodes"),
                    )
                    .await;
            }
            Err(error) => {
                this.inner
                    .events
                    .log("warn", format!("WARP fold deferred: {}", error.message))
                    .await;
            }
        }
        if this.inner.cfg.recover_runtime {
            // The two passes that are **cleanup**, not restoration, and that run under every policy:
            // a system proxy we own but cannot serve is put back, and a resolver we own that is not
            // answering is rolled back. Both leave the machine as the user left it *minus* something
            // that would be broken — which is not the same act as bringing a tunnel back.
            this.recover_system_proxy_journal().await;
            // The resolver's own boot pass, and it is the **guard's** pass rather than a bespoke
            // recovery, because §D8 makes them one rule: roll back a setting we own that the
            // resolver cannot serve, re-arm one the user asked for and that *can* serve. At this
            // instant the container is almost never up yet, so the rollback half is what runs — the
            // mirror file is what makes it immediate. The **re-arm** is the startup restore's last
            // step (`auto_layer::rearm_resolver`), which waits for the container runtime instead of
            // giving up on it; this pass is not repeated on a timer, because there is no timer.
            if let Ok(outcome) = this.dns_guard_once().await
                && outcome.action != DnsGuardAction::Idle
            {
                this.inner
                    .events
                    .log(
                        "warn",
                        format!(
                            "dns boot pass: {}",
                            outcome
                                .snapshot
                                .message
                                .as_deref()
                                .unwrap_or("state changed")
                        ),
                    )
                    .await;
            }
            // The restore itself (iteration 63). One ordered path for both modes and every policy:
            // containers → tunnels (Primary, chain, AUX, exits, proxy) → resolver, with the container
            // runtime waited for rather than assumed. Spawned, so the interface is usable while a
            // `colima start` is still running.
            this.spawn_startup_restore();
        }
        this.inner
            .events
            .emit(Event::BackendReady {
                instance_id: this.inner.cfg.instance_id,
            })
            .await;
        this.inner
            .events
            .log(
                "success",
                format!("backend ready ({:?})", this.inner.cfg.mode),
            )
            .await;
        this.spawn_runtime_event_bridge();
        this.spawn_zapret_event_bridge();
        // Every node kind, not only a WARP sidecar: the plan's own upstream is asked whether it
        // still carries traffic, and a plan that is desired but not applied is restarted.
        this.spawn_upstream_supervisor();
        this.spawn_connection_observer();
        this.spawn_sidecar_supervisor();
        this.spawn_traffic_collector();
        // The daemon's own observation of what is live (iteration 63). Daemon mode only, and spawned
        // after every bridge so the first capture sees the state the startup restore left behind.
        this.spawn_auto_capture();
        Ok(this)
    }

    #[must_use]
    pub fn events(&self) -> EventHub {
        self.inner.events.clone()
    }

    /// The restore's current stage (snapshot handbook §11.1).
    pub(crate) fn layer_stage(&self) -> LayerStage {
        LayerStage::from_u8(self.inner.layer_stage.load(Ordering::SeqCst))
    }

    /// Publish the restore's stage.
    pub(crate) fn set_layer_stage(&self, stage: LayerStage) {
        self.inner.layer_stage.store(stage as u8, Ordering::SeqCst);
    }

    /// The barrier every public runtime mutator passes before it changes anything (`§11.2` `G-2`).
    ///
    /// It **tries** the gate and releases it immediately: the question is "is a snapshot operation
    /// running", not "may I hold the gate". Awaiting it would be the freeze `G-4` forbids, and
    /// holding it would deadlock the mutator against itself the moment it is called from inside a
    /// restore — which is why the restore's own paths call the internal functions instead (`§11.3`).
    ///
    /// # Errors
    ///
    /// [`ErrorCode::RuntimeBusy`] while a capture or a restore holds the gate.
    pub(crate) fn ensure_runtime_free(&self) -> Result<(), PublicError> {
        match self.inner.layer_gate.try_lock() {
            Ok(guard) => {
                drop(guard);
                Ok(())
            }
            Err(_) => Err(PublicError::new(
                ErrorCode::RuntimeBusy,
                "a snapshot operation is already running",
            )
            .detail("wait for the snapshot operation to finish, then try again")
            .retryable(true)),
        }
    }

    #[must_use]
    pub fn info(&self) -> InfoSnapshot {
        InfoSnapshot {
            api_major: 1,
            // `2` since the snapshot layer: the minor version is what a client reads to know whether
            // the `layer` capability it is about to use exists (snapshot handbook §10.3). A minor
            // bump is the contract for an additive change, and every layer route is additive.
            //
            // `3` since LAN sharing (`D-17`, `R-09`): `POST /v1/runtime/lan/set` is a new route and
            // `lan_share` is a new capability, and neither removes the old `/v1/runtime/lan` route or
            // its meaning — an older client keeps working against this daemon unchanged.
            api_minor: 3,
            app_version: self.inner.cfg.app_version.clone(),
            instance_id: self.inner.cfg.instance_id,
            capabilities: vec![
                "sse".into(),
                "tun".into(),
                "aux".into(),
                "profiles".into(),
                "import_preview".into(),
                "subscriptions".into(),
                "system_proxy".into(),
                "dns".into(),
                "traffic".into(),
                "bulk_mutations".into(),
                // Snapshot handbook §10.3: the interface must see this before it shows the restore
                // hint or reacts to `f`/`F` against a daemon, so that an older daemon's silence is
                // "the feature is not there" rather than a key that appears to do nothing.
                "layer".into(),
                // `D-17`: the Share modal is shown only when the owner announces this. The name is
                // `neko_domain::CAP_LAN_SHARE`, defined once, and `scripts/verify-static.py` fails if
                // a second literal appears — a typo on either side would hide the whole feature
                // silently, which is exactly what a single definition prevents.
                neko_domain::CAP_LAN_SHARE.into(),
            ],
            sing_box_version: self.inner.cfg.sing_box_version.clone(),
            xray_version: self.inner.cfg.xray_version.clone(),
            // The base port the block is **actually** on: this is the owner's value, after the
            // `NEKOTUI_BASE_PORT` override, so a TUI (especially a remote one, which has no local
            // configuration at all) never has to invent it. See `neko_domain::ports`.
            base_port: self.inner.cfg.app_config.socks_port,
            mode: self.inner.cfg.mode,
            effects_enabled: !matches!(
                self.inner.cfg.app_config.effects,
                neko_platform::EffectsMode::Off
            ),
        }
    }

    pub async fn bootstrap(&self) -> Result<BootstrapSnapshot, PublicError> {
        let status = self.status().await?;
        Ok(BootstrapSnapshot {
            info: self.info(),
            status,
            // Filtered like [`Self::groups`], and for the same reason — the bootstrap is how the TUI
            // gets its very first list, so a partition left in here would be a partition the `G` modal
            // renders before any reload could take it away. See [`Self::groups`] for the argument.
            groups: crate::groups::user_groups(self.inner.db.list_groups().await?),
            profiles: self.inner.db.list_profiles().await?,
            subscriptions: self.inner.db.list_subscriptions().await?,
            catalog: self.inner.catalog.snapshot().await,
            log_tail: self.inner.events.logs(0, 500).await,
            // Best effort on purpose: the bootstrap is how the interface gets its first frame, and a
            // snapshot row this build cannot summarise must not stop the whole bootstrap. It reads as
            // "no snapshot", which is what the second line's hint shows — and the refusal itself is
            // still reachable, because `GET /v1/layer` and the preview both report it.
            layer: self.layer_summary().await.unwrap_or(None),
        })
    }

    pub async fn status(&self) -> Result<StatusSnapshot, PublicError> {
        let current = self.inner.db.current_group().await?;
        let cat = self.inner.catalog.meta().await;
        let active = self.inner.db.active_profile().await?;
        let routing_off = self.inner.db.routing_off().await?;
        let proxy = self.system_proxy_status().await;
        let dns = self.dns_status().await;
        Ok(StatusSnapshot {
            info: self.info(),
            current_group_id: current,
            current_group_revision: cat.as_ref().map(|(_, revision, _)| *revision),
            current_group_server_count: cat
                .as_ref()
                .map_or(0, |(_, _, total)| u32::try_from(*total).unwrap_or(u32::MAX)),
            active_profile_id: active.as_ref().map(|p| p.id),
            routing_off,
            selected_primary_server_id: active.as_ref().and_then(|p| p.selected_server_id),
            runtime: self.inner.runtime.snapshot(),
            system_proxy: proxy,
            dns,
            warp_unwanted_colos: self
                .inner
                .cfg
                .app_config
                .warp_unwanted_colos
                .iter()
                .map(|code| code.trim().to_ascii_uppercase())
                .filter(|code| !code.is_empty())
                .collect(),
            operations: self.inner.operations.list().await,
            health_errors: Vec::new(),
        })
    }

    /// The groups the user manages, in the store's order.
    ///
    /// # The raw tier's storage partition is not one of them
    ///
    /// `groups` holds two different things behind one table. A `Manual`/`Subscription` row is a group
    /// the user created, named, sorted and can delete. A `GroupKind::Zapret` row is the raw tier's
    /// **storage partition** — `zapret_strategies.group_id` is a non-null foreign key, so the
    /// strategies need a row to hang from, and the `zapret-ctr-setup` import creates one. The user's
    /// surface for those strategies is the **virtual `Zapret` group** (ADR-0036), which is a view over
    /// the strategies in every partition.
    ///
    /// So a partition listed here as well is the same catalog shown twice, once under a name that
    /// looks manageable and once as the view that actually is — which is the reported defect: a row
    /// reading `0 srv` (a partition never carries servers), believed empty and deleted, taking the
    /// catalog with it through `ON DELETE CASCADE`.
    ///
    /// This is the boundary the rule lives at, and it is the one every consumer reads: the `G` modal,
    /// the `[`/`]` walk, the group bar's `i/n`, the CLI and `GET /v1/groups`. Filtering in the store
    /// would hide the partitions from `ZapretService::catalog`, which walks them to build the virtual
    /// view; filtering in a view would let the row list and the cursor disagree about what a group is.
    /// See [`crate::groups`] for the whole argument.
    ///
    /// # Errors
    ///
    /// Whatever the store reports for the read.
    pub async fn groups(&self) -> Result<Vec<GroupSummary>, PublicError> {
        Ok(crate::groups::user_groups(
            self.inner.db.list_groups().await?,
        ))
    }
    pub async fn profiles(&self) -> Result<Vec<Profile>, PublicError> {
        self.inner.db.list_profiles().await
    }

    pub async fn set_active_profile(&self, profile_id: ProfileId) -> Result<Profile, PublicError> {
        let runtime = self.inner.runtime.snapshot();
        // Switching the router of a **running** plan is a reapply, not a refusal (`ADR-0247`). The
        // old guard made the most natural gesture in the window an error, and the TUI's `?` turned
        // that error into an exit. The plan's profile id is the one field that changes; the
        // composition (servers, chain, TUN) is exactly what was running.
        //
        // `was_off` is what makes Enter on the *parked* router mean "route again": the id does not
        // change, but the saved ports have to be compiled back into the plan.
        let was_off = self.inner.db.routing_off().await?;
        if let Some(desired) = runtime.desired.clone()
            && (desired.profile_id != profile_id || was_off)
            && desired.socks_enabled
        {
            let previous = runtime.desired.as_ref().map(|desired| desired.profile_id);
            let profile = self.inner.db.set_active_profile(profile_id).await?;
            let mut next = desired;
            next.profile_id = profile.id;
            next.generation = runtime.applied.generation.saturating_add(1);
            match self.apply_runtime(next, profile.clone()).await {
                Ok(_) => {
                    self.inner
                        .events
                        .emit(Event::ProfilesChanged {
                            revision: revision_ms(),
                        })
                        .await;
                    return Ok(profile);
                }
                Err(error) => {
                    // The switch is rolled back with the row it changed. The applied runtime was not
                    // replaced (the apply failed), so the old router is still the truthful active
                    // one.
                    if let Some(previous) = previous {
                        let _ = self.inner.db.set_active_profile(previous).await;
                    }
                    if was_off {
                        let _ = self.inner.db.set_routing_off(true).await;
                    }
                    self.inner
                        .events
                        .emit(Event::ProfilesChanged {
                            revision: revision_ms(),
                        })
                        .await;
                    return Err(error);
                }
            }
        }
        let profile = self.inner.db.set_active_profile(profile_id).await?;
        self.inner
            .events
            .emit(Event::ProfilesChanged {
                revision: revision_ms(),
            })
            .await;
        Ok(profile)
    }

    /// Park the active router: the `Off` row of the routers list (`ADR-0247`).
    ///
    /// The row keeps its identity, its stored ports and its selection memory; only the rules and the
    /// fallback stop reaching the plan. A running runtime is reapplied with that shape, and a failed
    /// apply puts the switch back — the same transaction discipline [`Self::set_active_profile`] uses.
    ///
    /// # Errors
    ///
    /// Whatever the store or the apply reports. A refusal leaves routing exactly as it was.
    pub async fn set_routing_off(&self) -> Result<Profile, PublicError> {
        if self.inner.db.routing_off().await? {
            return self.active_profile().await;
        }
        let runtime = self.inner.runtime.snapshot();
        self.inner.db.set_routing_off(true).await?;
        if let Some(desired) = runtime.desired.clone()
            && desired.socks_enabled
        {
            let profile = self.plan_profile().await?;
            let mut next = desired;
            next.generation = runtime.applied.generation.saturating_add(1);
            if let Err(error) = self.apply_runtime(next, profile).await {
                let _ = self.inner.db.set_routing_off(false).await;
                self.inner
                    .events
                    .emit(Event::ProfilesChanged {
                        revision: revision_ms(),
                    })
                    .await;
                return Err(error);
            }
        }
        self.inner
            .events
            .emit(Event::ProfilesChanged {
                revision: revision_ms(),
            })
            .await;
        self.active_profile().await
    }

    pub async fn create_profile(
        &self,
        name: String,
        ports: Vec<u16>,
    ) -> Result<Profile, PublicError> {
        let profile = self.inner.db.create_profile(name, ports).await?;
        self.inner
            .events
            .emit(Event::ProfilesChanged {
                revision: revision_ms(),
            })
            .await;
        Ok(profile)
    }

    pub async fn update_profile(
        &self,
        profile_id: ProfileId,
        name: String,
        ports: Vec<u16>,
    ) -> Result<Profile, PublicError> {
        let profile = self
            .inner
            .db
            .update_profile(profile_id, name, ports)
            .await?;
        self.inner
            .events
            .emit(Event::ProfilesChanged {
                revision: revision_ms(),
            })
            .await;
        // An edit of the router the plan is using has to reach the plan, or the window would be
        // editing a row the engines do not read (`ADR-0247`). This is best effort: the row is saved,
        // and a refusal is reported to the caller with the engine's reason.
        self.reapply_if_routed(profile.id).await?;
        Ok(profile)
    }

    /// Apply the current plan again with a router's freshly saved row, when that router is the one
    /// the plan uses. A no-op for an inactive router or a stopped runtime.
    async fn reapply_if_routed(&self, profile_id: ProfileId) -> Result<(), PublicError> {
        let snapshot = self.inner.runtime.snapshot();
        let Some(mut desired) = snapshot.desired else {
            return Ok(());
        };
        if desired.profile_id != profile_id || !desired.socks_enabled {
            return Ok(());
        }
        let Some(profile) = self
            .inner
            .db
            .list_profiles()
            .await?
            .into_iter()
            .find(|profile| profile.id == profile_id)
        else {
            return Ok(());
        };
        // An edit to the parked router still reapplies — with the parked shape. Turning a profile
        // into a routed one while `Off` is selected must not put a rule on the wire behind the row
        // the user is looking at (`ADR-0247`).
        let profile = if self.inner.db.routing_off().await? {
            profile.off_shape()
        } else {
            profile
        };
        desired.generation = snapshot.applied.generation.saturating_add(1);
        self.apply_runtime(desired, profile).await?;
        Ok(())
    }

    pub async fn delete_profile(&self, profile_id: ProfileId) -> Result<(), PublicError> {
        // Parked routing makes the active row a remembered row, not the plan (`ADR-0247`): it can be
        // deleted, and the store hands the active flag to the next row. Only an **unparked** active
        // row is the one the engines read, and only that one is refused here.
        let parked = self.inner.db.routing_off().await?;
        if !parked
            && self
                .inner
                .runtime
                .snapshot()
                .desired
                .as_ref()
                .is_some_and(|desired| desired.profile_id == profile_id)
        {
            return Err(PublicError::new(
                ErrorCode::RuntimeConflict,
                "active runtime profile cannot be deleted",
            ));
        }
        self.inner.db.delete_profile(profile_id).await?;
        self.inner
            .events
            .emit(Event::ProfilesChanged {
                revision: revision_ms(),
            })
            .await;
        Ok(())
    }

    pub async fn split_rules(&self, profile_id: ProfileId) -> Result<Vec<SplitRule>, PublicError> {
        self.inner.db.list_split_rules(profile_id).await
    }

    pub async fn replace_split_rules(
        &self,
        profile_id: ProfileId,
        rules: Vec<SplitRule>,
    ) -> Result<Vec<SplitRule>, PublicError> {
        let rules = self.inner.db.replace_split_rules(profile_id, rules).await?;
        self.inner
            .events
            .emit(Event::ProfilesChanged {
                revision: revision_ms(),
            })
            .await;
        self.reapply_if_routed(profile_id).await?;
        Ok(rules)
    }

    pub async fn catalog(&self, group_id: GroupId) -> Result<CatalogSnapshot, PublicError> {
        if self
            .inner
            .catalog
            .meta()
            .await
            .as_ref()
            .is_none_or(|(active_group, _, _)| *active_group != group_id)
        {
            self.reload_catalog(group_id, CatalogReason::GroupSwitch)
                .await?;
        }
        self.inner
            .catalog
            .snapshot()
            .await
            .ok_or_else(|| PublicError::new(ErrorCode::NotFound, "catalog unavailable"))
    }

    pub async fn set_current_group(
        &self,
        group_id: GroupId,
    ) -> Result<CatalogSnapshot, PublicError> {
        self.inner.db.set_current_group(group_id).await?;
        self.reload_catalog(group_id, CatalogReason::GroupSwitch)
            .await?;
        self.inner
            .catalog
            .snapshot()
            .await
            .ok_or_else(|| PublicError::new(ErrorCode::NotFound, "catalog unavailable"))
    }

    pub async fn create_group(
        &self,
        name: String,
        kind: GroupKind,
        subscription_url: Option<String>,
    ) -> Result<GroupSummary, PublicError> {
        // The group form offers `manual` and `subscription` and nothing else, and this is what keeps
        // that true for the HTTP API as well: a `zapret` group is the raw tier's storage partition,
        // created by `ZapretService::ensure_group` when a strategy is imported into it, and a client
        // that could mint one could also mint a second row the virtual view would then aggregate.
        if !kind.is_user_group() {
            return Err(not_a_user_group());
        }
        let group = self
            .inner
            .db
            .create_group(name, kind, subscription_url)
            .await?;
        self.inner
            .events
            .emit(Event::GroupsChanged {
                revision: revision_ms(),
            })
            .await;
        Ok(group)
    }

    pub async fn rename_group(
        &self,
        group_id: GroupId,
        name: String,
        expected_revision: u64,
    ) -> Result<GroupSummary, PublicError> {
        self.require_user_group(group_id).await?;
        let group = self
            .inner
            .db
            .rename_group(group_id, name, expected_revision)
            .await?;
        self.inner
            .events
            .emit(Event::GroupsChanged {
                revision: revision_ms(),
            })
            .await;
        Ok(group)
    }

    pub async fn update_group(
        &self,
        group_id: GroupId,
        name: String,
        kind: GroupKind,
        subscription_url: Option<String>,
        expected_revision: u64,
    ) -> Result<GroupSummary, PublicError> {
        self.require_user_group(group_id).await?;
        // Both directions are refused, for two different reasons. The target is refused because the
        // list does not show it, so a form cannot have selected it. The *new* kind is refused because
        // a group the user owns must not become the raw tier's storage: the strategies in it are
        // shown through the virtual `Zapret` group, and a partition minted from the group form would
        // be a second row that view aggregates — the same defect, reached from the other side.
        if !kind.is_user_group() {
            return Err(not_a_user_group());
        }
        let group = self
            .inner
            .db
            .update_group(group_id, name, kind, subscription_url, expected_revision)
            .await?;
        self.inner
            .events
            .emit(Event::GroupsChanged {
                revision: revision_ms(),
            })
            .await;
        Ok(group)
    }

    pub async fn subscriptions(&self) -> Result<Vec<neko_domain::Subscription>, PublicError> {
        self.inner.db.list_subscriptions().await
    }

    /// Renumber the user's groups in the order given, keeping the raw tier's partitions in place.
    ///
    /// The caller can only see [`Self::groups`], and `neko-store::reorder_groups` insists on a
    /// permutation of *every* row — so the visible order is completed with the partitions here, in
    /// [`crate::groups::complete_group_reorder`]. Without that the store would refuse a reorder from
    /// the interface for omitting a row the interface is not allowed to show.
    ///
    /// # Errors
    ///
    /// [`ErrorCode::InvalidArgument`] when `ordered_ids` is not exactly the listed groups, each named
    /// once, and whatever the store reports for the write.
    pub async fn reorder_groups(&self, ordered_ids: Vec<GroupId>) -> Result<(), PublicError> {
        let stored = self.inner.db.list_groups().await?;
        let complete = crate::groups::complete_group_reorder(&ordered_ids, &stored)?;
        self.inner.db.reorder_groups(complete).await?;
        self.inner
            .events
            .emit(Event::GroupsChanged {
                revision: revision_ms(),
            })
            .await;
        Ok(())
    }

    pub async fn delete_group(
        &self,
        group_id: GroupId,
        expected_revision: u64,
    ) -> Result<(), PublicError> {
        self.require_user_group(group_id).await?;
        let runtime = self.inner.runtime.snapshot();
        if let Some(desired) = runtime.desired.as_ref()
            && desired.connections.iter().any(|c| c.group_id == group_id)
        {
            return Err(PublicError::new(
                ErrorCode::RuntimeConflict,
                "disconnect runtime connections from the group before deleting it",
            ));
        }
        self.inner
            .db
            .delete_group(group_id, expected_revision)
            .await?;
        self.inner
            .events
            .emit(Event::GroupsChanged {
                revision: revision_ms(),
            })
            .await;
        if let Some(current) = self.inner.db.current_group().await? {
            self.reload_catalog(current, CatalogReason::GroupSwitch)
                .await?;
        }
        Ok(())
    }

    /// Refuse a group mutation whose target is not a group the user manages.
    ///
    /// The list hides the raw tier's partitions (see [`Self::groups`]), so nothing in the interface
    /// can reach one — but the HTTP API addresses a group by id, and a rule that holds only because a
    /// list happens not to show a row lasts until the next client. A partition stays reachable
    /// through the raw tier's own surface, which is where a strategy import looks it up.
    ///
    /// # Errors
    ///
    /// [`ErrorCode::NotFound`] when no group has that id, which is what the store would have said;
    /// [`ErrorCode::InvalidArgument`] when it is a partition.
    async fn require_user_group(&self, group_id: GroupId) -> Result<(), PublicError> {
        let kind = self
            .inner
            .db
            .list_groups()
            .await?
            .into_iter()
            .find(|group| group.id == group_id)
            .ok_or_else(|| PublicError::new(ErrorCode::NotFound, "group not found"))?
            .kind;
        if kind.is_user_group() {
            return Ok(());
        }
        Err(not_a_user_group())
    }

    pub async fn server_details(&self, id: ServerId) -> Result<ServerDetails, PublicError> {
        let stored = self
            .inner
            .db
            .get_server(id)
            .await?
            .ok_or_else(|| PublicError::new(ErrorCode::NotFound, "server not found"))?;
        Ok(ServerDetails {
            summary: stored.summary,
            spec: stored.spec,
            compatibility: stored.compatibility,
            canonical_uri: stored.canonical_uri,
        })
    }

    pub async fn update_server_from_text(
        &self,
        group_id: GroupId,
        server_id: ServerId,
        expected_revision: u64,
        text: String,
    ) -> Result<ServerDetails, PublicError> {
        if self
            .inner
            .runtime
            .snapshot()
            .applied
            .connections
            .iter()
            .any(|c| c.server_id == server_id)
        {
            return Err(PublicError::new(
                ErrorCode::RuntimeConflict,
                "disconnect the server before editing it",
            ));
        }
        let existing = self
            .inner
            .db
            .get_server(server_id)
            .await?
            .ok_or_else(|| PublicError::new(ErrorCode::NotFound, "server not found"))?;
        if existing.summary.group_id != group_id {
            return Err(PublicError::new(
                ErrorCode::Conflict,
                "server belongs to a different group",
            ));
        }
        let meta = SourceMeta {
            source_kind: SourceKind::Manual,
            source_name: Some("server editor".into()),
            imported_at_ms: now_ms(),
            original_format: neko_domain::ImportFormat::Mixed,
        };
        let preview = self.parse_import_body(text, meta).await?;
        if preview.servers.len() != 1 || !preview.invalid.is_empty() {
            return Err(PublicError::new(
                ErrorCode::ParseFailed,
                format!(
                    "server editor requires exactly one valid server; got {} valid and {} invalid entries",
                    preview.servers.len(),
                    preview.invalid.len()
                ),
            ));
        }
        let draft = preview.servers.into_iter().next().ok_or_else(|| {
            PublicError::new(ErrorCode::ParseFailed, "server editor parsed no server")
        })?;
        let mut updated =
            StoredServer::from_draft(server_id, group_id, existing.summary.sort_order, draft);
        // Editing protocol/display fields must not silently erase accumulated telemetry/history.
        updated.summary.geo_country_code = existing.summary.geo_country_code;
        updated.summary.geo_city = existing.summary.geo_city;
        updated.summary.test_status = existing.summary.test_status;
        updated.summary.latency_ms = existing.summary.latency_ms;
        updated.summary.speed_down_mbps = existing.summary.speed_down_mbps;
        updated.summary.speed_up_mbps = existing.summary.speed_up_mbps;
        updated.summary.traffic_up_total = existing.summary.traffic_up_total;
        updated.summary.traffic_down_total = existing.summary.traffic_down_total;
        updated.summary.update_rev = existing.summary.update_rev.saturating_add(1);
        self.inner
            .db
            .update_server(group_id, updated, expected_revision)
            .await?;
        self.reload_catalog(group_id, CatalogReason::Mutation)
            .await?;
        self.inner
            .events
            .log("info", format!("server edited: {server_id}"))
            .await;
        self.server_details(server_id).await
    }

    pub async fn delete_server(
        &self,
        group_id: GroupId,
        server_id: ServerId,
        expected_revision: u64,
    ) -> Result<u64, PublicError> {
        if self
            .inner
            .runtime
            .snapshot()
            .applied
            .connections
            .iter()
            .any(|c| c.server_id == server_id)
        {
            return Err(PublicError::new(
                ErrorCode::RuntimeConflict,
                "disconnect the server before deleting it",
            ));
        }
        let revision = self
            .inner
            .db
            .delete_server(group_id, server_id, expected_revision)
            .await?;
        self.reload_catalog(group_id, CatalogReason::Mutation)
            .await?;
        self.inner
            .events
            .log("info", format!("server deleted: {server_id}"))
            .await;
        Ok(revision)
    }

    pub async fn reorder_servers(
        &self,
        group_id: GroupId,
        ordered_ids: Vec<ServerId>,
        expected_revision: u64,
    ) -> Result<u64, PublicError> {
        let revision = self
            .inner
            .db
            .reorder_servers(group_id, ordered_ids, expected_revision)
            .await?;
        self.reload_catalog(group_id, CatalogReason::Reorder)
            .await?;
        Ok(revision)
    }

    pub async fn dedupe_group(
        &self,
        group_id: GroupId,
        expected_revision: u64,
    ) -> Result<(usize, u64), PublicError> {
        let applied = self
            .inner
            .runtime
            .snapshot()
            .applied
            .connections
            .iter()
            .map(|c| c.server_id)
            .collect::<Vec<_>>();
        if !applied.is_empty() {
            // With the v1 unique per-group dedupe index this is usually a no-op; fail safe for legacy/corrupt rows.
            let catalog = self.catalog(group_id).await?;
            if catalog.rows.iter().any(|r| applied.contains(&r.id)) {
                self.inner.events.log("warn", "dedupe requested while group has active runtime connections; active IDs are protected by store uniqueness").await;
            }
        }
        let result = self
            .inner
            .db
            .dedupe_group(group_id, expected_revision)
            .await?;
        if result.0 > 0 {
            self.reload_catalog(group_id, CatalogReason::Dedupe).await?;
        }
        Ok(result)
    }

    pub async fn drop_unavailable(
        &self,
        group_id: GroupId,
        expected_revision: u64,
    ) -> Result<(usize, u64), PublicError> {
        let catalog = self.catalog(group_id).await?;
        let applied = self
            .inner
            .runtime
            .snapshot()
            .applied
            .connections
            .iter()
            .map(|c| c.server_id)
            .collect::<Vec<_>>();
        if catalog
            .rows
            .iter()
            .any(|r| applied.contains(&r.id) && r.test_status.is_definitively_unavailable())
        {
            return Err(PublicError::new(
                ErrorCode::RuntimeConflict,
                "an active runtime server is marked unavailable; disconnect it before dropping unavailable rows",
            ));
        }
        let result = self
            .inner
            .db
            .drop_unavailable(group_id, expected_revision)
            .await?;
        if result.0 > 0 {
            self.reload_catalog(group_id, CatalogReason::Mutation)
                .await?;
        }
        Ok(result)
    }

    pub async fn preview_import(
        &self,
        text: &str,
        source_kind: SourceKind,
        source_name: Option<String>,
    ) -> Result<neko_domain::ImportPreview, PublicError> {
        // Source loading is deliberately kept above neko-import: parser stages stay deterministic
        // and side-effect free while the application boundary handles URL/file/clipboard policy.
        // For manual/clipboard input a single URL or existing file path is treated as a source;
        // multi-line text is always parsed literally so an embedded URL cannot trigger a fetch.
        let (body, actual_kind, actual_name, actual_url, mut source_warnings) = self
            .load_import_source(text, source_kind, source_name)
            .await?;
        let meta = SourceMeta {
            source_kind: actual_kind,
            source_name: actual_name.clone(),
            imported_at_ms: now_ms(),
            original_format: neko_domain::ImportFormat::Mixed,
        };
        let mut preview = self.parse_import_body(body, meta).await?;
        preview.source_kind = Some(actual_kind);
        preview.source_name = actual_name;
        preview.source_url = actual_url;
        if !source_warnings.is_empty() {
            source_warnings.append(&mut preview.warnings);
            preview.warnings = source_warnings;
        }
        let token = self.inner.imports.put(preview.clone()).await;
        preview.token = token;
        self.inner
            .events
            .log(
                "info",
                format!(
                    "import preview: {} valid, {} invalid, {} duplicates",
                    preview.servers.len(),
                    preview.invalid.len(),
                    preview.duplicates_in_input
                ),
            )
            .await;
        Ok(preview)
    }

    async fn load_import_source(
        &self,
        input: &str,
        requested_kind: SourceKind,
        requested_name: Option<String>,
    ) -> Result<
        (
            String,
            SourceKind,
            Option<String>,
            Option<String>,
            Vec<ImportWarning>,
        ),
        PublicError,
    > {
        let trimmed = input.trim();
        let single_line = !trimmed.is_empty() && !trimmed.contains('\n') && !trimmed.contains('\r');
        let wants_url = requested_kind == SourceKind::Url
            || (matches!(requested_kind, SourceKind::Manual | SourceKind::Clipboard)
                && single_line
                && (trimmed.starts_with("https://") || trimmed.starts_with("http://")));
        if wants_url {
            let parsed = reqwest::Url::parse(trimmed).map_err(|e| {
                PublicError::new(ErrorCode::InvalidArgument, "invalid import URL")
                    .detail(e.to_string())
            })?;
            if !matches!(parsed.scheme(), "http" | "https") {
                return Err(PublicError::new(
                    ErrorCode::InvalidArgument,
                    "import URL must use HTTP or HTTPS",
                ));
            }
            let mut warnings = Vec::new();
            if parsed.scheme() == "http" {
                warnings.push(ImportWarning {
                    code: "plain_http_source".into(),
                    message:
                        "import source uses plain HTTP; source contents can be modified in transit"
                            .into(),
                });
            }
            let (body, _, _) =
                subscription_service::fetch(&self.inner.http, parsed.as_str(), None, None).await?;
            let source_name = requested_name.or_else(|| Some(source_group_name_from_url(&parsed)));
            let mut source_identity = parsed.clone();
            source_identity.set_fragment(None);
            return Ok((
                body,
                SourceKind::Url,
                source_name,
                Some(source_identity.to_string()),
                warnings,
            ));
        }

        let explicit_file =
            requested_kind == SourceKind::File || (single_line && is_file_url(trimmed));
        let implicit_file = if matches!(requested_kind, SourceKind::Manual | SourceKind::Clipboard)
            && single_line
            && !trimmed.contains("://")
        {
            let candidate = import_path(trimmed)?;
            tokio::fs::metadata(candidate)
                .await
                .is_ok_and(|meta| meta.is_file())
        } else {
            false
        };
        if explicit_file || implicit_file {
            let path = import_path(trimmed)?;
            let metadata = tokio::fs::metadata(&path).await.map_err(|e| {
                PublicError::new(ErrorCode::IoError, "import file metadata failed")
                    .detail(e.to_string())
            })?;
            let limit = SourceLimits::default().max_bytes;
            if metadata.len() > u64::try_from(limit).unwrap_or(u64::MAX) {
                return Err(PublicError::new(
                    ErrorCode::InvalidArgument,
                    "import file exceeds 64 MiB limit",
                ));
            }
            let bytes = tokio::fs::read(&path).await.map_err(|e| {
                PublicError::new(ErrorCode::IoError, "import file read failed")
                    .detail(e.to_string())
            })?;
            if bytes.len() > limit {
                return Err(PublicError::new(
                    ErrorCode::InvalidArgument,
                    "import file exceeds 64 MiB limit",
                ));
            }
            let decoded = neko_import::source::decode_text_bytes(&bytes, SourceLimits::default())?;
            let decode_warnings = source_decode_warnings(&decoded);
            let body = decoded.text;
            let label = requested_name.or_else(|| {
                path.file_name()
                    .map(|name| name.to_string_lossy().into_owned())
            });
            let canonical = tokio::fs::canonicalize(&path).await.unwrap_or(path);
            let source_url = reqwest::Url::from_file_path(&canonical)
                .ok()
                .map(|url| url.to_string());
            return Ok((body, SourceKind::File, label, source_url, decode_warnings));
        }

        Ok((
            input.to_owned(),
            requested_kind,
            requested_name,
            None,
            Vec::new(),
        ))
    }

    async fn parse_import_body(
        &self,
        body: String,
        meta: SourceMeta,
    ) -> Result<neko_domain::ImportPreview, PublicError> {
        // Parsing tens of thousands of entries is CPU work. Keep it off Tokio workers and cap
        // concurrent parse jobs exactly as required by the foundation handbook. The owned permit
        // lives inside the blocking closure so capacity is released only after parsing finishes.
        let permit = self
            .inner
            .parse_jobs
            .clone()
            .acquire_owned()
            .await
            .map_err(|_| PublicError::new(ErrorCode::Internal, "import parser semaphore closed"))?;
        tokio::task::spawn_blocking(move || {
            let _permit = permit;
            preview_text(&body, meta, SourceLimits::default())
        })
        .await
        .map_err(|error| {
            PublicError::new(ErrorCode::Internal, "import parser task failed")
                .detail(error.to_string())
        })?
    }

    pub async fn apply_import(
        &self,
        group_id: GroupId,
        expected_revision: u64,
        token: String,
    ) -> Result<neko_domain::ImportApplyResult, PublicError> {
        // The destination rule for imported WireGuard/AmneziaWG nodes is the backend's, not the
        // TUI's (ADR-0206). The WARP group's rows are acquired devices with a provenance the
        // acquisition flow owns, and a zapret group is the raw tier's storage partition: neither is
        // a place a pasted or dropped `.conf` may land. `peek` leaves the preview for a retry after
        // the user selects an ordinary group.
        let groups = self.inner.db.list_groups().await?;
        if let Some(group) = groups.iter().find(|group| group.id == group_id)
            && (group.warp_label || group.kind == GroupKind::Zapret)
            && self.inner.imports.carries_wgx(token.clone()).await?
            && let Some(error) = wgx_import_destination_refusal(true, group)
        {
            return Err(error);
        }
        let preview = self.inner.imports.take(token).await?;
        let found = preview.found;
        let invalid = preview.invalid.len();
        let input_dupes = preview.duplicates_in_input;
        // One node is a node, not a subscription list. A local file that yields a single server —
        // a `.conf`, a `.vpn` with one connection, a one-outbound Xray JSON — goes to the selected
        // group like pasted text; the source branch would wrap it in a subscription group named
        // after the file (ADR-0206). A multi-node file is still a list and keeps that behaviour.
        let single_node_file = is_single_node_file(preview.source_kind, preview.servers.len());
        let source_url = preview.source_url.clone();
        let source_kind = preview.source_kind;
        let source_name = preview
            .source_name
            .clone()
            .filter(|name| !name.trim().is_empty())
            .unwrap_or_else(|| "Imported".into());

        if let Some(source_url) = source_url.filter(|url| !url.trim().is_empty())
            && matches!(source_kind, Some(SourceKind::Url | SourceKind::File))
            && !single_node_file
        {
            let servers = preview
                .servers
                .into_iter()
                .enumerate()
                .map(|(index, draft)| {
                    StoredServer::from_draft(
                        ServerId::new(),
                        group_id,
                        i64::try_from(index).unwrap_or(i64::MAX),
                        draft,
                    )
                })
                .collect();
            let source_type = if source_kind == Some(SourceKind::File) {
                "file"
            } else {
                "http"
            };
            let applied = self
                .inner
                .db
                .apply_source_import(source_name, source_url, source_type.into(), servers)
                .await?;
            if self.inner.db.current_group().await? == Some(applied.group_id) {
                self.reload_catalog(applied.group_id, CatalogReason::Import)
                    .await?;
            }
            self.inner
                .events
                .log(
                    "success",
                    format!(
                        "source import applied: {} new servers{}",
                        applied.inserted,
                        if applied.group_created {
                            " · subscription group created"
                        } else {
                            ""
                        }
                    ),
                )
                .await;
            return Ok(neko_domain::ImportApplyResult {
                found,
                imported: applied.inserted,
                duplicates: input_dupes.saturating_add(applied.duplicates),
                invalid,
                revision: applied.revision,
                group_id: applied.group_id,
                group_created: applied.group_created,
                subscription_saved: true,
            });
        }

        let base_order = self
            .catalog(group_id)
            .await?
            .rows
            .last()
            .map_or(0, |row| row.sort_order.saturating_add(1));
        let servers = preview
            .servers
            .into_iter()
            .enumerate()
            .map(|(index, draft)| {
                StoredServer::from_draft(
                    ServerId::new(),
                    group_id,
                    base_order.saturating_add(i64::try_from(index).unwrap_or(i64::MAX)),
                    draft,
                )
            })
            .collect();
        let (imported, db_dupes, revision) = self
            .inner
            .db
            .apply_import(group_id, expected_revision, servers)
            .await?;
        self.reload_catalog(group_id, CatalogReason::Import).await?;
        self.inner
            .events
            .log("success", format!("import applied: {imported} new servers"))
            .await;
        Ok(neko_domain::ImportApplyResult {
            found,
            imported,
            duplicates: input_dupes.saturating_add(db_dupes),
            invalid,
            revision,
            group_id,
            group_created: false,
            subscription_saved: false,
        })
    }

    pub async fn refresh_subscription(
        &self,
        group_id: GroupId,
    ) -> Result<neko_store::SubscriptionReplaceResult, PublicError> {
        self.refresh_subscription_inner(group_id, None).await
    }

    async fn refresh_subscription_inner(
        &self,
        group_id: GroupId,
        cancellation: Option<&tokio_util::sync::CancellationToken>,
    ) -> Result<neko_store::SubscriptionReplaceResult, PublicError> {
        let sub = self
            .inner
            .db
            .subscription_for_group(group_id)
            .await?
            .ok_or_else(|| PublicError::new(ErrorCode::NotFound, "group has no subscription"))?;
        if sub.url.starts_with("http://") {
            self.inner
                .events
                .log("warn", "subscription uses plain HTTP")
                .await;
        }
        let source_result = if sub.source_type == "file" || sub.url.starts_with("file://") {
            self.load_import_source(&sub.url, SourceKind::File, None)
                .await
                .map(|(body, _, _, _, _)| (body, None, None))
        } else {
            // A deliberate refresh asks for the source as it is now. The stored validators are not
            // sent: a `304` from an intermediary would be indistinguishable from "the source did not
            // change", and the five-minute freshness window on GitHub's raw endpoint is long enough
            // for a user to press `U` and see nothing. `Cache-Control: no-cache` in the request makes
            // the intermediaries revalidate too.
            subscription_service::fetch_cancellable(
                &self.inner.http,
                &sub.url,
                None,
                None,
                cancellation,
            )
            .await
        };
        let (body, etag, last_modified) = match source_result {
            Ok(value) => value,
            Err(err) => {
                if err.code != ErrorCode::Cancelled {
                    let _ = self
                        .inner
                        .db
                        .mark_subscription_result(group_id, None, None, Some(err.message.clone()))
                        .await;
                }
                return Err(err);
            }
        };
        if cancellation.is_some_and(tokio_util::sync::CancellationToken::is_cancelled) {
            return Err(PublicError::new(
                ErrorCode::Cancelled,
                "subscription refresh cancelled",
            ));
        }
        if body.is_empty() {
            self.inner
                .db
                .mark_subscription_result(group_id, etag, last_modified, None)
                .await?;
            return Ok(neko_store::SubscriptionReplaceResult::default());
        }
        let meta = SourceMeta {
            source_kind: SourceKind::Subscription,
            source_name: Some(sub.url.clone()),
            imported_at_ms: now_ms(),
            original_format: neko_domain::ImportFormat::Mixed,
        };
        let preview = match self.parse_import_body(body, meta).await {
            Ok(preview) => preview,
            Err(error) => {
                // A parse failure is an answer about this source, so it belongs on the
                // subscription row. Without this the operation fails and the row keeps the previous
                // `last_error`: the user sees a flash and a collection that never changes, with no
                // record of why.
                let _ = self
                    .inner
                    .db
                    .mark_subscription_result(group_id, None, None, Some(error.message.clone()))
                    .await;
                return Err(error);
            }
        };
        if preview.servers.is_empty() {
            let message = format!(
                "subscription parsed no valid servers ({} invalid)",
                preview.invalid.len()
            );
            self.inner
                .db
                .mark_subscription_result(group_id, etag, last_modified, Some(message.clone()))
                .await?;
            return Err(PublicError::new(ErrorCode::ParseFailed, message));
        }
        let servers = preview
            .servers
            .into_iter()
            .enumerate()
            .map(|(i, draft)| {
                StoredServer::from_draft(
                    ServerId::new(),
                    group_id,
                    i64::try_from(i).unwrap_or(i64::MAX),
                    draft,
                )
            })
            .collect();
        let result = match self
            .inner
            .db
            .replace_subscription(group_id, sub.source_rev, servers, etag, last_modified)
            .await
        {
            Ok(result) => result,
            Err(error) => {
                // A lost race means another refresh replaced the same group and the data is fresh;
                // writing this one's conflict as `last_error` would leave a stale failure over a
                // successful result. Every other refusal is the source's or the database's.
                if error.code != ErrorCode::Conflict {
                    let _ = self
                        .inner
                        .db
                        .mark_subscription_result(group_id, None, None, Some(error.message.clone()))
                        .await;
                }
                return Err(error);
            }
        };
        // The catalogue is reloaded for **this** group, not only when the persisted current group
        // happens to match. The interface decides whether the event concerns the table it is
        // painting (`CatalogInvalidated` carries the group id), and a refresh is a deliberate
        // request for this group's rows. Gating on a second, database-side selection made a
        // successful replacement invisible until the next group switch.
        self.reload_catalog(group_id, CatalogReason::SubscriptionRefresh)
            .await?;
        self.inner
            .events
            .emit(Event::GroupsChanged {
                revision: revision_ms(),
            })
            .await;
        self.inner
            .events
            .log(
                "subscription",
                format!(
                    "subscription refreshed: +{} ~{} -{}",
                    result.inserted, result.updated, result.removed
                ),
            )
            .await;
        Ok(result)
    }

    pub async fn refresh_all_subscriptions(&self) -> Result<usize, PublicError> {
        let subscriptions = self.inner.db.list_subscriptions().await?;
        let mut refreshed = 0usize;
        let mut failures = Vec::new();
        for sub in subscriptions.into_iter().filter(|s| s.enabled) {
            match self.refresh_subscription(sub.group_id).await {
                Ok(_) => refreshed += 1,
                Err(err) => failures.push(format!("{}: {}", sub.group_id, err.message)),
            }
        }
        if !failures.is_empty() {
            self.inner
                .events
                .log(
                    "warn",
                    format!(
                        "refresh all completed with {} failures: {}",
                        failures.len(),
                        failures.join("; ")
                    ),
                )
                .await;
        }
        Ok(refreshed)
    }

    pub async fn select_server(&self, server_id: ServerId) -> Result<(), PublicError> {
        let profile = self.active_profile().await?;
        let server = self
            .inner
            .db
            .get_server(server_id)
            .await?
            .ok_or_else(|| PublicError::new(ErrorCode::NotFound, "server not found"))?;
        self.inner
            .db
            .save_selection(profile.id, server.summary.group_id, server_id)
            .await?;
        self.inner
            .events
            .emit(Event::ProfilesChanged {
                revision: revision_ms(),
            })
            .await;
        Ok(())
    }

    /// Make `server_id` the Primary connection, and change nothing else.
    ///
    /// The set is rebuilt from the current desired one, the way [`Self::toggle_aux`] does it, so the
    /// AUX connections survive the call. This is the whole point of the method: the symptom it fixes
    /// was `Enter` destroying every AUX server, and the cause was this function building
    /// `vec![one]` — the incoming set was never read, so the coordinator was handed a plan with no
    /// AUX connections in it and stopped the AUX slot as instructed.
    ///
    /// # The former Primary is released, not demoted
    ///
    /// It is dropped from the set, so the connection count never grows and no SOCKS port is
    /// repurposed behind the user's back. A server the user still wants is put back with `+`. The
    /// alternative — demoting it into an AUX slot — would grow the set on every switch, and the
    /// port it lands on would be one nobody asked for.
    ///
    /// # The Primary port is a role, not an identity
    ///
    /// The incoming server takes over the outgoing Primary's port and its LAN exposure, so
    /// applications pointed at that port keep working across a switch. That is the same rule
    /// [`Self::toggle_aux`] applies when it promotes a member (`conns[0].socks_port = primary_port`),
    /// and the one [`Self::toggle_lan`] implies by treating `share_lan` as a property of the port.
    ///
    /// # Already Primary is a no-op
    ///
    /// Asking for the state the runtime is already in returns the current snapshot **without
    /// applying anything**: a generation bump for a no-op would rebuild the whole plan and restart
    /// processes to arrive at the same place. Resetting everything is a separate, explicit action
    /// (`Action::ResetRuntime` in the TUI), not a side effect of pressing the most common key.
    ///
    /// # Errors
    ///
    /// As [`Self::load_compatible_server`], plus whatever [`Self::apply_runtime`] returns. The
    /// compatibility check still happens **before** the set is touched, so a refusal leaves the
    /// running plan exactly as it was.
    pub async fn connect_primary(
        &self,
        server_id: ServerId,
    ) -> Result<RuntimeSnapshot, PublicError> {
        self.ensure_runtime_free()?;
        // `D-05`: the read-modify-write below is taken under the move gate, so a concurrent LAN flip
        // or TUN toggle cannot read the plan this call is about to replace. Held across the apply.
        let _move = self.inner.move_gate.lock().await;
        let profile = self.plan_profile().await?;
        let server = self.load_compatible_server(server_id).await?;
        // The sidecar is started before `desired` names it; pin it until this function has published
        // the plan, so a finishing probe cannot stop it in between (`ADR-0262`).
        let _pin = SidecarPin::acquire(self, server_id);
        // `ADR-0112`: a WARP row's peer is a local sidecar this product owns, so the sidecar has to be
        // running before the runtime can dial the row. One call, one place — which is why the TUI's
        // key paths contain no mention of WARP at all.
        self.ensure_node_sidecar(server_id, None, true).await?;
        let current = self.inner.runtime.snapshot();
        let conns = current
            .desired
            .clone()
            .map_or_else(Vec::new, |desired| desired.connections);
        // Read off the *applied* primary rather than the desired one: the port is only real once the
        // coordinator has bound it, and a plan that never ran has no port to preserve.
        let (primary_port, share_lan) = current
            .applied
            .connections
            .iter()
            .find(|conn| conn.primary)
            .map_or((None, false), |conn| {
                (Some(conn.socks_addr.port()), conn.share_lan)
            });

        let incoming = RuntimeConnection {
            group_id: server.summary.group_id,
            server_id,
            profile_id: profile.id,
            socks_port: primary_port,
            primary: true,
            share_lan,
            parent_port: None,
        };
        // Asking for the state the runtime is already in applies nothing: a generation bump for a
        // no-op would rebuild the whole plan and restart processes to arrive at the same place.
        if conns
            .first()
            .is_some_and(|conn| conn.server_id == server_id)
        {
            return Ok(current);
        }
        let conns = with_primary(conns, incoming);
        let desired = DesiredRuntime {
            generation: current.applied.generation.saturating_add(1),
            profile_id: profile.id,
            socks_enabled: true,
            tun_enabled: current.desired.as_ref().is_some_and(|d| d.tun_enabled),
            // `ADR-0169`: the target travels with the plane. Dropping it here would turn an AUX TUN
            // into a Primary TUN on the next `Enter` — the plan would still say "TUN on", and the
            // exit would silently move.
            tun_aux_port: carried_tun_target(&current),
            connections: conns,
            // Chain intent survives an ordinary connection change (`CD-16`): the session's port and
            // password are fixed, so the same `ChainSession` is carried into the new plan rather than
            // rebuilt. `None` when intent is off, which is the whole of the field.
            chain: current
                .desired
                .as_ref()
                .and_then(|desired| desired.chain.clone()),
        };
        self.apply_runtime(desired, profile).await
    }

    /// Toggle an AUX channel for `server_id`, optionally on a named slot.
    ///
    /// # This method never changes the Primary role
    ///
    /// It used to open with `if applied.connections.is_empty() { return connect_primary(...) }` — a
    /// convenience that read as "the first connection is the Primary" and was wrong for a key that
    /// names a slot: pressing `+` on a server row while nothing was connected put the server on 2080,
    /// and `shift+1` — which means 2081 — did the same thing. The fix is not to special-case the
    /// first press but to remove the shortcut: `+` and `shift+<n>` only ever touch the AUX set, and
    /// the Primary role is set by its own action (`Enter`, `connect_primary`). An AUX-only runtime is
    /// a state the model now represents (`DesiredRuntime::normalize`), so there is nothing left for
    /// the shortcut to paper over.
    ///
    /// The same rule applies to removal: dropping the Primary member leaves an AUX-only set rather
    /// than quietly promoting another member into the role. Promotion was the other half of the same
    /// defect, and the role now moves only when the user names the server that should hold it.
    ///
    /// # Errors
    ///
    /// As [`Self::load_compatible_server`], plus [`ErrorCode::ConnectionLimit`] when the AUX block
    /// is full, and whatever [`Self::apply_runtime`] returns.
    pub async fn toggle_aux(
        &self,
        server_id: ServerId,
        pinned_port: Option<u16>,
    ) -> Result<RuntimeSnapshot, PublicError> {
        self.ensure_runtime_free()?;
        // `D-05`. The body is [`Self::toggle_aux_locked`] rather than inline because exactly one
        // internal caller — `zapret_enable_at`, which frees a slot before publishing an exit on it —
        // must reach it **without** this gate: it takes no gate of its own, so a second acquisition
        // here would be a deadlock rather than a nested lock.
        let _move = self.inner.move_gate.lock().await;
        self.toggle_aux_locked(server_id, pinned_port).await
    }

    /// The body of [`Self::toggle_aux`], **without** the move gate and **without** the snapshot-gate
    /// check.
    ///
    /// Both omissions are the caller's contract: a caller must already have passed
    /// `ensure_runtime_free` and must not hold `move_gate`. The public method does both; the one
    /// internal caller (`zapret_enable_at`) does the check itself and deliberately does not take the
    /// gate, because the operation it is part of is longer than a runtime move.
    pub(crate) async fn toggle_aux_locked(
        &self,
        server_id: ServerId,
        pinned_port: Option<u16>,
    ) -> Result<RuntimeSnapshot, PublicError> {
        let profile = self.plan_profile().await?;
        let server = self.load_compatible_server(server_id).await?;
        // The same window as `connect_primary`'s: this function can still refuse after the engine is
        // up, and a probe must not stop it while the refusal is being decided (`ADR-0262`).
        let _pin = SidecarPin::acquire(self, server_id);
        // The same prerequisite as `connect_primary`'s, for the same reason: an AUX listener dials the
        // row, and a WARP row's peer is a local process this product owns.
        self.ensure_node_sidecar(server_id, self.current_chain_hop(), false)
            .await?;
        let current = self.inner.runtime.snapshot();
        let mut conns = current
            .desired
            .clone()
            .map_or_else(Vec::new, |d| d.connections);
        let has_primary = conns.iter().any(|c| c.primary);
        // What the key means is the **plan model's** answer, not an expression written here. The
        // predicate used to be inlined as `!conns.iter().any(|c| c.server_id == server_id)` — "is this
        // server anywhere in the plan" — which conflated the two roles and made `+` on the **Primary**
        // row a *removal*: the key tore the Primary down, and when the Primary was the only connection
        // it stopped the runtime. `aux_key_intent` asks about the **role**, and it is a pure function
        // of the plan so the defect is pinned by a test rather than by a session (`§7.5` M-9).
        let key_intent = current
            .desired
            .as_ref()
            .map_or(AuxKeyIntent::Add, |plan| plan.aux_key_intent(server_id));
        let aux_pos = match key_intent {
            AuxKeyIntent::Remove { index } => Some(index),
            AuxKeyIntent::Add | AuxKeyIntent::RefusePrimaryRole | AuxKeyIntent::RefuseMegaRole => {
                None
            }
        };
        let adding = matches!(key_intent, AuxKeyIntent::Add);
        // A server that already holds the Primary role cannot also hold the AUX role. The rule is the
        // plan model's, not a preference: the compiled plan is keyed by `ServerId` in four places and
        // the WARP sidecar is keyed by the node id, so one server cannot carry two configurations at
        // once. Refusing states that; the removal it replaces performed a *different* action than the
        // key asked for, which is the defect.
        if matches!(key_intent, AuxKeyIntent::RefusePrimaryRole) {
            return Err(PublicError::new(
                ErrorCode::AuxMatchesPrimary,
                "this server is the primary connection",
            )
            .detail(crate::chain::aux_matches_primary_text(
                current
                    .desired
                    .as_ref()
                    .is_some_and(|desired| desired.chain.is_some()),
            )));
        }
        // A third-level member is removed by the gesture that created it, not by the AUX key. The
        // refusal is fail-closed in the useful direction: the key does nothing rather than silently
        // dismantling a chain whose AUX is still carrying it.
        if matches!(key_intent, AuxKeyIntent::RefuseMegaRole) {
            return Err(PublicError::new(
                ErrorCode::ServerHoldsMegaRole,
                "this server is already part of a third-level chain",
            )
            .detail(
                "Remove it in mega-chain management (shift+m on its AUX, then shift+<n> on this \
                 row), then use it as an AUX channel.",
            ));
        }
        // Fail-closed (`CD-12`, `R2`): while intent is on but no chain is applied, a new AUX must not
        // start. Its config would carry no hop and its traffic would leave directly through the local
        // interface — the one outcome chain mode exists to prevent. Removing or repositioning an
        // existing member is unaffected, and an applied chain admits the node normally (`S-C`).
        if adding
            && current
                .desired
                .as_ref()
                .is_some_and(|desired| desired.chain.is_some())
            && current.applied.chain.is_none()
        {
            return Err(PublicError::new(
                ErrorCode::ChainRequiresPrimary,
                "connect the primary first: chain mode runs an AUX only through it",
            ));
        }
        // `§8.1` `ConnectAux` (`applied = on`): a node that cannot go through a chain at all is
        // refused **before** a process is touched. The same table and the same sentence as the enable
        // pre-flight — one function, two callers — because a node refused at the `+` key must say what
        // the same node says at the enable modal (`R12`).
        if adding && current.applied.chain.is_some() {
            let primary_spec = self.applied_primary_spec().await?;
            crate::chain::check_members([&server.spec], primary_spec.as_ref())?;
        }
        let primary_port = conns.iter().find(|c| c.primary).and_then(|c| c.socks_port);
        if let Some(target) = pinned_port {
            // Snapshot this before removing any occupant below. A port already assigned to one of our
            // RuntimeConnections is known to be ours; only an otherwise-busy port needs the separate
            // Zapret-container lookup.
            let runtime_owns_target =
                runtime_owns_applied_port(&current.applied.connections, target);
            if primary_port == Some(target) {
                return Err(PublicError::new(
                    ErrorCode::InvalidArgument,
                    "pinned AUX port cannot be the active Primary role port",
                ));
            }
            // The **non-primary** entry, for the reason the predicate above gives. The old
            // `position(|c| c.server_id == server_id)` could land on the Primary; the guard that caught
            // that ("the Primary cannot be removed through a pinned AUX slot") is unreachable now,
            // because a server holding the Primary role and no AUX entry was refused before this
            // branch was reached.
            let cursor_pos = aux_pos;
            if let Some(pos) = cursor_pos.filter(|pos| conns[*pos].socks_port == Some(target)) {
                conns.remove(pos);
            } else {
                if let Some(pos) = cursor_pos {
                    conns.remove(pos);
                }
                if let Some(pos) = conns.iter().position(|c| c.socks_port == Some(target)) {
                    conns.remove(pos);
                }
                // The slot has two possible owners: an ordinary runtime connection, and a Zapret
                // container exit. The runtime owner was detected before the removals above, so do
                // not ask the container subsystem about a port we already know is ours — WARP's
                // active nodes make this the common case, and a raw-tier CLI must not stand between
                // an ordinary pinned-AUX key and its plan. Only a busy port outside our runtime set
                // needs the container lookup; this preserves displacement of a Zapret exit and its
                // refusal to move an in-flight probe.
                if !runtime_owns_target {
                    self.release_aux_exit(target).await?;
                }
                conns.push(RuntimeConnection {
                    group_id: server.summary.group_id,
                    server_id,
                    profile_id: profile.id,
                    socks_port: Some(target),
                    primary: false,
                    share_lan: false,
                    parent_port: None,
                });
            }
        } else if let Some(pos) = aux_pos {
            conns.remove(pos);
            if conns.is_empty() {
                return self.stop_runtime().await;
            }
        } else {
            // The ceiling is the block, not a flat 16: one Primary plus the AUX slots when a Primary
            // is held, and the AUX slots alone when it is not.
            let ceiling = usize::from(neko_domain::ports::AUX_SLOTS) + usize::from(has_primary);
            if conns.len() >= ceiling {
                return Err(PublicError::new(
                    ErrorCode::ConnectionLimit,
                    format!("maximum {ceiling} SOCKS connections reached"),
                ));
            }
            conns.push(RuntimeConnection {
                group_id: server.summary.group_id,
                server_id,
                profile_id: profile.id,
                socks_port: None,
                primary: false,
                share_lan: false,
                parent_port: None,
            });
        }
        // `ADR-0242`: replacing the node on an AUX channel rewrites every third level that enters
        // through it. The channel keeps its port, so the children survive — but their protocol is now
        // sitting behind a different upstream, and the one table that decides whether that works is
        // `mega_support`. A child that cannot sit behind the new node is refused here, as the child
        // itself would have been; the same table means the two refusals cannot drift (`R12`).
        if let Some(target) = pinned_port {
            let children = conns
                .iter()
                .filter(|conn| conn.parent_port == Some(target))
                .map(|conn| conn.server_id)
                .collect::<Vec<_>>();
            if !children.is_empty() {
                let mut specs = Vec::with_capacity(children.len());
                for child in children {
                    specs.push(self.load_compatible_server(child).await?.spec);
                }
                crate::chain::check_mega_members(specs.iter(), &server.spec)?;
            }
        }
        // The role is left exactly as it was found. `normalize` (reached through `apply_runtime`)
        // places a flagged member first and refuses a plan wider than the block, so this returns a
        // set that is valid on its own without re-deciding who is Primary.
        let desired = DesiredRuntime {
            generation: current.applied.generation.saturating_add(1),
            profile_id: profile.id,
            socks_enabled: true,
            tun_enabled: current.desired.as_ref().is_some_and(|d| d.tun_enabled),
            // The switch the maintainer asked to keep: `shift+<n>` on another server replaces the
            // occupant of the **same port**, and the TUN is attached to the port, so it stays up and
            // now exits through the incoming member. `normalize` is what turns it off when the
            // gesture removes the last member on that port instead.
            tun_aux_port: carried_tun_target(&current),
            connections: conns,
            // Chain intent survives an ordinary connection change (`CD-16`): the session's port and
            // password are fixed, so the same `ChainSession` is carried into the new plan rather than
            // rebuilt. `None` when intent is off, which is the whole of the field.
            chain: current
                .desired
                .as_ref()
                .and_then(|desired| desired.chain.clone()),
        };
        self.apply_runtime(desired, profile).await
    }

    /// The **mega key**: add, remove, move or rebuild one third-level chain (`ADR-0242`).
    ///
    /// `shift+<n>` while the mega-chain management mode is armed is the AUX key one level down: the
    /// row under the cursor is the exit node, `parent_port` is the AUX channel the mode was armed on,
    /// and `target_port` is the third-level slot the number names. All three are explicit because the
    /// gesture names them: the parent is what the user armed, the port is what they pressed, and the
    /// row is what the cursor was on. A coordinator that guessed any of them would put a chain
    /// somewhere nobody pointed at.
    ///
    /// # What the key means
    ///
    /// [`DesiredRuntime::mega_key_intent`] answers, so the two gestures cannot drift (`R12`): the row
    /// is this parent's child on this port → remove; elsewhere → move; a different server already
    /// holds the port → rebuild; otherwise → add. A displaced chain is **replaced**, not refused: the
    /// port is the channel's identity (`ADR-0239`), and the confirmation the interface raises is where
    /// the user agrees to it.
    ///
    /// # Fail closed
    ///
    /// Without a chain **applied** there is no `chain-in` for the AUX to hop through, so a child
    /// started now would be a direct listener on its public port (`R2`). The key refuses and names the
    /// key that turns the mode on.
    ///
    /// # Errors
    ///
    /// [`ErrorCode::ChainRequiresPrimary`] when the chain is not applied, [`ErrorCode::AuxMatchesPrimary`]
    /// when the row holds the Primary, [`ErrorCode::MegaMatchesAux`] when it holds an AUX channel,
    /// [`ErrorCode::InvalidArgument`] when the parent channel is not in the plan,
    /// [`ErrorCode::ConnectionLimit`] when the third-level run is full, and whatever
    /// [`Self::apply_runtime`] returns.
    pub async fn toggle_mega(
        &self,
        server_id: ServerId,
        parent_port: u16,
        target_port: u16,
    ) -> Result<RuntimeSnapshot, PublicError> {
        self.ensure_runtime_free()?;
        let _move = self.inner.move_gate.lock().await;
        let profile = self.plan_profile().await?;
        let server = self.load_compatible_server(server_id).await?;
        let current = self.inner.runtime.snapshot();
        let Some(mut desired) = current.desired.clone() else {
            return Err(mega_needs_chain());
        };
        if desired.chain.is_none() || current.applied.chain.is_none() {
            return Err(mega_needs_chain());
        }
        // The parent's spec is what the child is judged against (`mega_support`), and it is loaded
        // from the **plan** rather than trusted from the caller: a port that names a channel is one
        // thing, and which node is on it is another.
        let Some(parent_id) = desired
            .aux()
            .find(|conn| conn.socks_port == Some(parent_port))
            .map(|conn| conn.server_id)
        else {
            return Err(PublicError::new(
                ErrorCode::InvalidArgument,
                "the AUX channel this mode is armed on is not in the plan",
            )
            .detail("press Esc, connect the AUX channel, and arm the mode again with shift+m"));
        };
        let parent_spec = self.load_compatible_server(parent_id).await?.spec;
        let intent = desired.mega_key_intent(parent_port, target_port, server_id);
        match intent {
            MegaKeyIntent::RefuseParentMissing => {
                return Err(PublicError::new(
                    ErrorCode::InvalidArgument,
                    "the AUX channel this mode is armed on is not in the plan",
                )
                .detail("press Esc and arm the mode again with shift+m"));
            }
            MegaKeyIntent::RefusePrimaryRole => {
                return Err(PublicError::new(
                    ErrorCode::AuxMatchesPrimary,
                    "this server is the primary connection",
                )
                .detail(
                    "a third level exits through a node that is neither the primary nor an AUX \
                     channel; press Esc and use another row",
                ));
            }
            MegaKeyIntent::RefuseAuxRole => {
                return Err(PublicError::new(
                    ErrorCode::MegaMatchesAux,
                    "this server is already an AUX channel",
                )
                .detail(
                    "a server holds one role: remove it from its AUX slot first, then use it as a \
                     third-level exit",
                ));
            }
            MegaKeyIntent::Add => {
                let ceiling = usize::from(neko_domain::ports::MEGA_SLOTS);
                if desired.mega().count() >= ceiling {
                    return Err(PublicError::new(
                        ErrorCode::ConnectionLimit,
                        format!("maximum {ceiling} third-level chains reached"),
                    ));
                }
                crate::chain::check_mega_members([&server.spec], &parent_spec)?;
                desired.connections.push(RuntimeConnection {
                    group_id: server.summary.group_id,
                    server_id,
                    profile_id: profile.id,
                    socks_port: Some(target_port),
                    primary: false,
                    share_lan: false,
                    parent_port: Some(parent_port),
                });
            }
            MegaKeyIntent::Remove { index } => {
                desired.connections.remove(index);
            }
            MegaKeyIntent::Move { index } => {
                let moved = desired.connections.remove(index);
                // The port is the identity of the channel: a chain already there is displaced by
                // this gesture, exactly as `Replace` does.
                desired.connections.retain(|conn| {
                    conn.parent_port.is_none() || conn.socks_port != Some(target_port)
                });
                crate::chain::check_mega_members([&server.spec], &parent_spec)?;
                desired.connections.push(RuntimeConnection {
                    socks_port: Some(target_port),
                    parent_port: Some(parent_port),
                    share_lan: moved.share_lan,
                    ..moved
                });
            }
            MegaKeyIntent::Replace { index } => {
                desired.connections.remove(index);
                crate::chain::check_mega_members([&server.spec], &parent_spec)?;
                desired.connections.push(RuntimeConnection {
                    group_id: server.summary.group_id,
                    server_id,
                    profile_id: profile.id,
                    socks_port: Some(target_port),
                    primary: false,
                    share_lan: false,
                    parent_port: Some(parent_port),
                });
            }
        }
        desired.generation = current.applied.generation.saturating_add(1);
        desired.socks_enabled = true;
        // The TUN follows the channel it names: `normalize` drops a target whose channel is gone, and
        // keeps it when the gesture rebuilt that channel around another node (`ADR-0169`).
        self.apply_runtime(desired, profile).await
    }

    /// Free an AUX slot a zapret exit is publishing on, because a connection is about to take it.
    ///
    /// # Why the two writers have to displace each other
    ///
    /// Slot `208n` is one resource with two kinds of occupant (`ADR-0047`): a SOCKS listener the
    /// runtime serves, or a container exit this product published. `shift+<n>` on a server row means
    /// "put this server on slot n", and only the first kind could be displaced — the pinned path
    /// removed a *connection* that held the port and had no idea a container could. So with an exit on
    /// 2081 the key answered `PortBusy: port 2081 is busy by a foreign process` and did nothing, while
    /// the port was not foreign at all: it was this product's own exit, and the user had asked for it.
    ///
    /// # The order, and the one case that is refused
    ///
    /// The exit is stopped **before** the plan is applied, so the port is released rather than raced
    /// for. A **probe** exit is not displaced: it is a measurement's instrument rather than a channel,
    /// and stopping it would silently end a test the user is running — so it is refused by name, and
    /// the message says the truthful thing, which is that the slot frees itself.
    ///
    /// # Why the container layer is asked only when it has to be
    ///
    /// An empty slot is the common case, and these are keystrokes: a bind probe answers "free" without
    /// spawning a container listing. The listing happens only when the port is genuinely held.
    ///
    /// # Errors
    ///
    /// [`ErrorCode::Conflict`] when the holder is a running probe, and whatever
    /// [`ZapretService::exit_down`] reports. Two things are deliberately **not** errors: a port held
    /// by a **foreign** process (nothing of ours is on it, and the plan's own port validation is what
    /// names that case) and one the **container layer cannot be asked about** — which is the state a
    /// machine without the raw tier is permanently in, and cannot be allowed to swallow a keystroke
    /// whose question has nothing to do with the raw tier.
    async fn release_aux_exit(&self, port: u16) -> Result<(), PublicError> {
        if ports::is_free(port) {
            return Ok(());
        }
        // The container layer is asked **best-effort**, and the failure has to be swallowed rather
        // than propagated. A bind probe cannot tell this product's own SOCKS listener from a foreign
        // process, so the ordinary case reaches this line: the `WARP` group is the one a user keeps
        // live, so its slots are busy with this product's own listeners and every `shift+<n>` there
        // asked the raw tier's daemon — a *different* subsystem, with its own CLI and its own
        // timeout — which exit holds a port nothing of the raw tier owns. When that daemon is not
        // answering, "is a zapret exit on this port?" has no answer, and the honest reading is
        // "nothing of ours could be named", which is exactly the branch the `find` below takes: the
        // plan's own port validation names a genuinely foreign holder.
        //
        // The one refusal that survives is the running **probe** (the next block), because that one
        // is not a failure to ask — it is an answer, and moving a measurement in flight is the thing
        // `ADR-0047` forbids.
        let status = match self.zapret_service()?.exit_status().await {
            Ok(status) => status,
            Err(error) => {
                tracing::warn!(
                    target: "runtime",
                    port,
                    error = %error.message,
                    "the raw tier could not be asked which exit holds this AUX slot; assuming none"
                );
                return Ok(());
            }
        };
        let Some(row) = status
            .exits
            .iter()
            .find(|row| row.host_port == Some(port) && row.running)
        else {
            return Ok(());
        };
        let Some(strategy) = row.strategy.clone() else {
            return Ok(());
        };
        if row.probe {
            return Err(PublicError::new(
                ErrorCode::Conflict,
                format!("AUX slot {port} is measuring {strategy}"),
            )
            .detail(
                "a strategy test publishes its probe from the same AUX pool, at its top, so the slot \
                 is busy until the test finishes; moving the probe would re-point a measurement that \
                 is already running. Press `+` to start this strategy on the next free slot, or \
                 `shift+<n>` for a different named slot",
            ));
        }
        // By **port**, which is what this function was given and what names exactly one container.
        // By name it would not: `ADR-0086` lets two engines hold one strategy name, so the name
        // selects both engines' exits and freeing this slot could take down the other one's channel.
        self.zapret_service()?
            .exit_down(&ZapretExitTarget::Port { port })
            .await?;
        Ok(())
    }

    /// Share a connection with the local network, or stop sharing it — an **absolute** intent
    /// (`nekotui-lan-share-implementation-handbook-v1.md` `D-03`).
    ///
    /// # Why the intent is absolute and not a toggle
    ///
    /// The modal acts on what the user is looking at, and what the user is looking at is the
    /// **applied** state. `apply_failure` deliberately leaves `desired` holding the attempt that
    /// failed while `applied` keeps the state that is really running (`F-3`), so after a refused
    /// enable the two disagree — and a *toggling* request computed from `desired` would then turn the
    /// feature **off** on the retry that was meant to turn it on (the defect this decision closes).
    /// Stating the target instead makes the request idempotent: asking twice for the same thing
    /// changes nothing the second time, and a retry after a failure is a retry.
    ///
    /// `_` keeps the toggling meaning users already have for it, resolved against the plan the daemon
    /// holds at the moment the gate is taken — see [`Self::toggle_lan`].
    pub async fn set_lan(
        &self,
        server_id: ServerId,
        enabled: bool,
    ) -> Result<RuntimeSnapshot, PublicError> {
        self.lan_move(server_id, LanIntent::Set(enabled)).await
    }

    /// The `_` key's move: the other of whatever the plan currently holds (`D-02`).
    ///
    /// The semantics of the key are unchanged — it is the quick flip it always was. What changed is
    /// where the "what does it currently hold" is read: inside the move gate, from a plan no other
    /// move is in the middle of replacing.
    pub async fn toggle_lan(&self, server_id: ServerId) -> Result<RuntimeSnapshot, PublicError> {
        self.lan_move(server_id, LanIntent::Flip).await
    }

    /// The one read-modify-write of `share_lan` (`R-02`), and the only place it is written.
    ///
    /// # The shape
    ///
    /// `ensure_runtime_free` (a *check* on the snapshot gate, released at once) → `move_gate` held for
    /// the whole of the read-modify-write including the apply → read the plan → decide → write one
    /// field → bump the generation → apply. Holding the gate across the apply is what makes two moves
    /// **serialise** rather than race: the second reads the plan the first produced.
    ///
    /// # The generation (`D-20`)
    ///
    /// `max(applied, desired) + 1`, not `applied + 1`. The coordinator refuses a plan whose
    /// generation is not strictly greater than what it holds, so after a failed apply — which leaves
    /// `desired` ahead of `applied` — `applied + 1` can name a generation that already exists and the
    /// retry is refused as `stale`. Taking the maximum makes the number strictly increasing within
    /// the process, and a `stale generation` conflict then means the gate was bypassed, which is a bug
    /// rather than a user-visible case.
    ///
    /// # The no-op
    ///
    /// Returned only when **both** halves already hold the target: the intent in `desired` and the
    /// truth in `applied`. `desired` alone is not enough — after a failure it holds an intent that was
    /// never applied, and answering that with "nothing to do" would leave the user looking at a modal
    /// that says the change happened when it did not.
    async fn lan_move(
        &self,
        server_id: ServerId,
        intent: LanIntent,
    ) -> Result<RuntimeSnapshot, PublicError> {
        self.ensure_runtime_free()?;
        let _move = self.inner.move_gate.lock().await;
        let profile = self.plan_profile().await?;
        let current = self.inner.runtime.snapshot();
        let not_connected =
            || PublicError::new(ErrorCode::RuntimeConflict, "server is not connected");
        let mut desired = current.desired.clone().ok_or_else(not_connected)?;
        let applied_share = current
            .applied
            .connections
            .iter()
            .find(|connection| connection.server_id == server_id)
            .map(|connection| connection.share_lan);
        let target = {
            let connection = desired
                .connections
                .iter_mut()
                .find(|connection| connection.server_id == server_id)
                .ok_or_else(not_connected)?;
            let target = match intent {
                LanIntent::Set(value) => value,
                LanIntent::Flip => !connection.share_lan,
            };
            if connection.share_lan == target && applied_share == Some(target) {
                return Ok(current);
            }
            connection.share_lan = target;
            target
        };
        let base = current.applied.generation.max(desired.generation);
        desired.generation = base.saturating_add(1);
        let snapshot = self.apply_runtime(desired, profile).await?;
        if target {
            self.inner.events.log("warn", format!("LAN sharing enabled for {server_id}; local network peers can use this SOCKS port")).await;
        } else {
            self.inner
                .events
                .log("info", format!("LAN sharing disabled for {server_id}"))
                .await;
        }
        Ok(snapshot)
    }

    /// Toggle the TUN plane, **resolving a Primary** when the runtime does not hold one.
    ///
    /// # Why this resolves instead of refusing
    ///
    /// Before the plan model allowed an AUX-only set, "nothing is connected" was the only state with
    /// no Primary, and this path handled it by starting the **persisted selection** —
    /// `profile.selected_server_id` is what the last connected server left behind, and it survives a
    /// restart, so enabling TUN with nothing up brought the previous server back. Allowing AUX without
    /// a Primary added a *second* such state, and the first cut of that change refused it — which lost
    /// the behaviour: a user with only an AUX channel up pressed `t` and was told to connect a Primary
    /// first. TUN is the *reason* to have a Primary, so it resolves one instead.
    ///
    /// The precedence is the same question the empty case always answered, now also asked of a
    /// non-empty AUX-only set:
    ///
    /// 1. the persisted selection — **promoted** if it is already in the set (its AUX slot becomes
    ///    the role port) or **added** if it is not, which is the old "remember what was working";
    /// 2. otherwise the first connection already up, promoted — the "or whatever was connected"
    ///    fallback;
    /// 3. otherwise a refusal that asks for a selection.
    pub async fn toggle_tun(&self) -> Result<RuntimeSnapshot, PublicError> {
        self.ensure_runtime_free()?;
        // `D-05`, and the race it was written for: `_` flips `desired.share_lan` while `t` flips
        // `desired.tun_enabled`, and without a shared gate each reads the plan the other is about to
        // replace — so one of the two user actions disappears. The gate is what makes the second read
        // the first's result.
        let _move = self.inner.move_gate.lock().await;
        let profile = self.plan_profile().await?;
        let current = self.inner.runtime.snapshot();
        let mut desired = current.desired.clone().unwrap_or(DesiredRuntime {
            generation: current.applied.generation,
            profile_id: profile.id,
            socks_enabled: true,
            tun_enabled: false,
            tun_aux_port: None,
            connections: Vec::new(),
            chain: None,
        });
        desired.generation = current.applied.generation.saturating_add(1);
        desired.tun_enabled = !desired.tun_enabled;
        // `ADR-0169`: `t` is the **Primary's** toggle, so the target is cleared in both directions —
        // switching the plane on always means the Primary, and switching it off must not leave a plan
        // that says "off" while remembering where it used to exit. `shift+t` is the only key that
        // sets a target, and it sets it after this.
        desired.tun_aux_port = None;
        desired.socks_enabled = true;
        // TUN's bridge inbound lives in the Primary's sing-box config (`single_config`, via
        // `tun_bridge_port`), so enabling it on a set with no Primary has to resolve a Primary first,
        // and a set that resolves none is refused by name.
        if desired.tun_enabled
            && !desired.connections.iter().any(|conn| conn.primary)
            && !self.ensure_primary(&mut desired, &profile).await?
        {
            return Err(PublicError::new(
                ErrorCode::InvalidArgument,
                "select a server before enabling TUN",
            ));
        }
        self.apply_runtime(desired, profile).await
    }

    /// `shift+t`: put the TUN on the AUX channel this server holds, or turn an active TUN off.
    ///
    /// # One key, two directions, and the direction is read from the runtime
    ///
    /// The maintainer's rule is that **either** TUN key only ever *stops* a TUN that is already up:
    /// `t` and `shift+t` are the same gesture in that state, because a user who wants the capture gone
    /// should not have to remember which exit they gave it. So the first question is `tun_enabled`, and
    /// the target is not consulted at all.
    ///
    /// # Why the port comes from `applied`
    ///
    /// The TUN dials a **listener**, so the port has to be one that is really bound. `applied` is the
    /// fact (`desired` may hold a port the coordinator has not allocated yet), and the AUX member is
    /// found by the role flag rather than by position, like every other reader of the plan.
    ///
    /// # What is refused
    ///
    /// A server with no AUX channel is refused by name: there is nothing to attach the capture to, and
    /// the sentence names the key that would create one. The TUI asks the same question before it shows
    /// its modal — that is a *preview* of this refusal, not a second guard of it, because the plan can
    /// move while the modal is open and this call is the one that decides.
    ///
    /// # Errors
    ///
    /// [`ErrorCode::InvalidArgument`] when the server holds no AUX channel, and whatever
    /// [`Self::apply_runtime`] returns.
    pub async fn toggle_tun_aux(
        &self,
        server_id: ServerId,
    ) -> Result<RuntimeSnapshot, PublicError> {
        self.ensure_runtime_free()?;
        // The same gate `toggle_tun` takes, for the same reason: this is a read-modify-write of the
        // plan, and a concurrent `_`/`t` must not read the plan this call is about to replace.
        let _move = self.inner.move_gate.lock().await;
        let profile = self.plan_profile().await?;
        let current = self.inner.runtime.snapshot();
        let mut desired = current.desired.clone().unwrap_or(DesiredRuntime {
            generation: current.applied.generation,
            profile_id: profile.id,
            socks_enabled: true,
            tun_enabled: false,
            tun_aux_port: None,
            connections: Vec::new(),
            chain: None,
        });
        desired.generation = current.applied.generation.saturating_add(1);
        if desired.tun_enabled {
            desired.tun_enabled = false;
            desired.tun_aux_port = None;
            return self.apply_runtime(desired, profile).await;
        }
        let Some(port) = current
            .applied
            .connections
            .iter()
            .find(|conn| !conn.primary && conn.server_id == server_id)
            .map(|conn| conn.socks_addr.port())
        else {
            return Err(PublicError::new(
                ErrorCode::InvalidArgument,
                "this server has no AUX channel, so there is nothing to attach the TUN to",
            )
            .detail(
                "connect it on an AUX channel first — `+` for the next free slot, or `shift+<n>` for \
                 a named one — and press `shift+t` again",
            ));
        };
        desired.socks_enabled = true;
        desired.tun_enabled = true;
        desired.tun_aux_port = Some(port);
        self.apply_runtime(desired, profile).await
    }

    /// Drop connections whose server is no longer in the catalogue, and say so once.
    ///
    /// The persisted plan is not a cache of the catalogue: a subscription re-import replaces its
    /// rows with new ids, and a restore from an older database can name a row that a later import
    /// removed. Every runtime move reads that plan, so a missing row used to turn every `t`,
    /// `shift+t`, `_` and `Enter` into the same `server not found` — the live defect this iteration
    /// diagnosed. Pruning here is the plan healing itself rather than a TUN special case.
    async fn prune_missing_connections(
        &self,
        desired: &mut DesiredRuntime,
        _profile: &neko_domain::Profile,
    ) -> Result<(), PublicError> {
        let connections = std::mem::take(&mut desired.connections);
        let mut kept = Vec::with_capacity(connections.len());
        for connection in connections {
            match self.inner.db.get_server(connection.server_id).await {
                Ok(Some(_)) => kept.push(connection),
                Ok(None) => {
                    tracing::warn!(
                        target: "nekoray_diag",
                        server = %connection.server_id,
                        primary = connection.primary,
                        "dropping a plan connection whose server no longer exists"
                    );
                    self.inner
                        .events
                        .log(
                            "warn",
                            format!(
                                "the plan named server {} which no longer exists; its connection was dropped",
                                connection.server_id
                            ),
                        )
                        .await;
                }
                Err(error) => return Err(error),
            }
        }
        desired.connections = kept;
        Ok(())
    }

    /// Promote the first connection that can hold the Primary role, and say whether one existed.
    ///
    /// The role is mutually exclusive with a third-level membership (`normalize` refuses a member that
    /// claims both), so the first **root** connection is chosen; a set made only of children still gets
    /// its first row rather than a refusal, and that row is detached from its parent as part of becoming
    /// the root. The caller is the last resort of [`AppService::ensure_primary`], after a remembered
    /// selection turned out to name a deleted row.
    fn promote_first_connection(desired: &mut DesiredRuntime) -> bool {
        let Some(index) = desired
            .connections
            .iter()
            .position(|connection| connection.parent_port.is_none())
            .or(if desired.connections.is_empty() {
                None
            } else {
                Some(0)
            })
        else {
            return false;
        };
        let connection = &mut desired.connections[index];
        connection.primary = true;
        connection.socks_port = None;
        connection.parent_port = None;
        true
    }

    /// Give `desired` a Primary, resolving one the way the empty-runtime path always did.
    ///
    /// # The precedence, and why it is shared
    ///
    /// The two actions that need a Primary — **TUN** (its bridge inbound lives in the Primary's
    /// sing-box config) and the **system proxy** (it dials the Primary's port) — resolve one rather
    /// than refuse an empty or AUX-only runtime. Both ask the same question "nothing is connected"
    /// always answered, and the answer is the user's remembered intent:
    ///
    /// 1. the persisted selection, `profile.selected_server_id` — what the last connected server left
    ///    behind, and it survives a restart: **promoted** if it is already in the set, **added** if it
    ///    is not;
    /// 2. otherwise the first connection already up, promoted — the "whatever was connected"
    ///    fallback when nothing is selected;
    /// 3. otherwise nothing was resolved, and the caller says what to select (a neutral `Ok(false)`
    ///    rather than an error, because the right sentence differs per action).
    ///
    /// A promoted connection's `socks_port` is cleared so the role is placed on the block's **base**
    /// port by the coordinator rather than keeping the AUX slot number it happened to hold; an added
    /// connection starts with no port for the same reason.
    ///
    /// # Errors
    ///
    /// Whatever [`Self::load_compatible_server`] reports when the selection exists but cannot serve.
    async fn ensure_primary(
        &self,
        desired: &mut DesiredRuntime,
        profile: &neko_domain::Profile,
    ) -> Result<bool, PublicError> {
        if let Some(server_id) = profile.selected_server_id {
            if let Some(conn) = desired
                .connections
                .iter_mut()
                .find(|conn| conn.server_id == server_id)
            {
                conn.primary = true;
                conn.socks_port = None;
                return Ok(true);
            }
            // A remembered selection is a hint, not a promise: the row may have been deleted by a
            // later import. Falling through to "the first connection up" is the behaviour the
            // caller wants, and a hard `server not found` here is what made TUN unstartable on a
            // machine whose selection had gone.
            let server = match self.load_compatible_server(server_id).await {
                Ok(server) => server,
                Err(error) if error.code == ErrorCode::NotFound => {
                    tracing::warn!(
                        target: "nekoray_diag",
                        server = %server_id,
                        "the remembered primary no longer exists; resolving another"
                    );
                    return Ok(Self::promote_first_connection(desired));
                }
                Err(error) => return Err(error),
            };
            desired.connections.push(RuntimeConnection {
                group_id: server.summary.group_id,
                server_id,
                profile_id: profile.id,
                socks_port: None,
                primary: true,
                share_lan: false,
                parent_port: None,
            });
            return Ok(true);
        }
        Ok(Self::promote_first_connection(desired))
    }

    /// Point the machine's system proxy at `server_id`'s **AUX channel** (`ADR-0200`, `shift+o`).
    ///
    /// The gesture is the mirror of `shift+t`: `o` is about the machine and dials the Primary, while
    /// this one names a row and dials that row's AUX listener. In the state where the proxy is
    /// already up both keys mean the same thing — turn it off — because there is nothing to say about
    /// *where* to point a proxy that is already pointed, and a second keystroke must not be a way to
    /// move a live system-wide dial without saying so.
    ///
    /// The port is resolved here, from the applied snapshot, and never by the caller: the AUX slot's
    /// port belongs to the coordinator, so the refusal below is the same sentence for a local and a
    /// remote caller (`CD-19`).
    ///
    /// # Errors
    ///
    /// [`ErrorCode::InvalidArgument`] when the server holds no AUX channel, [`ErrorCode::RuntimeConflict`]
    /// when the channel is applied but not observed ready, and whatever the platform backend or the
    /// journal reports.
    pub async fn set_system_proxy_aux(
        &self,
        server_id: ServerId,
    ) -> Result<SystemProxySnapshot, PublicError> {
        self.ensure_runtime_free()?;
        // The disable half touches no plan — it is an OS write, not a runtime move — so it returns
        // before the gate, exactly as `set_system_proxy(false)` does.
        if self.system_proxy_status().await.status == SystemProxyStatus::Enabled {
            return self.disable_system_proxy_owned().await;
        }
        let _move = self.inner.move_gate.lock().await;
        let runtime = self.inner.runtime.snapshot();
        let Some(channel) = runtime
            .applied
            .connections
            .iter()
            .find(|conn| !conn.primary && conn.server_id == server_id)
        else {
            return Err(PublicError::new(
                ErrorCode::InvalidArgument,
                "this server has no AUX channel, so there is nothing to point the system proxy at",
            )
            .detail(
                "connect it on an AUX channel first — `+` for the next free slot, or `shift+<n>` for \
                 a named one — and press `shift+o` again",
            ));
        };
        // The channel has to be **this** one, not merely "an AUX channel": a third-level exit is its
        // own process (`ADR-0240`), and the aggregate `Slots.mega` cannot answer for a single chain.
        // `ChainSnapshot.mega` can, and it is the same per-chain fact the table and the `m` window
        // read (`ADR-0243`) — so a system proxy pointed at an exit whose process never started is
        // refused here instead of being written to a port nothing answers.
        let third_level = runtime
            .desired
            .as_ref()
            .is_some_and(|desired| desired.mega().any(|child| child.server_id == server_id));
        let ready = if third_level {
            runtime
                .chain
                .mega
                .iter()
                .any(|mega| mega.port == channel.socks_addr.port())
        } else {
            runtime_slot_is_ready(&runtime, RuntimeSlot::Aux)
        };
        if !ready {
            return Err(PublicError::new(
                ErrorCode::RuntimeConflict,
                if third_level {
                    "the third-level chain is not observed ready"
                } else {
                    "the AUX channel is not observed ready"
                },
            ));
        }
        let host = if channel.socks_addr.ip().is_unspecified() {
            IpAddr::V4(Ipv4Addr::LOCALHOST)
        } else {
            channel.socks_addr.ip()
        };
        let endpoint = SocketAddr::new(host, channel.socks_addr.port());
        self.enable_system_proxy_on_endpoint(&runtime, endpoint)
            .await
    }

    pub async fn set_system_proxy(
        &self,
        enabled: bool,
    ) -> Result<SystemProxySnapshot, PublicError> {
        self.ensure_runtime_free()?;
        if !enabled {
            return self.disable_system_proxy_owned().await;
        }
        // `D-05`: the enable path may resolve and apply a Primary, which is a read-modify-write of the
        // plan like any other move. The disable path above touches no plan and deliberately returns
        // before the gate — it is an OS write, not a runtime move.
        let _move = self.inner.move_gate.lock().await;
        let mut runtime = self.inner.runtime.snapshot();
        // The system proxy dials the Primary's port, so an AUX-only (or empty) runtime has to
        // have a Primary resolved before it can be pointed at — the same rule TUN follows, and
        // the same "remember what was working" the empty case always had. Refusing here was the
        // regression the AUX-only model introduced: the user pressed `o` and was told to connect
        // a Primary, instead of being connected.
        if !runtime.applied.connections.iter().any(|c| c.primary) {
            let profile = self.plan_profile().await?;
            let mut desired = runtime.desired.clone().unwrap_or(DesiredRuntime {
                generation: runtime.applied.generation,
                profile_id: profile.id,
                socks_enabled: true,
                tun_enabled: false,
                tun_aux_port: None,
                connections: Vec::new(),
                chain: None,
            });
            desired.generation = runtime.applied.generation.saturating_add(1);
            desired.socks_enabled = true;
            if !self.ensure_primary(&mut desired, &profile).await? {
                return Err(PublicError::new(
                    ErrorCode::InvalidArgument,
                    "select a server before enabling the system proxy",
                ));
            }
            runtime = self.apply_runtime(desired, profile).await?;
        }
        self.enable_system_proxy_on_applied_primary(&runtime).await
    }

    /// Point the machine's proxy at the Primary a snapshot already holds (snapshot handbook §9.5
    /// SP-3).
    ///
    /// This is the half of `set_system_proxy(true)` **after** the Primary is known to be applied: it
    /// finds the role, proves the slot is observed ready, records the OS state it is about to
    /// overwrite, applies and journals. It is a separate function so a restore can reach it without
    /// the public method's gate check (`F-04`) and, crucially, **without** `ensure_primary` — a
    /// restore that promoted a server out of the profile would replace the user's plan with something
    /// the layer never described (`§9.5`, `O-10`).
    ///
    /// # Errors
    ///
    /// [`ErrorCode::RuntimeConflict`] when the snapshot holds no Primary or its slot is not observed
    /// ready, plus whatever the platform backend or the journal reports.
    pub(crate) async fn enable_system_proxy_on_applied_primary(
        &self,
        runtime: &RuntimeSnapshot,
    ) -> Result<SystemProxySnapshot, PublicError> {
        let primary = runtime
            .applied
            .connections
            .iter()
            .find(|c| c.primary)
            .ok_or_else(|| {
                PublicError::new(
                    ErrorCode::RuntimeConflict,
                    "Primary SOCKS must be running before system proxy can be enabled",
                )
            })?;
        if !runtime_slot_is_ready(runtime, RuntimeSlot::Primary) {
            return Err(PublicError::new(
                ErrorCode::RuntimeConflict,
                "Primary SOCKS is not observed ready",
            ));
        }
        let host = if primary.socks_addr.ip().is_unspecified() {
            IpAddr::V4(Ipv4Addr::LOCALHOST)
        } else {
            primary.socks_addr.ip()
        };
        let endpoint = SocketAddr::new(host, primary.socks_addr.port());
        self.enable_system_proxy_on_endpoint(runtime, endpoint)
            .await
    }

    /// Point the machine's proxy at one **endpoint** the snapshot already holds (`ADR-0200`).
    ///
    /// This is the whole of the enable path after the caller has decided *which* channel the OS proxy
    /// should dial: it records the OS state it is about to overwrite, applies, journals and announces.
    /// The Primary and the AUX gesture differ in the endpoint they resolve and in nothing else, so
    /// there is one implementation — a second copy would be a second place to forget the journal, and
    /// a proxy a user cannot get rid of is the failure this journal exists to prevent.
    async fn enable_system_proxy_on_endpoint(
        &self,
        runtime: &RuntimeSnapshot,
        endpoint: SocketAddr,
    ) -> Result<SystemProxySnapshot, PublicError> {
        let backend = NativeSystemProxy;
        let host = endpoint.ip();
        let port = endpoint.port();
        let before = backend.snapshot()?;
        let applied = match backend.apply_socks(host, port) {
            Ok(applied) => applied,
            Err(error) => {
                return Err(proxy_enable_error(error, backend.restore(&before)));
            }
        };
        let before_json = match serde_json::to_string(&before).map_err(json_error) {
            Ok(value) => value,
            Err(error) => {
                return Err(proxy_enable_error(
                    error,
                    rollback_proxy_enable(&backend, &before, &applied),
                ));
            }
        };
        let applied_json = match serde_json::to_string(&applied).map_err(json_error) {
            Ok(value) => value,
            Err(error) => {
                return Err(proxy_enable_error(
                    error,
                    rollback_proxy_enable(&backend, &before, &applied),
                ));
            }
        };
        let state = SystemProxyPersistedState {
            generation: runtime.applied.generation,
            backend: Some(before.backend.clone()),
            enabled_by_us: true,
            snapshot_json: Some(before_json),
            applied_state_json: Some(applied_json),
            ownership_fingerprint: Some(snapshot_fingerprint(&applied)),
            status: "enabled".into(),
        };
        if let Err(error) = self.inner.db.save_system_proxy_journal(state).await {
            return Err(proxy_enable_error(
                error,
                rollback_proxy_enable(&backend, &before, &applied),
            ));
        }
        let snapshot = SystemProxySnapshot {
            status: SystemProxyStatus::Enabled,
            endpoint: Some(endpoint),
            message: None,
        };
        self.inner
            .events
            .emit(Event::SystemProxyChanged {
                snapshot: snapshot.clone(),
            })
            .await;
        Ok(snapshot)
    }

    /// Put the machine's proxy back if we were the ones who set it (snapshot handbook §9.5 SP-2).
    ///
    /// The whole of `set_system_proxy(false)`, extracted so a restore can reach it without the
    /// public method's gate check (`F-04`). It is a no-op when the journal does not say the proxy is
    /// ours — the same guard `stop_runtime` used to make before calling the public method — and when
    /// the proxy **was** ours but the OS value no longer matches what we wrote, it clears ownership
    /// rather than overwriting somebody else's change (`ADR-0008`).
    ///
    /// # Errors
    ///
    /// [`ErrorCode::DatabaseError`] when the journal is missing a snapshot it claims to have, plus
    /// whatever the platform backend reports.
    pub(crate) async fn disable_system_proxy_owned(
        &self,
    ) -> Result<SystemProxySnapshot, PublicError> {
        let backend = NativeSystemProxy;
        let mut journal = self.inner.db.load_system_proxy_journal().await?;
        if !journal.enabled_by_us {
            return Ok(SystemProxySnapshot::default());
        }
        let before: ProxySnapshot = journal
            .snapshot_json
            .as_deref()
            .ok_or_else(|| {
                PublicError::new(
                    ErrorCode::DatabaseError,
                    "system proxy restore snapshot is missing",
                )
            })
            .and_then(|v| serde_json::from_str(v).map_err(json_error))?;
        let applied: ProxySnapshot = journal
            .applied_state_json
            .as_deref()
            .ok_or_else(|| {
                PublicError::new(
                    ErrorCode::DatabaseError,
                    "system proxy applied snapshot is missing",
                )
            })
            .and_then(|v| serde_json::from_str(v).map_err(json_error))?;
        let current = backend.snapshot()?;
        if current != applied {
            journal.enabled_by_us = false;
            journal.status = "externally_modified".into();
            self.inner.db.save_system_proxy_journal(journal).await?;
            let snapshot = SystemProxySnapshot {
                status: SystemProxyStatus::ExternallyModified,
                endpoint: None,
                message: Some(
                    "system proxy was changed externally; previous settings were not overwritten"
                        .into(),
                ),
            };
            self.inner
                .events
                .emit(Event::SystemProxyChanged {
                    snapshot: snapshot.clone(),
                })
                .await;
            return Ok(snapshot);
        }
        backend.restore(&before)?;
        journal.enabled_by_us = false;
        journal.status = "idle".into();
        journal.applied_state_json = None;
        journal.ownership_fingerprint = None;
        self.inner.db.save_system_proxy_journal(journal).await?;
        let snapshot = SystemProxySnapshot::default();
        self.inner
            .events
            .emit(Event::SystemProxyChanged {
                snapshot: snapshot.clone(),
            })
            .await;
        Ok(snapshot)
    }

    pub async fn runtime_flows(&self) -> Result<Vec<RuntimeFlowSummary>, PublicError> {
        let runtime = self.inner.runtime.snapshot();
        let mut flows = Vec::new();
        // TUN is the process-attribution authority for captured OS traffic. Query it before
        // Primary so a modal shows the originating process rather than the internal bridge.
        let ports = [
            (
                RuntimeSlot::Tun,
                self.inner.cfg.app_config.controller_port.saturating_add(1),
            ),
            (
                RuntimeSlot::Primary,
                self.inner.cfg.app_config.controller_port,
            ),
            (
                RuntimeSlot::Aux,
                self.inner.cfg.app_config.controller_port.saturating_add(2),
            ),
        ];
        for (slot, port) in ports {
            if !runtime_slot_is_ready(&runtime, slot) {
                continue;
            }
            match fetch_controller_flows(&self.inner.http, port, slot).await {
                Ok(mut slot_flows) => {
                    if slot == RuntimeSlot::Primary {
                        slot_flows.retain(|flow| !is_internal_tun_bridge(flow));
                    }
                    flows.append(&mut slot_flows);
                }
                Err(err) if slot == RuntimeSlot::Primary => return Err(err),
                Err(err) => {
                    self.inner
                        .events
                        .log(
                            "debug",
                            format!("live flows unavailable for {slot:?}: {}", err.message),
                        )
                        .await;
                }
            }
            if flows.len() >= 512 {
                flows.truncate(512);
                break;
            }
        }
        flows.sort_by_key(|flow| std::cmp::Reverse(flow.upload.saturating_add(flow.download)));
        Ok(flows)
    }

    pub async fn service_status(&self) -> Result<ServiceSnapshot, PublicError> {
        let mut snapshot = tokio::task::spawn_blocking(neko_platform::service::snapshot)
            .await
            .map_err(|e| {
                PublicError::new(ErrorCode::Internal, "service status task failed")
                    .detail(e.to_string())
            })??;
        // The platform answers about the registration; the policy is this installation's own fact
        // and lives in the configuration. Joined here, where both are in hand, so the interface gets
        // one answer to "what happens when I am not looking" rather than two it has to merge.
        snapshot.restore_on_start = self.inner.cfg.app_config.restore_on_start;
        Ok(snapshot)
    }

    pub async fn service_action(
        &self,
        action: ServiceAction,
    ) -> Result<ServiceSnapshot, PublicError> {
        // Stopping a daemon from its own HTTP request must not wait for systemd/launchd/task
        // scheduler to synchronously reap the process that is serving this response. Return a
        // predicted stopped state, then let a detached thread request the service stop.
        if self.inner.cfg.mode == BackendMode::Daemon && action == ServiceAction::Stop {
            let mut snapshot = self.service_status().await?;
            snapshot.running = false;
            snapshot.message =
                Some("service stop requested; daemon will disconnect after this response".into());
            std::thread::spawn(|| {
                std::thread::sleep(std::time::Duration::from_millis(150));
                let _ = neko_platform::service::stop();
            });
            return Ok(snapshot);
        }
        let installing = action == ServiceAction::Install;
        let mut snapshot =
            tokio::task::spawn_blocking(move || neko_platform::service::perform(action))
                .await
                .map_err(|e| {
                    PublicError::new(ErrorCode::Internal, "service action task failed")
                        .detail(e.to_string())
                })??;
        // Installing the service is the moment the user says "keep this running without me", so it
        // is also the moment the answer to "and bring it back when the machine does?" is recorded
        // (`RestoreOnStart`). Recording it here — rather than baking it into the registration — is
        // what makes one policy work on three platforms: a launchd plist and a systemd unit can carry
        // an environment, a Task Scheduler action cannot, and a policy that existed on two of them
        // would be a policy nobody could reason about.
        //
        // A failed write does not fail the install: the service *is* installed, and the policy is
        // reported rather than raised, exactly as the zapret job note below is.
        if installing {
            match neko_platform::AppConfig::persist_restore_on_start(
                &self.inner.cfg.paths,
                self.inner.cfg.app_config.restore_on_start,
            ) {
                Ok(()) => {}
                Err(error) => {
                    let note = format!("restore policy not recorded: {}", error.message);
                    snapshot.message = Some(match snapshot.message.take() {
                        Some(existing) => format!("{existing}; {note}"),
                        None => note,
                    });
                }
            }
        }
        snapshot.restore_on_start = self.inner.cfg.app_config.restore_on_start;
        // "Устанавливается и nekotuid, и zapretd" (ADR-0033 decision 5). `perform` above installs
        // the user agent and nothing else; the `zapretd` job definitions are written **without**
        // being loaded, because `zapretd` cannot come up before a strategy document exists — the
        // first daemon-mode enable loads them.
        //
        // A failure here is reported, never raised: the service *is* installed, and refusing the
        // whole operation over a zapret job the user may not have fetched would hide the half that
        // worked. The engine is optional by construction (ADR-0031 decision 1), so "no engine" is
        // the normal state of a default install.
        if installing && let Err(error) = self.inner.runtime.zapret_install_jobs().await {
            let note = format!("zapret service jobs not installed: {}", error.message);
            snapshot.message = Some(match snapshot.message.take() {
                Some(existing) => format!("{existing}; {note}"),
                None => note,
            });
        }
        Ok(snapshot)
    }

    /// Stop everything, because the **user** asked for it (`Reset runtime`, and the `down` path).
    ///
    /// The runtime is emptied and the auto snapshot is cleared with it: "nothing was connected" is the
    /// state the next start must bring back, and leaving the previous observation behind would make a
    /// deliberate disconnect reappear after a reboot.
    ///
    /// # Errors
    ///
    /// As [`Self::stop_runtime_body`].
    pub async fn stop_runtime(&self) -> Result<RuntimeSnapshot, PublicError> {
        let snapshot = self.stop_runtime_body().await?;
        // After the stop, not before: a failed stop leaves the runtime up, and the observation of it
        // is then still true. A failure to clear is logged and not raised — the stop itself succeeded,
        // and the next capture will rewrite the row with the empty state anyway.
        if let Err(error) = self.inner.db.clear_auto_layer().await {
            self.inner
                .events
                .log(
                    "warn",
                    format!("the auto snapshot was not cleared: {}", error.message),
                )
                .await;
        }
        Ok(snapshot)
    }

    /// Stop everything because **another owner is taking over** — the `b` handoff, and the daemon's
    /// own shutdown.
    ///
    /// The difference from [`Self::stop_runtime`] is exactly one thing, and it is the reason this is a
    /// separate method rather than a flag nobody reads: the auto snapshot must **survive**, because
    /// the process that starts next is the one that brings the session back. Without it, a `b`
    /// switch would end with an empty observation and a handoff that silently disconnects — and the
    /// daemon's SIGTERM at logout would erase the very state the next boot is supposed to restore, on
    /// macOS and Linux but not on Windows, whose shutdown is a kill (`ADR-0163`).
    ///
    /// # Errors
    ///
    /// As [`Self::stop_runtime_body`].
    pub async fn stop_runtime_for_handoff(&self) -> Result<RuntimeSnapshot, PublicError> {
        // Set before the first mutation, so no capture can slip in between; never cleared, because
        // after this the runtime is empty *on purpose* and this process is on its way out.
        self.inner
            .auto_capture_suspended
            .store(true, Ordering::SeqCst);
        self.stop_runtime_body().await
    }

    /// The shared body: proxy, runtime, plan, sidecars.
    ///
    /// # Errors
    ///
    /// [`ErrorCode::RuntimeBusy`] when a snapshot operation holds the gate, whatever the system-proxy
    /// disable reports, and whatever the coordinator reports when it stops.
    async fn stop_runtime_body(&self) -> Result<RuntimeSnapshot, PublicError> {
        self.ensure_runtime_free()?;
        if self
            .inner
            .db
            .load_system_proxy_journal()
            .await
            .is_ok_and(|j| j.enabled_by_us)
        {
            // The internal path, not the public `set_system_proxy(false)`: `stop_runtime` is itself
            // behind the gate, and the disable half is now reachable without it (`§9.5` SP-2). The
            // outer `is_ok_and` guard is kept so a journal read that fails still lets the runtime
            // stop, which is what this did before.
            self.disable_system_proxy_owned().await?;
        }
        let previous_generation = self.inner.runtime.snapshot().applied.generation;
        let snapshot = self.inner.runtime.stop().await?;
        self.inner
            .db
            .clear_runtime_desired(previous_generation.saturating_add(1))
            .await?;
        self.inner
            .events
            .emit(Event::RuntimeChanged {
                snapshot: snapshot.clone(),
            })
            .await;
        self.inner.events.log("info", "runtime stopped").await;
        // Nothing is in the plan any more, so nothing needs a sidecar (`ADR-0118`). This is the other
        // half of the per-node lifecycle, and it is what makes `stop` mean "no WARP process is left
        // running" rather than "the plan is gone but its tunnels are still up".
        self.retain_warp_sidecars(&[]).await;
        Ok(snapshot)
    }

    pub async fn operation(&self, id: OperationId) -> Result<OperationSnapshot, PublicError> {
        self.inner.operations.get(id).await
    }

    pub async fn cancel_operation(
        &self,
        id: OperationId,
    ) -> Result<OperationSnapshot, PublicError> {
        // A restore that has begun applying cannot be cancelled (snapshot handbook §9.2a): the
        // coordinator owns the apply, and a cancel that claimed otherwise would report a state the
        // product is not in. `RuntimeBusy` is the answer, with the instruction to wait.
        let requested = self.inner.operations.get(id).await?;
        if requested.kind == OperationKind::LayerRestore
            && requested.state == OperationState::Running
            && !self.layer_stage().is_cancellable()
        {
            return Err(PublicError::new(
                ErrorCode::RuntimeBusy,
                "the restore has already begun applying",
            )
            .detail("wait for it to finish"));
        }
        let snapshot = self.inner.operations.cancel(id).await?;
        self.inner
            .events
            .emit(Event::OperationFinished {
                snapshot: snapshot.clone(),
            })
            .await;
        Ok(snapshot)
    }

    pub async fn start_latency_current(&self) -> Result<OperationSnapshot, PublicError> {
        self.start_latency_current_from(None, TestOrder::Original)
            .await
    }

    pub async fn start_latency_current_from(
        &self,
        start_server_id: Option<ServerId>,
        order: TestOrder,
    ) -> Result<OperationSnapshot, PublicError> {
        let cat = self
            .inner
            .catalog
            .snapshot()
            .await
            .ok_or_else(|| PublicError::new(ErrorCode::NotFound, "no active catalog"))?;
        let rows = test_rows_from(cat.rows, start_server_id, order)?;
        self.start_latency_rows(
            rows,
            format!("group:{}", cat.group_id),
            "latency · current group · cursor down",
        )
        .await
    }

    pub async fn start_latency_all(&self) -> Result<OperationSnapshot, PublicError> {
        let groups = self.inner.db.list_groups().await?;
        let mut rows = Vec::new();
        for group in groups {
            let (_, mut group_rows) = self.inner.db.list_summaries(group.id).await?;
            rows.append(&mut group_rows);
        }
        self.start_latency_rows(rows, "all-groups", "latency · all groups")
            .await
    }

    async fn start_latency_rows(
        &self,
        rows: Vec<neko_domain::ServerSummary>,
        scope_key: impl Into<String>,
        label: impl Into<String>,
    ) -> Result<OperationSnapshot, PublicError> {
        self.chain_measurement_guard()?;
        let total = u64::try_from(rows.len()).unwrap_or(u64::MAX);
        let (snapshot, cancellation) = self
            .inner
            .operations
            .begin_test(
                OperationKind::LatencyTest,
                scope_key,
                Some(total),
                Some(label.into()),
            )
            .await?;
        self.inner
            .events
            .emit(Event::OperationProgress {
                snapshot: snapshot.clone(),
            })
            .await;
        let this = self.clone();
        let id = snapshot.id;
        let sweep_ids: Vec<ServerId> = rows.iter().map(|row| row.id).collect();
        tokio::spawn(async move {
            // The terminal-state guarantee: completion disarms this; cancellation, the watchdog and a
            // panic all end the operation, clear `testing…` and release the engines through it.
            let guard = SweepGuard::new(
                &this,
                id,
                sweep_ids,
                "latency test interrupted",
                cancellation.clone(),
            );
            let mut completed = 0u64;
            let mut summary = TestProgressSummary::default();
            let mut published_completed = 0u64;
            let mut published_at = Instant::now();

            #[cfg(not(feature = "full-parallel-tests"))]
            {
                // The default deliberately keeps the historical batch barrier. That makes the
                // request cadence less like a permanently saturated scanner, which is useful on
                // providers where a regular high-concurrency pattern can attract DPI/throttling.
                for chunk in rows.chunks(LATENCY_TEST_PARALLELISM) {
                    if cancellation.is_cancelled() {
                        return;
                    }
                    let batch = chunk.to_vec();
                    let mut probes = stream::iter(batch.into_iter().map(|row| {
                        let this = this.clone();
                        let cancellation = cancellation.clone();
                        async move { this.probe_latency_row(row, cancellation).await }
                    }))
                    .buffer_unordered(LATENCY_TEST_PARALLELISM);
                    loop {
                        let status =
                            match tokio::time::timeout(TEST_STALL_TIMEOUT, probes.next()).await {
                                Ok(Some(status)) => status,
                                // The stream ended before the loop's own condition: treat it as the end of
                                // this batch rather than as a wedge.
                                Ok(None) => break,
                                Err(_) => {
                                    this.inner
                                    .events
                                    .log(
                                        "warn",
                                        format!(
                                            "latency sweep made no progress for {} s; ending it",
                                            TEST_STALL_TIMEOUT.as_secs()
                                        ),
                                    )
                                    .await;
                                    return;
                                }
                            };
                        if cancellation.is_cancelled() {
                            return;
                        }
                        completed = completed.saturating_add(1);
                        if let Some(status) = status {
                            summary.record(status);
                        }
                        // The engine of the row that just finished is released by its `ProbeLease`
                        // (`ADR-0262`): one node, one stop, and never another sweep's engine.
                        if completed.saturating_sub(published_completed) >= TEST_PROGRESS_BATCH
                            || published_at.elapsed() >= TEST_PROGRESS_MAX_DELAY
                        {
                            this.publish_test_progress(id, completed, summary).await;
                            published_completed = completed;
                            published_at = Instant::now();
                        }
                    }
                }
            }

            #[cfg(feature = "full-parallel-tests")]
            {
                // Opt-in work-conserving mode: as soon as one slot completes, the next server is
                // admitted. This removes batch-tail idle time while keeping the same hard limit.
                let mut probes = stream::iter(rows.into_iter().map(|row| {
                    let this = this.clone();
                    let cancellation = cancellation.clone();
                    async move { this.probe_latency_row(row, cancellation).await }
                }))
                .buffer_unordered(LATENCY_TEST_PARALLELISM);
                loop {
                    let status = match tokio::time::timeout(TEST_STALL_TIMEOUT, probes.next()).await
                    {
                        Ok(Some(status)) => status,
                        Ok(None) => break,
                        Err(_) => {
                            this.inner
                                .events
                                .log(
                                    "warn",
                                    format!(
                                        "latency sweep made no progress for {} s; ending it",
                                        TEST_STALL_TIMEOUT.as_secs()
                                    ),
                                )
                                .await;
                            return;
                        }
                    };
                    if cancellation.is_cancelled() {
                        return;
                    }
                    completed = completed.saturating_add(1);
                    if let Some(status) = status {
                        summary.record(status);
                    }
                    if completed.saturating_sub(published_completed) >= TEST_PROGRESS_BATCH
                        || published_at.elapsed() >= TEST_PROGRESS_MAX_DELAY
                    {
                        this.publish_test_progress(id, completed, summary).await;
                        published_completed = completed;
                        published_at = Instant::now();
                    }
                }
            }

            if completed != published_completed {
                this.publish_test_progress(id, completed, summary).await;
            }
            this.finish_test_operation(
                id,
                format!(
                    "latency complete · {completed}/{total} · light {} · full {}",
                    summary.reachable, summary.available
                ),
            )
            .await;
            // A sweep over a group can start one sidecar per WARP row. They were needed for the
            // measurement and for nothing else, so they go now (`ADR-0118`) — and the plan's own
            // nodes are kept, as is every node another sweep is still measuring.
            this.retain_warp_sidecars(&this.plan_sidecar_keys()).await;
            guard.disarm();
        });
        Ok(snapshot)
    }

    async fn probe_latency_row(
        &self,
        row: neko_domain::ServerSummary,
        cancellation: CancellationToken,
    ) -> Option<TestStatus> {
        if cancellation.is_cancelled() {
            return None;
        }
        // Wait for the process-wide budget **before** the row is painted `testing…`: otherwise three
        // scopes would mark 96 rows as in flight while only sixteen are actually measured, and the
        // table would claim work the machine is not doing (`ADR-0262`).
        let _lease = ProbeLease::acquire(self, row.id).await;
        let stored = match self.inner.db.get_server(row.id).await {
            Ok(Some(stored)) => stored,
            Ok(None) => return Some(TestStatus::Error),
            Err(error) => {
                self.inner
                    .events
                    .log(
                        "debug",
                        format!("latency load failed for {}: {}", row.id, error.message),
                    )
                    .await;
                return Some(TestStatus::Error);
            }
        };
        let previous_status = stored.summary.test_status;
        let previous_latency = stored.summary.latency_ms;
        if matches!(
            &stored.compatibility,
            RuntimeCompatibility::Unsupported { .. }
        ) {
            // A row this build cannot run is not a row that **failed** (`ADR-0244`). The catalogue
            // already badges it `!` and the details pane names the reason; writing `error` here
            // painted the corpus of valid-but-unrunnable links red on every sweep, and it made the
            // surviving count look like a measurement of the nodes. No packet was sent, so the row
            // keeps whatever it last earned — usually nothing.
            //
            // One exception: an `error` already written by the old path is exactly the red mark the
            // fix exists to remove, and no future sweep would ever overwrite it. It is cleared to
            // "never measured" here, without claiming a test.
            if previous_status == TestStatus::Error {
                self.clear_stale_refusal(row.id).await;
            }
            return None;
        }
        // `S-I`/`S-I′`: how this measurement reaches its node, decided before any process is touched.
        // A refusal here is the policy table's, and it leaves the row's mark alone (`None`): no probe
        // ran, so the row still describes whatever measurement last did.
        //
        // That `None` is not a detail. Writing `error` here — which this arm once did — tells the user
        // their node failed a test it was never given, and it does so in the one place the policy table
        // speaks: a node refused *because it cannot chain* is not a node that cannot work. The refusal
        // is still reported, by the operation that asked for the sweep (`chain_measurement_guard`, the
        // enable pre-flight) and by the log line below; the row's own column keeps the last real
        // verdict, which is the only thing it ever held evidence for.
        let chain = match self.measurement_chain(row.id, &stored.spec).await {
            Ok(route) => route,
            Err(error) => {
                self.inner
                    .events
                    .log(
                        "debug",
                        format!("latency probe refused for {}: {}", row.id, error.message),
                    )
                    .await;
                return status_after_a_refused_measurement();
            }
        };
        self.patch_latency_result(row.id, TestStatus::Running, None, None)
            .await;
        // The node's sidecar has to be running before the plan that measures it can dial it
        // (`ADR-0117`). Keyed by the row's id, the same key `load_runtime_specs` uses, so a node that
        // is both connected and being measured shares one process instead of starting a second one.
        let warp_port = match self
            .ensure_sidecar_for_test(
                Some(row.id),
                &stored.spec,
                stored.summary.required_backend,
                self.sidecar_hop_for_node(row.id),
                false,
                cancellation.clone(),
            )
            .await
        {
            Ok(port) => port,
            Err(error) => {
                let verdict = verdict_after_a_sidecar_failure(&error);
                self.inner
                    .events
                    .log(
                        "debug",
                        format!(
                            "the sidecar for {} did not start: {} ({})",
                            row.id,
                            error.message,
                            error.detail.as_deref().unwrap_or("no detail")
                        ),
                    )
                    .await;
                match verdict {
                    Some(status) => {
                        self.patch_latency_result(row.id, status, None, None).await;
                        return Some(status);
                    }
                    // The engine was busy: no probe ran, so the row keeps the verdict it last
                    // earned (the same contract a refused chained measurement has).
                    None => {
                        self.patch_latency_result(row.id, previous_status, previous_latency, None)
                            .await;
                        return None;
                    }
                }
            }
        };
        let result = self
            .inner
            .runtime
            .test_server(
                &stored.spec,
                ServerTestMode::Latency,
                cancellation.clone(),
                warp_port,
                chain.as_ref(),
            )
            .await;
        if cancellation.is_cancelled() {
            self.patch_latency_result(row.id, previous_status, previous_latency, None)
                .await;
            return None;
        }
        if let Some(error) = result.error.as_deref() {
            self.inner
                .events
                .log(
                    "debug",
                    format!("latency probe failed for {}: {error}", row.id),
                )
                .await;
        }
        let status = if result.available && result.strict {
            TestStatus::Available
        } else if result.available {
            TestStatus::Reachable
        } else {
            TestStatus::Unavailable
        };
        self.patch_latency_result(
            row.id,
            status,
            result.latency_ms,
            Some(result.measured_via_chain),
        )
        .await;
        // A WARP row also records which colo its endpoint exits through. One trace request, on the
        // sidecar this measurement already started; a failure writes nothing, because "not measured"
        // is not "no colo" (`ADR-0217`).
        if let Some(port) = warp_port.filter(|_| is_warp_spec(&stored.spec)) {
            self.record_warp_colo(row.id, port).await;
        }
        Some(status)
    }

    async fn publish_test_progress(
        &self,
        id: OperationId,
        completed: u64,
        summary: TestProgressSummary,
    ) {
        if let Ok(progress) = self
            .inner
            .operations
            .test_progress(id, completed, summary)
            .await
        {
            self.inner
                .events
                .emit(Event::OperationProgress { snapshot: progress })
                .await;
        }
    }

    /// Move one test operation to its terminal state and tell the interface.
    async fn finish_test_operation(&self, id: OperationId, message: String) {
        if let Ok(finished) = self.inner.operations.finish(id, Some(message)).await {
            self.inner
                .events
                .emit(Event::OperationFinished { snapshot: finished })
                .await;
        }
    }

    /// End a sweep that left its loop through cancellation, the stall watchdog or a panic.
    ///
    /// Three obligations, in this order because each one is visible to the user for a different
    /// reason: the operation strip must stop saying the sweep is running, the rows the sweep painted
    /// `testing…` must stop claiming a measurement, and the engines the sweep started must stop.
    /// The order is not a race with the probes: their futures have already been dropped by the time
    /// the guard runs, and every node still owned by another live sweep is kept by the retain.
    pub(crate) async fn end_interrupted_sweep(
        &self,
        id: OperationId,
        ids: Vec<ServerId>,
        message: String,
    ) {
        // No count surgery here: a probe's `ProbeLease` gives its own count back when its future is
        // dropped, and a count that belongs to **another** sweep must not be cleared, or that sweep's
        // sidecar would be stopped mid-measurement (`ADR-0262`).
        self.clear_running_rows(ids).await;
        self.finish_test_operation(id, message).await;
        self.retain_warp_sidecars(&self.plan_sidecar_keys()).await;
    }

    /// Retire a `running` badge that no operation will ever turn into a verdict.
    ///
    /// Both an interrupted sweep and the one-shot path's watchdog can drop a probe between its
    /// `running` write and its result. The rows are changed in the store and published one revision
    /// at a time so the table leaves `testing…` without a reload; a final verdict is never touched
    /// (`clear_running_tests` only matches `running`).
    async fn clear_running_rows(&self, ids: Vec<ServerId>) {
        match self.inner.db.clear_running_tests(ids).await {
            Ok(changed) => {
                for (id, rev) in changed {
                    let patch = ServerPatch {
                        test_status: Some(TestStatus::Unknown),
                        ..ServerPatch::default()
                    };
                    self.inner.catalog.patch(id, rev, patch.clone()).await;
                    self.inner
                        .events
                        .emit(Event::ServerPatched {
                            id,
                            update_rev: rev,
                            patch,
                        })
                        .await;
                }
            }
            Err(error) => {
                self.inner
                    .events
                    .log(
                        "debug",
                        format!(
                            "a transient `running` status could not be cleared: {}",
                            error.message
                        ),
                    )
                    .await;
            }
        }
    }

    /// `S-I′`: a measurement with the intent on and no chain applied is **refused**, not run direct.
    ///
    /// A measurement is traffic, and chain mode is a promise about where traffic goes (`R2`). With the
    /// intent on and no Primary carrying `chain-in`, there is no chain to measure through, so the only
    /// alternatives are to refuse or to answer a question the user did not ask. One refusal for the
    /// whole operation rather than one per row: the condition is a property of the **plan**, not of any
    /// node, and reporting it as N node failures would be a lie about what failed.
    fn chain_measurement_guard(&self) -> Result<(), PublicError> {
        let snapshot = self.inner.runtime.snapshot();
        let intent = snapshot
            .desired
            .as_ref()
            .is_some_and(|desired| desired.chain.is_some());
        if intent && snapshot.applied.chain.is_none() {
            return Err(PublicError::new(
                ErrorCode::ChainRequiresPrimary,
                "connect the primary first: chain mode measures through it",
            ));
        }
        Ok(())
    }

    /// The spec of the node that currently holds the Primary role, when a chain is **applied**.
    ///
    /// `None` in three cases, and all three mean the same thing to both callers — there is no chain
    /// whose prerequisite could be asked about: no chain is applied, the plan names no Primary, or the
    /// row has vanished between the snapshot and this read. A vanished row is not worth an error at a
    /// refusal site: the caller is deciding whether to refuse, and "the Primary is gone" is already the
    /// stronger answer.
    async fn applied_primary_spec(&self) -> Result<Option<ServerSpec>, PublicError> {
        let snapshot = self.inner.runtime.snapshot();
        if snapshot.applied.chain.is_none() {
            return Ok(None);
        }
        let Some(primary) = snapshot
            .desired
            .as_ref()
            .and_then(|desired| desired.primary())
        else {
            return Ok(None);
        };
        Ok(self
            .inner
            .db
            .get_server(primary.server_id)
            .await?
            .map(|stored| stored.spec))
    }

    /// How a measurement of `server_id` reaches its node: directly, or through an applied chain.
    ///
    /// The decision itself is [`crate::chain::measurement_route`]'s — a pure function over the
    /// snapshot and the two specs, so the three answers are pinned without an engine. This method is
    /// the thin part: it reads the Primary's spec from the database, and only when a chain is actually
    /// applied, so an ordinary measurement pays no extra query.
    ///
    /// # Errors
    ///
    /// Whatever [`crate::chain::measurement_route`] refuses with: [`ErrorCode::ChainUnsupportedProtocol`]
    /// for a node that cannot go through a chain while one is applied.
    async fn measurement_chain(
        &self,
        server_id: ServerId,
        spec: &ServerSpec,
    ) -> Result<Option<ChainRoute>, PublicError> {
        let snapshot = self.inner.runtime.snapshot();
        let primary_spec = self.applied_primary_spec().await?;
        crate::chain::measurement_route(&snapshot, server_id, spec, primary_spec.as_ref())
    }

    async fn patch_latency_result(
        &self,
        server_id: ServerId,
        status: TestStatus,
        latency_ms: Option<u32>,
        measured_via_chain: Option<bool>,
    ) {
        let Ok(rev) = self
            .inner
            .db
            .patch_latency(server_id, status, latency_ms, measured_via_chain)
            .await
        else {
            return;
        };
        let patch = ServerPatch {
            test_status: Some(status),
            latency_ms: Some(latency_ms),
            measured_via_chain,
            ..ServerPatch::default()
        };
        self.inner
            .catalog
            .patch(server_id, rev, patch.clone())
            .await;
        self.inner
            .events
            .emit(Event::ServerPatched {
                id: server_id,
                update_rev: rev,
                patch,
            })
            .await;
    }

    /// Forget an `error` this build wrote before `ADR-0244` for a row it now refuses to probe.
    ///
    /// No measurement is claimed: the status becomes `unknown` and the latency `None`, while the
    /// database's own `last_test_at` and the group's mark are left alone. The catalogue and the
    /// event stream follow so the table repaints immediately.
    async fn clear_stale_refusal(&self, server_id: ServerId) {
        let Ok(rev) = self.inner.db.clear_stale_error(server_id).await else {
            return;
        };
        let patch = ServerPatch {
            test_status: Some(TestStatus::Unknown),
            latency_ms: Some(None),
            ..ServerPatch::default()
        };
        self.inner
            .catalog
            .patch(server_id, rev, patch.clone())
            .await;
        self.inner
            .events
            .emit(Event::ServerPatched {
                id: server_id,
                update_rev: rev,
                patch,
            })
            .await;
    }

    /// What the footer says when a single-group refresh completes.
    ///
    /// The counts are the useful half: "refreshed" alone cannot distinguish a source that changed
    /// from one that answered identically, and the previous one-word message made both look the
    /// same for the one second the operation was visible.
    fn subscription_refresh_message(result: &neko_store::SubscriptionReplaceResult) -> String {
        if result.inserted == 0 && result.updated == 0 && result.removed == 0 {
            "subscription unchanged".to_owned()
        } else {
            format!(
                "subscription refreshed: +{} ~{} -{}",
                result.inserted, result.updated, result.removed
            )
        }
    }

    pub async fn start_refresh_subscription(
        &self,
        group_id: GroupId,
    ) -> Result<OperationSnapshot, PublicError> {
        let (snapshot, cancellation) = self
            .inner
            .operations
            .begin(
                OperationKind::SubscriptionRefresh,
                Some(1),
                Some("subscription refresh".into()),
            )
            .await?;
        self.inner
            .events
            .emit(Event::OperationProgress {
                snapshot: snapshot.clone(),
            })
            .await;
        let this = self.clone();
        let id = snapshot.id;
        tokio::spawn(async move {
            if cancellation.is_cancelled() {
                return;
            }
            match this
                .refresh_subscription_inner(group_id, Some(&cancellation))
                .await
            {
                Ok(result) if !cancellation.is_cancelled() => {
                    let message = Self::subscription_refresh_message(&result);
                    if let Ok(done) = this.inner.operations.finish(id, Some(message)).await {
                        this.inner
                            .events
                            .emit(Event::OperationFinished { snapshot: done })
                            .await;
                    }
                }
                Ok(_) => {}
                Err(error) if error.code == ErrorCode::Cancelled || cancellation.is_cancelled() => {
                }
                Err(error) => {
                    if let Ok(failed) = this.inner.operations.fail(id, error).await {
                        this.inner
                            .events
                            .emit(Event::OperationFinished { snapshot: failed })
                            .await;
                    }
                }
            }
        });
        Ok(snapshot)
    }

    pub async fn start_refresh_all_subscriptions(&self) -> Result<OperationSnapshot, PublicError> {
        let subscriptions = self
            .inner
            .db
            .list_subscriptions()
            .await?
            .into_iter()
            .filter(|s| s.enabled)
            .collect::<Vec<_>>();
        let total = u64::try_from(subscriptions.len()).unwrap_or(u64::MAX);
        let (snapshot, cancellation) = self
            .inner
            .operations
            .begin(
                OperationKind::SubscriptionRefresh,
                Some(total),
                Some("refresh all subscriptions".into()),
            )
            .await?;
        self.inner
            .events
            .emit(Event::OperationProgress {
                snapshot: snapshot.clone(),
            })
            .await;
        let this = self.clone();
        let id = snapshot.id;
        tokio::spawn(async move {
            let mut completed = 0u64;
            let mut failed_count = 0u64;
            for sub in subscriptions {
                if cancellation.is_cancelled() {
                    return;
                }
                match this
                    .refresh_subscription_inner(sub.group_id, Some(&cancellation))
                    .await
                {
                    Ok(_) => {}
                    Err(error)
                        if error.code == ErrorCode::Cancelled || cancellation.is_cancelled() =>
                    {
                        return;
                    }
                    Err(_) => failed_count = failed_count.saturating_add(1),
                }
                completed = completed.saturating_add(1);
                if let Ok(progress) = this
                    .inner
                    .operations
                    .progress(
                        id,
                        completed,
                        Some(format!(
                            "refreshed {completed}/{total} · failures {failed_count}"
                        )),
                    )
                    .await
                {
                    this.inner
                        .events
                        .emit(Event::OperationProgress { snapshot: progress })
                        .await;
                }
            }
            if cancellation.is_cancelled() {
                return;
            }
            if let Ok(done) = this
                .inner
                .operations
                .finish(
                    id,
                    Some(format!(
                        "subscriptions complete · {completed} · failures {failed_count}"
                    )),
                )
                .await
            {
                this.inner
                    .events
                    .emit(Event::OperationFinished { snapshot: done })
                    .await;
            }
        });
        Ok(snapshot)
    }

    pub async fn start_speed_current(&self) -> Result<OperationSnapshot, PublicError> {
        self.start_speed_current_from(None, TestOrder::Original)
            .await
    }

    pub async fn start_speed_current_from(
        &self,
        start_server_id: Option<ServerId>,
        order: TestOrder,
    ) -> Result<OperationSnapshot, PublicError> {
        let cat = self
            .inner
            .catalog
            .snapshot()
            .await
            .ok_or_else(|| PublicError::new(ErrorCode::NotFound, "no active catalog"))?;
        let group_id = cat.group_id;
        let ids = test_rows_from(cat.rows, start_server_id, order)?
            .into_iter()
            .map(|row| row.id)
            .collect::<Vec<_>>();
        self.start_speed_ids(
            ids,
            format!("group:{group_id}"),
            "speed · current group · cursor down",
        )
        .await
    }

    pub async fn start_speed_all(&self) -> Result<OperationSnapshot, PublicError> {
        let groups = self.inner.db.list_groups().await?;
        let mut ids = Vec::new();
        for group in groups {
            let (_, rows) = self.inner.db.list_summaries(group.id).await?;
            ids.extend(rows.into_iter().map(|row| row.id));
        }
        self.start_speed_ids(ids, "all-groups", "speed · all groups")
            .await
    }

    pub async fn start_speed_all_connected(&self) -> Result<OperationSnapshot, PublicError> {
        let ids = self
            .inner
            .runtime
            .snapshot()
            .applied
            .connections
            .into_iter()
            .map(|connection| connection.server_id)
            .collect::<Vec<_>>();
        self.start_speed_ids(ids, "active-connections", "speed · active connections")
            .await
    }

    async fn start_speed_ids(
        &self,
        ids: Vec<ServerId>,
        scope_key: impl Into<String>,
        label: impl Into<String>,
    ) -> Result<OperationSnapshot, PublicError> {
        self.chain_measurement_guard()?;
        let total = u64::try_from(ids.len()).unwrap_or(u64::MAX);
        let (snapshot, cancellation) = self
            .inner
            .operations
            .begin_test(
                OperationKind::SpeedTest,
                scope_key,
                Some(total),
                Some(label.into()),
            )
            .await?;
        self.inner
            .events
            .emit(Event::OperationProgress {
                snapshot: snapshot.clone(),
            })
            .await;
        let this = self.clone();
        let id = snapshot.id;
        let sweep_ids = ids.clone();
        tokio::spawn(async move {
            let guard = SweepGuard::new(
                &this,
                id,
                sweep_ids,
                "speed test interrupted",
                cancellation.clone(),
            );
            let mut completed = 0u64;
            let mut summary = TestProgressSummary::default();
            let mut published_completed = 0u64;
            let mut published_at = Instant::now();

            #[cfg(not(feature = "full-parallel-tests"))]
            {
                // Keep bounded batch waves by default for the same provider/DPI reason as
                // latency testing. The opt-in feature below removes only the batch barrier.
                for chunk in ids.chunks(SPEED_TEST_PARALLELISM) {
                    if cancellation.is_cancelled() {
                        return;
                    }
                    let batch = chunk.to_vec();
                    let mut probes = stream::iter(batch.into_iter().map(|server_id| {
                        let this = this.clone();
                        let cancellation = cancellation.clone();
                        async move {
                            match this.probe_speed_server(server_id, cancellation).await {
                                Ok(status) => status,
                                Err(error) => {
                                    this.inner
                                        .events
                                        .log(
                                            "debug",
                                            format!(
                                                "speed probe state update failed for {server_id}: {}",
                                                error.message
                                            ),
                                        )
                                        .await;
                                    Some(TestStatus::Error)
                                }
                            }
                        }
                    }))
                    .buffer_unordered(SPEED_TEST_PARALLELISM);
                    loop {
                        let status =
                            match tokio::time::timeout(TEST_STALL_TIMEOUT, probes.next()).await {
                                Ok(Some(status)) => status,
                                Ok(None) => break,
                                Err(_) => {
                                    this.inner
                                        .events
                                        .log(
                                            "warn",
                                            format!(
                                                "speed sweep made no progress for {} s; ending it",
                                                TEST_STALL_TIMEOUT.as_secs()
                                            ),
                                        )
                                        .await;
                                    return;
                                }
                            };
                        if cancellation.is_cancelled() {
                            return;
                        }
                        completed = completed.saturating_add(1);
                        if let Some(status) = status {
                            summary.record(status);
                        }
                        if completed.saturating_sub(published_completed) >= TEST_PROGRESS_BATCH
                            || published_at.elapsed() >= TEST_PROGRESS_MAX_DELAY
                        {
                            this.publish_test_progress(id, completed, summary).await;
                            published_completed = completed;
                            published_at = Instant::now();
                        }
                    }
                }
            }

            #[cfg(feature = "full-parallel-tests")]
            {
                let mut probes = stream::iter(ids.into_iter().map(|server_id| {
                    let this = this.clone();
                    let cancellation = cancellation.clone();
                    async move {
                        match this.probe_speed_server(server_id, cancellation).await {
                            Ok(status) => status,
                            Err(error) => {
                                this.inner
                                    .events
                                    .log(
                                        "debug",
                                        format!(
                                            "speed probe state update failed for {server_id}: {}",
                                            error.message
                                        ),
                                    )
                                    .await;
                                Some(TestStatus::Error)
                            }
                        }
                    }
                }))
                .buffer_unordered(SPEED_TEST_PARALLELISM);
                loop {
                    let status = match tokio::time::timeout(TEST_STALL_TIMEOUT, probes.next()).await
                    {
                        Ok(Some(status)) => status,
                        Ok(None) => break,
                        Err(_) => {
                            this.inner
                                .events
                                .log(
                                    "warn",
                                    format!(
                                        "speed sweep made no progress for {} s; ending it",
                                        TEST_STALL_TIMEOUT.as_secs()
                                    ),
                                )
                                .await;
                            return;
                        }
                    };
                    if cancellation.is_cancelled() {
                        return;
                    }
                    completed = completed.saturating_add(1);
                    if let Some(status) = status {
                        summary.record(status);
                    }
                    if completed.saturating_sub(published_completed) >= TEST_PROGRESS_BATCH
                        || published_at.elapsed() >= TEST_PROGRESS_MAX_DELAY
                    {
                        this.publish_test_progress(id, completed, summary).await;
                        published_completed = completed;
                        published_at = Instant::now();
                    }
                }
            }

            if completed != published_completed {
                this.publish_test_progress(id, completed, summary).await;
            }
            this.finish_test_operation(
                id,
                format!(
                    "speed complete · {completed}/{total} · light {} · full {}",
                    summary.reachable, summary.available
                ),
            )
            .await;
            this.retain_warp_sidecars(&this.plan_sidecar_keys()).await;
            guard.disarm();
        });
        Ok(snapshot)
    }

    pub async fn latency_current(&self) -> Result<usize, PublicError> {
        let cat = self
            .inner
            .catalog
            .snapshot()
            .await
            .ok_or_else(|| PublicError::new(ErrorCode::NotFound, "no active catalog"))?;
        self.latency_rows(cat.rows).await
    }

    pub async fn latency_all(&self) -> Result<usize, PublicError> {
        let groups = self.inner.db.list_groups().await?;
        let mut rows = Vec::new();
        for group in groups {
            let (_, mut group_rows) = self.inner.db.list_summaries(group.id).await?;
            rows.append(&mut group_rows);
        }
        self.latency_rows(rows).await
    }

    async fn latency_rows(
        &self,
        rows: Vec<neko_domain::ServerSummary>,
    ) -> Result<usize, PublicError> {
        let count = rows.len();
        let ids: Vec<ServerId> = rows.iter().map(|row| row.id).collect();
        let this = self.clone();
        // The one-shot path (`latency_current` / `latency_all`) has no operation strip, but it
        // starts the same per-node engines and owes the machine the same release (`ADR-0244`). The
        // budget and the per-node release live inside `probe_latency_row`, so this path cannot
        // multiply them either (`ADR-0262`).
        let mut probes = stream::iter(rows.into_iter().map(|row| {
            let this = this.clone();
            async move {
                let _ = this.probe_latency_row(row, CancellationToken::new()).await;
            }
        }))
        .buffer_unordered(LATENCY_TEST_PARALLELISM);
        loop {
            match tokio::time::timeout(TEST_STALL_TIMEOUT, probes.next()).await {
                Ok(Some(())) => {}
                Ok(None) => break,
                Err(_) => {
                    this.inner
                        .events
                        .log(
                            "warn",
                            format!(
                                "latency probe batch made no progress for {} s; ending it",
                                TEST_STALL_TIMEOUT.as_secs()
                            ),
                        )
                        .await;
                    // Drop the in-flight probes **before** repairing the rows: a probe between its
                    // `running` write and its verdict must not write after the repair. There is no
                    // operation strip on this path, so the rows are the only visible state (`ADR-0263`).
                    drop(probes);
                    this.clear_running_rows(ids.clone()).await;
                    break;
                }
            }
        }
        this.retain_warp_sidecars(&this.plan_sidecar_keys()).await;
        Ok(count)
    }

    pub async fn speed_connected(&self, server_id: ServerId) -> Result<(), PublicError> {
        self.probe_speed_server(server_id, CancellationToken::new())
            .await
            .map(|_| ())
    }

    async fn probe_speed_server(
        &self,
        server_id: ServerId,
        cancellation: CancellationToken,
    ) -> Result<Option<TestStatus>, PublicError> {
        if cancellation.is_cancelled() {
            return Ok(None);
        }
        // The same global slot as a latency probe: a speed session is heavier, but it is measured
        // against the machine's descriptor budget, not against the group's row count (`ADR-0262`).
        let _lease = ProbeLease::acquire(self, server_id).await;
        let Some(stored) = self.inner.db.get_server(server_id).await? else {
            return Err(PublicError::new(ErrorCode::NotFound, "server not found"));
        };
        let previous_status = stored.summary.test_status;
        let previous_down = stored.summary.speed_down_mbps;
        let previous_up = stored.summary.speed_up_mbps;
        if matches!(
            &stored.compatibility,
            RuntimeCompatibility::Unsupported { .. }
        ) {
            // The same contract as the latency arm (`ADR-0244`): a policy refusal is the
            // catalogue's `!`, not a measurement, and it must not be written to the row. A stale
            // `error` from the old path is cleared for the same reason as there.
            if previous_status == TestStatus::Error {
                self.clear_stale_refusal(server_id).await;
            }
            return Ok(None);
        }
        // The same `S-I`/`S-I′` decision the latency path makes, for the same reason and with the same
        // sentence: a speed measurement is traffic too, and the policy table answers for both.
        //
        // And the same `Ok(None)`: a refusal is the table's, no probe ran, so the row keeps the verdict
        // it last earned. `error` here would be the speed column inventing a failure for a node that
        // was never dialled — the exact reading this arm is most likely to produce, because a speed
        // sweep writes eight fields at once and a red `error` in the middle of them looks like a
        // result. The refusal is the operation's to report, not the row's.
        let chain = match self.measurement_chain(server_id, &stored.spec).await {
            Ok(route) => route,
            Err(error) => {
                self.inner
                    .events
                    .log(
                        "debug",
                        format!("speed probe refused for {server_id}: {}", error.message),
                    )
                    .await;
                return Ok(status_after_a_refused_measurement());
            }
        };
        self.patch_speed_result(
            server_id,
            SpeedSample {
                status: TestStatus::Running,
                latency_ms: None,
                down_mbps: None,
                up_mbps: None,
                geo_country_code: None,
                geo_city: None,
                measured_via_chain: None,
            },
        )
        .await?;
        // The same prerequisite as the latency path's, for the same reason: a speed test against a
        // WARP node measures the **tunnel**, so the sidecar has to be up before the measuring plan is
        // compiled (`ADR-0117`), and keyed by the row's id so it is the same process a connect uses.
        let warp_port = match self
            .ensure_sidecar_for_test(
                Some(server_id),
                &stored.spec,
                stored.summary.required_backend,
                self.sidecar_hop_for_node(server_id),
                false,
                cancellation.clone(),
            )
            .await
        {
            Ok(port) => port,
            Err(error) => {
                let verdict = verdict_after_a_sidecar_failure(&error);
                self.inner
                    .events
                    .log(
                        "debug",
                        format!(
                            "the sidecar for {server_id} did not start: {}",
                            error.message
                        ),
                    )
                    .await;
                match verdict {
                    Some(status) => {
                        self.patch_speed_result(
                            server_id,
                            SpeedSample {
                                status,
                                latency_ms: None,
                                down_mbps: None,
                                up_mbps: None,
                                geo_country_code: None,
                                geo_city: None,
                                measured_via_chain: None,
                            },
                        )
                        .await?;
                        return Ok(Some(status));
                    }
                    // No probe ran, so the row keeps what it last earned.
                    None => {
                        self.patch_speed_result(
                            server_id,
                            SpeedSample {
                                status: previous_status,
                                latency_ms: None,
                                down_mbps: previous_down,
                                up_mbps: previous_up,
                                geo_country_code: None,
                                geo_city: None,
                                measured_via_chain: None,
                            },
                        )
                        .await?;
                        return Ok(None);
                    }
                }
            }
        };
        let result = self
            .inner
            .runtime
            .test_server(
                &stored.spec,
                ServerTestMode::Speed,
                cancellation.clone(),
                warp_port,
                chain.as_ref(),
            )
            .await;
        if cancellation.is_cancelled() {
            self.patch_speed_result(
                server_id,
                SpeedSample {
                    status: previous_status,
                    latency_ms: None,
                    down_mbps: previous_down,
                    up_mbps: previous_up,
                    geo_country_code: None,
                    geo_city: None,
                    measured_via_chain: None,
                },
            )
            .await?;
            return Ok(None);
        }
        if let Some(error) = result.error.as_deref() {
            self.inner
                .events
                .log(
                    "debug",
                    format!("speed probe failed for {server_id}: {error}"),
                )
                .await;
        }
        if let Some(error) = result.geo_error.as_deref() {
            self.inner
                .events
                .log(
                    "debug",
                    format!("speed geoip lookup failed for {server_id}: {error}"),
                )
                .await;
        }
        let result_status = if result.available && result.strict {
            TestStatus::Available
        } else if result.available {
            TestStatus::Reachable
        } else {
            TestStatus::Unavailable
        };
        // Persist the speed verdict, optional latency metadata and optional GeoIP as one DB/event
        // patch. This avoids a transient latency-status write racing the authoritative speed result.
        self.patch_speed_result(
            server_id,
            SpeedSample {
                status: result_status,
                latency_ms: result.latency_ms,
                down_mbps: result.speed_down_mbps,
                up_mbps: result.speed_up_mbps,
                geo_country_code: result.geo_country_code,
                geo_city: result.geo_city,
                measured_via_chain: Some(result.measured_via_chain),
            },
        )
        .await?;
        // A WARP row's badge is about the **tunnel**, not about the speed sample, so it is measured
        // after the verdict is written and against the sidecar this function just started. A node
        // whose endpoint answers Discord but not YouTube is exactly the row the badge exists for, and
        // that observation is as true of a failed speed test as of a fast one — hence the separate
        // write rather than folding it into the sample (`ADR-0215`).
        //
        // The badge is a compile-time mode, off by default (`ADR-0223`): with it off this branch
        // makes no service requests at all. The colo probe is not part of that mode — it is the one
        // fact this group is read for and it keeps running.
        //
        // Nothing is written when the suite was cancelled or probed nothing: the previous badge stays,
        // because "not measured" is not "nothing answered".
        if let Some(port) = warp_port.filter(|_| is_warp_spec(&stored.spec)) {
            self.record_warp_colo(server_id, port).await;
            if neko_domain::WARP_SERVICE_SUITE_ENABLED {
                self.record_service_suite(server_id, port, &cancellation)
                    .await;
            }
        }
        // The sidecar this measurement needed goes with it (`ADR-0118`), unless the node is in the
        // plan — in which case `keep` names it and the connect's own tunnel survives the test.
        self.retain_warp_sidecars(&self.plan_sidecar_keys()).await;
        Ok(Some(result_status))
    }

    /// Measure the colo a WARP node's endpoint exits through and publish it (`ADR-0217`).
    ///
    /// One `cdn-cgi/trace` through the sidecar the test already started. Best effort: a probe that
    /// did not answer leaves the previous code on the row, which is the only honest thing a failure
    /// can say — the last measurement was still a measurement.
    ///
    /// Only a tunnelled answer counts. A `warp=off` body means the request left by some other path,
    /// and its `colo` is that path's edge, not this endpoint's; writing it would put a code on the
    /// row that the node never exited through.
    async fn record_warp_colo(&self, server_id: ServerId, port: u16) {
        let socks: std::net::SocketAddr = ([127, 0, 0, 1], port).into();
        let report =
            neko_runtime::warp::probe::probe(&server_id.to_string(), socks, now_ms()).await;
        if !report.verdict.is_tunnelled() {
            return;
        }
        let Some(colo) = report.colo else {
            return;
        };
        self.store_warp_colo(server_id, colo).await;
    }

    /// Write one observed colo to the row and publish it (`ADR-0219`).
    ///
    /// The one writer shared by the testers and the live-session path, so the in-memory
    /// "last written" map can never disagree with what the database holds. A failed write leaves the
    /// map untouched, which makes the next supervision pass retry rather than remember a value that
    /// never landed.
    async fn store_warp_colo(&self, server_id: ServerId, colo: String) {
        let patch = ServerPatch {
            colo: Some(Some(colo.clone())),
            ..ServerPatch::default()
        };
        match self
            .inner
            .db
            .patch_colo(server_id, Some(colo.clone()))
            .await
        {
            Ok(rev) => {
                self.inner
                    .catalog
                    .patch(server_id, rev, patch.clone())
                    .await;
                self.inner
                    .events
                    .emit(Event::ServerPatched {
                        id: server_id,
                        update_rev: rev,
                        patch,
                    })
                    .await;
                let mut known = self
                    .inner
                    .live_colos
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                known.insert(server_id, colo);
            }
            Err(error) => {
                self.inner
                    .events
                    .log(
                        "debug",
                        format!(
                            "the colo for {server_id} could not be stored: {}",
                            error.message
                        ),
                    )
                    .await;
            }
        }
    }

    /// Persist a live session's colo, but only when this process has not already written it.
    ///
    /// The comparison is what keeps the 20 s supervisor free: a session that keeps exiting through
    /// the same edge costs no database write.
    pub(crate) async fn persist_live_colo(&self, server_id: ServerId, colo: &str) {
        {
            let known = self
                .inner
                .live_colos
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if !live_colo_changed(known.get(&server_id).map(String::as_str), colo) {
                return;
            }
        }
        self.store_warp_colo(server_id, colo.to_owned()).await;
    }

    /// Measure a WARP node's service suite through `port` and publish the result.
    ///
    /// Only reachable when `neko_domain::WARP_SERVICE_SUITE_ENABLED` is `true` (`ADR-0223`); in the
    /// default build the caller's branch is compiled away and this probe never runs.
    ///
    /// Best effort by design: the speed verdict has already been written and is the measurement the
    /// user asked for by pressing `s`. A suite that could not run (no TLS backend, a cancelled probe)
    /// leaves the previous badge alone and logs — failing the speed test over the badge would throw
    /// away a real observation for an auxiliary one.
    async fn record_service_suite(
        &self,
        server_id: ServerId,
        port: u16,
        cancellation: &CancellationToken,
    ) {
        let suite = match self.zapret_service() {
            Ok(service) => {
                service
                    .service_suite(neko_runtime::zapret::ProbeRoute::socks(port), cancellation)
                    .await
            }
            Err(error) => {
                self.inner
                    .events
                    .log(
                        "debug",
                        format!(
                            "service suite for {server_id} could not start: {}",
                            error.message
                        ),
                    )
                    .await;
                None
            }
        };
        let Some(degree) = suite else {
            return;
        };
        let patch = ServerPatch {
            test_degree: Some(Some(degree.clone())),
            ..ServerPatch::default()
        };
        match self.inner.db.patch_test_degree(server_id, degree).await {
            Ok(rev) => {
                self.inner
                    .catalog
                    .patch(server_id, rev, patch.clone())
                    .await;
                self.inner
                    .events
                    .emit(Event::ServerPatched {
                        id: server_id,
                        update_rev: rev,
                        patch,
                    })
                    .await;
            }
            Err(error) => {
                self.inner
                    .events
                    .log(
                        "debug",
                        format!(
                            "service suite for {server_id} was not stored: {}",
                            error.message
                        ),
                    )
                    .await;
            }
        }
    }

    async fn patch_speed_result(
        &self,
        server_id: ServerId,
        sample: SpeedSample,
    ) -> Result<(), PublicError> {
        let SpeedSample {
            status,
            latency_ms,
            down_mbps,
            up_mbps,
            geo_country_code,
            geo_city,
            measured_via_chain,
        } = sample;
        let geo_observed = geo_country_code.is_some();
        let patch = ServerPatch {
            test_status: Some(status),
            latency_ms: latency_ms.map(Some),
            speed_down_mbps: Some(down_mbps),
            speed_up_mbps: Some(up_mbps),
            geo_country_code: geo_country_code.clone().map(Some),
            geo_city: geo_observed.then_some(geo_city.clone()),
            measured_via_chain,
            ..ServerPatch::default()
        };
        let rev = self
            .inner
            .db
            .patch_speed(
                server_id,
                SpeedSample {
                    status,
                    latency_ms,
                    down_mbps,
                    up_mbps,
                    geo_country_code,
                    geo_city,
                    measured_via_chain,
                },
            )
            .await?;
        self.inner
            .catalog
            .patch(server_id, rev, patch.clone())
            .await;
        self.inner
            .events
            .emit(Event::ServerPatched {
                id: server_id,
                update_rev: rev,
                patch,
            })
            .await;
        Ok(())
    }

    pub async fn dedupe_all(&self) -> Result<usize, PublicError> {
        let groups = self.inner.db.list_groups().await?;
        let current = self.inner.db.current_group().await?;
        let mut changed = 0usize;
        for group in groups {
            let (removed, _) = self.inner.db.dedupe_group(group.id, group.revision).await?;
            changed = changed.saturating_add(removed);
        }
        if let Some(group_id) = current {
            self.reload_catalog(group_id, CatalogReason::Dedupe).await?;
        }
        Ok(changed)
    }

    pub async fn group_uris(&self, group_id: GroupId) -> Result<(String, usize), PublicError> {
        let (_, rows) = self.inner.db.list_summaries(group_id).await?;
        let mut uris = Vec::with_capacity(rows.len());
        let mut skipped = 0usize;
        for row in rows {
            let Some(stored) = self.inner.db.get_server(row.id).await? else {
                continue;
            };
            if let Some(uri) = stored.canonical_uri {
                uris.push(uri);
            } else {
                skipped = skipped.saturating_add(1);
            }
        }
        if uris.is_empty() {
            return Err(PublicError::new(
                ErrorCode::UnsupportedProtocol,
                "group has no servers that can be represented as canonical URIs",
            ));
        }
        Ok((uris.join("\n"), skipped))
    }

    /// Versioned, lossless application configuration snapshot. Runtime journals, daemon tokens,
    /// PIDs and observed test/traffic telemetry are deliberately excluded. Secret-bearing server
    /// specs are included because this is an explicit backup operation and the platform writer
    /// stores exported files with owner-only permissions where the OS supports them.
    pub async fn export_json_v1(&self) -> Result<String, PublicError> {
        let groups = self.inner.db.list_groups().await?;
        let subscriptions = self.inner.db.list_subscriptions().await?;
        let profiles = self.inner.db.list_profiles().await?;
        let current_group_id = self.inner.db.current_group().await?.ok_or_else(|| {
            PublicError::new(
                ErrorCode::Conflict,
                "cannot export configuration without a current group",
            )
        })?;

        let mut backup_groups = Vec::with_capacity(groups.len());
        for group in groups {
            let subscription = subscriptions
                .iter()
                .find(|subscription| subscription.group_id == group.id)
                .map(|subscription| BackupSubscription {
                    id: subscription.id,
                    url: subscription.url.clone(),
                    source_type: subscription.source_type.clone(),
                    enabled: subscription.enabled,
                    user_agent: subscription.user_agent.clone(),
                    valid_count: group.subscription_valid,
                });
            let (_, rows) = self.inner.db.list_summaries(group.id).await?;
            let mut servers = Vec::with_capacity(rows.len());
            for row in rows {
                if let Some(stored) = self.inner.db.get_server(row.id).await? {
                    servers.push(BackupServer {
                        id: stored.summary.id,
                        name: stored.summary.name.to_string(),
                        sort_order: stored.summary.sort_order,
                        spec: stored.spec,
                        compatibility: stored.compatibility,
                        canonical_uri: stored.canonical_uri,
                        dedupe_key: stored.dedupe_key,
                    });
                }
            }
            backup_groups.push(BackupGroup {
                id: group.id,
                name: group.name,
                kind: group.kind,
                subscription,
                servers,
            });
        }

        let mut backup_profiles = Vec::with_capacity(profiles.len());
        for profile in profiles {
            let rules = self.inner.db.list_split_rules(profile.id).await?;
            backup_profiles.push(BackupProfile { profile, rules });
        }

        let backup = ConfigBackupV1 {
            app: BACKUP_APP.to_owned(),
            schema: BACKUP_SCHEMA.to_owned(),
            version: BACKUP_VERSION,
            schema_version: 1,
            format: BACKUP_FORMAT.to_owned(),
            exported_at_ms: now_ms(),
            current_group_id,
            settings: AppConfig::load_or_create(&self.inner.cfg.paths)?,
            groups: backup_groups,
            profiles: backup_profiles,
        };
        serde_json::to_string_pretty(&backup).map_err(|error| {
            PublicError::new(ErrorCode::Internal, "JSON export serialization failed")
                .detail(error.to_string())
        })
    }

    /// Restore an explicit full configuration backup. This path is intentionally separate from
    /// the normal server importer: a full restore is destructive replacement and therefore only
    /// runs while runtime is stopped and after the UI has asked for confirmation.
    pub async fn import_json_v1(&self, text: &str) -> Result<ConfigImportResult, PublicError> {
        let runtime = self.inner.runtime.snapshot();
        if runtime.desired.is_some()
            || runtime.applied.status != RuntimeStatus::Stopped
            || runtime.observed.slots.iter().any(|slot| slot.ready)
        {
            return Err(PublicError::new(
                ErrorCode::RuntimeConflict,
                "stop proxy/TUN runtime before restoring the full configuration",
            ));
        }

        let document = parse_restore(text)?;
        let RestoreDocument {
            settings,
            plan,
            notes,
        } = document;
        let current_group_id = plan.current_group_id;
        let restart_required = settings != self.inner.cfg.app_config;
        let previous_settings = self.inner.cfg.app_config.clone();

        // AppConfig has an atomic owner-only writer. Write it first; if SQLite validation or the
        // transaction fails, restore the previous file so a failed import never leaves settings
        // from a backup paired with the old catalog.
        settings.store(&self.inner.cfg.paths)?;
        let restored = match self.inner.db.restore_config(plan).await {
            Ok(restored) => restored,
            Err(error) => {
                if let Err(rollback_error) = previous_settings.store(&self.inner.cfg.paths) {
                    return Err(error.detail(format!(
                        "database restore failed and settings rollback also failed: {}",
                        rollback_error.message
                    )));
                }
                return Err(error);
            }
        };

        self.reload_catalog(current_group_id, CatalogReason::Import)
            .await?;
        self.inner
            .events
            .emit(Event::GroupsChanged {
                revision: revision_ms(),
            })
            .await;
        self.inner
            .events
            .emit(Event::ProfilesChanged {
                revision: revision_ms(),
            })
            .await;
        self.inner
            .events
            .log(
                "success",
                format!(
                    "full configuration restored: {} group(s), {} server(s), {} profile(s)",
                    restored.groups, restored.servers, restored.profiles
                ),
            )
            .await;
        // A legacy portable export is converted rather than restored verbatim. Report what the
        // adapter had to synthesize, skip or drop so a "successful" restore is never silently
        // different from the file the operator selected.
        for note in notes {
            self.inner.events.log("info", note).await;
        }

        Ok(ConfigImportResult {
            groups: restored.groups,
            servers: restored.servers,
            subscriptions: restored.subscriptions,
            profiles: restored.profiles,
            rules: restored.rules,
            restart_required,
        })
    }

    pub async fn speed_all_connected(&self) -> Result<usize, PublicError> {
        let ids = self
            .inner
            .runtime
            .snapshot()
            .applied
            .connections
            .into_iter()
            .map(|c| c.server_id)
            .collect::<Vec<_>>();
        let count = ids.len();
        stream::iter(ids.into_iter().map(|id| {
            let this = self.clone();
            async move {
                let _ = this.speed_connected(id).await;
            }
        }))
        .buffer_unordered(3)
        .collect::<Vec<_>>()
        .await;
        Ok(count)
    }

    pub async fn diagnostics(&self) -> DiagnosticsSnapshot {
        let cat = self.inner.catalog.meta().await;
        let (seq, replay) = self.inner.events.stats().await;
        let metrics = self.inner.db.metrics();
        DiagnosticsSnapshot {
            catalog_size: cat.as_ref().map_or(0, |(_, _, total)| *total),
            catalog_revision: cat.as_ref().map_or(0, |(_, revision, _)| *revision),
            catalog_load_ms_last: 0,
            catalog_snapshot_bytes_last: 0,
            ui_rendered_rows_last: 0,
            dropped_or_coalesced_telemetry: 0,
            event_seq: seq,
            event_replay_size: replay,
            db_queue_depth: metrics
                .queue_depth
                .load(std::sync::atomic::Ordering::Relaxed),
            runtime_restart_count: 0,
            runtime_readiness_failures: 0,
            parser_entries_seen: 0,
            parser_imported: 0,
            parser_invalid: 0,
            sing_box_version: self.inner.cfg.sing_box_version.clone(),
        }
    }

    pub(crate) async fn active_profile(&self) -> Result<Profile, PublicError> {
        self.inner
            .db
            .active_profile()
            .await?
            .ok_or_else(|| PublicError::new(ErrorCode::NotFound, "active profile missing"))
    }

    /// The profile the **plan** is compiled with (`ADR-0247`).
    ///
    /// When the routers list's `Off` entry is selected, the active row is returned in its parked
    /// shape: same id, same name, same remembered selection, no port and no fallback target. Every
    /// path that hands a profile to the compiler uses this, so "off" cannot be forgotten by one of
    /// them; the few paths that need the row's own settings (editing it, remembering a node) ask
    /// [`Self::active_profile`] instead.
    pub(crate) async fn plan_profile(&self) -> Result<Profile, PublicError> {
        let profile = self.active_profile().await?;
        if self.inner.db.routing_off().await? {
            Ok(profile.off_shape())
        } else {
            Ok(profile)
        }
    }

    async fn load_compatible_server(
        &self,
        server_id: ServerId,
    ) -> Result<StoredServer, PublicError> {
        let stored = self
            .inner
            .db
            .get_server(server_id)
            .await?
            .ok_or_else(|| PublicError::new(ErrorCode::NotFound, "server not found"))?;
        if let RuntimeCompatibility::Unsupported {
            reason_code,
            message,
        } = &stored.compatibility
        {
            return Err(PublicError::new(
                ErrorCode::UnsupportedProtocol,
                format!("{reason_code}: {message}"),
            ));
        }
        Ok(stored)
    }

    pub(crate) async fn apply_runtime(
        &self,
        mut desired: DesiredRuntime,
        profile: Profile,
    ) -> Result<RuntimeSnapshot, PublicError> {
        // A plan is a list of **existing** nodes. The persisted plan can outlive a catalogue row —
        // a subscription re-import replaces its rows, and a restore or an older build can leave a
        // connection pointing at an id the store no longer holds. Every runtime move passes here,
        // so this is the one place the plan heals: prune the missing entries, then resolve a
        // Primary if the pruned plan is meant to run TUN. Without it the whole interface fails at
        // the first missing row with `server not found` — measured on the live instance this
        // iteration diagnosed, where one stale connection blocked every `t` and `shift+t`.
        self.prune_missing_connections(&mut desired, &profile)
            .await?;
        // The plan belongs to the active profile. A stored plan from a deleted profile would
        // otherwise keep naming it in every snapshot.
        desired.profile_id = profile.id;
        // A TUN with no connection behind it is not a plan: pruning can leave exactly that when the
        // stale rows were the whole target, and a capture with nowhere to exit is not a state to
        // apply. Any other empty target is applied normally — a snapshot restore of an empty plan
        // expects its generation, and `verify_applied` reads that number (`V-1`).
        if desired.tun_enabled && desired.connections.is_empty() {
            return self.stop_runtime().await;
        }
        if desired.tun_enabled
            && !desired
                .connections
                .iter()
                .any(|connection| connection.primary)
            && !self.ensure_primary(&mut desired, &profile).await?
        {
            return Err(PublicError::new(
                ErrorCode::InvalidArgument,
                "select a server before enabling TUN",
            ));
        }
        // `ADR-0248`: a sidecar-carried third-level child keeps the chain by dialling the parent
        // AUX's `mega-in` **from inside its own config**, so that port has to exist before the
        // sidecar is rendered. The coordinator answers with the number it would choose anyway, and
        // remembers it, so the apply below cannot disagree with what the sidecars were told.
        let mega_ins = self.mega_in_for_sidecars(&desired).await?;
        let loaded = self.load_runtime_specs(&desired, &mega_ins).await?;
        let split_rules = self.inner.db.list_split_rules(profile.id).await?;
        self.inner
            .db
            .save_runtime_desired(desired.clone(), None)
            .await?;
        match self
            .inner
            .runtime
            .apply(
                desired.clone(),
                loaded.specs,
                profile,
                split_rules,
                loaded.tun_route_exclude_endpoints,
                loaded.sidecar_nodes,
                loaded.name_forwarding_sidecars,
            )
            .await
        {
            Ok(snapshot) => {
                if let Some(applied_desired) = snapshot.desired.clone() {
                    self.inner
                        .db
                        .save_runtime_desired(applied_desired, None)
                        .await?;
                }
                // `CD-09`: an apply that advanced the chain `epoch` restarts the sidecars. The
                // start during `load_runtime_specs` ran **before** the apply and could not know the
                // new `epoch`, so this second call is what moves them — onto the port each held
                // (`CD-10`). A no-op when no chain is applied, and the whole call is skipped without
                // the feature, where no sidecar exists.
                self.reconcile_chain_sidecars(&snapshot).await;
                self.inner
                    .events
                    .emit(Event::RuntimeChanged {
                        snapshot: snapshot.clone(),
                    })
                    .await;
                Ok(snapshot)
            }
            Err(err) => {
                let persisted_desired = self.inner.runtime.snapshot().desired.unwrap_or(desired);
                self.inner
                    .db
                    .save_runtime_desired(persisted_desired, Some(err.message.clone()))
                    .await?;
                self.inner.events.log("error", err.message.clone()).await;
                Err(err)
            }
        }
    }

    /// Turn chain intent on or off (`CD-01`, `CD-16`).
    ///
    /// # The pre-flight, and why it refuses
    ///
    /// Before the plan reaches the actor, every AUX that would sit behind the chain is checked
    /// against [`neko_domain::chain_support`] (`CD-11`). An `Unsupported` member refuses the enable
    /// with the node's protocol named, and no process is touched (`§5.2` step 1, `CD-12`). This is
    /// the enable-side half of fail-closed; the connect-side half is the guard in [`Self::toggle_aux`].
    ///
    /// # The session
    ///
    /// Enabling materialises a [`neko_domain::ChainSession`] once — a port from `20000…32767` and a
    /// 32-byte password — and stores it in the plan. Every later apply carries the same session, so
    /// the port and password are fixed for the life of the intent (`CD-05`). Disabling drops it.
    /// Nothing is written to disk either way: the field is `#[serde(skip)]` (`CD-01`, `R11`).
    ///
    /// # Errors
    ///
    /// `StaleRevision` when `expected_generation` names a plan the runtime has already left behind,
    /// `UnsupportedProtocol` from the pre-flight, `PortBusy` when the window is full, and whatever
    /// [`Self::apply_runtime`] returns.
    pub async fn set_chain(
        &self,
        enabled: bool,
        expected_generation: Option<u64>,
    ) -> Result<RuntimeSnapshot, PublicError> {
        self.ensure_runtime_free()?;
        // `D-05`: chain intent is a field of the plan, so this is a read-modify-write like the LAN
        // and TUN moves. The gate is taken **before** the snapshot below, which is what makes the
        // `expected_generation` token a token against a plan no other move is editing.
        let _move = self.inner.move_gate.lock().await;
        let profile = self.plan_profile().await?;
        let current = self.inner.runtime.snapshot();
        // `§4.2`/`§8.3`: the token is checked **first** — before the no-op shortcut below and before
        // the pre-flight — because the promise it makes is that a stale command changes nothing at
        // all. A caller that quoted a generation has already read a snapshot, and answering it from a
        // newer plan is exactly the silent inversion the token exists to prevent. `None` is legal: the
        // daemon is a trusted local channel (`CD-19`), so an unqualified command applies to whatever
        // the plan currently is.
        if let Some(expected) = expected_generation {
            let plan_generation = current
                .desired
                .as_ref()
                .map_or(current.applied.generation, |plan| plan.generation);
            if expected != plan_generation {
                return Err(PublicError::new(
                    ErrorCode::StaleRevision,
                    "the runtime plan changed while the confirmation was open",
                )
                .detail("re-read the snapshot and try again")
                .with_revision(plan_generation));
            }
        }
        let mut desired = current.desired.clone().unwrap_or(DesiredRuntime {
            generation: current.applied.generation,
            profile_id: profile.id,
            socks_enabled: true,
            tun_enabled: false,
            tun_aux_port: None,
            connections: Vec::new(),
            chain: None,
        });
        // A toggle that asks for the state already in effect applies nothing: a generation bump would
        // restart the Primary to arrive at the same place.
        if enabled == desired.chain.is_some() {
            return Ok(current);
        }
        // `S-A`/M-1: chain may be turned on with **nothing connected**, and that is the case the
        // handbook's first modal exists for. `DesiredRuntime::normalize` refuses `socks_enabled`
        // together with an empty connection list, so the flag is derived from the plan at the end of
        // this method rather than carried over: with nothing connected there is no local listener to
        // enable, and the intent is the only thing this apply has to publish. Without that the enable
        // fails with `InvalidArgument` on an idle machine — the one state M-1 describes.
        desired.generation = current.applied.generation.saturating_add(1);
        // How many AUX channels this gesture released. Zero in the enable branch by construction;
        // carried into the one `chain.intent_changed` line below so the log says both what the
        // intent became and what it cost (`RELEASE_AUX_ON_CHAIN_OFF`).
        let mut released = 0_usize;
        if enabled {
            self.chain_preflight(&desired).await?;
            // `§5.2` step 5, `§15.1`, `R7`: zapret never runs through a chain, so enabling the mode
            // stops the raw tier rather than leaving it steering beside a mode that promised a
            // different path. The **read** is best-effort — a machine with no container router must
            // still be able to turn chain on, and the tier cannot be engaged there — while the
            // **stop** is strict, because the alternative to stopping it is enabling a mode whose own
            // rule says it must not be running.
            let zapret_engaged = self
                .zapret_engine()
                .await
                .is_ok_and(|snapshot| snapshot.status.is_engaged());
            if zapret_engaged {
                self.zapret_disable().await?;
            }
            desired.chain = Some(self.new_chain_session(&desired)?);
        } else {
            // Turning the mode off removes the hop. An AUX channel that existed to run behind it has
            // no hop to run behind now, and leaving its listener up would silently turn it into a
            // direct channel — the outcome chain mode exists to prevent (`R2`). Whether to keep them
            // as independent channels is a product decision, not a property of this call site, so it
            // is [`crate::chain::RELEASE_AUX_ON_CHAIN_OFF`] that answers it. `normalize` clears a TUN
            // target whose channel no longer exists, so nothing here has to know about ports.
            let before = desired.connections.len();
            desired.connections =
                crate::chain::connections_after_chain_off(std::mem::take(&mut desired.connections));
            released = before - desired.connections.len();
            desired.chain = None;
        }
        // Derived from what is left rather than carried over: with every channel released there is no
        // listener, and `normalize` refuses `socks_enabled` next to an empty connection list.
        desired.socks_enabled = !desired.connections.is_empty();
        // §9's `chain.intent_changed`, emitted only when the intent **actually** changes: the no-op
        // shortcut above returns before this point, and a failed pre-flight or a port refusal returns
        // from the branches above — so a line here is a change that is about to be applied.
        // `generation` is the plan's new generation, which is the number every later `chain.applied`
        // line quotes, so the two records join on it.
        tracing::info!(
            target: neko_domain::CHAIN_LOG_TARGET,
            event = neko_domain::CHAIN_LOG_INTENT_CHANGED,
            enabled,
            released,
            generation = desired.generation,
            "the chain intent changed"
        );
        self.apply_runtime(desired, profile).await
    }

    /// Materialise a chain session for `desired` (snapshot handbook §9.1).
    ///
    /// Extracted from `set_chain` **without changing it**: the port is chosen from the admissible
    /// window against the ports the plan already reserves, and the password is a fresh 32 bytes. The
    /// caller stores the result in the plan; nothing is written to disk (`CD-01`, `R11`).
    ///
    /// It is a function because a restore has to build a session the same way — a restore that
    /// invented its own port or reused a stale one would be a second answer to "which port is the
    /// chain on", and the two would drift.
    ///
    /// # Errors
    ///
    /// [`ErrorCode::PortBusy`] when every admissible port in the window is taken.
    pub(crate) fn new_chain_session(
        &self,
        desired: &DesiredRuntime,
    ) -> Result<neko_domain::ChainSession, PublicError> {
        let base = self.inner.cfg.app_config.socks_port;
        let reserved = chain_reserved_ports(desired, base);
        neko_runtime::chain::create_chain_session(base, &reserved, desired.generation)
    }

    /// The enable-side pre-flight (`§5.2` step 1): load each member's spec and ask the one table.
    async fn chain_preflight(&self, desired: &DesiredRuntime) -> Result<(), PublicError> {
        let primary_spec = match desired.primary() {
            Some(conn) => Some(self.load_compatible_server(conn.server_id).await?.spec),
            None => None,
        };
        let mut members = Vec::new();
        for conn in desired.aux() {
            members.push(self.load_compatible_server(conn.server_id).await?.spec);
        }
        crate::chain::check_members(&members, primary_spec.as_ref())
    }

    /// The plan's specs, plus the tunnel endpoints the TUN must keep out of its own route.
    ///
    /// The second half of the return is not derivable from the first: the spec handed to the plan
    /// is the **bridged** loopback SOCKS dial (`ADR-0117`), so the tunnel endpoint is gone by the
    /// time the compiler sees it. It has to be read here, from the stored spec, before the bridge —
    /// and it is returned alongside rather than smuggled through a field so the compiler's input
    /// stays a pure function of what the caller passes.
    ///
    /// Why the TUN needs it at all is `ADR-0120`: the sidecar's own WireGuard/MASQUE UDP is a flow
    /// the capturing TUN would otherwise swallow, and a swallowed flow does not survive being
    /// re-originated to `direct` — measured as a plain-traffic timeout, with DNS as the first
    /// visible casualty.
    async fn load_runtime_specs(
        &self,
        desired: &DesiredRuntime,
        mega_ins: &HashMap<u16, u16>,
    ) -> Result<LoadedRuntimeSpecs, PublicError> {
        let mut specs = HashMap::with_capacity(desired.connections.len());
        let mut tun_route_exclude_endpoints: Vec<Endpoint> = Vec::new();
        // Filled below when a sidecar bridge exists; empty for a plan of ordinary servers.
        let mut sidecar_nodes: Vec<ServerId> = Vec::new();
        let mut name_forwarding_sidecars: Vec<ServerId> = Vec::new();
        // The keys whose live sidecar may carry a `WireGuard` transport. Only asked while a TUN is
        // on: an ordinary plan has nothing to keep out of a route.
        let mut live_sidecar_keys: Vec<String> = Vec::new();
        // `CD-04`/`CD-09`: the hop a **sidecar** carries. Only an AUX sidecar carries one — the
        // Primary's own sidecar dials its node directly, because chaining it through its own
        // `chain-in` would be a loop — and only while a chain is applied (`I2`).
        let aux_hop = self.chain_hop_for(desired);
        for connection in &desired.connections {
            // `ADR-0248`: a third-level child's sidecar hops into its **parent AUX**, not into the
            // Primary — the parent's own outbound is what carries the Primary hop. `None` for the
            // Primary (chaining it through its own `chain-in` would be a loop) and for every member
            // while no chain is applied. A chained child whose internal port is unknown is refused
            // here rather than started direct.
            let member_hop =
                self.member_sidecar_hop(desired, connection, mega_ins, aux_hop.clone())?;
            let stored = self.load_compatible_server(connection.server_id).await?;
            // Read the tunnel endpoint off the **stored** spec, before the bridge below replaces it
            // with a loopback SOCKS dial. `warp_tunnel` is `None` for every ordinary node, so a plan
            // of ordinary servers produces an empty list and the TUN's config is unchanged — the
            // exclusion is not "whatever address the plan dials", it is specifically the far side of
            // a tunnel this process carries.
            //
            // Pushed without looking for a repeat: two rows can name one endpoint, and the compiler
            // sorts and deduplicates the list before it becomes a route (`tun_route_exclusions`).
            // Doing it here as well would be a second, weaker copy of that guarantee.
            // `ADR-0251`: a sidecar's own dial — a WARP tunnel's far side, or a `mieru` server
            // address — must not enter the capture. The domain list is one answer for both; a
            // `mieru` profile contributes only its IP literals, because the compiler refuses a
            // non-literal route exclusion and `process_path` covers the rest.
            tun_route_exclude_endpoints.extend(stored.spec.tun_bypass_endpoints());
            // A WARP node is a SOCKS dial to its own sidecar from the plan's point of view
            // (`ADR-0117`): the sidecar is started first, and the plan receives the **bridged**
            // loopback spec - the compiler itself refuses an unbridged `WGx`/`MASQUEx`.
            let spec = match self
                .ensure_sidecar_for(
                    Some(connection.server_id),
                    &stored.spec,
                    stored.summary.required_backend,
                    member_hop,
                    connection.primary,
                )
                .await?
            {
                Some(port) => {
                    sidecar_nodes.push(connection.server_id);
                    live_sidecar_keys.push(connection.server_id.to_string());
                    if matches!(stored.spec, neko_domain::ServerSpec::Mieru(_)) {
                        name_forwarding_sidecars.push(connection.server_id);
                    }
                    neko_runtime::synthetic_socks_spec(&stored.spec, port)
                }
                None => stored.spec,
            };
            specs.insert(connection.server_id, spec);
        }
        // `ADR-0256`: a `WireGuard` WARP sidecar picks an **anycast** endpoint from a sweep, and the
        // winning one is not necessarily the stored `WgWarpSpec.tunnel` that `ADR-0120` excludes.
        // The stored tunnel stays in the list (it is the sweep's own first attempt), and the live
        // attempt is added here because it is the address whose UDP the sidecar is dialling now.
        // Without it the TUN captures that transport, the tunnel dies, the health probe restarts the
        // sidecar, and the machine loses every flow that exits through it.
        if desired.tun_enabled && !live_sidecar_keys.is_empty() {
            match self.inner.warp.live_ports(live_sidecar_keys).await {
                Ok(live) => {
                    // One helper decides which records contribute: a MASQUE sidecar's dial is the
                    // account's deterministic endpoint and is already in `tun_bypass_endpoints`.
                    tun_route_exclude_endpoints.extend(crate::warp::wireguard_endpoints(&live));
                }
                // The apply must not fail because the sidecar actor was busy: the stored tunnel is
                // still excluded, and the next apply asks again. A TUN that refuses to start is
                // worse than one that has to fall back to the pre-`ADR-0256` list for one apply.
                Err(error) => tracing::warn!(
                    message = %error.message,
                    detail = ?error.detail,
                    "the live WARP endpoints could not be read for the TUN's route exclusion"
                ),
            }
        }
        // Every sidecar outside this plan is released (`ADR-0118`). This is where a node's process
        // stops being needed: the user connected something else, dropped a connection, or ran a test
        // that started one of its own. Doing it here rather than per-operation is what makes the
        // lifetime a property of the **plan** — the one thing that knows what is still in use.
        self.retain_warp_sidecars(
            &desired
                .connections
                .iter()
                .map(|connection| connection.server_id.to_string())
                .collect::<Vec<_>>(),
        )
        .await;
        Ok(LoadedRuntimeSpecs {
            specs,
            tun_route_exclude_endpoints,
            sidecar_nodes,
            name_forwarding_sidecars,
        })
    }

    pub(crate) async fn reload_catalog(
        &self,
        group_id: GroupId,
        reason: CatalogReason,
    ) -> Result<(), PublicError> {
        let (revision, rows) = self.inner.db.list_summaries(group_id).await?;
        self.inner.catalog.install(group_id, revision, rows).await;
        self.inner
            .events
            .emit(Event::CatalogInvalidated {
                group_id,
                revision,
                reason,
            })
            .await;
        Ok(())
    }

    async fn recover_system_proxy_journal(&self) {
        let mut journal = match self.inner.db.load_system_proxy_journal().await {
            Ok(value) if value.enabled_by_us => value,
            Ok(_) => return,
            Err(error) => {
                self.inner
                    .events
                    .log(
                        "warn",
                        format!(
                            "system proxy recovery journal unavailable: {}",
                            error.message
                        ),
                    )
                    .await;
                return;
            }
        };
        let before = if let Some(value) = journal
            .snapshot_json
            .as_deref()
            .and_then(|value| serde_json::from_str::<ProxySnapshot>(value).ok())
        {
            value
        } else {
            journal.enabled_by_us = false;
            journal.status = "recovery_invalid_snapshot".into();
            let _ = self.inner.db.save_system_proxy_journal(journal).await;
            self.inner.events.log("warn", "system proxy recovery journal is incomplete; ownership was dropped without changing OS state").await;
            return;
        };
        let applied = if let Some(value) = journal
            .applied_state_json
            .as_deref()
            .and_then(|value| serde_json::from_str::<ProxySnapshot>(value).ok())
        {
            value
        } else {
            journal.enabled_by_us = false;
            journal.status = "recovery_invalid_applied_state".into();
            let _ = self.inner.db.save_system_proxy_journal(journal).await;
            self.inner.events.log("warn", "system proxy applied-state journal is incomplete; ownership was dropped without changing OS state").await;
            return;
        };
        let current = match tokio::task::spawn_blocking(|| NativeSystemProxy.snapshot()).await {
            Ok(Ok(value)) => value,
            Ok(Err(error)) => {
                self.inner
                    .events
                    .log(
                        "warn",
                        format!(
                            "system proxy recovery OS snapshot failed: {}",
                            error.message
                        ),
                    )
                    .await;
                return;
            }
            Err(error) => {
                self.inner
                    .events
                    .log(
                        "warn",
                        format!("system proxy recovery task failed: {error}"),
                    )
                    .await;
                return;
            }
        };
        if current != applied {
            journal.enabled_by_us = false;
            journal.status = "externally_modified".into();
            let _ = self.inner.db.save_system_proxy_journal(journal).await;
            self.inner.events.log("warn", "system proxy changed externally while NekoTUI was down; previous settings were not overwritten").await;
            return;
        }
        if runtime_slot_is_ready(&self.inner.runtime.snapshot(), RuntimeSlot::Primary) {
            journal.status = "recovered_owned".into();
            let _ = self.inner.db.save_system_proxy_journal(journal).await;
            self.inner
                .events
                .log(
                    "event",
                    "system proxy ownership recovered with a ready Primary SOCKS runtime",
                )
                .await;
            return;
        }
        let restored =
            tokio::task::spawn_blocking(move || NativeSystemProxy.restore(&before)).await;
        match restored {
            Ok(Ok(())) => {
                journal.enabled_by_us = false;
                journal.status = "recovered_restored".into();
                let _ = self.inner.db.save_system_proxy_journal(journal).await;
                self.inner.events.log("warn", "stale owned system proxy was restored because Primary SOCKS could not be recovered").await;
            }
            Ok(Err(error)) => {
                self.inner
                    .events
                    .log(
                        "error",
                        format!(
                            "failed to restore stale owned system proxy: {}",
                            error.message
                        ),
                    )
                    .await;
            }
            Err(error) => {
                self.inner
                    .events
                    .log(
                        "error",
                        format!("system proxy restore task failed: {error}"),
                    )
                    .await;
            }
        }
    }

    pub(crate) async fn system_proxy_status(&self) -> SystemProxySnapshot {
        let mut journal = match self.inner.db.load_system_proxy_journal().await {
            Ok(journal) => journal,
            Err(err) => {
                return SystemProxySnapshot {
                    status: SystemProxyStatus::Error,
                    endpoint: None,
                    message: Some(err.message),
                };
            }
        };
        if journal.status == "externally_modified" {
            return SystemProxySnapshot {
                status: SystemProxyStatus::ExternallyModified,
                endpoint: None,
                message: Some("system proxy ownership was lost to an external change".into()),
            };
        }
        if !journal.enabled_by_us {
            return SystemProxySnapshot::default();
        }

        // A persisted ownership bit is only Desired/Applied state. Re-observe the OS before
        // presenting system proxy as active so a manual `networksetup`/gsettings change cannot
        // leave the blue header or status marker stuck on stale journal state.
        let applied = match journal
            .applied_state_json
            .as_deref()
            .ok_or_else(|| {
                PublicError::new(
                    ErrorCode::DatabaseError,
                    "system proxy applied snapshot is missing",
                )
            })
            .and_then(|value| serde_json::from_str::<ProxySnapshot>(value).map_err(json_error))
        {
            Ok(applied) => applied,
            Err(error) => {
                return SystemProxySnapshot {
                    status: SystemProxyStatus::Error,
                    endpoint: None,
                    message: Some(error.message),
                };
            }
        };
        let current = match tokio::task::spawn_blocking(|| NativeSystemProxy.snapshot()).await {
            Ok(Ok(current)) => current,
            Ok(Err(error)) => {
                return SystemProxySnapshot {
                    status: SystemProxyStatus::Error,
                    endpoint: None,
                    message: Some(error.message),
                };
            }
            Err(error) => {
                return SystemProxySnapshot {
                    status: SystemProxyStatus::Error,
                    endpoint: None,
                    message: Some(format!("system proxy observation failed: {error}")),
                };
            }
        };
        if current != applied {
            journal.enabled_by_us = false;
            journal.status = "externally_modified".into();
            if let Err(error) = self.inner.db.save_system_proxy_journal(journal).await {
                tracing::warn!(
                    code=?error.code,
                    message=%error.message,
                    "failed to persist observed system proxy ownership loss"
                );
            }
            return SystemProxySnapshot {
                status: SystemProxyStatus::ExternallyModified,
                endpoint: None,
                message: Some(
                    "system proxy differs from the state applied by NekoTUI; ownership was dropped"
                        .into(),
                ),
            };
        }

        let endpoint = self
            .inner
            .runtime
            .snapshot()
            .applied
            .connections
            .iter()
            .find(|connection| connection.primary)
            .map(|connection| {
                SocketAddr::new(
                    if connection.socks_addr.ip().is_unspecified() {
                        IpAddr::V4(Ipv4Addr::LOCALHOST)
                    } else {
                        connection.socks_addr.ip()
                    },
                    connection.socks_addr.port(),
                )
            });
        SystemProxySnapshot {
            status: SystemProxyStatus::Enabled,
            endpoint,
            message: None,
        }
    }

    fn spawn_runtime_log_bridge(&self) {
        let mut rx = self.inner.runtime.subscribe_logs();
        let events = self.inner.events.clone();
        tokio::spawn(async move {
            loop {
                match rx.recv().await {
                    Ok(line) => {
                        let badge = match line.slot {
                            RuntimeSlot::Primary => "",
                            RuntimeSlot::Tun => "[TUN] ",
                            RuntimeSlot::Aux => "[AUX] ",
                            // A third-level process has its own log stream; the badge is what tells a
                            // reader that a line about a listener on `308n` came from the chain one
                            // level down rather than from the AUX.
                            RuntimeSlot::Mega => "[MEGA] ",
                            // The fifth plane needs a badge for the same reason the other two do: the
                            // badge is what tells the reader which plane a line came from, and
                            // `nfqws` output is the least likely to be recognisable on its own.
                            RuntimeSlot::Zapret => "[ZAPRET] ",
                        };
                        events
                            .log(
                                runtime_log_level(&line.message),
                                format!("{badge}{}", line.message),
                            )
                            .await;
                    }
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(skipped)) => {
                        events
                            .log(
                                "warn",
                                format!(
                                    "runtime public log bridge dropped {skipped} line(s); file log remains authoritative"
                                ),
                            )
                            .await;
                    }
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                }
            }
        });
    }

    fn spawn_runtime_journal_bridge(&self) {
        let mut rx = self.inner.runtime.subscribe_journal();
        let db = self.inner.db.clone();
        tokio::spawn(async move {
            loop {
                let entries = rx
                    .borrow()
                    .clone()
                    .into_iter()
                    .map(|entry| neko_store::RuntimeSlotPersistedState {
                        slot: entry.slot,
                        generation: entry.generation,
                        plan_hash: entry.plan_hash,
                        owner_instance_id: entry.owner_instance_id,
                        pid: entry.pid,
                        process_start_id: entry.process_start_id,
                        config_path: entry
                            .config_path
                            .map(|path| path.to_string_lossy().into_owned()),
                        privileged: entry.privileged,
                        status: entry.status,
                    })
                    .collect::<Vec<_>>();
                if let Err(error) = db.replace_runtime_journal(entries).await {
                    tracing::error!(code=?error.code, message=%error.message, "failed to persist runtime process journal");
                }
                if rx.changed().await.is_err() {
                    break;
                }
            }
        });
    }

    fn spawn_runtime_event_bridge(&self) {
        let mut rx = self.inner.runtime.subscribe();
        let this = self.clone();
        tokio::spawn(async move {
            while rx.changed().await.is_ok() {
                // `watch::Ref` is intentionally not held across any async send or rollback.
                let snapshot = rx.borrow().clone();
                let primary_running = runtime_slot_is_ready(&snapshot, RuntimeSlot::Primary);
                this.inner
                    .events
                    .emit(Event::RuntimeChanged { snapshot })
                    .await;
                if primary_running {
                    continue;
                }
                let owns_proxy = this
                    .inner
                    .db
                    .load_system_proxy_journal()
                    .await
                    .is_ok_and(|journal| journal.enabled_by_us);
                if !owns_proxy {
                    continue;
                }
                match this.set_system_proxy(false).await {
                    Ok(_) => {
                        this.inner
                            .events
                            .log("warn", "Primary stopped; system proxy was restored")
                            .await;
                    }
                    Err(error) => {
                        this.inner
                            .events
                            .log(
                                "error",
                                format!(
                                    "Primary stopped; system proxy restore failed: {}",
                                    error.message
                                ),
                            )
                            .await;
                    }
                }
            }
        });
    }

    /// Push the raw-tier engine's own state to subscribers, the way `RuntimeChanged` pushes the
    /// runtime's.
    ///
    /// Without this a UI learned of a zapret change only when it had caused one: `enable`/`disable`
    /// return a snapshot, and nothing else ever reported. So a plane that stopped, degraded, or was
    /// taken down by the TUN side of the exclusion kept whatever state was last written to the row
    /// — which is how a strategy could stay starred, and the header control stay purple, after the
    /// engine had gone (ADR-0037 decision 3). The watch channel already existed
    /// ([`neko_runtime::RuntimeHandle::subscribe_zapret`]); nothing was reading it.
    ///
    /// The snapshot is completed from the store before it is sent, because the two halves of the row
    /// live in different processes' heads: the runtime reports what it is doing and owns no
    /// preference, so it answers `last_strategy_id: None` — while the column belongs to the store and
    /// holds the strategy the user last chose. Forwarding the runtime's answer unchanged would erase
    /// that choice on every transition, *including the stop that must not erase it*, and every
    /// subscriber would inherit the erasure. Read back here, at the one place all of them pass
    /// through, rather than patched by each reader (ADR-0040 decision 2).
    fn spawn_zapret_event_bridge(&self) {
        let mut rx = self.inner.runtime.subscribe_zapret();
        let this = self.clone();
        tokio::spawn(async move {
            while rx.changed().await.is_ok() {
                let mut snapshot = rx.borrow().clone();
                if snapshot.last_strategy_id.is_none()
                    && let Ok(stored) = this.zapret_engine().await
                {
                    snapshot.last_strategy_id = stored.last_strategy_id;
                }
                this.inner
                    .events
                    .emit(Event::ZapretEngineChanged { snapshot })
                    .await;
            }
        });
    }

    /// Re-applies the plan when its **own upstream** stops carrying traffic, or when the plan is
    /// desired but no longer applied (`ADR-0151`).
    ///
    /// # Why this is not the sidecar supervisor
    ///
    /// `spawn_sidecar_supervisor` asks a WARP sidecar's own port whether it is still a tunnel. That
    /// question cannot be asked of a VLESS/Trojan/SS node, and it is not asked at all when
    /// `applied.connections` is empty — which is exactly what `detect_runtime_exit` produces when
    /// the Primary exits. So a router reboot or a Wi-Fi change could leave the product with a live
    /// `sing-box`, a live SOCKS listener and an unreachable remote server, and nothing would ever
    /// retry.
    ///
    /// This loop asks the applied Primary's **local SOCKS listener** for an HTTPS response through
    /// itself ([`neko_runtime::upstream`]). That covers every node kind, chain mode (the Primary is
    /// the chain's first hop), TUN (the Primary is the TUN bridge's exit) and WARP nodes (the
    /// Primary's outbound dials the sidecar, so a dead sidecar fails this request too).
    ///
    /// # The schedule, and why it is the sidecar's schedule
    ///
    /// A probe costs a real request, so it runs every [`UPSTREAM_PROBE_INTERVAL`] (20 s), not every
    /// tick, and needs [`UPSTREAM_PROBE_STRIKES`] (2) consecutive failures. The wall-clock suspend
    /// detector is shared with the sidecar loop: after a wake the first probe is immediate and the
    /// counts are forgotten, because monotonic schedules did not advance while the machine slept.
    ///
    /// # The retry, and why it is bounded
    ///
    /// Re-applying while the router is still booting cannot work, and retrying every two seconds
    /// would turn a network outage into a process-start loop. `UPSTREAM_HEAL_COOLDOWN` doubles on
    /// each heal that has not yet been followed by a successful probe, capped at five minutes, and
    /// resets on the first successful probe. The plan is never abandoned: the cap keeps trying for
    /// as long as the user's `desired` plan exists.
    fn spawn_upstream_supervisor(&self) {
        let this = self.clone();
        tokio::spawn(async move {
            let mut interval = tokio::time::interval(UPSTREAM_SUPERVISOR_TICK);
            let mut state = UpstreamSupervisorState::default();
            let mut last_tick_ms = now_ms();
            loop {
                interval.tick().await;
                let tick_ms = now_ms();
                let tick_ms_i64 =
                    i64::try_from(UPSTREAM_SUPERVISOR_TICK.as_millis()).unwrap_or(i64::MAX);
                if was_suspended(tick_ms.saturating_sub(last_tick_ms), tick_ms_i64) {
                    // Same reason as the sidecar loop (`ADR-0144`): `Instant` stops while the
                    // machine sleeps, so every deadline here says "recently" about hours ago.
                    state.reset();
                    // Not the restart event: no restart happened yet. This only says the schedule
                    // was stale and the next probe is immediate.
                    tracing::info!(
                        target: neko_domain::CHAIN_LOG_TARGET,
                        reason = "the machine was suspended",
                        away_ms = tick_ms.saturating_sub(last_tick_ms),
                        "the applied upstream is probed again now"
                    );
                }
                last_tick_ms = tick_ms;
                this.supervise_upstream(&mut state).await;
            }
        });
    }

    /// One upstream-supervision pass.
    async fn supervise_upstream(&self, state: &mut UpstreamSupervisorState) {
        let snapshot = self.inner.runtime.snapshot();
        let Some(desired) = snapshot.desired.clone() else {
            // The user stopped the runtime. Nothing is desired, so nothing may be restarted.
            state.reset();
            return;
        };
        if !upstream_is_supervised(&desired) {
            state.reset();
            return;
        }
        state.observe_generation(snapshot.applied.generation);
        let now = Instant::now();
        let Some(primary) = applied_primary(&snapshot) else {
            // Desired but not applied: a process exited, or an apply failed and left `applied`
            // empty. This is the case the sidecar loop returns on, and the one a reboot produces.
            if state.heal_due(now) {
                self.heal_upstream(UpstreamHeal::Missing, snapshot.applied.generation, state)
                    .await;
            }
            return;
        };
        if snapshot.applied.slots.primary != RuntimeStatus::Running {
            if state.heal_due(now) {
                self.heal_upstream(UpstreamHeal::Missing, snapshot.applied.generation, state)
                    .await;
            }
            return;
        }
        if !state.probe_due(now) {
            return;
        }
        let report = neko_runtime::upstream::probe(primary.socks_addr).await;
        state.last_probe = Some(Instant::now());
        if report.is_reachable() {
            // One good answer clears both the strikes and the retry ladder. A link that flaps must
            // not accumulate either across good probes.
            state.strikes = 0;
            state.failed_heals = 0;
            state.last_heal = None;
            return;
        }
        state.strikes = state.strikes.saturating_add(1);
        tracing::debug!(
            target: neko_domain::CHAIN_LOG_TARGET,
            strikes = state.strikes,
            detail = report.detail.as_deref().unwrap_or("no detail"),
            "the applied upstream probe failed"
        );
        if !upstream_strikes_reached(state.strikes) || !state.heal_due(Instant::now()) {
            return;
        }
        self.heal_upstream(UpstreamHeal::Silent, snapshot.applied.generation, state)
            .await;
    }

    /// Re-apply the desired plan once, serialised with every user move.
    ///
    /// The snapshot is read **again** under `move_gate`: the decision was made from a snapshot that
    /// may be a probe (up to ten seconds) old, and applying that decision to a newer plan would
    /// restart a node the user just chose. The generation check makes "someone else already healed
    /// this" a no-op rather than a second restart.
    async fn heal_upstream(
        &self,
        reason: UpstreamHeal,
        observed_generation: u64,
        state: &mut UpstreamSupervisorState,
    ) {
        if self.ensure_runtime_free().is_err() {
            return;
        }
        let Ok(_move) = self.inner.move_gate.try_lock() else {
            // A user move is in flight; it will leave a snapshot this loop can judge next tick.
            return;
        };
        if self.ensure_runtime_free().is_err() {
            return;
        }
        let snapshot = self.inner.runtime.snapshot();
        if snapshot.applied.generation != observed_generation {
            return;
        }
        let Some(mut desired) = snapshot.desired.clone() else {
            return;
        };
        if !upstream_is_supervised(&desired) {
            return;
        }
        match reason {
            UpstreamHeal::Missing => {
                let still_missing = applied_primary(&snapshot).is_none()
                    || snapshot.applied.slots.primary != RuntimeStatus::Running;
                if !still_missing {
                    return;
                }
            }
            UpstreamHeal::Silent => {
                if applied_primary(&snapshot).is_none() {
                    return;
                }
            }
        }
        // Never move the generation backwards: a failed apply leaves `desired` newer than
        // `applied`, and reusing that number would be a second attempt at the same plan.
        desired.generation = desired
            .generation
            .max(snapshot.applied.generation)
            .saturating_add(1);
        let profile = match self.plan_profile().await {
            Ok(profile) => profile,
            Err(error) => {
                // The attempt happened even though it could not start: charge it to the ladder so a
                // missing profile cannot become a two-second error loop.
                state.last_heal = Some(Instant::now());
                state.failed_heals = state.failed_heals.saturating_add(1);
                self.inner.events.log("error", error.message).await;
                return;
            }
        };
        let reason_text = reason.as_str();
        let strikes = state.strikes;
        let attempt = state.failed_heals.saturating_add(1);
        tracing::warn!(
            target: neko_domain::CHAIN_LOG_TARGET,
            event = neko_domain::CHAIN_LOG_UPSTREAM_RESTARTED,
            reason = reason_text,
            generation = desired.generation,
            strikes,
            attempt,
            "the applied upstream is being restarted"
        );
        self.inner
            .events
            .log(
                "warn",
                match reason {
                    UpstreamHeal::Missing => {
                        "the applied plan's Primary is not running; restarting it"
                    }
                    UpstreamHeal::Silent => {
                        "the upstream stopped answering through the applied Primary; reconnecting"
                    }
                },
            )
            .await;
        let result = self.apply_runtime(desired, profile).await;
        // The attempt happened whether it worked or not. The ladder is reset by a **probe**, not by
        // an apply: an apply can succeed while the router is still down, and that must not look
        // like recovery.
        state.last_heal = Some(Instant::now());
        state.strikes = 0;
        state.last_probe = None;
        state.failed_heals = state.failed_heals.saturating_add(1);
        match result {
            Ok(applied) => {
                // Our own apply moved the generation; do not read that as a user move next tick.
                state.generation = Some(applied.applied.generation);
            }
            Err(error) => {
                self.inner
                    .events
                    .log(
                        "error",
                        format!(
                            "restarting the applied upstream failed (attempt {attempt}): {}",
                            error.message
                        ),
                    )
                    .await;
            }
        }
    }

    /// Re-applies the plan when a WARP sidecar that the applied plan runs on has exited **or has
    /// stopped carrying traffic** (`ADR-0134`, `ADR-0144`).
    ///
    /// A sidecar is the peer of a `WGx`/`MASQUEx` node, and the plan dials it. An exit was noticed only by
    /// the next connect, so a sidecar that died mid-session left every connection through its node
    /// dead while the snapshot still said the plan was applied; the `try_wait` half of this loop is
    /// the fix for that.
    ///
    /// The liveness half is iteration 52's fix for the second, quieter failure: a sidecar whose
    /// **process is alive and whose tunnel is not**. It is what a suspended machine leaves behind
    /// (the userspace `WireGuard` session does not survive a suspend, and `keepAlive` cannot re-
    /// handshake a session the OS froze) and what an aged session leaves behind after a day. Nothing
    /// in the product noticed it, because `try_wait` cannot see it — the reported symptom was "the
    /// connection through an Xray-backed primary hangs after sleep, and switching node and back fixes
    /// it", and switching node is exactly the restart this loop performs.
    ///
    /// The two questions are asked of different things and stay separate: `exited` asks the operating
    /// system, the probe asks the tunnel. A probe is expensive (one HTTPS request), so it runs on its
    /// own schedule — [`SIDECAR_PROBE_INTERVAL`], not every tick — and it needs
    /// [`SIDECAR_PROBE_STRIKES`] consecutive failures before it acts, so one unlucky request cannot
    /// tear down a working tunnel.
    fn spawn_sidecar_supervisor(&self) {
        let this = self.clone();
        tokio::spawn(async move {
            let mut interval = tokio::time::interval(SIDECAR_SUPERVISOR_TICK);
            let mut last_heal: HashMap<String, Instant> = HashMap::new();
            let mut last_probe: HashMap<String, Instant> = HashMap::new();
            let mut strikes: HashMap<String, u32> = HashMap::new();
            let mut last_tick_ms = now_ms();
            loop {
                interval.tick().await;
                let tick_ms = now_ms();
                let tick_ms_i64 =
                    i64::try_from(SIDECAR_SUPERVISOR_TICK.as_millis()).unwrap_or(i64::MAX);
                if was_suspended(tick_ms.saturating_sub(last_tick_ms), tick_ms_i64) {
                    // The machine was away. Every schedule kept here is measured in monotonic time,
                    // which did not advance while it slept, so all three of them are stale in the same
                    // direction: they say "recently" about a moment hours ago. Forgetting them makes
                    // the first probe after a wake **immediate** instead of up to
                    // `SIDECAR_PROBE_INTERVAL` away, and makes the strikes count start again — a
                    // sidecar that healed on its own while the machine was asleep must not be
                    // condemned by a count it earned before it.
                    last_probe.clear();
                    strikes.clear();
                    last_heal.clear();
                    tracing::info!(
                        target: neko_domain::CHAIN_LOG_TARGET,
                        event = neko_domain::CHAIN_LOG_SIDECAR_RESTARTED,
                        away_ms = tick_ms.saturating_sub(last_tick_ms),
                        "the machine was suspended; the WARP sidecars are probed again now"
                    );
                }
                last_tick_ms = tick_ms;
                this.supervise_sidecars(&mut last_heal, &mut last_probe, &mut strikes)
                    .await;
            }
        });
    }

    /// One supervision pass: find the applied sidecars that have exited or gone silent, and re-apply
    /// once.
    async fn supervise_sidecars(
        &self,
        last_heal: &mut HashMap<String, Instant>,
        last_probe: &mut HashMap<String, Instant>,
        strikes: &mut HashMap<String, u32>,
    ) {
        let applied_keys: Vec<String> = self
            .inner
            .runtime
            .snapshot()
            .applied
            .connections
            .iter()
            .map(|conn| conn.server_id.to_string())
            .collect();
        if applied_keys.is_empty() {
            return;
        }
        // A busy actor (`RuntimeBusy`) is not a dead sidecar: the question is asked again next tick.
        let Ok(mut dead) = self.inner.warp.exited(applied_keys.clone()).await else {
            return;
        };
        // The keys the **probe** condemned, kept apart from `dead`: an exited sidecar needs no stop,
        // and stopping one would only report the same exit through a second path (`warp.rs`'s
        // `Disposition::Gone` says the same thing). A silent one does, and that is the whole
        // difference — see the stop below.
        let mut silent: Vec<String> = Vec::new();
        self.probe_live_sidecars(&applied_keys, last_probe, strikes, &mut dead, &mut silent)
            .await;
        if dead.is_empty() {
            return;
        }
        let now = Instant::now();
        let cooling = dead.iter().all(|key| {
            last_heal
                .get(key)
                .is_some_and(|at| now.duration_since(*at) < SIDECAR_HEAL_COOLDOWN)
        });
        if cooling {
            return;
        }
        for key in &dead {
            last_heal.insert(key.clone(), now);
        }
        // A silent sidecar is **stopped before the apply**, and this line is what makes the restart a
        // restart rather than a no-op: `up_spec` reuses a live process whose spec still matches
        // (`warp.rs`, `Disposition::Reuse`), so a sidecar that is alive with a dead tunnel would be
        // handed straight back to the apply — same process, same frozen session, same silence — and
        // the plan would be "re-applied" onto the tunnel that is broken. Stopping it removes the
        // record, so the apply that follows starts a fresh process and picks up its new port.
        //
        // Best-effort: a sidecar that refuses to stop is reported and the apply still runs, because a
        // process that will not die must not also stop the rest of the plan from being healed.
        if !silent.is_empty()
            && let Err(error) = self.inner.warp.stop_keys(silent.clone()).await
        {
            tracing::warn!(
                target: neko_domain::CHAIN_LOG_TARGET,
                event = neko_domain::CHAIN_LOG_SIDECAR_RESTARTED,
                message = %error.message,
                "a silent WARP sidecar did not stop before the restart"
            );
        }
        // The plan is read again after the question above: the generation must come from the
        // snapshot the apply is compared against, not from one taken before the round trip.
        let snapshot = self.inner.runtime.snapshot();
        let Some(mut desired) = snapshot.desired.clone() else {
            return;
        };
        self.inner
            .events
            .log(
                "warn",
                "a WARP sidecar exited; restarting the connections that use it",
            )
            .await;
        let profile = match self.plan_profile().await {
            Ok(profile) => profile,
            Err(error) => {
                self.inner.events.log("error", error.message).await;
                return;
            }
        };
        desired.generation = snapshot.applied.generation.saturating_add(1);
        if let Err(error) = self.apply_runtime(desired, profile).await {
            self.inner
                .events
                .log(
                    "error",
                    format!("restarting the WARP sidecar failed: {}", error.message),
                )
                .await;
        }
        // The restart is the answer to the strikes that caused it. Clearing them here rather than
        // letting the count stand means a healed sidecar is judged on its own merits, and a machine
        // that heals on the first try is not restarted again on the strength of the old count.
        for key in &dead {
            strikes.remove(key);
            last_probe.remove(key);
        }
    }

    /// Ask each live sidecar whether it is **still a tunnel**, and add the silent ones to `dead`.
    ///
    /// For a WARP sidecar the question is [`neko_runtime::warp::probe`], which is the same one
    /// `warp test` asks: an HTTPS request through the sidecar's own SOCKS port, whose answer must
    /// say `warp=on|plus`. A plain `WireGuard` link imported as `WGx` has no such answer to give, so
    /// it is asked the generic question in [`neko_runtime::upstream`] instead (`ADR-0154`). Either
    /// way the test is the only honest one — a TCP connect to the port succeeds against a sidecar
    /// whose tunnel is dead, and a request that merely succeeds proves only that something answered.
    ///
    /// The probes run **concurrently** and off the supervisor's own path, so N sidecars cost one
    /// budget rather than N, and nothing here can hold up a draw. `dead` is appended to, never
    /// rebuilt: a key already reported gone by `exited` is not probed twice. `silent` collects the
    /// keys **this** function condemned, so the caller can stop exactly those before the re-apply —
    /// the two lists answer different questions and the heal needs both.
    async fn probe_live_sidecars(
        &self,
        applied_keys: &[String],
        last_probe: &mut HashMap<String, Instant>,
        strikes: &mut HashMap<String, u32>,
        dead: &mut Vec<String>,
        silent: &mut Vec<String>,
    ) {
        let now = Instant::now();
        let due: Vec<String> = applied_keys
            .iter()
            .filter(|key| {
                !dead.contains(*key)
                    && last_probe
                        .get(*key)
                        .is_none_or(|at| now.duration_since(*at) >= SIDECAR_PROBE_INTERVAL)
            })
            .cloned()
            .collect();
        if due.is_empty() {
            return;
        }
        // A busy actor answers an error here; the probe is simply not due again until the next
        // interval, and the sidecars keep running. That is the same "not known yet" reading
        // `exited` takes.
        let Ok(live) = self.inner.warp.live_ports(due.clone()).await else {
            return;
        };
        for key in &due {
            last_probe.insert(key.clone(), now);
        }
        let at_ms = now_ms();
        let reports = futures_util::future::join_all(live.into_iter().map(|sidecar| async move {
            let crate::warp::LiveSidecar {
                key,
                port,
                requires_warp_probe,
                observe_colo,
                ..
            } = sidecar;
            let socks = std::net::SocketAddr::from((std::net::Ipv4Addr::LOCALHOST, port));
            let (carrying, verdict, colo) = if requires_warp_probe {
                let report = neko_runtime::warp::probe::probe(&key, socks, at_ms).await;
                (
                    report.is_success(),
                    report.verdict.as_str().to_owned(),
                    observed_colo(&report),
                )
            } else {
                // The generic liveness question (`ADR-0154`), with the edge trace beside it for a
                // registration whose port list was pinned to one (`ADR-0224`). A `warp=off` answer
                // to the trace is not a dead tunnel here; only its `colo` is read.
                let (liveness, trace) = tokio::join!(neko_runtime::upstream::probe(socks), async {
                    if observe_colo {
                        Some(neko_runtime::warp::probe::probe(&key, socks, at_ms).await)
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
            (key, carrying, verdict, colo)
        }))
        .await;
        let mut observed: Vec<(String, String)> = Vec::new();
        for (key, carrying, verdict, colo) in reports {
            if let Some(colo) = colo {
                observed.push((key.clone(), colo));
            }
            if carrying {
                strikes.remove(&key);
                continue;
            }
            let count = strikes.entry(key.clone()).or_insert(0);
            *count = count.saturating_add(1);
            if *count < SIDECAR_PROBE_STRIKES {
                continue;
            }
            // §9's own event, reused rather than a new one: the sidecar is being restarted for a
            // reason, and the reason is the one the chain diagnostics already record.
            tracing::warn!(
                target: neko_domain::CHAIN_LOG_TARGET,
                event = neko_domain::CHAIN_LOG_SIDECAR_RESTARTED,
                node = %key,
                reason = "the tunnel stopped carrying traffic",
                verdict = %verdict,
                strikes = *count,
                "a sidecar is alive but no longer a tunnel; restarting it"
            );
            self.inner
                .events
                .log(
                    "warn",
                    format!(
                        "the tunnel behind {} stopped carrying traffic ({}); reconnecting it",
                        key, verdict
                    ),
                )
                .await;
            dead.push(key.clone());
            silent.push(key);
        }
        // The probes just read `colo` from each trace. Record those codes on the actor **before**
        // publishing: `sync_live_sidecars` reads the live records, so without this write it would
        // re-publish the admission code and every pass would revert the row (`ADR-0224`). Then
        // publish the complete set rather than storing it per key (`ADR-0219`). `set_live` is a
        // comparison, so an edge that keeps answering the same code wakes nobody. The set is re-read
        // from the actor instead of assembled from the reports because a sidecar that was not due
        // still owns a valid entry. The keys come from the **current** plan rather than the pass's
        // applied list: a connect that landed while the probes ran must not have its fresh entry
        // replaced by an older set.
        if !observed.is_empty()
            && let Err(error) = self.inner.warp.set_colos(observed).await
        {
            self.inner
                .events
                .log(
                    "debug",
                    format!(
                        "the observed live colo could not be recorded: {}",
                        error.message
                    ),
                )
                .await;
        }
        let plan_keys = self.plan_sidecar_keys();
        self.sync_live_sidecars(&plan_keys).await;
    }

    fn spawn_connection_observer(&self) {
        let this = self.clone();
        tokio::spawn(async move {
            // The reference implementation emits one semantic `conn:` event per Clash
            // connection identity. Primary/TUN use the reference 2s cadence here; AUX process
            // attribution piggybacks the existing 250ms accounting snapshot below so we do not
            // decode the same potentially large /connections payload twice. The Connections
            // modal remains the 1s on-demand live-flow surface.
            let mut interval = tokio::time::interval(std::time::Duration::from_secs(2));
            let mut generation = u64::MAX;
            let mut seen: HashMap<RuntimeSlot, HashSet<String>> = HashMap::new();
            let mut last_error: HashMap<RuntimeSlot, Instant> = HashMap::new();
            loop {
                interval.tick().await;
                let runtime = this.inner.runtime.snapshot();
                if runtime.applied.generation != generation {
                    generation = runtime.applied.generation;
                    seen.clear();
                    last_error.clear();
                }
                let slots = [
                    (
                        RuntimeSlot::Tun,
                        this.inner.cfg.app_config.controller_port.saturating_add(1),
                    ),
                    (
                        RuntimeSlot::Primary,
                        this.inner.cfg.app_config.controller_port,
                    ),
                ];
                let mut any_ready = false;
                for (slot, port) in slots {
                    if !runtime_slot_is_ready(&runtime, slot) {
                        seen.remove(&slot);
                        continue;
                    }
                    any_ready = true;
                    let flows = match fetch_controller_flows(&this.inner.http, port, slot).await {
                        Ok(flows) => flows,
                        Err(error) => {
                            let should_log = last_error
                                .get(&slot)
                                .is_none_or(|at| at.elapsed() >= std::time::Duration::from_secs(5));
                            if should_log {
                                this.inner
                                    .events
                                    .log(
                                        "debug",
                                        format!(
                                            "connection attribution unavailable for {slot:?}: {}",
                                            error.message
                                        ),
                                    )
                                    .await;
                                last_error.insert(slot, Instant::now());
                            }
                            continue;
                        }
                    };
                    last_error.remove(&slot);
                    let mut new_lines = Vec::new();
                    {
                        let slot_seen = seen.entry(slot).or_default();
                        let mut current = HashSet::with_capacity(flows.len());
                        for flow in flows {
                            let id = if flow.id.trim().is_empty() {
                                stable_flow_id(&flow)
                            } else {
                                flow.id.clone()
                            };
                            if id.is_empty() {
                                continue;
                            }
                            current.insert(id.clone());
                            if slot_seen.insert(id)
                                && let Some(line) = connection_log_line(&flow)
                            {
                                new_lines.push(line);
                            }
                        }
                        if slot_seen.len() > 2048 {
                            slot_seen.retain(|id| current.contains(id));
                        }
                    }
                    for line in new_lines {
                        this.inner.events.log("event", line).await;
                    }
                }
                if !any_ready {
                    seen.clear();
                }
            }
        });
    }

    /// Read every live traffic source and publish the graph's four scopes.
    ///
    /// # The scopes are views, not a partition
    ///
    /// A byte can be named by more than one scope. In chain mode every AUX payload is carried by the
    /// Primary (`CD-03`), so `Primary` and `Aux` overlap on purpose; `All` is the union, and it is
    /// the only scope that promises each byte once. A zapret exit is a SOCKS channel a client dials
    /// directly, so its bytes are never inside the Primary or the AUX controller — they are the
    /// third source, read from the exit's own `sing-box` Clash API (`ADR-0208`).
    ///
    /// # Why the poll cadences differ
    ///
    /// The three controllers are cheap loopback JSON and are polled at 250 ms so short-lived flows
    /// stay visible to the semantic `conn:` lines. The exit **list** costs a carrier detection and a
    /// `docker ps`, so it is refreshed every five seconds; a newly started exit appears in the graph
    /// within that window. A controller that does not answer is retried after thirty seconds rather
    /// than on every tick — an exit from a build without the API answers `ECONNREFUSED` forever, and
    /// retrying four times a second would be a busy loop whose log nobody reads.
    ///
    /// # What is not a source
    ///
    /// TUN is chained through Primary or AUX, so it is not added a second time. Probe exits are a
    /// measurement's instrument, not a channel, and are filtered out at the list.
    fn spawn_traffic_collector(&self) {
        let this = self.clone();
        tokio::spawn(async move {
            let mut previous_primary: Option<(u64, u64)> = None;
            let mut graph_sampler = TrafficGraphSampler::new();
            let mut pending: HashMap<ServerId, (u64, u64)> = HashMap::new();
            let mut aux_previous: HashMap<String, (ServerId, u64, u64)> = HashMap::new();
            let mut aux_seen: HashSet<String> = HashSet::new();
            let mut last_aux_error: Option<Instant> = None;
            let mut generation = 0u64;
            let mut last_flush = Instant::now();
            let mut exit_controllers: Vec<crate::zapret::ExitController> = Vec::new();
            let mut last_exit_refresh: Option<Instant> = None;
            let mut exit_retry: HashMap<String, Instant> = HashMap::new();
            let mut exit_seen: HashMap<String, HashSet<String>> = HashMap::new();
            let mut interval = tokio::time::interval(std::time::Duration::from_millis(250));

            loop {
                interval.tick().await;
                let now = Instant::now();
                let runtime = this.inner.runtime.snapshot();
                if runtime.applied.generation != generation {
                    if !pending.is_empty() {
                        flush_traffic_accounting(&this, &mut pending).await;
                    }
                    generation = runtime.applied.generation;
                    previous_primary = None;
                    graph_sampler.reset();
                    aux_previous.clear();
                    aux_seen.clear();
                    last_aux_error = None;
                }

                let primary_running = runtime.applied.slots.primary == RuntimeStatus::Running;
                let primary = if primary_running {
                    fetch_controller_totals(
                        &this.inner.http,
                        this.inner.cfg.app_config.controller_port,
                    )
                    .await
                    .ok()
                } else {
                    None
                };
                if let Some((primary_up, primary_down)) = primary {
                    if let Some((previous_up, previous_down)) =
                        previous_primary.replace((primary_up, primary_down))
                    {
                        if let Some(connection) = runtime
                            .applied
                            .connections
                            .iter()
                            .find(|connection| connection.primary)
                        {
                            add_pending_traffic(
                                &mut pending,
                                connection.server_id,
                                primary_up.saturating_sub(previous_up),
                                primary_down.saturating_sub(previous_down),
                            );
                        }
                    }
                } else {
                    previous_primary = None;
                }

                let aux_running = runtime.applied.slots.aux == RuntimeStatus::Running;
                let aux_process_ready = runtime_slot_is_ready(&runtime, RuntimeSlot::Aux);
                if !aux_process_ready {
                    aux_seen.clear();
                }
                let aux_snapshot = if aux_running {
                    match fetch_controller_snapshot(
                        &this.inner.http,
                        this.inner.cfg.app_config.controller_port.saturating_add(2),
                    )
                    .await
                    {
                        Ok(snapshot) => {
                            last_aux_error = None;
                            Some(snapshot)
                        }
                        Err(error) => {
                            let should_log = last_aux_error
                                .is_none_or(|at| at.elapsed() >= std::time::Duration::from_secs(5));
                            if should_log {
                                this.inner
                                    .events
                                    .log(
                                        "debug",
                                        format!(
                                            "AUX traffic/process attribution unavailable: {}",
                                            error.message
                                        ),
                                    )
                                    .await;
                                last_aux_error = Some(Instant::now());
                            }
                            None
                        }
                    }
                } else {
                    last_aux_error = None;
                    None
                };
                let aux_totals = aux_snapshot
                    .as_ref()
                    .map(|snapshot| (snapshot.upload_total, snapshot.download_total));

                if aux_running {
                    let aux_connections = runtime
                        .applied
                        .connections
                        .iter()
                        .filter(|connection| !connection.primary)
                        .map(|connection| connection.server_id)
                        .collect::<Vec<_>>();
                    if let Some(snapshot) = aux_snapshot {
                        let mut observed = HashMap::new();
                        let mut current = HashSet::with_capacity(snapshot.connections.len());
                        let mut new_lines = Vec::new();
                        for sample in snapshot.connections {
                            let connection_id = sample.flow.id.clone();
                            if !connection_id.is_empty() {
                                current.insert(connection_id.clone());
                                if aux_process_ready
                                    && aux_seen.insert(connection_id.clone())
                                    && let Some(line) = connection_log_line(&sample.flow)
                                {
                                    new_lines.push(line);
                                }
                            }
                            let Some(aux_index) = sample.aux_index else {
                                continue;
                            };
                            let Some(server_id) =
                                aux_connections.get(aux_index.saturating_sub(1)).copied()
                            else {
                                continue;
                            };
                            if let Some((previous_server, previous_up, previous_down)) =
                                aux_previous.get(&connection_id).copied()
                                && previous_server == server_id
                            {
                                add_pending_traffic(
                                    &mut pending,
                                    server_id,
                                    sample.flow.upload.saturating_sub(previous_up),
                                    sample.flow.download.saturating_sub(previous_down),
                                );
                            }
                            observed.insert(
                                connection_id,
                                (server_id, sample.flow.upload, sample.flow.download),
                            );
                        }
                        if aux_seen.len() > 2048 {
                            aux_seen.retain(|id| current.contains(id));
                        }
                        aux_previous = observed;
                        for line in new_lines {
                            this.inner.events.log("event", line).await;
                        }
                    }
                } else {
                    aux_previous.clear();
                    aux_seen.clear();
                }

                // The exit list moves at the speed of an exit appearing or going away. The
                // controllers below are polled every tick.
                if last_exit_refresh
                    .is_none_or(|at| now.duration_since(at) >= ZAPRET_EXIT_LIST_INTERVAL)
                {
                    exit_controllers = match this.zapret_service() {
                        Ok(service) => service.running_exit_controllers().await,
                        Err(_) => Vec::new(),
                    };
                    last_exit_refresh = Some(now);
                    let live: HashSet<&str> = exit_controllers
                        .iter()
                        .map(|controller| controller.name.as_str())
                        .collect();
                    exit_retry.retain(|name, _| live.contains(name.as_str()));
                    exit_seen.retain(|name, _| live.contains(name.as_str()));
                }

                let mut exit_totals: HashMap<String, (u64, u64)> = HashMap::new();
                let mut exit_lines: Vec<String> = Vec::new();
                for controller in &exit_controllers {
                    if exit_retry
                        .get(&controller.name)
                        .is_some_and(|until| *until > now)
                    {
                        continue;
                    }
                    match fetch_controller_snapshot(&this.inner.http, controller.controller_port)
                        .await
                    {
                        Ok(snapshot) => {
                            exit_retry.remove(&controller.name);
                            exit_totals.insert(
                                controller.name.clone(),
                                (snapshot.upload_total, snapshot.download_total),
                            );
                            let seen = exit_seen.entry(controller.name.clone()).or_default();
                            let mut current = HashSet::with_capacity(snapshot.connections.len());
                            for sample in snapshot.connections {
                                let connection_id = sample.flow.id.clone();
                                if connection_id.is_empty() {
                                    continue;
                                }
                                current.insert(connection_id.clone());
                                if seen.insert(connection_id.clone())
                                    && let Some(line) = zapret_connection_log_line(&sample.flow)
                                {
                                    exit_lines
                                        .push(format!("[ZAPRET {}] {line}", controller.host_port));
                                }
                            }
                            if seen.len() > 2048 {
                                seen.retain(|id| current.contains(id));
                            }
                        }
                        Err(_) => {
                            // One failed poll is not an error the user can act on: the exit is still
                            // running, its channel still works, and only the accounting is missing.
                            exit_retry.insert(controller.name.clone(), now + ZAPRET_EXIT_RETRY);
                        }
                    }
                }

                let any_live = primary_running || aux_running || !exit_controllers.is_empty();
                if !any_live {
                    graph_sampler.reset();
                } else if let Some(rates) =
                    graph_sampler.observe(primary, aux_totals, &exit_totals, now)
                {
                    let at_ms = now_ms();
                    let (all_up, all_down) =
                        all_scope_rates(rates, runtime.applied.chain.is_some());
                    for (scope, up_bps, down_bps) in [
                        (TrafficScope::Primary, rates.primary_up, rates.primary_down),
                        (TrafficScope::Aux, rates.aux_up, rates.aux_down),
                        (TrafficScope::Zapret, rates.zapret_up, rates.zapret_down),
                        (TrafficScope::All, all_up, all_down),
                    ] {
                        this.inner
                            .events
                            .emit(Event::TrafficSample {
                                scope,
                                sample: TrafficPoint {
                                    at_ms,
                                    up_bps,
                                    down_bps,
                                },
                            })
                            .await;
                    }
                }

                for line in exit_lines {
                    this.inner.events.log("event", line).await;
                }

                if last_flush.elapsed() >= std::time::Duration::from_secs(30) {
                    flush_traffic_accounting(&this, &mut pending).await;
                    last_flush = now;
                }
            }
        });
    }
}

/// Whether a spec is a Cloudflare WARP tunnel.
///
/// The `colo` and the `svc` badge are facts about a WARP endpoint, and `warp_port` is not the gate:
/// `ensure_sidecar_for` answers for an ordinary `lx` node and an `AmneziaWG` tunnel too (`ADR-0209`,
/// `ADR-0212`). A trace through an ordinary proxy would report the proxy provider's edge and put a
/// meaningless code on the row, and the service suite would spend nine probes on a node whose table
/// has no `svc` column by construction (`ADR-0215`, `ADR-0218`).
///
/// A `Wg` spec is **not** automatically WARP: Proton's free tier and an imported server `.conf`
/// share the same Xray sidecar, and asking Cloudflare's trace endpoint about them is a request about
/// a service they do not use. The peer key decides it (`WarpSecrets::is_cloudflare`).
fn is_warp_spec(spec: &neko_domain::ServerSpec) -> bool {
    crate::warp::secrets_from_spec(spec).is_some_and(|secrets| secrets.is_cloudflare())
}

/// Pin one candidate: the device's account with exactly this address and port.
///
/// A one-entry `endpoint_ports` is the documented "dial exactly this" form of
/// [`neko_runtime::warp::attempts_for`], so the start loop cannot replace the measured endpoint with
/// a random draw (`ADR-0217`).
pub(crate) fn pin_candidate(
    secrets: &WarpSecrets,
    candidate: &neko_runtime::warp::scan::WarpCandidate,
) -> WarpSecrets {
    match secrets {
        WarpSecrets::WireGuard(material) => {
            let mut material = material.clone();
            material.endpoint.clone_from(&candidate.address);
            material.account.endpoint_ports = vec![candidate.port];
            WarpSecrets::WireGuard(material)
        }
        WarpSecrets::Masque(account) => WarpSecrets::Masque(account.clone()),
    }
}

/// The pause between two scan starts. Small enough not to dominate a batch, large enough that the
/// handshakes are not one burst (`ADR-0217`).
pub(crate) async fn jitter() {
    tokio::time::sleep(std::time::Duration::from_millis(150)).await;
}

/// The terms gate for registering a WARP device (handbook §11.4).
///
/// A free function rather than an inline `if` so the rule has one name and one test: it is the only
/// thing standing between a mis-keyed `Ctrl+Enter` and a device registered under the user's name, and
/// a rule that exists only as a branch inside a method is a rule nothing can assert.
///
/// The refusal is [`ErrorCode::WarpTosRequired`], the same code `warp setup` raises, so a client that
/// handles one handles both. Its `detail` names where the flag comes from, because the two callers
/// ask for it in different places: the CLI's `--accept-tos` and the add modal's checkbox.
///
pub(crate) fn require_warp_tos(accept_tos: bool) -> Result<(), PublicError> {
    if accept_tos {
        return Ok(());
    }
    Err(
        PublicError::new(
            ErrorCode::WarpTosRequired,
            "Cloudflare's terms have not been accepted",
        )
        .detail("registering a device accepts them; `--accept-tos` on the CLI, the checkbox in the add modal"),
    )
}

#[derive(Debug)]
struct AuxConnectionSample {
    flow: RuntimeFlowSummary,
    aux_index: Option<usize>,
}

#[derive(Debug)]
struct ControllerSnapshot {
    upload_total: u64,
    download_total: u64,
    connections: Vec<AuxConnectionSample>,
}

const TRAFFIC_GRAPH_SAMPLE_INTERVAL: Duration = Duration::from_secs(1);
/// How stale a source may be and still contribute to a bar.
///
/// The AUX and exit controllers are polled four times a second, but a failed poll is not a zero: the
/// last reading stays usable for a moment so a single miss does not punch a hole in the graph. Once
/// it is older than this, the source is dropped and its next reading seeds a fresh interval instead
/// of dumping everything accumulated during the gap into one point.
const TRAFFIC_GRAPH_SOURCE_FRESHNESS: Duration = Duration::from_millis(1_500);
/// How often the **exit list** is refreshed.
///
/// The controllers themselves are cheap loopback JSON and are polled every 250 ms; the list costs a
/// carrier detection and a `docker ps`, so it moves at the speed of "an exit appeared or went away",
/// which a user notices in seconds, not in quarter-seconds.
const ZAPRET_EXIT_LIST_INTERVAL: Duration = Duration::from_secs(5);
/// How long an exit whose controller does not answer is skipped before it is tried again.
///
/// An exit started by a build before the API existed, or one whose published mapping was lost,
/// answers `ECONNREFUSED` forever. Retrying it four times a second would be a busy loop with a
/// message nobody reads; thirty seconds is soon enough for a recovered carrier and slow enough to be
/// invisible.
const ZAPRET_EXIT_RETRY: Duration = Duration::from_secs(30);

#[derive(Debug, Clone, Copy)]
struct TrafficCounterSnapshot {
    up: u64,
    down: u64,
    at: Instant,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct TrafficGraphRates {
    primary_up: u64,
    primary_down: u64,
    aux_up: u64,
    aux_down: u64,
    zapret_up: u64,
    zapret_down: u64,
}

/// Converts fast cumulative controller polls into the one-second rate samples consumed by the
/// graph. Every source has an independent baseline, so one failed controller cannot turn a
/// reconnect into an artificial aggregate spike, and a counter that went backwards (an exit
/// restarted) costs one empty interval rather than a negative or absurd rate.
#[derive(Debug, Default)]
struct TrafficGraphSampler {
    primary_base: Option<TrafficCounterSnapshot>,
    primary_latest: Option<TrafficCounterSnapshot>,
    aux_base: Option<TrafficCounterSnapshot>,
    aux_latest: Option<TrafficCounterSnapshot>,
    exit_base: HashMap<String, TrafficCounterSnapshot>,
    exit_latest: HashMap<String, TrafficCounterSnapshot>,
    last_emit: Option<Instant>,
}

impl TrafficGraphSampler {
    fn new() -> Self {
        Self::default()
    }

    fn reset(&mut self) {
        *self = Self::default();
    }

    /// Feed one poll. Returns rates only on the one-second boundary.
    ///
    /// `primary` and `aux` are `None` when their process is not running or the controller did not
    /// answer; a source that disappears loses its baseline, so its return seeds a fresh interval
    /// instead of counting the bytes of the gap.
    fn observe(
        &mut self,
        primary: Option<(u64, u64)>,
        aux: Option<(u64, u64)>,
        exits: &HashMap<String, (u64, u64)>,
        now: Instant,
    ) -> Option<TrafficGraphRates> {
        if let Some((up, down)) = primary {
            self.primary_latest = Some(TrafficCounterSnapshot { up, down, at: now });
        } else {
            self.primary_base = None;
            self.primary_latest = None;
        }
        if let Some((up, down)) = aux {
            // A source that was gone for longer than the freshness window has no continuous
            // interval to report: drop its baseline so the first bar after the return is a seeded
            // zero rather than an average stretched over the gap.
            if self.aux_latest.is_some_and(|latest| {
                now.checked_duration_since(latest.at)
                    .unwrap_or(Duration::ZERO)
                    >= TRAFFIC_GRAPH_SOURCE_FRESHNESS
            }) {
                self.aux_base = None;
            }
            self.aux_latest = Some(TrafficCounterSnapshot { up, down, at: now });
        }
        for (name, (up, down)) in exits {
            if self.exit_latest.get(name).is_some_and(|latest| {
                now.checked_duration_since(latest.at)
                    .unwrap_or(Duration::ZERO)
                    >= TRAFFIC_GRAPH_SOURCE_FRESHNESS
            }) {
                self.exit_base.remove(name);
            }
            self.exit_latest.insert(
                name.clone(),
                TrafficCounterSnapshot {
                    up: *up,
                    down: *down,
                    at: now,
                },
            );
        }
        self.exit_latest.retain(|name, _| exits.contains_key(name));

        let Some(last_emit) = self.last_emit else {
            // The first poll has nothing to subtract from. Seed every baseline and stay silent for
            // one interval, so the first visible bar is a real rate rather than the process's
            // lifetime total.
            self.last_emit = Some(now);
            self.primary_base = self.primary_latest;
            self.aux_base = self.aux_latest;
            self.exit_base = self.exit_latest.clone();
            return None;
        };
        if now.checked_duration_since(last_emit)? < TRAFFIC_GRAPH_SAMPLE_INTERVAL {
            return None;
        }

        let (primary_up, primary_down) = match (self.primary_base, self.primary_latest) {
            (Some(base), Some(latest)) => counter_rate(base, latest).unwrap_or((0, 0)),
            _ => (0, 0),
        };
        self.primary_base = self.primary_latest;

        let (aux_up, aux_down) = fresh_rates(self.aux_base, self.aux_latest, now);
        self.aux_base = self.aux_latest.filter(|latest| is_fresh(*latest, now));

        let mut zapret_up: u64 = 0;
        let mut zapret_down: u64 = 0;
        let mut next_exit_base = HashMap::with_capacity(self.exit_latest.len());
        for (name, latest) in &self.exit_latest {
            if !is_fresh(*latest, now) {
                continue;
            }
            if let Some(base) = self.exit_base.get(name) {
                let (up, down) = counter_rate(*base, *latest).unwrap_or((0, 0));
                zapret_up = zapret_up.saturating_add(up);
                zapret_down = zapret_down.saturating_add(down);
            }
            next_exit_base.insert(name.clone(), *latest);
        }
        self.exit_base = next_exit_base;
        self.last_emit = Some(now);

        Some(TrafficGraphRates {
            primary_up,
            primary_down,
            aux_up,
            aux_down,
            zapret_up,
            zapret_down,
        })
    }
}

/// The rate between a stored baseline and the latest reading, or zero when either is missing or the
/// reading is too old to be a rate for the current interval.
fn fresh_rates(
    base: Option<TrafficCounterSnapshot>,
    latest: Option<TrafficCounterSnapshot>,
    now: Instant,
) -> (u64, u64) {
    match (base, latest) {
        (Some(base), Some(latest)) if is_fresh(latest, now) => {
            counter_rate(base, latest).unwrap_or((0, 0))
        }
        _ => (0, 0),
    }
}

/// The union of the three sources, with the chain's overlap removed.
///
/// `Primary` and `Aux` are views and may name the same bytes: in chain mode every AUX connection is
/// dialled through the Primary's `chain-in` (`CD-03`), so its payload is counted by both controllers.
/// They are allowed to overlap — that is what each scope means — but `All` is the union, so the AUX
/// part is added only when it is not already inside `Primary`. A zapret exit is dialled directly and
/// is never inside either controller, so it is always added.
fn all_scope_rates(rates: TrafficGraphRates, chain_applied: bool) -> (u64, u64) {
    let (aux_up, aux_down) = if chain_applied {
        (0, 0)
    } else {
        (rates.aux_up, rates.aux_down)
    };
    (
        rates
            .primary_up
            .saturating_add(aux_up)
            .saturating_add(rates.zapret_up),
        rates
            .primary_down
            .saturating_add(aux_down)
            .saturating_add(rates.zapret_down),
    )
}

fn is_fresh(snapshot: TrafficCounterSnapshot, now: Instant) -> bool {
    now.checked_duration_since(snapshot.at)
        .unwrap_or(Duration::ZERO)
        <= TRAFFIC_GRAPH_SOURCE_FRESHNESS
}

fn counter_rate(
    base: TrafficCounterSnapshot,
    current: TrafficCounterSnapshot,
) -> Option<(u64, u64)> {
    if current.up < base.up || current.down < base.down {
        return None;
    }
    let elapsed = current.at.checked_duration_since(base.at)?;
    if elapsed.is_zero() {
        return None;
    }
    Some((
        bytes_per_second(current.up - base.up, elapsed),
        bytes_per_second(current.down - base.down, elapsed),
    ))
}

fn bytes_per_second(bytes: u64, elapsed: Duration) -> u64 {
    let nanos = elapsed.as_nanos().max(1);
    let value = u128::from(bytes).saturating_mul(1_000_000_000) / nanos;
    u64::try_from(value).unwrap_or(u64::MAX)
}

fn add_pending_traffic(
    pending: &mut HashMap<ServerId, (u64, u64)>,
    server_id: ServerId,
    up: u64,
    down: u64,
) {
    if up == 0 && down == 0 {
        return;
    }
    let entry = pending.entry(server_id).or_insert((0, 0));
    entry.0 = entry.0.saturating_add(up);
    entry.1 = entry.1.saturating_add(down);
}

async fn flush_traffic_accounting(app: &AppService, pending: &mut HashMap<ServerId, (u64, u64)>) {
    if pending.is_empty() {
        return;
    }
    let batch = std::mem::take(pending);
    let mut any_group_changed = false;
    for (server_id, (up_delta, down_delta)) in batch {
        match app
            .inner
            .db
            .add_traffic(server_id, up_delta, down_delta)
            .await
        {
            Ok((up_total, down_total, update_rev)) => {
                let patch = ServerPatch {
                    traffic_up_total: Some(up_total),
                    traffic_down_total: Some(down_total),
                    ..ServerPatch::default()
                };
                app.inner
                    .catalog
                    .patch(server_id, update_rev, patch.clone())
                    .await;
                app.inner
                    .events
                    .emit(Event::ServerPatched {
                        id: server_id,
                        update_rev,
                        patch,
                    })
                    .await;
                any_group_changed = true;
            }
            Err(error) => {
                app.inner
                    .events
                    .log(
                        "warn",
                        format!(
                            "traffic accounting flush failed for {server_id}: {}",
                            error.message
                        ),
                    )
                    .await;
                add_pending_traffic(pending, server_id, up_delta, down_delta);
            }
        }
    }
    if any_group_changed {
        app.inner
            .events
            .emit(Event::GroupsChanged {
                revision: revision_ms(),
            })
            .await;
    }
}

async fn fetch_controller_snapshot(
    client: &reqwest::Client,
    port: u16,
) -> Result<ControllerSnapshot, PublicError> {
    let url = format!("http://127.0.0.1:{port}/connections");
    let response = client
        .get(url)
        .timeout(std::time::Duration::from_millis(800))
        .send()
        .await
        .map_err(|error| {
            PublicError::new(
                ErrorCode::ExternalProcessFailed,
                "sing-box connection accounting query failed",
            )
            .detail(error.to_string())
        })?;
    if !response.status().is_success() {
        return Err(PublicError::new(
            ErrorCode::ExternalProcessFailed,
            "sing-box controller returned an accounting error",
        ));
    }
    let payload: serde_json::Value = response.json().await.map_err(|error| {
        PublicError::new(
            ErrorCode::ExternalProcessFailed,
            "invalid sing-box accounting response",
        )
        .detail(error.to_string())
    })?;
    let upload_total = payload
        .get("uploadTotal")
        .and_then(serde_json::Value::as_u64)
        .unwrap_or(0);
    let download_total = payload
        .get("downloadTotal")
        .and_then(serde_json::Value::as_u64)
        .unwrap_or(0);
    let Some(items) = payload
        .get("connections")
        .and_then(serde_json::Value::as_array)
    else {
        return Ok(ControllerSnapshot {
            upload_total,
            download_total,
            connections: Vec::new(),
        });
    };

    let mut connections = Vec::with_capacity(items.len().min(4096));
    for connection in items.iter().take(4096) {
        let flow = parse_runtime_flow(connection, RuntimeSlot::Aux);
        let aux_index = flow
            .inbound
            .as_deref()
            .and_then(parse_aux_runtime_index)
            .or_else(|| {
                flow.chains
                    .iter()
                    .find_map(|tag| parse_aux_runtime_index(tag))
            });
        connections.push(AuxConnectionSample { flow, aux_index });
    }
    Ok(ControllerSnapshot {
        upload_total,
        download_total,
        connections,
    })
}

fn parse_aux_runtime_index(value: &str) -> Option<usize> {
    let value = value.trim();
    for prefix in ["socks/aux-socks-in-", "aux-socks-in-", "aux-proxy-"] {
        if let Some(rest) = value.strip_prefix(prefix)
            && let Ok(index) = rest.parse::<usize>()
            && index > 0
        {
            return Some(index);
        }
    }
    None
}

async fn fetch_controller_flows(
    client: &reqwest::Client,
    port: u16,
    slot: RuntimeSlot,
) -> Result<Vec<RuntimeFlowSummary>, PublicError> {
    let url = format!("http://127.0.0.1:{port}/connections");
    let response = client
        .get(url)
        .timeout(std::time::Duration::from_millis(1_200))
        .send()
        .await
        .map_err(|error| {
            PublicError::new(
                ErrorCode::ExternalProcessFailed,
                "sing-box controller flow query failed",
            )
            .detail(error.to_string())
        })?;
    if !response.status().is_success() {
        return Err(PublicError::new(
            ErrorCode::ExternalProcessFailed,
            "sing-box controller returned an error while reading flows",
        ));
    }
    let payload: serde_json::Value = response.json().await.map_err(|error| {
        PublicError::new(
            ErrorCode::ExternalProcessFailed,
            "invalid sing-box controller flow response",
        )
        .detail(error.to_string())
    })?;
    let Some(items) = payload
        .get("connections")
        .and_then(serde_json::Value::as_array)
    else {
        return Ok(Vec::new());
    };
    let mut out = Vec::with_capacity(items.len().min(512));
    for connection in items.iter().take(512) {
        out.push(parse_runtime_flow(connection, slot));
    }
    Ok(out)
}

fn parse_runtime_flow(connection: &serde_json::Value, slot: RuntimeSlot) -> RuntimeFlowSummary {
    let metadata = connection
        .get("metadata")
        .unwrap_or(&serde_json::Value::Null);
    let source_ip = json_string(metadata, "sourceIP");
    let source_port = json_string(metadata, "sourcePort");
    let destination_ip = json_string(metadata, "destinationIP");
    let destination_port = json_string(metadata, "destinationPort");
    let source = join_host_port(source_ip.as_deref(), source_port.as_deref());
    let destination = join_host_port(destination_ip.as_deref(), destination_port.as_deref());
    let host = json_string(metadata, "host").filter(|value| !value.is_empty());
    let process = json_string(metadata, "process")
        .filter(|value| !value.trim().is_empty())
        .or_else(|| {
            json_string(metadata, "processPath").and_then(|value| process_path_basename(&value))
        });
    let inbound = json_string(metadata, "type").and_then(|value| inbound_tag(&value));
    let rule = json_string(connection, "rule")
        .filter(|value| !value.trim().is_empty())
        .map(|value| {
            json_string(connection, "rulePayload")
                .filter(|payload| !payload.trim().is_empty())
                .map_or(value.clone(), |payload| format!("{value}:{payload}"))
        });
    let chains = connection
        .get("chains")
        .and_then(serde_json::Value::as_array)
        .map_or_else(Vec::new, |values| {
            values
                .iter()
                .filter_map(|value| value.as_str().map(str::to_owned))
                .take(16)
                .collect()
        });
    let mut flow = RuntimeFlowSummary {
        id: json_string(connection, "id").unwrap_or_default(),
        slot,
        network: json_string(metadata, "network"),
        source,
        destination,
        host,
        process,
        inbound,
        rule,
        upload: connection
            .get("upload")
            .and_then(serde_json::Value::as_u64)
            .unwrap_or(0),
        download: connection
            .get("download")
            .and_then(serde_json::Value::as_u64)
            .unwrap_or(0),
        chains,
    };
    if flow.id.trim().is_empty() {
        flow.id = stable_flow_id(&flow);
    }
    flow
}

fn process_path_basename(value: &str) -> Option<String> {
    let normalized = value.trim().replace('\\', "/");
    normalized
        .rsplit('/')
        .next()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_owned)
}

/// Warnings for the source-decode stage of a file import. Kept out of the import entrypoint so the
/// decode metadata is reported from one place instead of three inline branches.
fn source_decode_warnings(decoded: &neko_import::source::DecodedText) -> Vec<ImportWarning> {
    let mut warnings = Vec::new();
    if decoded.encoding != "utf-8" {
        warnings.push(ImportWarning {
            code: "source_encoding_normalized".into(),
            message: format!("decoded import file as {}", decoded.encoding),
        });
    }
    if decoded.repaired_mojibake > 0 {
        warnings.push(ImportWarning {
            code: "repair_latin1_mojibake".into(),
            message: format!(
                "restored {} run(s) of text that a provider had passed through a single-byte \
                 decoder",
                decoded.repaired_mojibake
            ),
        });
    }
    if decoded.sanitized_controls > 0 {
        warnings.push(ImportWarning {
            code: "source_controls_sanitized".into(),
            message: format!(
                "replaced {} sparse control byte(s) in otherwise textual input",
                decoded.sanitized_controls
            ),
        });
    }
    warnings
}

fn inbound_tag(value: &str) -> Option<String> {
    value
        .trim()
        .rsplit('/')
        .next()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_owned)
}

fn stable_flow_id(flow: &RuntimeFlowSummary) -> String {
    format!(
        "{:?}|{}|{}|{}|{}|{}|{}",
        flow.slot,
        flow.network.as_deref().unwrap_or(""),
        flow.inbound.as_deref().unwrap_or(""),
        flow.source.as_deref().unwrap_or(""),
        flow.destination.as_deref().unwrap_or(""),
        flow.host.as_deref().unwrap_or(""),
        flow.process.as_deref().unwrap_or("")
    )
}

fn test_rows_from(
    mut rows: Vec<neko_domain::ServerSummary>,
    start_server_id: Option<ServerId>,
    order: TestOrder,
) -> Result<Vec<neko_domain::ServerSummary>, PublicError> {
    match order {
        TestOrder::Original => rows.sort_by_key(|row| (row.sort_order, row.id)),
        TestOrder::Name => rows.sort_by(|a, b| a.search_key.cmp(&b.search_key)),
        TestOrder::Latency => rows.sort_by_key(|row| row.latency_ms.unwrap_or(u32::MAX)),
        TestOrder::Speed => rows.sort_by(|a, b| {
            b.speed_down_mbps
                .unwrap_or(-1.0)
                .total_cmp(&a.speed_down_mbps.unwrap_or(-1.0))
        }),
        TestOrder::Traffic => rows.sort_by_key(|row| {
            std::cmp::Reverse(row.traffic_down_total.saturating_add(row.traffic_up_total))
        }),
    }
    let Some(start_server_id) = start_server_id else {
        return Ok(rows);
    };
    let start = rows
        .iter()
        .position(|row| row.id == start_server_id)
        .ok_or_else(|| {
            PublicError::new(
                ErrorCode::NotFound,
                "test start cursor is no longer in the current group",
            )
        })?;
    Ok(rows.split_off(start))
}

fn is_internal_tun_bridge(flow: &RuntimeFlowSummary) -> bool {
    flow.slot == RuntimeSlot::Primary && flow.inbound.as_deref() == Some("tun-bridge-in")
}

fn connection_log_line(flow: &RuntimeFlowSummary) -> Option<String> {
    if is_internal_tun_bridge(flow) {
        return None;
    }
    let target = connection_target(flow)?;
    let process = flow
        .process
        .as_deref()
        .filter(|value| !value.trim().is_empty())
        .or(flow.source.as_deref())
        .unwrap_or("unknown-source");
    let mut parts = vec![
        "conn:".to_owned(),
        process.to_owned(),
        "->".to_owned(),
        target,
    ];
    if !flow.chains.is_empty() {
        parts.push("via".into());
        parts.push(flow.chains.join(" > "));
    }
    if let Some(rule) = flow
        .rule
        .as_deref()
        .filter(|value| !value.trim().is_empty())
    {
        parts.push(format!("rule={rule}"));
    }
    Some(parts.join(" "))
}

fn zapret_connection_log_line(flow: &RuntimeFlowSummary) -> Option<String> {
    let target = connection_target(flow)?;
    // The exit's own DNS-over-TLS resolver is internal plumbing it needs before it can reach
    // anything; one line per lookup would bury the traffic those lookups resolve. 853 is outside
    // the capture window and is the only port the exit's `sing-box` dials on its own behalf.
    if target.ends_with(":853") {
        return None;
    }
    // No process: the container sees the Docker gateway as its client, not the application. Naming
    // the gateway would be noise that looks like an attribution.
    Some(format!("conn: -> {target}"))
}

fn connection_target(flow: &RuntimeFlowSummary) -> Option<String> {
    if let Some(host) = flow
        .host
        .as_deref()
        .filter(|value| !value.trim().is_empty())
    {
        if let Some(destination) = flow.destination.as_deref()
            && let Some((_, port)) = destination.rsplit_once(':')
        {
            let port = port.trim_matches(']');
            if port.parse::<u16>().is_ok() {
                return Some(if host.contains(':') {
                    format!("[{host}]:{port}")
                } else {
                    format!("{host}:{port}")
                });
            }
        }
        return Some(host.to_owned());
    }
    flow.destination
        .as_deref()
        .filter(|value| !value.trim().is_empty())
        .map(str::to_owned)
}

fn json_string(value: &serde_json::Value, key: &str) -> Option<String> {
    let value = value.get(key)?;
    if let Some(text) = value.as_str() {
        return Some(text.to_owned());
    }
    if let Some(number) = value.as_u64() {
        return Some(number.to_string());
    }
    if let Some(number) = value.as_i64() {
        return Some(number.to_string());
    }
    None
}

fn join_host_port(host: Option<&str>, port: Option<&str>) -> Option<String> {
    let host = host.filter(|value| !value.is_empty())?;
    let port = port.filter(|value| !value.is_empty());
    if host.contains(':') {
        Some(port.map_or_else(|| host.to_owned(), |p| format!("[{host}]:{p}")))
    } else {
        Some(port.map_or_else(|| host.to_owned(), |p| format!("{host}:{p}")))
    }
}

async fn fetch_controller_totals(
    client: &reqwest::Client,
    port: u16,
) -> Result<(u64, u64), PublicError> {
    #[derive(serde::Deserialize)]
    struct Payload {
        #[serde(rename = "uploadTotal")]
        upload_total: u64,
        #[serde(rename = "downloadTotal")]
        download_total: u64,
    }
    let url = format!("http://127.0.0.1:{port}/connections");
    let response = client
        .get(url)
        .timeout(std::time::Duration::from_millis(750))
        .send()
        .await
        .map_err(|e| {
            PublicError::new(
                ErrorCode::ExternalProcessFailed,
                "sing-box controller query failed",
            )
            .detail(e.to_string())
        })?;
    if !response.status().is_success() {
        return Err(PublicError::new(
            ErrorCode::ExternalProcessFailed,
            "sing-box controller returned an error",
        ));
    }
    let payload: Payload = response.json().await.map_err(|e| {
        PublicError::new(
            ErrorCode::ExternalProcessFailed,
            "invalid sing-box controller response",
        )
        .detail(e.to_string())
    })?;
    Ok((payload.upload_total, payload.download_total))
}

fn is_file_url(value: &str) -> bool {
    value
        .get(..7)
        .is_some_and(|prefix| prefix.eq_ignore_ascii_case("file://"))
}

fn import_path(value: &str) -> Result<PathBuf, PublicError> {
    if is_file_url(value) {
        let url = reqwest::Url::parse(value).map_err(|e| {
            PublicError::new(ErrorCode::InvalidArgument, "invalid file URL").detail(e.to_string())
        })?;
        return url.to_file_path().map_err(|()| {
            PublicError::new(
                ErrorCode::InvalidArgument,
                "file URL cannot be converted to a local path",
            )
        });
    }
    if let Some(rest) = value.strip_prefix("~/")
        && let Some(home) = std::env::var_os("HOME")
    {
        return Ok(Path::new(&home).join(rest));
    }
    Ok(Path::new(value).to_path_buf())
}

fn source_group_name_from_url(url: &reqwest::Url) -> String {
    if let Some(segment) = url
        .path_segments()
        .and_then(|mut segments| segments.rfind(|segment| !segment.is_empty()))
    {
        return segment.to_owned();
    }
    url.host_str().unwrap_or("Imported").to_owned()
}

fn rollback_proxy_enable(
    backend: &NativeSystemProxy,
    before: &ProxySnapshot,
    applied: &ProxySnapshot,
) -> Result<(), PublicError> {
    let current = backend.snapshot()?;
    if current != *applied {
        return Err(PublicError::new(
            ErrorCode::Conflict,
            "system proxy changed externally while enable was being committed; rollback skipped",
        ));
    }
    backend.restore(before)
}

fn proxy_enable_error(mut error: PublicError, rollback: Result<(), PublicError>) -> PublicError {
    if let Err(rollback_error) = rollback {
        let rollback_text = match rollback_error.detail.as_deref() {
            Some(detail) if !detail.is_empty() => {
                format!("{}: {detail}", rollback_error.message)
            }
            _ => rollback_error.message,
        };
        let detail = match error.detail.take() {
            Some(detail) if !detail.is_empty() => {
                format!("{detail}; rollback failed/skipped: {rollback_text}")
            }
            _ => format!("rollback failed/skipped: {rollback_text}"),
        };
        error.detail = Some(detail);
    }
    error
}

fn snapshot_fingerprint(snapshot: &ProxySnapshot) -> String {
    let bytes = serde_json::to_vec(snapshot).unwrap_or_default();
    hex::encode(Sha256::digest(bytes))
}
fn json_error(err: serde_json::Error) -> PublicError {
    PublicError::new(
        ErrorCode::DatabaseError,
        "system proxy journal JSON is invalid",
    )
    .detail(err.to_string())
}
pub(crate) fn runtime_slot_is_ready(snapshot: &RuntimeSnapshot, slot: RuntimeSlot) -> bool {
    let applied = match slot {
        RuntimeSlot::Primary => snapshot.applied.slots.primary,
        RuntimeSlot::Tun => snapshot.applied.slots.tun,
        RuntimeSlot::Aux => snapshot.applied.slots.aux,
        // The third level may hold several chains; this helper answers for the aggregate, and the
        // per-chain fact is `ChainSnapshot.mega`.
        RuntimeSlot::Mega => snapshot.applied.slots.mega,
        // The zapret plane is observed exactly like the others: a slot is only "ready" when the
        // applied status says Running *and* the supervisor's own observation agrees. Reporting it as
        // ready from the applied status alone is what would let a crashed packet engine look healthy.
        RuntimeSlot::Zapret => snapshot.applied.slots.zapret,
    };
    applied == RuntimeStatus::Running
        && snapshot
            .observed
            .slots
            .iter()
            .any(|observed| observed.slot == slot && observed.ready)
}

fn runtime_log_level(message: &str) -> &'static str {
    let upper = message.to_ascii_uppercase();
    if ["FATAL", "PANIC", "CRITICAL"]
        .into_iter()
        .any(|token| upper.contains(token))
    {
        "critical"
    } else if ["ERROR", " ERR "]
        .into_iter()
        .any(|token| upper.contains(token))
    {
        "error"
    } else if ["WARN", "WARNING"]
        .into_iter()
        .any(|token| upper.contains(token))
    {
        "warn"
    } else if is_runtime_chatter(message) {
        // Demoted, not dropped: the line still reaches the file log, which is the record, and the
        // panel no longer spends a line per DNS query on it. The check sits *after* the error and
        // warn tests above on purpose — a failing lookup is not chatter.
        "debug"
    } else if ["DEBUG", "TRACE"]
        .into_iter()
        .any(|token| upper.contains(token))
    {
        "debug"
    } else {
        "info"
    }
}

/// The runtime lines that are emitted at `info` for every single query or connection.
///
/// `dns/router.go` logs `lookup succeed for <domain>: <addrs>` from `Lookup`, and `Lookup` is what
/// the iteration-62 `resolve` rule calls for every domain a connection needs — on a **cache hit** as
/// well, because the hit is answered by the same function. A page load is therefore dozens of lines,
/// and a resolver in a chain multiplies that. `route/process_cache.go` logs `found process path` once
/// per new outbound connection, for the same reason.
///
/// Both are `InfoContext`, so no configuration value can quiet them: `"level": "warn"` in the sing-box
/// config would silence them *and* every other informational line the file log is worth having. The
/// only lever that keeps the record and cleans the screen is this demotion.
///
/// Matched on the **success** wording only. `lookup failed for` and a `process path` error must stay
/// visible, which is what the ordering inside [`runtime_log_level`] guarantees.
fn is_runtime_chatter(message: &str) -> bool {
    const CHATTER: [&str; 2] = ["lookup succeed for ", "found process path"];
    CHATTER.iter().any(|needle| message.contains(needle))
}

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |v| i64::try_from(v.as_millis()).unwrap_or(i64::MAX))
}

/// The revision stamp the change events carry.
///
/// [`now_ms`] is `i64` because the event fields that carry an actual timestamp (`at_ms`,
/// `imported_at_ms`) are, but a *revision* is a "this changed at" marker and the event schema types
/// it `u64`. `now_ms` is non-negative by construction — it falls back to `0`, never a negative
/// duration — so the conversion cannot lose a sign. Doing it here keeps that argument in one place
/// instead of restating it at every emit site.
pub(crate) fn revision_ms() -> u64 {
    u64::try_from(now_ms()).unwrap_or_default()
}

/// The refusal a group mutation gets when its target — or the kind it asks for — is the raw tier's
/// storage partition rather than a group the user manages.
///
/// One constructor rather than a message per site, because it is one rule with one reason: the group
/// list does not show partitions (see [`AppService::groups`]), so nothing in the interface can name
/// one, and the only route that legitimately creates or edits one is the strategy import
/// (`ZapretService::ensure_group`). The detail names that route, because a user who reached this from
/// the HTTP API is asking "then how do I add a strategy" and the answer is not in the error's title.
fn not_a_user_group() -> PublicError {
    PublicError::new(
        ErrorCode::InvalidArgument,
        "a zapret group is the raw tier's storage partition, not a group you manage",
    )
    .detail(
        "its strategies are shown by the virtual Zapret group beside Default; import and remove them \
         with `nekotui zapret`",
    )
}

/// The connection set after making `incoming` the Primary, given the set that is running now.
///
/// Whether the runtime has an **applied listener** on `port`.
///
/// A bind probe cannot distinguish a runtime SOCKS listener from a Zapret exit or a foreign process.
/// The applied plan can: if the runtime reports a listener at this port, there is no reason to call
/// out to the container layer to ask whether *it* owns it. Use `applied`, not merely `desired`, so a
/// planned-but-not-running connection cannot make us skip a real container-owner lookup. This matters
/// most when a live WARP row has already been enabled with `+` and the user pins another row onto that
/// slot — an ordinary AUX replacement, not a Zapret operation.
fn runtime_owns_applied_port(conns: &[AppliedConnection], port: u16) -> bool {
    conns.iter().any(|conn| conn.socks_addr.port() == port)
}

/// How often the upstream supervisor looks at the applied plan (`ADR-0151`).
const UPSTREAM_SUPERVISOR_TICK: std::time::Duration = std::time::Duration::from_secs(2);

/// How often the applied Primary is asked whether its upstream still answers (`ADR-0151`).
///
/// The same twenty seconds as the sidecar probe, and for the same reason: the question costs an
/// HTTPS request through the tunnel, so asking it every tick would spend the link's own bandwidth
/// and make a momentarily slow link look dead.
const UPSTREAM_PROBE_INTERVAL: std::time::Duration = std::time::Duration::from_secs(20);

/// How many consecutive failed upstream probes make the plan count as broken (`ADR-0151`).
const UPSTREAM_PROBE_STRIKES: u32 = 2;

/// The first retry delay after a heal that has not yet been followed by a good probe (`ADR-0151`).
const UPSTREAM_HEAL_COOLDOWN: std::time::Duration = std::time::Duration::from_secs(15);

/// The ceiling of the retry ladder (`ADR-0151`).
///
/// Five minutes, not "never": the router may be rebooting, the laptop may have moved to a network
/// that needs a captive-portal login, and the product must still reconnect by itself when either
/// becomes reachable again.
const UPSTREAM_HEAL_MAX_COOLDOWN: std::time::Duration = std::time::Duration::from_secs(300);

/// The retry delay after `failed_heals` consecutive heals without a healthy probe (`ADR-0151`).
///
/// Doubling from [`UPSTREAM_HEAL_COOLDOWN`] and capped. Pure, so the ladder is asserted without a
/// runtime: a retry loop that is too eager is a process-start loop, and one that is too patient is
/// indistinguishable from the bug this loop fixes.
#[must_use]
fn upstream_heal_delay(failed_heals: u32) -> std::time::Duration {
    let shift = failed_heals.min(5);
    let factor = 1u32 << shift;
    UPSTREAM_HEAL_COOLDOWN
        .saturating_mul(factor)
        .min(UPSTREAM_HEAL_MAX_COOLDOWN)
}

/// Whether `strikes` consecutive failures are enough to act on (`ADR-0151`).
#[must_use]
fn upstream_strikes_reached(strikes: u32) -> bool {
    strikes >= UPSTREAM_PROBE_STRIKES
}

/// Whether `desired` is a plan this loop may restart.
///
/// Three facts, and each excludes a different false positive: no SOCKS means the runtime is
/// stopped or TUN-only with nothing compiled; no connections means the user disconnected; no
/// Primary means the plan is AUX-only, which is valid but has no first hop to probe or restart.
#[must_use]
fn upstream_is_supervised(desired: &DesiredRuntime) -> bool {
    desired.socks_enabled && !desired.connections.is_empty() && desired.has_primary()
}

/// The applied Primary, found by its role rather than by its position.
#[must_use]
fn applied_primary(snapshot: &RuntimeSnapshot) -> Option<&AppliedConnection> {
    snapshot
        .applied
        .connections
        .iter()
        .find(|connection| connection.primary)
}

/// What made the upstream supervisor re-apply (`ADR-0151`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum UpstreamHeal {
    /// `desired` has connections, but no Primary is applied (process exit or failed apply).
    Missing,
    /// A Primary is applied, but its own SOCKS listener no longer reaches an endpoint.
    Silent,
}

impl UpstreamHeal {
    const fn as_str(self) -> &'static str {
        match self {
            Self::Missing => "the applied Primary is missing",
            Self::Silent => "the upstream stopped answering",
        }
    }
}

/// The upstream supervisor's memory between ticks (`ADR-0151`).
///
/// One struct rather than five locals so the reset rules are stated once: a suspend and a plan the
/// user changed both invalidate every deadline in the same direction.
#[derive(Debug, Default)]
struct UpstreamSupervisorState {
    /// The applied generation this state belongs to.
    generation: Option<u64>,
    /// When the applied Primary was last probed.
    last_probe: Option<Instant>,
    /// Consecutive failed probes.
    strikes: u32,
    /// When a heal was last attempted.
    last_heal: Option<Instant>,
    /// Heals attempted since the last successful probe.
    failed_heals: u32,
}

impl UpstreamSupervisorState {
    /// Forget every deadline and count.
    fn reset(&mut self) {
        *self = Self::default();
    }

    /// Reset the probe schedule when the applied plan changed under us.
    ///
    /// `failed_heals` is deliberately reset too: a user who switches node has made a new attempt,
    /// and the old ladder was earned by a different plan.
    fn observe_generation(&mut self, generation: u64) {
        if self.generation == Some(generation) {
            return;
        }
        let generation = Some(generation);
        self.reset();
        self.generation = generation;
    }

    fn probe_due(&self, now: Instant) -> bool {
        self.last_probe
            .is_none_or(|at| now.duration_since(at) >= UPSTREAM_PROBE_INTERVAL)
    }

    fn heal_due(&self, now: Instant) -> bool {
        self.last_heal
            .is_none_or(|at| now.duration_since(at) >= upstream_heal_delay(self.failed_heals))
    }
}

/// How often the sidecar supervisor asks whether a sidecar of the applied plan has exited (ADR-0134).
const SIDECAR_SUPERVISOR_TICK: std::time::Duration = std::time::Duration::from_secs(2);

/// The least time between two heal passes for the same sidecars (ADR-0134).
const SIDECAR_HEAL_COOLDOWN: std::time::Duration = std::time::Duration::from_secs(15);

/// How often a live sidecar is asked whether it is still a tunnel (ADR-0144).
///
/// Twenty seconds, and not the two-second tick, because the question costs an HTTPS request through
/// the tunnel: asking it thirty times more often would spend the tunnel's own bandwidth on the
/// question and would make a momentarily slow link look like a dead one. It is also the number that
/// decides how long a machine stays broken after a wake, which is why it is not minutes.
const SIDECAR_PROBE_INTERVAL: std::time::Duration = std::time::Duration::from_secs(20);

/// How many consecutive failed probes make a sidecar count as dead (ADR-0144).
///
/// Two, not one. A single `Unreachable` is what a congested link, a sleeping machine's radio coming
/// back, or a Cloudflare edge having a bad second looks like — and tearing down a working tunnel on
/// that would turn a transient into a reconnect. Two consecutive failures twenty seconds apart is a
/// statement about the tunnel rather than about the moment.
const SIDECAR_PROBE_STRIKES: u32 = 2;

/// How late a supervisor tick has to be before the machine is read as having been asleep (`ADR-0144`).
///
/// Measured in **ticks**, so the threshold is `30 × 2 s = 60 s`, and the number is chosen against the
/// product's own apply budget rather than against a guess: one command is allowed up to forty seconds
/// (`WarpEngineHandle::send`'s `RuntimeBusy` contract), and a supervisor tick that spans an apply can
/// therefore be forty-odd seconds late without anything being wrong. Sixty is past that and still far
/// below any sleep a user would report. A false positive costs one extra probe request; a false
/// negative is the bug this exists for.
///
/// Shared by the sidecar supervisor and the upstream supervisor (`ADR-0151`): both are monotonic
/// schedules whose deadlines are stale after a suspend, and both must probe immediately on wake.
const SUSPEND_DETECTION_FACTOR: i64 = 30;

/// Whether the wall-clock gap between two ticks means the machine was suspended (`ADR-0144`).
///
/// Wall clock, not `Instant`, and that is the entire point: `Instant` is the monotonic clock, which
/// **stops while the machine is asleep** — so a suspend is invisible to every timer in the product,
/// including the ones that would have noticed it. The supervisor's own tick is the proof: after a
/// wake it fires on schedule, `last_probe` still says "probed three seconds ago" (monotonic seconds
/// do not count the hours the machine was away), and the probe that would find the dead tunnel is
/// therefore not due for another `SIDECAR_PROBE_INTERVAL` of *awake* time. `SystemTime` keeps running
/// through a suspend, so the gap between two ticks is the one place a suspend is visible from inside
/// the process — and this is that place.
///
/// A gap that is negative is not a suspend: nothing about the runtime is stale, and reading it as one
/// would spend a probe on a clock adjustment.
#[must_use]
fn was_suspended(gap_ms: i64, tick_ms: i64) -> bool {
    gap_ms > tick_ms.saturating_mul(SUSPEND_DETECTION_FACTOR)
}

/// Pure, and that is the point: "Enter changes the Primary role and nothing else" is an invariant
/// over a set, and an invariant that can only be exercised through a store, a coordinator and a
/// process spawn is an invariant nobody exercises. The three cases it encodes are the three the user
/// reported:
///
/// * `incoming` is already at index 0 → the set comes back untouched;
/// * `incoming` is an AUX member → it moves to index 0, the former Primary is **released**, and every
///   other AUX connection keeps its slot **and its port**;
/// * `incoming` is not connected at all → it is inserted at index 0 and the former Primary is
///   released.
///
/// # Released, not demoted
///
/// The former Primary is dropped rather than moved into the AUX slot the incoming server vacated.
/// That is decision `Р2 = B` in `zapret-aux-scoping-implementation-plan.md`, and it buys two things:
/// the set never grows on a switch (so the 16-connection limit cannot be reached by switching
/// servers), and no SOCKS port is handed to a server the user did not put there. A server that is
/// still wanted goes back with `+`, which is an explicit action with a visible row.
///
/// The final loop restores the invariant [`DesiredRuntime::normalize`] enforces — index 0 is the
/// Primary and nothing else is — so the set this returns is valid on its own rather than only after
/// the coordinator has had a look at it.
/// The AUX port the current plan's TUN exits through, if it exits through one (`ADR-0169`).
///
/// Read from the **intent**, because that is where the target lives: it is a decision the user made
/// (`shift+t`) and no observation can re-derive it. Every plan edit that carries `tun_enabled`
/// forward must carry this with it, or the next apply silently re-points the capture at the Primary —
/// which is why the read is one function rather than an expression at each of the five call sites.
pub(crate) fn carried_tun_target(current: &RuntimeSnapshot) -> Option<u16> {
    current
        .desired
        .as_ref()
        .and_then(|desired| desired.tun_aux_port)
}

/// The refusal a mega key answers when the chain is not applied (`ADR-0242`, `R2`).
///
/// One sentence, because two call sites ask the same question (no intent, or intent with nothing
/// applied) and the answer is the same: a third level dials an entry that only an applied chain
/// creates, and starting it without one would be a direct listener on its public port.
fn mega_needs_chain() -> PublicError {
    PublicError::new(
        ErrorCode::ChainRequiresPrimary,
        "chain mode has to be on before a third level can run",
    )
    .detail(
        "press `shift+c` to turn chain mode on, connect the primary and the AUX channel, then \
         `shift+m` on that AUX channel",
    )
}

/// The ports a fresh `chain-in` must not take: every connection port the plan already owns, plus the
/// TUN bridge when a tunnel is enabled (`CD-05`, `§4.6`).
///
/// The AUX block itself is excluded by [`neko_domain::is_chain_port`] rather than listed here, so a
/// base inside the window cannot hand `chain-in` a port the block owns even though this helper never
/// saw the base.
fn chain_reserved_ports(desired: &DesiredRuntime, base: u16) -> Vec<u16> {
    let mut reserved: Vec<u16> = desired
        .connections
        .iter()
        .filter_map(|conn| conn.socks_port)
        .collect();
    if desired.tun_enabled {
        reserved.push(neko_domain::tun_bridge_port(base));
    }
    reserved
}

/// What a measurement writes to its row when the route decision was **not** a run (`S-I′`, `R2`).
///
/// `None`, and that is the whole contract: *leave the row's mark alone*. The result column is evidence
/// about the **node**, and a policy refusal is evidence about the **plan** — no process was started and
/// no packet was sent, so there is nothing the column could honestly carry, and the row keeps the
/// verdict it last earned.
///
/// # Why this is one function and not a `return None` at each site
///
/// Because `TestStatus::Error` is the tempting answer at both sites and it is wrong at both, and
/// because "the two measurements answer identically" is a fact worth stating once rather than twice.
/// It was a real defect (iteration 52): both arms wrote `error`, which `table.rs` renders as a **red**
/// `error`, so a node refused by the policy table wore the colour of a node that had been dialled and
/// failed. A user asking "why was this node refused" was shown a broken node instead of a plan that
/// cannot carry it — the refusal is the *operation's* to report (`chain_measurement_guard`, the enable
/// pre-flight, and the log line each arm writes), never the row's.
///
/// `#[must_use]` so a caller cannot drop the answer and fall through to a probe that must not run.
/// What a measurement writes to its row when the **sidecar** the node needs could not be brought up.
///
/// Three outcomes, and the split is the one the column means (`ADR-0209`):
///
/// * [`ErrorCode::SidecarUnreachable`] — the process ran and the tunnel carried nothing, so the node
///   itself could not be reached. That is exactly what `unavailable` means, and the row would lie if
///   it said `error`: no configuration was rejected, the remote end simply did not answer.
/// * [`ErrorCode::RuntimeBusy`] — the actor was still working on another command, so **no probe
///   ran**. `None` leaves the row's mark alone, the same contract a refused chained measurement
///   has: the failure is the queue's, not the node's.
/// * [`ErrorCode::ExternalProcessFailed`], [`ErrorCode::Timeout`], [`ErrorCode::IoError`] — the
///   engine did not come up. Nothing was dialled, so there is no evidence about the node; a large
///   sweep produces these under memory pressure or a lost port race, and writing `error` for them
///   turned a machine's bad minute into a corpus of "broken" nodes (`ADR-0244`). `None` keeps the
///   row's last verdict, and the operation reports the failure in its own log.
/// * every other code — the engine binary is missing ([`ErrorCode::SidecarEngineUnavailable`]), the
///   node cannot be rendered (an `allowInsecure` refusal, an AWG endpoint that is not a literal IP),
///   or the config failed validation. Those are refusals of **this build** and `error` is the
///   honest word: retrying will not help, and the detail says which field.
///
/// The distinction is the whole reason `ensure_sidecar_for` keeps the actor's [`ErrorCode`] instead
/// of flattening to one status: the row is evidence about the node, and "unreachable", "the engine
/// was busy", "the engine never started" and "misconfigured" are four different pieces of evidence.
#[must_use]
fn verdict_after_a_sidecar_failure(error: &PublicError) -> Option<TestStatus> {
    match error.code {
        ErrorCode::SidecarUnreachable => Some(TestStatus::Unavailable),
        ErrorCode::RuntimeBusy
        | ErrorCode::ExternalProcessFailed
        | ErrorCode::Timeout
        | ErrorCode::IoError
        // A start the sweep cancelled before it began is not a verdict about the node (`ADR-0263`).
        | ErrorCode::Cancelled => None,
        _ => Some(TestStatus::Error),
    }
}

#[must_use]
fn status_after_a_refused_measurement() -> Option<TestStatus> {
    None
}

fn with_primary(
    mut conns: Vec<RuntimeConnection>,
    incoming: RuntimeConnection,
) -> Vec<RuntimeConnection> {
    if conns
        .first()
        .is_some_and(|conn| conn.server_id == incoming.server_id)
    {
        return conns;
    }
    // The incoming server may already hold an AUX slot: it leaves that slot to become the Primary.
    conns.retain(|conn| conn.server_id != incoming.server_id);
    // The old Primary leaves the plan. It is found by its role flag and never by its position: an
    // AUX-only plan has no Primary, and `remove(0)` there silently dropped a live AUX channel (P0.1).
    conns.retain(|conn| !conn.primary);
    conns.insert(0, incoming);
    for (index, conn) in conns.iter_mut().enumerate() {
        conn.primary = index == 0;
    }
    conns
}

/// Whether a preview is one file-backed node rather than a subscription list.
///
/// A path is not a subscription URL: a file that holds one server is a node the user asked to add
/// to the group they are looking at. A file with many servers is a list and keeps the source-import
/// path (a group refreshable from that path). A URL is always a subscription, even when it answers
/// with one server, because its value is the refresh.
fn is_single_node_file(source_kind: Option<SourceKind>, servers: usize) -> bool {
    source_kind == Some(SourceKind::File) && servers == 1
}

/// The destination rule for a preview that carries a `Wg` draft (ADR-0206).
///
/// The WARP group is the acquisition catalogue (`a` writes its rows, with the device identity the
/// flow registered) and a zapret group is the raw tier's storage partition. A `.conf` or a
/// `wireguard://` link is an ordinary imported server, so its home is an ordinary group. The
/// function is separate from [`AppService::apply_import`] so the rule is testable without a
/// database or a live runtime.
fn wgx_import_destination_refusal(carries_wgx: bool, group: &GroupSummary) -> Option<PublicError> {
    if !carries_wgx || !(group.warp_label || group.kind == GroupKind::Zapret) {
        return None;
    }
    Some(
        PublicError::new(
            ErrorCode::InvalidArgument,
            "a WireGuard/AmneziaWG profile cannot be imported into this group",
        )
        .detail(format!(
            "`{}` is the {}, so choose an ordinary group as the destination",
            group.name,
            if group.warp_label {
                "WARP group — `a` acquires its nodes"
            } else {
                "zapret group — it holds strategies, not servers"
            }
        )),
    )
}

/// The hop one plan member's sidecar carries (`CD-04`, `ADR-0248`), with the epoch passed in.
///
/// Split out of [`AppService::member_sidecar_hop`] so the three-way decision is a pure function a
/// test can hold; the method only reads the applied epoch.
///
/// # Errors
///
/// [`ErrorCode::SidecarUnreachable`] when a chained third-level child has no internal port yet.
/// Starting its sidecar without one would dial the node directly, outside the chain — so the caller
/// fails the member instead of starting it un-hopped.
pub(crate) fn member_hop(
    desired: &DesiredRuntime,
    connection: &RuntimeConnection,
    mega_ins: &HashMap<u16, u16>,
    aux_hop: Option<ChainHop>,
    epoch: u64,
) -> Result<Option<ChainHop>, PublicError> {
    if connection.primary {
        return Ok(None);
    }
    let Some(session) = desired.chain.as_ref() else {
        return Ok(None);
    };
    if connection.parent_port.is_none() {
        return Ok(aux_hop);
    }
    let child_port = connection.socks_port.ok_or_else(|| {
        PublicError::new(
            ErrorCode::SidecarUnreachable,
            "the third-level channel has no port to hop from",
        )
        .detail("the plan was applied before its ports were assigned; apply it again")
    })?;
    let port = mega_ins.get(&child_port).copied().ok_or_else(|| {
        PublicError::new(
            ErrorCode::SidecarUnreachable,
            "the third-level channel's internal entry was not reserved",
        )
        .detail(
            "the sidecar would dial the node outside the chain, so it was not started; \
             apply the plan again",
        )
    })?;
    Ok(Some(ChainHop {
        port,
        password: session.password.clone(),
        epoch,
    }))
}

#[cfg(test)]
mod tests;

/// The WARP terms gate (`ADR-0104`, handbook §11.4).
///
/// Gated with the function it tests (`ADR-0084`). What it pins is not "the flag is checked" but the
/// two facts a refactor would quietly lose: that the **only** accepted value is `true` — no default,
/// no "absent means yes" — and that the refusal carries the error code a client already handles.
#[cfg(test)]
mod warp_tos_tests {
    use super::require_warp_tos;
    use neko_domain::ErrorCode;

    #[test]
    fn an_unticked_terms_box_refuses_with_the_code_a_client_already_knows() {
        let error = require_warp_tos(false).expect_err("an unticked box must refuse");
        assert_eq!(error.code, ErrorCode::WarpTosRequired);
        assert!(
            error.detail.is_some(),
            "the refusal names where the flag comes from, so the user can find it"
        );
    }

    #[test]
    fn an_accepted_terms_box_is_the_only_thing_that_gets_through() {
        assert!(require_warp_tos(true).is_ok());
    }
}

#[cfg(test)]
mod runtime_log_level_tests {
    use super::{is_runtime_chatter, runtime_log_level};

    /// The two lines sing-box emits per query and per connection are demoted, and **only** those.
    ///
    /// The exact text is pinned because it is the engine's, not ours: `dns/router.go:1345` builds
    /// `"lookup succeed for " + domain + ": " + addrs` and `route/process_cache.go:57` builds
    /// `"found process path: " + path`. A change to either string in a future sing-box would show up
    /// here as a test that no longer demotes, which is the failure this test is for — the alternative
    /// is a panel that quietly fills with one line per DNS query again.
    #[test]
    fn the_per_query_chatter_is_demoted_to_debug() {
        assert_eq!(
            runtime_log_level("INFO dns: lookup succeed for www.gstatic.com: 142.251.1.1"),
            "debug"
        );
        assert_eq!(
            runtime_log_level("INFO route: found process path: /usr/bin/curl, user: user"),
            "debug"
        );
    }

    /// A **failing** lookup is not chatter: it must stay visible, which is why the demotion is
    /// checked after the error and warn levels rather than before them.
    #[test]
    fn a_failed_lookup_stays_visible() {
        assert_eq!(
            runtime_log_level("ERROR dns: lookup failed for example.com: i/o timeout"),
            "error"
        );
        assert_eq!(
            runtime_log_level(
                "WARN dns: lookup succeed for example.com but the response was rejected"
            ),
            "warn"
        );
        // And an ordinary line keeps the level its own text gives it.
        assert_eq!(
            runtime_log_level("INFO outbound/ssocks[proxy]: outbound connection to 1.1.1.1:443"),
            "info"
        );
        assert!(!is_runtime_chatter("lookup failed for example.com"));
    }
}
