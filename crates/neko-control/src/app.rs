use crate::{
    backup::{
        BACKUP_APP, BACKUP_FORMAT, BACKUP_SCHEMA, BACKUP_VERSION, BackupGroup, BackupProfile,
        BackupServer, BackupSubscription, ConfigBackupV1, RestoreDocument, parse_restore,
    },
    catalog::CatalogHandle,
    dns::{DnsDoctor, DnsGuardAction, DnsGuardOutcome, DnsService},
    event_hub::EventHub,
    import_registry::ImportRegistry,
    operation_registry::OperationRegistry,
    subscription_service,
    zapret::{
        ZapretArmOutcome, ZapretCatalog, ZapretEnableOutcome, ZapretExit, ZapretExitStatus,
        ZapretExitTarget, ZapretService, ZapretSweepStep, runtime_port_holder,
    },
};
use futures_util::{StreamExt, stream};
use neko_domain::{
    AppliedConnection, AuxKeyIntent, BackendMode, BootstrapSnapshot, CatalogReason,
    CatalogSnapshot, ConfigImportResult, DesiredRuntime, DiagnosticsSnapshot, DnsSnapshot,
    Endpoint, ErrorCode, Event, GroupId, GroupKind, GroupSummary, ImportWarning, InfoSnapshot,
    InstanceId, MegaKeyIntent, OperationId, OperationKind, OperationSnapshot, OperationState,
    Profile, ProfileId, PublicError, RuntimeCompatibility, RuntimeConnection, RuntimeFlowSummary,
    RuntimeSlot, RuntimeSnapshot, RuntimeStatus, ServerDetails, ServerId, ServerPatch,
    ServiceAction, ServiceSnapshot, SourceKind, SourceMeta, SplitRule, StatusSnapshot,
    SystemProxySnapshot, SystemProxyStatus, TestOrder, TestProgressSummary, TestStatus,
    TrafficPoint, TrafficScope, ZapretEngineSnapshot, ZapretStrategyId, ZapretStrategySummary,
};
// `ServerSpec` is named by `ensure_sidecar_for`'s signature and nowhere else, so a build without the
// feature has nothing to import (`ADR-0084`). Gated here rather than written as a fully-qualified
// path at the one use: the path would be the only place in this file naming the type twice.
#[cfg(feature = "warp")]
use neko_domain::{ChainHop, ChainRoute, ServerSpec};
use neko_import::{preview_text, source::SourceLimits};
use neko_platform::{AppConfig, AppPaths, NativeSystemProxy, ProxySnapshot, SystemProxyBackend};
use neko_runtime::{RuntimeHandle, ServerTestMode, ports};
use neko_store::{DbHandle, SpeedSample, StoredServer, SystemProxyPersistedState};

// The WARP subsystem's control-layer types. Imported separately from the groups above rather than
// nested inside them because an attribute on a nested `use`-tree item is not accepted by rustc — the
// whole statement has to carry the `cfg`. Behind the `warp` feature (`ADR-0084`): the whole subsystem
// is `cfg`-gated, so this block, the `Inner` field that owns the actor, and the two `impl` blocks at
// the bottom of this file come and go together.
#[cfg(feature = "warp")]
use crate::warp::{WarpAcquire, WarpEngineContext, WarpEngineHandle, WarpProfileAdded, WarpSetup};
#[cfg(feature = "warp")]
use neko_domain::WarpTunnelKind;
#[cfg(feature = "warp")]
use neko_runtime::sidecar::SidecarJob;
#[cfg(feature = "warp")]
use neko_runtime::warp::probe::probe;
#[cfg(feature = "warp")]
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

/// Whether an observed live colo is a new value this process has not written yet (`ADR-0219`).
///
/// `None` means "nothing written by this process yet", so the first observation is always stored.
/// The comparison is the whole load gate: the same code must cost no database write on the 20 s
/// supervision pass, and a code that actually changed must be written once.
#[cfg(feature = "warp")]
fn live_colo_changed(known: Option<&str>, observed: &str) -> bool {
    known != Some(observed)
}

/// The colo a supervisor report may publish (`ADR-0224`).
///
/// Only a trace that says the request came through the tunnel names the tunnel's egress. A
/// `warp=off` body is a good HTTP answer from some other path, and publishing its edge would put a
/// code on the row that the tunnel never exited through — the same rule `record_warp_colo` applies.
#[cfg(feature = "warp")]
fn observed_colo(report: &neko_domain::WarpProbeReport) -> Option<String> {
    report.is_success().then(|| report.colo.clone()).flatten()
}

/// The scope a zapret sweep is busy on, for [`OperationRegistry::begin_test`]'s mutual exclusion.
///
/// One scope for the whole machine rather than one per group, because the raw tier is one per
/// machine: two sweeps over two groups would still be restarting the same engine under each other,
/// so scoping this per group would let exactly the interference through that the scope exists to
/// prevent.
/// The server ids a test sweep is **currently measuring** (`ADR-0244`).
///
/// A probe's engine is needed only while that probe runs. Without this set the sweep kept every
/// per-node sidecar alive until the whole operation ended — a 1829-row group left up to 390
/// `xray`/`sing-box-lx` processes running at once, and the starts that then failed were written to
/// the rows as node verdicts. With it, the sweep releases each engine as its probe finishes and the
/// live count is bounded by the probe parallelism.
#[derive(Clone, Default)]
struct TestInFlight(std::sync::Arc<Mutex<HashSet<ServerId>>>);

impl TestInFlight {
    async fn enter(&self, id: ServerId) {
        self.0.lock().await.insert(id);
    }

    async fn leave(&self, id: ServerId) {
        self.0.lock().await.remove(&id);
    }

    /// The **node keys** of the probes still running, the same spelling `retain` keeps.
    async fn keys(&self) -> Vec<String> {
        self.0
            .lock()
            .await
            .iter()
            .map(ServerId::to_string)
            .collect()
    }
}

/// The sidecar keys a per-probe release must keep: the applied plan's own, plus every probe still
/// running (`ADR-0244`).
///
/// Kept as a named function rather than inlined into [`AppService::release_test_sidecars`] because it
/// is the one line that decides what survives: dropping a plan key stops a tunnel the user is using,
/// and dropping an in-flight key stops the engine a probe is about to dial. Both are silent until the
/// next failed request, so the union is pinned by a test.
#[must_use]
fn sidecar_keep_set(plan: Vec<String>, in_flight: Vec<String>) -> Vec<String> {
    let mut keep = plan;
    for key in in_flight {
        if !keep.contains(&key) {
            keep.push(key);
        }
    }
    keep
}

const ZAPRET_SWEEP_SCOPE: &str = "zapret:sweep";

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
fn zapret_sweep_selectors(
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
fn zapret_testing_patch(strategy: &ZapretStrategySummary) -> Event {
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
    #[cfg(feature = "warp")]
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
    catalog: CatalogHandle,
    pub(crate) runtime: RuntimeHandle,
    /// The WARP sidecar's owner. One per process, spawned in [`AppService::new`]: an actor built per
    /// call would be two actors on one runtime directory. It is a handle, not the service —
    /// [`WarpAcquire`] is built per call the way every other service here is.
    ///
    /// Gated with the subsystem it owns (`ADR-0084`). Note the asymmetry with [`Inner::cfg`]'s
    /// `warp_xray_resolver`: that one is a *fact the binary resolved*, this one is the *process*.
    #[cfg(feature = "warp")]
    warp: WarpEngineHandle,
    pub(crate) events: EventHub,
    imports: ImportRegistry,
    pub(crate) operations: OperationRegistry,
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
    #[cfg(feature = "warp")]
    pub(crate) warp_scan_cancel: Arc<AtomicBool>,
    /// The last live `colo` this process wrote to the row, by node (`ADR-0219`).
    ///
    /// A plain `std` mutex because nothing awaits while it is held: it is read to decide whether a
    /// database write is needed, and written after that write returns. Without it the 20 s supervisor
    /// would rewrite the same code on every pass; with it, the steady state is zero writes and a
    /// connect that observes a new code pays exactly one.
    #[cfg(feature = "warp")]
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
        // The WARP engine's context needs the paths, the database and the configuration, all of which
        // the caller has already resolved — so it is built here, where the one owner of those facts
        // lives, rather than being re-derived by every service that needs it.
        //
        // Gated with the subsystem (`ADR-0084`): with the feature off there is no actor to spawn and
        // no `warp` field to fill, so the `let` and the field initialiser carry the same `cfg`. The
        // process is not started lazily anywhere — a WARP-free build has no code path that starts the
        // sidecar at all.
        #[cfg(feature = "warp")]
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
                #[cfg(feature = "warp")]
                warp,
                events,
                imports: ImportRegistry::spawn(),
                operations: OperationRegistry::spawn(),
                http: subscription_service::client()?,
                parse_jobs: Arc::new(Semaphore::new(2)),
                exit_lan: neko_runtime::zapret::LanPublisher::new(),
                layer_gate: Arc::new(Mutex::new(())),
                layer_stage: Arc::new(AtomicU8::new(LayerStage::Done as u8)),
                auto_capture_suspended: AtomicBool::new(false),
                #[cfg(feature = "warp")]
                warp_scan_cancel: Arc::new(AtomicBool::new(false)),
                #[cfg(feature = "warp")]
                live_colos: std::sync::Mutex::new(HashMap::new()),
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
        #[cfg(feature = "warp")]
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
        #[cfg(feature = "warp")]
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
        // `ADR-0112`: a WARP row's peer is a local sidecar this product owns, so the sidecar has to be
        // running before the runtime can dial the row. One call, one place — which is why the TUI's
        // key paths contain no mention of WARP at all.
        #[cfg(feature = "warp")]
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
    async fn toggle_aux_locked(
        &self,
        server_id: ServerId,
        pinned_port: Option<u16>,
    ) -> Result<RuntimeSnapshot, PublicError> {
        let profile = self.plan_profile().await?;
        let server = self.load_compatible_server(server_id).await?;
        // The same prerequisite as `connect_primary`'s, for the same reason: an AUX listener dials the
        // row, and a WARP row's peer is a local process this product owns.
        #[cfg(feature = "warp")]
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
        #[cfg(feature = "warp")]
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
        tokio::spawn(async move {
            let in_flight = TestInFlight::default();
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
                        let in_flight = in_flight.clone();
                        async move {
                            let id = row.id;
                            in_flight.enter(id).await;
                            let status = this.probe_latency_row(row, cancellation).await;
                            in_flight.leave(id).await;
                            status
                        }
                    }))
                    .buffer_unordered(LATENCY_TEST_PARALLELISM);
                    while let Some(status) = probes.next().await {
                        if cancellation.is_cancelled() {
                            return;
                        }
                        completed = completed.saturating_add(1);
                        if let Some(status) = status {
                            summary.record(status);
                        }
                        // `ADR-0244`: the engine of the row that just finished is no longer needed
                        // unless the plan runs it, so it goes now. Keeping every sidecar until the
                        // sweep ends is what made a large group exhaust the machine.
                        #[cfg(feature = "warp")]
                        this.release_test_sidecars(&in_flight).await;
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
                    let in_flight = in_flight.clone();
                    async move {
                        let id = row.id;
                        in_flight.enter(id).await;
                        let status = this.probe_latency_row(row, cancellation).await;
                        in_flight.leave(id).await;
                        status
                    }
                }))
                .buffer_unordered(LATENCY_TEST_PARALLELISM);
                while let Some(status) = probes.next().await {
                    if cancellation.is_cancelled() {
                        return;
                    }
                    completed = completed.saturating_add(1);
                    if let Some(status) = status {
                        summary.record(status);
                    }
                    #[cfg(feature = "warp")]
                    this.release_test_sidecars(&in_flight).await;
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
            if let Ok(finished) = this
                .inner
                .operations
                .finish(
                    id,
                    Some(format!(
                        "latency complete · {completed}/{total} · light {} · full {}",
                        summary.reachable, summary.available
                    )),
                )
                .await
            {
                this.inner
                    .events
                    .emit(Event::OperationFinished { snapshot: finished })
                    .await;
            }
            // A sweep over a group can start one sidecar per WARP row. They were needed for the
            // measurement and for nothing else, so they go now (`ADR-0118`) — and the plan's own
            // nodes are kept, because `keep` names them.
            #[cfg(feature = "warp")]
            this.retain_warp_sidecars(&this.plan_sidecar_keys()).await;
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
        #[cfg(feature = "warp")]
        let warp_port = match self
            .ensure_sidecar_for(
                Some(row.id),
                &stored.spec,
                stored.summary.required_backend,
                self.sidecar_hop_for_node(row.id),
                false,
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
        #[cfg(not(feature = "warp"))]
        let warp_port = None;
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
        #[cfg(feature = "warp")]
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
        tokio::spawn(async move {
            let in_flight = TestInFlight::default();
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
                        let in_flight = in_flight.clone();
                        async move {
                            in_flight.enter(server_id).await;
                            let status = match this
                                .probe_speed_server(server_id, cancellation)
                                .await
                            {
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
                            };
                            in_flight.leave(server_id).await;
                            status
                        }
                    }))
                    .buffer_unordered(SPEED_TEST_PARALLELISM);
                    while let Some(status) = probes.next().await {
                        if cancellation.is_cancelled() {
                            return;
                        }
                        completed = completed.saturating_add(1);
                        if let Some(status) = status {
                            summary.record(status);
                        }
                        #[cfg(feature = "warp")]
                        this.release_test_sidecars(&in_flight).await;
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
                    let in_flight = in_flight.clone();
                    async move {
                        in_flight.enter(server_id).await;
                        let status = match this.probe_speed_server(server_id, cancellation).await {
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
                        };
                        in_flight.leave(server_id).await;
                        status
                    }
                }))
                .buffer_unordered(SPEED_TEST_PARALLELISM);
                while let Some(status) = probes.next().await {
                    if cancellation.is_cancelled() {
                        return;
                    }
                    completed = completed.saturating_add(1);
                    if let Some(status) = status {
                        summary.record(status);
                    }
                    #[cfg(feature = "warp")]
                    this.release_test_sidecars(&in_flight).await;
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
            if let Ok(done) = this
                .inner
                .operations
                .finish(
                    id,
                    Some(format!(
                        "speed complete · {completed}/{total} · light {} · full {}",
                        summary.reachable, summary.available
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
        let this = self.clone();
        let in_flight = TestInFlight::default();
        // The one-shot path (`latency_current` / `latency_all`) has no operation strip, but it
        // starts the same per-node engines and owes the machine the same release (`ADR-0244`).
        let mut probes = stream::iter(rows.into_iter().map(|row| {
            let this = this.clone();
            let in_flight = in_flight.clone();
            async move {
                let id = row.id;
                in_flight.enter(id).await;
                let _ = this.probe_latency_row(row, CancellationToken::new()).await;
                in_flight.leave(id).await;
            }
        }))
        .buffer_unordered(32);
        while probes.next().await.is_some() {
            #[cfg(feature = "warp")]
            this.release_test_sidecars(&in_flight).await;
        }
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
        #[cfg(feature = "warp")]
        let warp_port = match self
            .ensure_sidecar_for(
                Some(server_id),
                &stored.spec,
                stored.summary.required_backend,
                self.sidecar_hop_for_node(server_id),
                false,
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
        #[cfg(not(feature = "warp"))]
        let warp_port = None;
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
        #[cfg(feature = "warp")]
        if let Some(port) = warp_port.filter(|_| is_warp_spec(&stored.spec)) {
            self.record_warp_colo(server_id, port).await;
            if neko_domain::WARP_SERVICE_SUITE_ENABLED {
                self.record_service_suite(server_id, port, &cancellation)
                    .await;
            }
        }
        // The sidecar this measurement needed goes with it (`ADR-0118`), unless the node is in the
        // plan — in which case `keep` names it and the connect's own tunnel survives the test.
        #[cfg(feature = "warp")]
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
    #[cfg(feature = "warp")]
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
    #[cfg(feature = "warp")]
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
    #[cfg(feature = "warp")]
    async fn persist_live_colo(&self, server_id: ServerId, colo: &str) {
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
    #[cfg(feature = "warp")]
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
                #[cfg(feature = "warp")]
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
        // `cfg`-paired (`ADR-0084`): with the feature on this is filled below, with it off no bridge
        // can exist and the list is empty. The pair, rather than one `let mut` the off-build never
        // mutates, is what keeps the off-build warning-free.
        #[cfg(feature = "warp")]
        let mut sidecar_nodes: Vec<ServerId> = Vec::new();
        #[cfg(not(feature = "warp"))]
        let sidecar_nodes: Vec<ServerId> = Vec::new();
        #[cfg(feature = "warp")]
        let mut name_forwarding_sidecars: Vec<ServerId> = Vec::new();
        #[cfg(not(feature = "warp"))]
        let name_forwarding_sidecars: Vec<ServerId> = Vec::new();
        // `CD-04`/`CD-09`: the hop a **sidecar** carries. Only an AUX sidecar carries one — the
        // Primary's own sidecar dials its node directly, because chaining it through its own
        // `chain-in` would be a loop — and only while a chain is applied (`I2`).
        #[cfg(feature = "warp")]
        let aux_hop = self.chain_hop_for(desired);
        for connection in &desired.connections {
            // `ADR-0248`: a third-level child's sidecar hops into its **parent AUX**, not into the
            // Primary — the parent's own outbound is what carries the Primary hop. `None` for the
            // Primary (chaining it through its own `chain-in` would be a loop) and for every member
            // while no chain is applied. A chained child whose internal port is unknown is refused
            // here rather than started direct.
            #[cfg(feature = "warp")]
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
            //
            // `cfg`-paired rather than an `if` (`ADR-0084`): with the feature off there is no
            // `ensure_sidecar_for` and no `WGx`/`MASQUEx` a build could carry, so the honest statement is
            // "the spec goes to the plan unchanged" rather than a branch that cannot be taken. An
            // attribute on an `if`/`else` alternative is not something rustc accepts, which is why
            // this is two `let`s rather than one expression.
            #[cfg(feature = "warp")]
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
                    if matches!(stored.spec, neko_domain::ServerSpec::Mieru(_)) {
                        name_forwarding_sidecars.push(connection.server_id);
                    }
                    neko_runtime::synthetic_socks_spec(&stored.spec, port)
                }
                None => stored.spec,
            };
            #[cfg(not(feature = "warp"))]
            let spec = stored.spec;
            specs.insert(connection.server_id, spec);
        }
        // Every sidecar outside this plan is released (`ADR-0118`). This is where a node's process
        // stops being needed: the user connected something else, dropped a connection, or ran a test
        // that started one of its own. Doing it here rather than per-operation is what makes the
        // lifetime a property of the **plan** — the one thing that knows what is still in use.
        #[cfg(feature = "warp")]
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

    async fn reload_catalog(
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
    #[cfg(feature = "warp")]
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
    #[cfg(feature = "warp")]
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
    #[cfg(feature = "warp")]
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

/// The resolver (DNS) surface — the decision document's §D7 transaction and §D8 guard.
///
/// Built per call from the same three handles everything else uses, exactly like
/// [`Self::zapret_service`] and for the same reason: they are `Arc` clones, so building the service
/// costs three refcount bumps, and every piece of its state lives in the database — which is what
/// lets a CLI, a TUI and the daemon agree about whether the resolver is on. `runtime` is passed
/// because `doctor` names the runtime plane from it (§D6: the resolver's egress is outside the
/// tunnel by contract, so "TUN is running" and "the resolver works" are not in tension).
impl AppService {
    /// Build the resolver service over this instance's paths, database and runtime.
    #[must_use]
    fn dns_service(&self) -> DnsService {
        DnsService::new(
            self.inner.cfg.paths.clone(),
            self.inner.db.clone(),
            Some(self.inner.runtime.clone()),
        )
    }

    /// The resolver's state, for the header and the modal.
    ///
    /// Never fails, so it can ride inside `status()` without turning a status refresh into a
    /// fallible call: [`DnsService::status`] folds a journal that cannot be read into a message
    /// rather than an error, which is honest — with no journal there is no claim that anything is
    /// applied.
    pub async fn dns_status(&self) -> DnsSnapshot {
        self.dns_service().status().await
    }

    /// Turn the resolver on, as a user action (§D7's nine-step transaction).
    ///
    /// # Errors
    ///
    /// Whatever the transaction's failing step reported. A failure at or after the apply puts the
    /// machine back exactly once before returning, so the caller never has to.
    pub async fn enable_dns(&self) -> Result<DnsSnapshot, PublicError> {
        self.ensure_runtime_free()?;
        let snapshot = self.dns_service().enable().await?;
        self.emit_dns(&snapshot).await;
        Ok(snapshot)
    }

    /// Turn the resolver off, as a user action.
    ///
    /// # Errors
    ///
    /// [`ErrorCode::PermissionDenied`]/[`ErrorCode::TunAuthorizationRequired`] when the system
    /// resolver cannot be put back — in which case the engine is deliberately **not** stopped,
    /// because the machine still points at it.
    pub async fn disable_dns(&self) -> Result<DnsSnapshot, PublicError> {
        self.ensure_runtime_free()?;
        let snapshot = self.dns_service().disable().await?;
        self.emit_dns(&snapshot).await;
        Ok(snapshot)
    }

    /// One pass of the guard, for the boot path and a periodic tick.
    ///
    /// The pass itself never emits — see [`crate::dns::guard`] for why — so the event is raised here,
    /// and **only on a change**: this runs on a five-second loop, and an event per tick would make the
    /// TUI redraw the header twelve times a minute to show the same value.
    ///
    /// # Errors
    ///
    /// Whatever the journal reports, and the restore's own failure when a rollback cannot complete.
    pub async fn dns_guard_once(&self) -> Result<DnsGuardOutcome, PublicError> {
        let outcome = self.dns_service().guard_once().await?;
        if outcome.action != DnsGuardAction::Idle {
            self.emit_dns(&outcome.snapshot).await;
        }
        Ok(outcome)
    }

    /// Bring the resolver back from a background start (iteration 63, `ADR-0166`).
    ///
    /// [`Self::dns_enable`] is the user's key and may ask for elevation; this is the same transaction
    /// with [`neko_platform::elevation::Prompt::Never`], which is what a daemon that has just come up
    /// has to use — and it is the only path that **creates** the container, because the guard can only
    /// restart one that already exists (`dns.rs::guard`).
    ///
    /// # Errors
    ///
    /// Whatever the enable transaction's failing step reported; a start treats each as "not yet".
    pub async fn dns_enable_quiet(&self) -> Result<DnsSnapshot, PublicError> {
        let snapshot = self.dns_service().enable_quiet().await?;
        self.emit_dns(&snapshot).await;
        Ok(snapshot)
    }

    /// What a user runs when the resolver is not doing what they expect.
    ///
    /// Never fails: it reports each question §7.6 lists rather than a verdict, because the value of
    /// the command is telling "the provider is forging answers" apart from "our engine is down".
    pub async fn dns_doctor(&self) -> DnsDoctor {
        self.dns_service().doctor().await
    }

    /// The password the resolver's control interface is protected with, generated on first use.
    ///
    /// # Errors
    ///
    /// [`ErrorCode::IoError`] when it cannot be stored.
    pub fn dns_password(&self) -> Result<String, PublicError> {
        self.dns_service().password()
    }

    /// Publish a resolver state change to every subscriber.
    async fn emit_dns(&self, snapshot: &DnsSnapshot) {
        self.inner
            .events
            .emit(Event::DnsStateChanged {
                snapshot: snapshot.clone(),
            })
            .await;
    }
}

/// The WARP surface: the acquire path, and the sidecar prerequisite.
///
/// Two things live here, and between them they are the whole of what the control layer knows about
/// WARP (`ADR-0117`): the **acquire** operations the `a` modal, the CLI and the API call, and the
/// single hook that makes a `WGx`/`MASQUEx` node connectable. Everything else — connect, test, delete,
/// reorder, pin — is the ordinary server path, because a WARP node **is** an ordinary server.
///
/// The block is behind the `warp` feature (`ADR-0084`), which is why the attribute sits on the `impl`
/// rather than on each method: there is no build in which some of these exist and others do not.
#[cfg(feature = "warp")]
impl AppService {
    /// Build the acquire surface over this instance's handles.
    ///
    /// The actor that owns the sidecars is **not** rebuilt: [`WarpEngineHandle`] lives in [`Inner`]
    /// for the life of the process (`ADR-0080` decision 2), and this is a thin set of file-and-database
    /// operations beside it.
    #[must_use]
    fn warp_acquire(&self) -> WarpAcquire {
        WarpAcquire::new(
            self.inner.cfg.paths.clone(),
            self.inner.db.clone(),
            self.inner.cfg.warp_xray_resolver.clone(),
            self.inner.cfg.app_config.clone(),
        )
    }

    /// Bring the sidecar a **node** is built by up, if it is built by one.
    ///
    /// The pivot's **transparent prerequisite** (`ADR-0117`): a `WGx`/`MASQUEx` node's peer is a local
    /// sidecar this product owns, so reaching that node means making sure the sidecar is running.
    /// Doing it here rather than in the interface is what lets the WARP group be an ordinary group:
    /// `Enter`, `+`, `shift+<n>` and `l`/`s` need no WARP branch anywhere, because the only thing they
    /// call is this, `connect_primary` or `toggle_aux`.
    ///
    /// It takes a **spec**, not a row id, because the spec is the authoritative statement of "this
    /// node is built by that sidecar": it is written when the row is created, it survives the row not
    /// having been read yet, and it is what every data path already has in hand.
    ///
    /// A no-op for every ordinary row: `secrets_from_spec` answers `None` and nothing is read, started
    /// or waited for. That is the whole cost of the hook on a VLESS connect.
    ///
    /// # Errors
    ///
    /// Whatever the actor reports — including [`ErrorCode::WarpEngineUnavailable`] when the engine is
    /// not installed, which is the answer a connect to a `WGx`/`MASQUEx` node on a machine without `xray`
    /// should give.
    #[cfg(feature = "warp")]
    async fn ensure_sidecar_for(
        &self,
        server_id: Option<ServerId>,
        spec: &ServerSpec,
        stored_backend: neko_domain::RequiredBackend,
        hop: Option<ChainHop>,
        is_primary: bool,
    ) -> Result<Option<u16>, PublicError> {
        // One answer for every kind of node: a WARP transport, an AmneziaWG tunnel, or an ordinary
        // node whose **stored** engine needs a sidecar (`ADR-0209`, `ADR-0210`, `ADR-0212`). The
        // question is asked of the spec plus the stored backend, because the spec alone would
        // silently re-engine a compatibility row written before the classifier changed
        // (`ADR-0213`).
        let Some(job) = crate::warp::sidecar_job_for(spec, stored_backend, is_primary) else {
            return Ok(None);
        };
        // The node's own TLS name, when it has one; the actor resolves the other three levels
        // (`ADR-0203`).
        let profile_sni = crate::warp::sni_from_spec(spec);
        // The key is the node's id when the caller has one and the tunnel's address otherwise: both
        // are 1:1 with "which node this sidecar is for", and the actor is idempotent per key.
        let key = server_id
            .map(|id| id.to_string())
            .unwrap_or_else(|| format!("spec:{}:{}", spec.endpoint().host, spec.endpoint().port));
        // The **port comes back** (`ADR-0118`): a node's sidecar listens on an OS-chosen loopback
        // port, so there is nothing to pass down and nothing to collide on. A node that is already up
        // answers with the port it is already listening on.
        let port = self
            .inner
            .warp
            .up_spec(&key, job, hop, profile_sni)
            .await
            .map_err(|error| {
                error.detail(format!(
                    "the sidecar for node {} could not be started; the node was not reached",
                    key
                ))
            })?;
        Ok(Some(port))
    }

    /// The same prerequisite, asked by row id — the shape the two connect paths have in hand.
    ///
    /// # Errors
    ///
    /// As [`Self::ensure_sidecar_for`], plus [`ErrorCode::NotFound`] when the row has vanished between
    /// the caller's compatibility check and this read.
    #[cfg(feature = "warp")]
    pub(crate) async fn ensure_node_sidecar(
        &self,
        server_id: ServerId,
        hop: Option<ChainHop>,
        is_primary: bool,
    ) -> Result<(), PublicError> {
        let stored = self
            .inner
            .db
            .get_server(server_id)
            .await?
            .ok_or_else(|| PublicError::new(ErrorCode::NotFound, "server not found"))?;
        self.ensure_sidecar_for(
            Some(server_id),
            &stored.spec,
            stored.summary.required_backend,
            hop,
            is_primary,
        )
        .await
        .map(|_| ())
    }

    /// The hop a sidecar carries while a chain is **applied** (`CD-04`).
    ///
    /// Read from the runtime's own snapshot: intent lives in `desired.chain` and the `epoch` in
    /// `applied.chain`. `None` when no chain is applied, which is what keeps `chain = off` — and
    /// `S-A`, intent on with no Primary — starting a sidecar identical to the ordinary one (`R3`).
    #[cfg(feature = "warp")]
    fn current_chain_hop(&self) -> Option<ChainHop> {
        let snapshot = self.inner.runtime.snapshot();
        let epoch = snapshot.applied.chain.as_ref()?.epoch;
        let desired = snapshot.desired.as_ref()?;
        let session = desired.chain.as_ref()?;
        // A `chain-in` exists only when a Primary is in the plan (`CD-15`).
        desired.primary()?;
        Some(ChainHop::from_route(
            &ChainRoute::from_session(session),
            epoch,
        ))
    }

    /// The hop a node's sidecar carries under the **applied** plan (`CD-04`).
    ///
    /// `None` for the Primary's own sidecar — it dials its node directly, and chaining it through its
    /// own `chain-in` would be a loop — and for every node when no chain is applied. The connect and
    /// test paths know a node's id but not its role in the plan, so the role is read here;
    /// `load_runtime_specs` reads it from the plan it is compiling instead.
    #[cfg(feature = "warp")]
    fn sidecar_hop_for_node(&self, server_id: ServerId) -> Option<ChainHop> {
        let snapshot = self.inner.runtime.snapshot();
        let is_primary = snapshot
            .desired
            .as_ref()
            .and_then(|desired| desired.primary())
            .is_some_and(|primary| primary.server_id == server_id);
        if is_primary {
            return None;
        }
        self.current_chain_hop()
    }

    /// The hop a plan **being applied** attaches, computed from the plan itself rather than from the
    /// snapshot, because the snapshot still describes the previous apply.
    ///
    /// The `epoch` here is the one currently applied (or `0` when none is). The apply decides the new
    /// one, so a moved `epoch` is reconciled **after** the apply by [`Self::reconcile_chain_sidecars`].
    #[cfg(feature = "warp")]
    pub(crate) fn chain_hop_for(&self, desired: &DesiredRuntime) -> Option<ChainHop> {
        let session = desired.chain.as_ref()?;
        desired.primary()?;
        let epoch = self
            .inner
            .runtime
            .snapshot()
            .applied
            .chain
            .map_or(0, |chain| chain.epoch);
        Some(ChainHop::from_route(
            &ChainRoute::from_session(session),
            epoch,
        ))
    }

    /// The internal `mega-in` port of every third-level child in a plan **about to be applied**
    /// (`ADR-0248`).
    ///
    /// Asked before the sidecars start, because a sidecar-carried child keeps the chain by dialling
    /// that port from inside its own config. The coordinator chooses and remembers; the apply that
    /// follows asks the same allocator with the same memory and therefore sees the same numbers.
    ///
    /// An empty answer is the ordinary case: no chain intent, or no third level.
    ///
    /// # Errors
    ///
    /// [`ErrorCode::PortBusy`] when the `chain-in` window holds no room for another child.
    pub(crate) async fn mega_in_for_sidecars(
        &self,
        desired: &DesiredRuntime,
    ) -> Result<HashMap<u16, u16>, PublicError> {
        if desired.chain.is_none() || desired.mega().next().is_none() {
            return Ok(HashMap::new());
        }
        self.inner.runtime.reserve_mega_in(desired).await
    }

    /// The hop one plan member's sidecar carries (`CD-04`, `ADR-0248`).
    ///
    /// Three answers, and the role — not the position — decides:
    ///
    /// * the **Primary** never hops: chaining it through its own `chain-in` would be a loop;
    /// * a **third-level child** hops into its **parent AUX's** `mega-in`, because the parent's own
    ///   outbound already carries the hop into the Primary;
    /// * an **AUX** hops into the Primary's `chain-in`.
    ///
    /// # Errors
    ///
    /// [`ErrorCode::SidecarUnreachable`] when a chained child has no internal port yet. Starting its
    /// sidecar without one would dial the node directly, outside the chain, and that is the one
    /// outcome the chain track exists to prevent — so the caller treats it as a member that could
    /// not be started, never as a member to start un-hopped.
    #[cfg(feature = "warp")]
    pub(crate) fn member_sidecar_hop(
        &self,
        desired: &DesiredRuntime,
        connection: &RuntimeConnection,
        mega_ins: &HashMap<u16, u16>,
        aux_hop: Option<ChainHop>,
    ) -> Result<Option<ChainHop>, PublicError> {
        let epoch = self
            .inner
            .runtime
            .snapshot()
            .applied
            .chain
            .map_or(0, |chain| chain.epoch);
        member_hop(desired, connection, mega_ins, aux_hop, epoch)
    }

    /// Restart the chained sidecars after an apply whose `epoch` advanced (`CD-09`).
    ///
    /// `up_spec`'s digest covers the `epoch` (`CD-24`), so re-running the start with the new one is
    /// what moves a sidecar the Primary restart left pointing at a listener that is gone. Only the
    /// **AUX** sidecars are reconciled: the Primary's is deliberate and un-chained. Best-effort — a
    /// sidecar that will not restart is logged, not raised — because the apply it belongs to has
    /// already succeeded.
    #[cfg(feature = "warp")]
    async fn reconcile_chain_sidecars(&self, snapshot: &RuntimeSnapshot) {
        if snapshot.applied.chain.is_none() {
            return;
        }
        let Some(hop) = self.current_chain_hop() else {
            return;
        };
        let Some(desired) = snapshot.desired.clone() else {
            return;
        };
        for connection in desired.aux() {
            if let Err(error) = self
                .ensure_node_sidecar(connection.server_id, Some(hop.clone()), false)
                .await
            {
                self.inner
                    .events
                    .log(
                        "debug",
                        format!(
                            "a chained WARP sidecar was not re-started: {}",
                            error.message
                        ),
                    )
                    .await;
            }
        }
    }

    /// The node ids the **current** plan carries, in the spelling the sidecar registry uses.
    #[cfg(feature = "warp")]
    fn plan_sidecar_keys(&self) -> Vec<String> {
        self.inner
            .runtime
            .snapshot()
            .desired
            .map_or_else(Vec::new, |desired| {
                desired
                    .connections
                    .iter()
                    .map(|connection| connection.server_id.to_string())
                    .collect()
            })
    }

    /// Stop every WARP sidecar the plan is **not** using (`ADR-0118`).
    ///
    /// The lifecycle half of the ephemeral-port model: a sidecar exists for a node the plan carries
    /// (or a node a test is measuring right now) and nothing else. Called after every plan apply and
    /// after every test operation, so a latency sweep over twenty rows cannot leave twenty processes
    /// behind — which is what a one-shot `retain` at start-up could never fix.
    ///
    /// Best-effort: a sidecar that refuses to stop is logged, not raised. It holds no port anybody
    /// else can want (the ports are OS-chosen), so the honest answer is a warning rather than a failed
    /// connect.
    /// Release the engines of probes that have finished, keeping the plan's and the running ones'
    /// (`ADR-0244`).
    ///
    /// Called by a sweep after every completion. The raw `retain` rather than
    /// [`Self::retain_warp_sidecars`]: the overlay sync behind that helper is about the **published**
    /// sidecars a user connects through, and a measurement's ephemeral engine is not one of them.
    #[cfg(feature = "warp")]
    async fn release_test_sidecars(&self, in_flight: &TestInFlight) {
        let keep = sidecar_keep_set(self.plan_sidecar_keys(), in_flight.keys().await);
        if let Err(error) = self.inner.warp.retain(keep).await {
            self.inner
                .events
                .log(
                    "debug",
                    format!("a finished probe's sidecar did not stop: {}", error.message),
                )
                .await;
        }
    }

    #[cfg(feature = "warp")]
    async fn retain_warp_sidecars(&self, keep: &[String]) {
        if let Err(error) = self.inner.warp.retain(keep.to_vec()).await {
            self.inner
                .events
                .log(
                    "debug",
                    format!(
                        "a WARP sidecar outside the plan did not stop: {}",
                        error.message
                    ),
                )
                .await;
        }
        // The overlay follows the same boundary: a sidecar that is gone is not a session, and a
        // sidecar that survived is one even when this apply did not start it itself (`ADR-0219`).
        self.sync_live_sidecars(keep).await;
    }

    /// Publish the live facts of the sidecars among `keys` that are still running (`ADR-0219`).
    ///
    /// The actor, not the caller, is the authority: an entry in `keep` that has already exited is
    /// absent here, which is what removes a claim about a session that no longer exists. The overlay
    /// itself is in memory and has no revision; the observed code is written to the row through
    /// [`Self::persist_live_colo`], which pays one database write only when it changed.
    #[cfg(feature = "warp")]
    async fn sync_live_sidecars(&self, keys: &[String]) {
        let Ok(live) = self.inner.warp.live_ports(keys.to_vec()).await else {
            return;
        };
        let entries: Vec<neko_domain::ServerLive> = live
            .into_iter()
            .filter_map(|sidecar| {
                // Keys are a node id for every connect and every plan (the one exception is the
                // acquire panel's `spec:`/`scan:` probes, which are not rows and must not publish).
                let server_id = sidecar.key.parse().ok()?;
                Some(neko_domain::ServerLive {
                    server_id,
                    via: sidecar.via,
                    colo: sidecar.colo,
                })
            })
            .collect();
        // The observation is a measurement of the session, so it belongs on the row as well: losing
        // it on disconnect is what made the table fall back to an older code (`ADR-0219`). The write
        // is skipped unless the code changed since this process last wrote it, so a healthy session
        // costs nothing on the 20 s pass.
        for entry in &entries {
            if let Some(colo) = entry.colo.as_deref() {
                self.persist_live_colo(entry.server_id, colo).await;
            }
        }
        if self.inner.catalog.set_live(entries.clone()).await {
            self.inner.events.emit(Event::ServerLive { entries }).await;
        }
    }

    /// Re-read the labelled group's catalogue after a row write, and tell the interface.
    ///
    /// `add_generated`/`add_import` write a `servers` row straight through `neko-store`, and what the
    /// interface reads is the service's **catalogue cache** — a cache [`Self::catalog`] only refills
    /// when the *active* group changes or when a mutating operation asks for it. A row write from the
    /// `a` modal is neither. So the node the modal had just created stayed out of the table until the
    /// user switched groups and back.
    ///
    /// Reloading here also emits [`neko_domain::Event::CatalogInvalidated`], which is the ordinary way
    /// the interface learns a group's contents moved — so a remote client is told without another
    /// round trip, and an embedded one before the next frame.
    ///
    /// Silent on failure: the row is written either way, and failing an acquire because a *cache*
    /// could not be refilled would report a write that succeeded as one that did not.
    #[cfg(feature = "warp")]
    async fn reload_warp_group(&self) {
        let Ok(groups) = self.inner.db.list_groups().await else {
            return;
        };
        let Some(group) = groups.iter().find(|group| group.warp_label) else {
            return;
        };
        let _ = self.reload_catalog(group.id, CatalogReason::Mutation).await;
    }

    /// What this machine can acquire, and what it already has (`GET /v1/warp`).
    ///
    /// # Errors
    ///
    /// Whatever the database reports. An engine that does not resolve is not an error — "xray is not
    /// installed" is the answer the caller asked for.
    pub async fn warp_status(&self) -> Result<crate::warp::WarpStatus, PublicError> {
        self.warp_acquire().status().await
    }

    /// Register a device and write it as an ordinary MASQUE node.
    ///
    /// The terms gate is the **caller's**: `POST /v1/warp/setup` refuses before this runs and the CLI
    /// checks its own `--accept-tos`, so there is no flag to thread here. Registering a device accepts
    /// Cloudflare's terms and the acceptance is the user's (handbook §11.4).
    ///
    /// # Errors
    ///
    /// Whatever the registration or the row write reports.
    pub async fn warp_setup(&self, via: Option<&str>) -> Result<WarpSetup, PublicError> {
        self.ensure_runtime_free()?;
        let setup = self.warp_acquire().setup(via).await?;
        self.reload_warp_group().await;
        Ok(setup)
    }

    /// Register a fresh Cloudflare device and write it as a self-contained node (`ADR-0101`).
    ///
    /// # Errors
    ///
    /// [`ErrorCode::WarpTosRequired`] before any request leaves the machine, plus whatever the
    /// registration or the row write reports.
    pub async fn warp_profile_add_generated(
        &self,
        transport: WarpTunnelKind,
        via: Option<&str>,
        accept_tos: bool,
    ) -> Result<WarpProfileAdded, PublicError> {
        self.ensure_runtime_free()?;
        // The gate, and the only copy of it on this path. The TUI's add modal, the HTTP handler and
        // any future caller all arrive here, so a second check anywhere else would be a second rule to
        // keep in step — and the one that drifted would be the one that let a request out. Registering
        // a device accepts Cloudflare's terms, and the acceptance is the user's (handbook §11.4): a
        // default of `true` anywhere would be this code accepting on their behalf, so nothing leaves
        // the machine until the flag is set. The CLI keeps its own `require_tos` because it calls the
        // acquire surface directly, one layer below this.
        require_warp_tos(accept_tos)?;
        let added = self.warp_acquire().add_generated(transport, via).await?;
        // The row was written through the ordinary insert; the group's readers hear it the ordinary
        // way.
        self.reload_warp_group().await;
        Ok(added)
    }

    /// Add a node from a `wg-quick`/`AmneziaWG` `.conf` on this machine (`ADR-0100`).
    ///
    /// # Errors
    ///
    /// [`ErrorCode::ParseFailed`] for a file that is not a config,
    /// [`ErrorCode::WarpProfileImportRejected`] for one that is not a WARP profile, and
    /// [`ErrorCode::NotFound`] when the path does not exist.
    pub async fn warp_profile_add_import(
        &self,
        path: &Path,
    ) -> Result<WarpProfileAdded, PublicError> {
        self.ensure_runtime_free()?;
        let added = self.warp_acquire().add_import(path).await?;
        self.reload_warp_group().await;
        Ok(added)
    }

    /// Forget this machine's WARP material: the labelled group, its nodes, and the legacy files.
    ///
    /// Answers how many nodes went with it, so the caller can report something more useful than
    /// "done".
    ///
    /// # Errors
    ///
    /// Whatever the database reports.
    pub async fn warp_forget(&self) -> Result<usize, PublicError> {
        self.ensure_runtime_free()?;
        let removed = self.warp_acquire().forget().await?;
        self.reload_warp_group().await;
        Ok(removed)
    }

    /// The devices the acquire panel can combine with a measured endpoint (`ADR-0217`).
    ///
    /// # Errors
    ///
    /// Whatever the store reports.
    pub async fn warp_devices(&self) -> Result<Vec<neko_domain::WarpDeviceSummary>, PublicError> {
        self.warp_acquire().list_devices().await
    }

    /// Register a fresh Cloudflare device and store it without writing a node (`ADR-0217`).
    ///
    /// # Errors
    ///
    /// [`ErrorCode::WarpTosRequired`] before any request leaves the machine, plus the registration
    /// and the store.
    pub async fn warp_device_create(
        &self,
        transport: WarpTunnelKind,
        via: Option<&str>,
        accept_tos: bool,
    ) -> Result<neko_domain::WarpDeviceSummary, PublicError> {
        require_warp_tos(accept_tos)?;
        self.warp_acquire().create_device(transport, via).await
    }

    /// Store a device from a `.conf` without writing a node (`ADR-0217`).
    ///
    /// # Errors
    ///
    /// As [`Self::warp_profile_add_import`], plus the store.
    pub async fn warp_device_import(
        &self,
        path: &Path,
    ) -> Result<neko_domain::WarpDeviceSummary, PublicError> {
        self.warp_acquire().import_device(path).await
    }

    /// Delete a device row and its measurements. Nodes are snapshots and stay (`ADR-0217`).
    ///
    /// # Errors
    ///
    /// Whatever the store reports.
    pub async fn warp_device_delete(&self, id: &str) -> Result<(), PublicError> {
        self.warp_acquire().delete_device(id).await
    }

    /// The measured endpoints of one device, best first within each colo class.
    ///
    /// # Errors
    ///
    /// Whatever the store reports; an unknown device is `NotFound`.
    pub async fn warp_endpoints(
        &self,
        device_row_id: &str,
    ) -> Result<Vec<neko_domain::WarpEndpointSummary>, PublicError> {
        self.warp_acquire().endpoints(device_row_id).await
    }

    /// Stop an in-flight acquire-panel scan (`ADR-0217`).
    ///
    /// The scan checks the flag between candidates and stops every `scan:` sidecar on its way out;
    /// this call itself returns immediately so the interface remains responsive.
    pub fn warp_scan_cancel(&self) {
        #[cfg(feature = "warp")]
        self.inner
            .warp_scan_cancel
            .store(true, std::sync::atomic::Ordering::SeqCst);
    }

    /// Measure one small batch of endpoint candidates for a device and store what answered.
    ///
    /// The order is the global shuffle of [`neko_runtime::warp::scan::ScanSpace`]; `round` is how
    /// many batches this panel has already measured, so "next" resumes instead of repeating. Each
    /// candidate is a real sidecar through the product's own `up_spec` with a one-endpoint pin, one
    /// `cdn-cgi/trace` for colo and latency, then the sidecar is stopped. A candidate that did not
    /// answer is not stored.
    ///
    /// # Errors
    ///
    /// [`ErrorCode::NotFound`] for an unknown device,
    /// [`ErrorCode::InvalidArgument`] for a `MASQUE` device (this iteration scans `WireGuard` only), and
    /// the store's errors. A failed candidate is not an error.
    #[cfg(feature = "warp")]
    pub async fn warp_scan_endpoints(
        &self,
        device_row_id: &str,
        batch: usize,
        seed: u64,
        round: usize,
        clear: bool,
    ) -> Result<Vec<neko_domain::WarpEndpointSummary>, PublicError> {
        let acquire = self.warp_acquire();
        let (record, secrets) = acquire.device_material(device_row_id).await?;
        let WarpSecrets::WireGuard(material) = &secrets else {
            return Err(PublicError::new(
                ErrorCode::InvalidArgument,
                "MASQUE endpoint scanning is not part of this build",
            )
            .detail(
                "the endpoint pool is a WireGuard measurement; a MASQUE device has two fixed \
                 addresses and is scanned by a later step (ADR-0217)",
            ));
        };
        // `clear` belongs to a scan that will actually run: erasing a MASQUE device's rows before
        // refusing would be a write the user did not ask for.
        if clear {
            acquire
                .clear_measurements(&record.summary.device_id)
                .await?;
        }
        let ports = if material.account.endpoint_ports.is_empty() {
            neko_runtime::warp::wgconf::REGISTERED_ENDPOINT_PORTS.to_vec()
        } else {
            material.account.endpoint_ports.clone()
        };
        let mut space = neko_runtime::warp::scan::ScanSpace::for_device(&ports, seed);
        let mut candidates = Vec::new();
        for _ in 0..=round {
            candidates = space.next_batch(batch);
        }
        self.inner
            .warp_scan_cancel
            .store(false, std::sync::atomic::Ordering::SeqCst);
        let mut measured = Vec::new();
        let mut keys: Vec<String> = Vec::new();
        for candidate in candidates {
            if self
                .inner
                .warp_scan_cancel
                .load(std::sync::atomic::Ordering::SeqCst)
            {
                break;
            }
            let key = format!("scan:{}:{}", record.summary.device_id, candidate.label());
            keys.push(key.clone());
            let pinned = pin_candidate(&secrets, &candidate);
            let port = match self
                .inner
                .warp
                .up_spec(&key, SidecarJob::Warp(Box::new(pinned)), None, None)
                .await
            {
                Ok(port) => port,
                Err(error) => {
                    tracing::debug!(target: "warp", endpoint = %candidate.label(), message = %error.message, "scan candidate did not tunnel");
                    let _ = self.inner.warp.stop_keys(vec![key]).await;
                    jitter().await;
                    continue;
                }
            };
            let socks: std::net::SocketAddr = ([127, 0, 0, 1], port).into();
            let report = probe(&key, socks, now_ms()).await;
            // Only a real tunnel with an answer is listed (`ADR-0217`): an edge that answered but
            // reported `warp=off` did not carry the device, and a candidate nobody reached has no
            // ping to rank. This is the whole filter — the expensive service suite belongs to the
            // tester, not to an acquisition scan.
            if report.verdict.is_tunnelled()
                && let Some(latency_ms) = report.latency_ms
            {
                measured.push(neko_domain::WarpEndpointSummary {
                    address: candidate.address.clone(),
                    port: candidate.port,
                    colo: report.colo.clone(),
                    latency_ms: Some(latency_ms),
                    measured_at_ms: now_ms(),
                });
            }
            let _ = self.inner.warp.stop_keys(vec![key]).await;
            jitter().await;
        }
        // A cancel that landed between candidates leaves every remaining key stopped; the sweep is
        // idempotent, so doing it again is the safe way to cover an early return.
        let _ = self.inner.warp.stop_keys(keys).await;
        acquire
            .record_measurements(
                &record.summary.device_id,
                &measured,
                Some(&seed.to_string()),
            )
            .await?;
        acquire.endpoints(device_row_id).await
    }

    /// Write one node from a device and one measured endpoint (`ADR-0217`).
    ///
    /// # Errors
    ///
    /// [`ErrorCode::WarpEndpointDuplicate`] when that pair already has a node, plus the store's.
    pub async fn warp_accept_endpoint(
        &self,
        device_row_id: &str,
        endpoint: neko_domain::WarpEndpointSummary,
    ) -> Result<WarpProfileAdded, PublicError> {
        let added = self
            .warp_acquire()
            .accept_endpoint(device_row_id, &endpoint)
            .await?;
        self.reload_warp_group().await;
        Ok(added)
    }
}

/// Whether a spec is a Cloudflare WARP tunnel.
///
/// The `colo` and the `svc` badge are facts about a WARP endpoint, and `warp_port` is not the gate:
/// `ensure_sidecar_for` answers for an ordinary `lx` node and an `AmneziaWG` tunnel too (`ADR-0209`,
/// `ADR-0212`). A trace through an ordinary proxy would report the proxy provider's edge and put a
/// meaningless code on the row, and the service suite would spend nine probes on a node whose table
/// has no `svc` column by construction (`ADR-0215`, `ADR-0218`).
#[cfg(feature = "warp")]
fn is_warp_spec(spec: &neko_domain::ServerSpec) -> bool {
    matches!(
        spec,
        neko_domain::ServerSpec::Wg(_) | neko_domain::ServerSpec::Masque(_)
    )
}

/// Pin one candidate: the device's account with exactly this address and port.
///
/// A one-entry `endpoint_ports` is the documented "dial exactly this" form of
/// [`neko_runtime::warp::attempts_for`], so the start loop cannot replace the measured endpoint with
/// a random draw (`ADR-0217`).
#[cfg(feature = "warp")]
fn pin_candidate(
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
#[cfg(feature = "warp")]
async fn jitter() {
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
/// Gated with its only caller (`ADR-0084`).
#[cfg(feature = "warp")]
fn require_warp_tos(accept_tos: bool) -> Result<(), PublicError> {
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

impl AppService {
    /// `disconnect_primary`: drop the Primary role and keep everything else (handbook §7.3 OFF п.1,
    /// ADR-0064).
    ///
    /// Exists because the handbook's `OFF` needs the alternative to "restore the previous Primary" to
    /// be *drop the role*, and the product had no such method: `stop_runtime` tears the whole plan
    /// down, AUX listeners included, which is a coarser operation than "stop pointing the user at
    /// this one server".
    ///
    /// It used to be written as [`Self::toggle_aux`] called on the Primary's own id, because that
    /// method's removal branch was role-blind and therefore did the right thing by accident. It no
    /// longer is: `toggle_aux` now reads the **non-primary** entry, so handing it the Primary's id is
    /// an *add* — and an add of a server that holds the Primary role is `M-9`'s refusal. Dropping the
    /// role is its own operation with its own body.
    ///
    /// Auxiliary listeners pointed at other servers survive, which is what the handbook's `OFF` wants:
    /// this is about the Primary, not about the user's other channels. The chain **intent** survives
    /// too (`CD-16`), because the session's port and password are fixed and a disconnect is not a
    /// decision to leave chain mode — which is exactly what `M-8` tells the user.
    ///
    /// # The Primary may be the only connection
    ///
    /// A plan whose only member is the Primary cannot become an empty plan: `DesiredRuntime::normalize`
    /// refuses `socks_enabled` with no connections. So the runtime is **stopped** rather than handed a
    /// plan the coordinator must reject, which is also what the user means by disconnecting the last
    /// thing they had connected.
    ///
    /// # Errors
    ///
    /// Whatever [`Self::apply_runtime`] returns, and [`Self::stop_runtime`]'s when the Primary was the
    /// only connection. A machine that has no Primary is not a failure: it answers with the current
    /// snapshot.
    pub async fn disconnect_primary(&self) -> Result<RuntimeSnapshot, PublicError> {
        self.ensure_runtime_free()?;
        // `D-05`: dropping the Primary is a read-modify-write of the connection list.
        let _move = self.inner.move_gate.lock().await;
        let current = self.inner.runtime.snapshot();
        let Some(primary) = current
            .desired
            .as_ref()
            .and_then(|desired| desired.primary())
            .map(|connection| connection.server_id)
        else {
            return Ok(current);
        };
        let profile = self.plan_profile().await?;
        let conns: Vec<RuntimeConnection> = current
            .desired
            .as_ref()
            .map(|desired| desired.connections.as_slice())
            .unwrap_or_default()
            .iter()
            .filter(|connection| !(connection.primary && connection.server_id == primary))
            .cloned()
            .collect();
        if conns.is_empty() {
            return self.stop_runtime().await;
        }
        let desired = DesiredRuntime {
            generation: current.applied.generation.saturating_add(1),
            profile_id: profile.id,
            socks_enabled: true,
            tun_enabled: current.desired.as_ref().is_some_and(|d| d.tun_enabled),
            // Dropping the Primary leaves its own exit behind: an AUX TUN is untouched by this key,
            // and a Primary TUN has nothing to bridge through once the role is gone, which is what
            // `normalize` reads as "the plane came down with its channel".
            tun_aux_port: carried_tun_target(&current),
            connections: conns,
            chain: current
                .desired
                .as_ref()
                .and_then(|desired| desired.chain.clone()),
        };
        self.apply_runtime(desired, profile).await
    }

    /// The plan left after a group's nodes are removed: the survivors and whether the Primary went.
    ///
    /// Pure so the dependency walk can be asserted without a runtime: a third-level child names its
    /// parent by **port**, and the port of a removed parent is the only link the plan carries. The walk
    /// repeats because a child can itself be a parent one level further down.
    fn reduce_group_connections(
        connections: &[RuntimeConnection],
        group_nodes: &std::collections::HashSet<ServerId>,
    ) -> (Vec<RuntimeConnection>, bool) {
        let mut removed_ports = std::collections::HashSet::new();
        let mut kept = Vec::with_capacity(connections.len());
        let mut primary_removed = false;
        for connection in connections {
            if group_nodes.contains(&connection.server_id) {
                primary_removed |= connection.primary;
                if let Some(port) = connection.socks_port {
                    removed_ports.insert(port);
                }
            } else {
                kept.push(connection.clone());
            }
        }
        loop {
            let mut changed = false;
            let mut survivors = Vec::with_capacity(kept.len());
            for connection in kept {
                let orphan = connection
                    .parent_port
                    .is_some_and(|port| removed_ports.contains(&port));
                if orphan {
                    if let Some(port) = connection.socks_port {
                        removed_ports.insert(port);
                    }
                    changed = true;
                } else {
                    survivors.push(connection);
                }
            }
            kept = survivors;
            if !changed {
                break;
            }
        }
        (kept, primary_removed)
    }

    /// Close one group: disconnect every node in it and every plan entry that depends on one.
    ///
    /// `w`/`z` asked to "close" a live group must mean that, not only "hide the row". The two are
    /// different operations and the interface asks which one; this is the first (`ADR-0252`).
    ///
    /// # What depends on a group's node
    ///
    /// * A **Primary** carries the whole plan. Removing it stops the runtime rather than leaving
    ///   channels dialling a role that no longer exists.
    /// * A third-level child names its parent by **port** (`parent_port`), and a port is not a
    ///   server id: the dependency is resolved here, where the plan is, by removing a child whose
    ///   `parent_port` belonged to a removed AUX. The walk repeats, because a child can itself carry
    ///   one more level.
    /// * An AUX TUN whose channel was removed loses its target; the plane is taken down with it
    ///   rather than pointed at a dead port.
    ///
    /// # Errors
    ///
    /// Whatever the store or [`Self::apply_runtime`] reports.
    pub async fn close_group(&self, group_id: GroupId) -> Result<RuntimeSnapshot, PublicError> {
        self.ensure_runtime_free()?;
        let _move = self.inner.move_gate.lock().await;
        let profile = self.plan_profile().await?;
        let current = self.inner.runtime.snapshot();
        let (_, rows) = self.inner.db.list_summaries(group_id).await?;
        let mut group_nodes = rows
            .into_iter()
            .map(|row| row.id)
            .collect::<std::collections::HashSet<_>>();
        let Some(desired) = current.desired.clone() else {
            return Ok(current);
        };
        // The plan records the group at connect time, so it can also name the group for a row the
        // store has since moved or removed. Both answers are "a node of this group" for the purpose
        // of closing it.
        group_nodes.extend(
            desired
                .connections
                .iter()
                .filter(|connection| connection.group_id == group_id)
                .map(|connection| connection.server_id),
        );
        if group_nodes.is_empty() {
            return Ok(current);
        }
        let (connections, primary_removed) =
            Self::reduce_group_connections(&desired.connections, &group_nodes);
        if primary_removed || connections.is_empty() {
            return self.stop_runtime().await;
        }
        let surviving_ports = connections
            .iter()
            .filter_map(|connection| connection.socks_port)
            .collect::<std::collections::HashSet<_>>();
        let tun_aux_port = desired
            .tun_aux_port
            .filter(|port| surviving_ports.contains(port));
        let tun_enabled = desired.tun_enabled
            && (tun_aux_port.is_some() || connections.iter().any(|connection| connection.primary));
        self.apply_runtime(
            DesiredRuntime {
                generation: current.applied.generation.saturating_add(1),
                profile_id: profile.id,
                socks_enabled: desired.socks_enabled,
                tun_enabled,
                tun_aux_port,
                connections,
                chain: desired.chain,
            },
            profile,
        )
        .await
    }

    /// The server holding the Primary role, if any — the one place this answer is produced.
    #[must_use]
    pub fn current_primary(&self) -> Option<ServerId> {
        self.inner
            .runtime
            .snapshot()
            .desired
            .as_ref()
            .and_then(|desired| desired.primary())
            .map(|connection| connection.server_id)
    }
}

/// The raw-tier (zapret) surface — handbook §9.1 and §15.
///
/// Every method builds a [`ZapretService`] over the same three handles the rest of `AppService` uses
/// rather than storing one. Two reasons, and the first is not style: `ZapretService` owns a TLS
/// client for the §9.4 tester, so a stored one would make every process pay for a prober it may
/// never use; and the three handles are `Arc` clones, so building it per call costs three refcount
/// bumps. Nothing here is stateful between calls — the active strategy and the engine snapshot live
/// in the database, which is what makes a CLI, a TUI and the daemon agree.
///
/// `enable`/`disable` reach the engine **only** through `RuntimeHandle::zapret_apply`, which is where
/// §1 п.11's exclusion against the TUN plane is enforced. A method here that started the engine
/// itself would be able to put the raw tier up while a TUN profile was already capturing — the
/// combination ADR-0030 refuses on every platform.
impl AppService {
    /// Build the zapret service over this instance's paths, database and runtime.
    ///
    /// # Errors
    ///
    /// [`ErrorCode::Internal`] when the tester's TLS backend cannot be initialised, which is a
    /// defect in the build rather than anything about the user's machine.
    pub(crate) fn zapret_service(&self) -> Result<ZapretService, PublicError> {
        ZapretService::new(
            self.inner.cfg.paths.clone(),
            self.inner.db.clone(),
            self.inner.runtime.clone(),
            self.inner.cfg.app_config.socks_port,
            self.inner.cfg.zapret_runtime.clone(),
        )
    }

    /// Every strategy in every zapret group, with the active one marked.
    ///
    /// An empty catalog is the state a fresh install is in and is not an error: the TUI renders it
    /// as an empty list, which is what makes "no strategies installed yet" distinguishable from
    /// "the subsystem is broken".
    ///
    /// # Errors
    ///
    /// Whatever the store reports when the catalog cannot be read.
    pub async fn zapret_catalog(&self) -> Result<ZapretCatalog, PublicError> {
        self.zapret_service()?.catalog().await
    }

    /// The engine's own reported state — status, pid, generation and last error.
    ///
    /// # Errors
    ///
    /// Whatever the store reports when the snapshot cannot be read.
    pub async fn zapret_engine(&self) -> Result<ZapretEngineSnapshot, PublicError> {
        self.zapret_service()?.engine_snapshot().await
    }

    /// Bring `selector`'s strategy up, replacing whatever was active.
    ///
    /// Switching strategies is one call rather than a stop followed by a start, so there is no
    /// window in which the machine is unprotected between two activations.
    ///
    /// # Errors
    ///
    /// As [`ZapretService::enable`]: [`ErrorCode::NotFound`]/[`ErrorCode::InvalidArgument`] for an
    /// ambiguous or unknown selector, [`ErrorCode::ZapretCapabilityUnsupported`] for a strategy this
    /// platform's tier cannot express, [`ErrorCode::ZapretMutualExclusionTun`] when the TUN plane is
    /// live, and [`ErrorCode::ZapretEngineUnavailable`] when the engine is not installed.
    pub async fn zapret_enable(&self, selector: &str) -> Result<ZapretEnableOutcome, PublicError> {
        self.ensure_runtime_free()?;
        self.zapret_service()?.enable(selector).await
    }

    /// Enable the raw tier without choosing a strategy, after verifying its placement can serve.
    ///
    /// The TUI's `z` reaches this. It is what "zapret mode" means under the container placement: the
    /// tier is on, the container-router subsystem has been checked, and no strategy is steering until
    /// the user starts one. The virtual group's presence follows this, so arming is also what makes
    /// the strategies reachable.
    ///
    /// # Errors
    ///
    /// As [`ZapretService::arm`]: [`ErrorCode::UnsupportedEnvironment`] when the container tier cannot
    /// serve, carrying [`ZapretExitStatus::advice`] as the message.
    pub async fn zapret_arm(&self) -> Result<ZapretArmOutcome, PublicError> {
        self.ensure_runtime_free()?;
        let service = self.zapret_service()?;
        // The user asked for the tier, and a stopped carrier is a state the product can repair
        // itself (`ADR-0150`): bring it up before the gate reads it, so `z` does not refuse with
        // advice the user cannot run. Best effort — a machine that cannot be repaired reaches the
        // same refusal it always did, from the readiness report below.
        service.ensure_carrier().await;
        service.arm().await
    }

    /// [`Self::zapret_enable`] with the exit published on `port` rather than on the first free one.
    ///
    /// The TUI's `shift+<n>` reaches this: the digit names a slot, [`zapret::exit_slot_port`] turns it
    /// into a port, and the port is passed through here so the caller never spells a port range out.
    ///
    /// # The slot is freed first, whichever writer holds it
    ///
    /// One pool has two writers (`ADR-0047`), so the slot a digit names may be occupied by a SOCKS
    /// connection rather than by another exit. `ZapretService` cannot move a connection — the desired
    /// runtime belongs to this service — so it can only refuse, and it does
    /// ([`ZapretService::exit_up`]). The displacement therefore happens here, and it is the exact
    /// mirror of what [`Self::toggle_aux`] does for an exit on the slot: the occupant leaves, then the
    /// new one starts. "Slot 3 is the third AUX channel" is then true for both keys, which is what
    /// makes the pool one pool from the user's side rather than only in the allocation code.
    ///
    /// The post-condition is checked rather than assumed: if the slot is still held after the release
    /// the call fails with a message naming the holder, instead of proceeding into the refusal in
    /// `exit_up` and reporting a collision one layer away from its cause.
    ///
    /// # Errors
    ///
    /// As [`Self::zapret_enable`], plus [`ErrorCode::InvalidArgument`] when `port` is outside the exit
    /// range — which is a real refusal rather than a formality, because the range abuts two others the
    /// product also owns — and [`ErrorCode::RuntimeConflict`] when the slot cannot be freed.
    pub async fn zapret_enable_at(
        &self,
        selector: &str,
        port: Option<u16>,
    ) -> Result<ZapretEnableOutcome, PublicError> {
        self.ensure_runtime_free()?;
        if let Some(port) = port
            && let Some(holder) = runtime_port_holder(Some(&self.inner.runtime), port)
        {
            // The gate-free body: this call is one step of a longer operation (freeing the slot,
            // then starting the exit container) and must not take the move gate, which a public
            // move may be holding. The snapshot gate was checked at the top of this function.
            self.toggle_aux_locked(holder, Some(port)).await?;
            if let Some(still) = runtime_port_holder(Some(&self.inner.runtime), port) {
                return Err(PublicError::new(
                    ErrorCode::RuntimeConflict,
                    format!("AUX slot {port} is still served by a SOCKS connection"),
                )
                .detail(format!(
                    "server {still} could not be taken off the slot, so an exit published there \
                     would collide with it"
                )));
            }
        }
        self.zapret_service()?.enable_at(selector, port).await
    }

    /// Which container exits exist, and whether this machine could start one.
    ///
    /// The `m` window's AUX list reads this to show a strategy beside the local port it is reachable
    /// on. A machine with no container runtime is **not** an error: [`ZapretExitStatus::guidance`]
    /// says what to install, and an empty list beside that guidance is the honest answer.
    ///
    /// # Errors
    ///
    /// [`ErrorCode::ExternalProcessFailed`] when a runtime is present but its daemon refuses to list
    /// containers.
    pub async fn zapret_exits(&self) -> Result<ZapretExitStatus, PublicError> {
        let mut status = self.zapret_service()?.exit_status().await?;
        self.publish_exit_ports(&mut status).await;
        Ok(status)
    }

    /// Make the host's publication match the exits, and stamp the answer on the rows.
    ///
    /// This runs on the **read** path on purpose. A shared exit's port publication is derived state —
    /// the container can outlive this process, the daemon can restart, the machine can change networks —
    /// so the honest place to bring it up to date is the read every surface makes, not a one-off step
    /// beside the `shift+-` handler that would leave a stale forwarder behind after a restart. It costs
    /// one bind per shared port per read in the steady state, and the publisher short-circuits that.
    ///
    /// The two fields it fills are the reachability fact rather than the intent: `share_lan` on a row
    /// says what the **container** was asked for, and on Windows that is a wildcard inside a WSL2 VM
    /// that no other device can reach. See [`ZapretExitRow::lan_endpoint`].
    async fn publish_exit_ports(&self, status: &mut ZapretExitStatus) {
        let ports: Vec<u16> = status
            .exits
            .iter()
            .filter(|row| row.share_lan && row.running && row.is_transport())
            .filter_map(|row| row.host_port)
            .collect();
        let published = self.inner.exit_lan.reconcile(&ports).await;
        for row in &mut status.exits {
            if !row.share_lan {
                continue;
            }
            let Some(port) = row.host_port else {
                continue;
            };
            if let Some(publication) = published.get(&port) {
                row.lan_endpoint = publication.endpoint.clone();
                row.lan_error = publication.error.clone();
            }
        }
    }

    /// Stop the exits `target` names, and report which containers went.
    ///
    /// The TUI's `+` reaches this to turn a strategy back off. It is deliberately *not*
    /// [`Self::zapret_disable`]: several exits can run at once (Р9), one per AUX channel, so stopping
    /// the one under the cursor must not stop the others — `disable` remains the "tear the whole raw
    /// tier down" action it has always been.
    ///
    /// # Errors
    ///
    /// [`ErrorCode::UnsupportedEnvironment`] when there is no container runtime — which a caller
    /// turning a strategy off should read as success, because an exit that cannot exist is not
    /// running — and [`ErrorCode::ExternalProcessFailed`] when the daemon refuses a removal.
    pub async fn zapret_exit_down(
        &self,
        target: &ZapretExitTarget,
    ) -> Result<Vec<String>, PublicError> {
        self.ensure_runtime_free()?;
        self.zapret_service()?.exit_down(target).await
    }

    /// Turn an exit's LAN sharing on or off, re-creating its container on the same port.
    ///
    /// The TUI's `shift+-` reaches this. It is *not* [`Self::zapret_exit_down`] and not
    /// [`Self::zapret_enable_at`]: the exit must already be running (a share key does not connect),
    /// and the port must not move (a client already pointed at it keeps working).
    ///
    /// # Errors
    ///
    /// [`ErrorCode::NotFound`] when no exit runs `selector`'s strategy, and otherwise as
    /// [`ZapretService::exit_share`].
    pub async fn zapret_exit_lan(
        &self,
        selector: &str,
        lan: bool,
    ) -> Result<ZapretExit, PublicError> {
        self.ensure_runtime_free()?;
        self.zapret_service()?.exit_share(selector, lan).await
    }

    /// Take the raw tier down and clear the active marker with it.
    ///
    /// Succeeds when nothing was running, which is what makes a `Disable` after a crash — or before
    /// anything was ever enabled — not an error, and what lets the TUI's `z` toggle be idempotent.
    ///
    /// # Errors
    ///
    /// Only when a running engine cannot be reaped.
    pub async fn zapret_disable(&self) -> Result<ZapretEngineSnapshot, PublicError> {
        self.ensure_runtime_free()?;
        self.zapret_service()?.disable().await
    }

    /// Sweep §9.4's connectivity probe over the catalog, from `start_strategy` down, as one
    /// operation.
    ///
    /// # Why this is a sweep and not a loop of reads
    ///
    /// A verdict is only about a strategy if the request met the engine running it. Since the engine
    /// moved into a container exit (ADR-0044) that means entering the exit that runs the strategy,
    /// which `ZapretService::sweep_step` does — so a sweep is a walk over measurements that each
    /// establish their own path, not a loop of reads over a shared one. The history matters here: the
    /// sweep used to *arm* each strategy through `enable` because the engine was a host process and
    /// arming it was the only way to get it into the path. That is no longer what arming means, and
    /// doing both was how a sweep came to leak a container per strategy and turn the tier off on its
    /// way out.
    ///
    /// # What it leaves behind
    ///
    /// Nothing. A step measures through an exit it starts and tears down, so the tier, the exits that
    /// were already running and the engine's own record are exactly as the sweep found them — the
    /// results are persisted per strategy (migration `0006`) precisely so that acting on them is a
    /// separate, deliberate act. A cancelled sweep leaves the same nothing.
    ///
    /// # Why an operation rather than a spawned task in the caller
    ///
    /// Handbook §9.4 specifies `Test` as an asynchronous `OperationKind::ZapretTest` with progress
    /// through `OperationProgress`, and the shape earns its keep here: the sweep is minutes long, it
    /// must be cancellable, and its progress belongs on the footer that already renders latency and
    /// speed tests. It also gets the mutual exclusion for free — `begin_test` refuses a second sweep
    /// on the same scope — which matters because each step occupies an exit and a published port.
    ///
    /// # Errors
    ///
    /// * [`ErrorCode::NotFound`] when the catalog is empty, or when `start_strategy` is not in it.
    /// * [`ErrorCode::TestBusy`] when a sweep is already running.
    pub async fn start_zapret_test_from(
        &self,
        start_strategy: Option<ZapretStrategyId>,
    ) -> Result<OperationSnapshot, PublicError> {
        let catalog = self.zapret_service()?.catalog().await?;
        let selectors = zapret_sweep_selectors(&catalog, start_strategy)?;
        let total = u64::try_from(selectors.len()).unwrap_or(u64::MAX);
        let (snapshot, cancellation) = self
            .inner
            .operations
            .begin_test(
                OperationKind::ZapretTest,
                ZAPRET_SWEEP_SCOPE,
                Some(total),
                Some(format!(
                    "zapret · {total} strateg{} from the cursor down",
                    if total == 1 { "y" } else { "ies" }
                )),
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
            this.run_zapret_sweep(id, selectors, cancellation).await;
        });
        Ok(snapshot)
    }

    /// Walk a sweep to the end, reporting each step.
    ///
    /// Split from [`Self::start_zapret_test_from`] because the two have different lifetimes: the
    /// start returns to the caller as soon as the operation exists, and everything below happens
    /// after the response has already been sent.
    ///
    /// Each step is announced before it is measured and reported after, so the table shows the row
    /// the sweep is on rather than only the rows it has finished. See
    /// [`Self::announce_zapret_test`].
    async fn run_zapret_sweep(
        &self,
        id: OperationId,
        selectors: Vec<String>,
        cancellation: CancellationToken,
    ) {
        let mut service = match self.zapret_service() {
            Ok(service) => service,
            Err(error) => {
                self.fail_zapret_sweep(id, error).await;
                return;
            }
        };
        let total = u64::try_from(selectors.len()).unwrap_or(u64::MAX);
        let mut completed = 0u64;
        let mut whole = 0usize;
        let mut partial = 0usize;
        let mut harmful = 0usize;
        let mut unusable = 0usize;
        let mut errored = 0usize;
        let mut failure: Option<PublicError> = None;
        for selector in &selectors {
            if cancellation.is_cancelled() {
                break;
            }
            // Resolved here as well as inside `sweep_step`, and the duplication is the price of the
            // announcement below: the row has to be named *before* it is measured, and `sweep_step`
            // can only report on a measurement it has already finished. One extra catalog read per
            // strategy, against a step that costs seconds of network I/O.
            let strategy = match service.resolve(selector).await {
                Ok(strategy) => strategy,
                Err(error) => {
                    failure = Some(error);
                    break;
                }
            };
            self.announce_zapret_test(&strategy).await;
            match service.sweep_step(selector, &cancellation).await {
                Ok(step) => {
                    completed = completed.saturating_add(1);
                    match step.outcome {
                        neko_domain::TestOutcome::Reachable => whole = whole.saturating_add(1),
                        neko_domain::TestOutcome::Unreachable => {
                            partial = partial.saturating_add(1);
                        }
                        // Counted apart from `unreachable` for the same reason the verdict is: a
                        // sweep summary that folded them together would report "N partial" for a
                        // run in which some of those N broke the whole path, and the count is what a
                        // reader uses to decide whether the corpus is worth another pass.
                        neko_domain::TestOutcome::Harmful => {
                            harmful = harmful.saturating_add(1);
                        }
                        // Counted apart from `error` because the two send a reader somewhere
                        // different: `unusable` is a strategy this build cannot run at all, while
                        // `error` is a strategy that ran and measured nothing. Both are walks-past
                        // rather than failures — the sweep carries on to the next selector.
                        neko_domain::TestOutcome::Unusable => {
                            unusable = unusable.saturating_add(1);
                        }
                        _ => errored = errored.saturating_add(1),
                    }
                    self.emit_zapret_step(&step).await;
                    self.publish_operation_progress(
                        id,
                        completed,
                        Some(format!(
                            "{whole} ok · {partial} partial · {harmful} harmful · {unusable} \
                             unusable · {errored} error"
                        )),
                    )
                    .await;
                }
                // What reaches here is a failure of the **machine**, not of the strategy: a step that
                // could not run a strategy at all comes back as `Unusable` and is walked past
                // (`ZapretService::test` decides which is which). So the first failure ends the
                // sweep. Continuing would measure the strategies after it against a datapath the
                // failed step never established, and reporting those as their own results is the
                // same lie a probe-without-activation would tell.
                Err(error) => {
                    // The row was announced in flight and nothing replaced the announcement, so it
                    // goes back to the observation it had. Without this a step that failed after the
                    // announcement would leave its row reading `testing…` for a measurement that is
                    // not running — and a stale `testing…` never clears, because the only writer
                    // that could clear it is the step that just failed.
                    self.restore_zapret_row(&strategy).await;
                    failure = Some(error);
                    break;
                }
            }
        }
        // There is nothing to put back. A step measures through an exit it starts and tears down, so
        // the tier, the exits that were already running and the engine's own record are exactly as
        // the sweep found them — which is what a measurement is supposed to leave behind, and what
        // the sweep used to get wrong by arming strategies and then calling `disable` at the end.
        if let Some(error) = failure {
            self.fail_zapret_sweep(id, error).await;
            return;
        }
        let cancelled = cancellation.is_cancelled();
        let message = format!(
            "zapret sweep {} · {completed}/{total} · {whole} ok · {partial} partial · \
             {harmful} harmful · {unusable} unusable · {errored} error · raw tier untouched",
            if cancelled { "cancelled" } else { "complete" }
        );
        self.finish_operation(id, message).await;
    }

    /// Push one sweep step's observation to every reader of the strategy rows.
    ///
    /// The values come from the row `sweep_step` re-read rather than from the report, so the event
    /// says what the catalog now holds: a step whose run produced no observation (a cancellation)
    /// writes nothing, and an event built from the report would announce a revision and a timestamp
    /// that were never stored.
    async fn emit_zapret_step(&self, step: &ZapretSweepStep) {
        self.inner
            .events
            .emit(Event::ZapretStrategyChanged {
                id: step.strategy.id,
                update_rev: step.strategy.update_rev,
                outcome: step.strategy.last_test,
                degree: step.strategy.last_test_degree.clone(),
            })
            .await;
    }

    /// Tell every reader of the strategy rows that the sweep is now measuring `strategy`.
    ///
    /// # The analogue, and why it was missing
    ///
    /// The latency test patches the server it is about to probe to `TestStatus::Running` before it
    /// touches the network, which is what draws `testing…` beside that server for the seconds the
    /// handshake takes. A strategy row had no equivalent: `TestOutcome::Testing`, its `testing…`
    /// rendering and the store's round trip of it have all existed since the domain types landed,
    /// and **nothing has ever set it** — so a sweep was silent for its whole duration and only the
    /// finished verdicts appeared, one per step, with no way to tell a sweep that was working through
    /// a slow row from one that had wedged.
    ///
    /// # Why the revision does not move
    ///
    /// `update_rev` is the row's **current** revision, not a new one. Nothing is written here — this
    /// is a statement about what this process is doing, not an observation — so moving the revision
    /// would make the row claim a change no store made. `apply_zapret_strategy_patch` accepts an
    /// *equal* revision (its guard is `update_rev < row.update_rev`), which is what lets the
    /// announcement through at all, and the step's own patch then arrives with the bumped revision
    /// and replaces it.
    ///
    /// # Every row is announced, and the event layer does not ask why
    ///
    /// Deliberately unconditional. Whether §9.4's window would answer a given step is a decision
    /// only the service makes, and asking it in advance here would be a second implementation of
    /// that rule in the event layer — the drift `cached_outcome`'s own doc warns against. Since
    /// `ADR-0196` the sweep passes `refresh`, so a step is measured rather than answered from the
    /// cache; announcing unconditionally means the event layer neither knows nor needs to know that.
    /// The announcement names the row the sweep is *on*, and the step's own patch replaces it with
    /// the fresh observation.
    async fn announce_zapret_test(&self, strategy: &ZapretStrategySummary) {
        self.inner.events.emit(zapret_testing_patch(strategy)).await;
    }

    /// Put an announced row back to the observation it had, when no measurement replaced it.
    ///
    /// The cancellation path does not need this: a cancelled probe returns [`TestOutcome::Unknown`]
    /// and `probe_and_record` writes nothing, so the step's own patch re-emits the row unchanged and
    /// the announcement is undone by the event that follows it. A step that *fails* has no such
    /// patch, and a `testing…` left behind by it would never clear.
    async fn restore_zapret_row(&self, strategy: &ZapretStrategySummary) {
        self.inner
            .events
            .emit(Event::ZapretStrategyChanged {
                id: strategy.id,
                update_rev: strategy.update_rev,
                outcome: strategy.last_test,
                degree: strategy.last_test_degree.clone(),
            })
            .await;
    }
    pub(crate) async fn publish_operation_progress(
        &self,
        id: OperationId,
        completed: u64,
        message: Option<String>,
    ) {
        if let Ok(progress) = self.inner.operations.progress(id, completed, message).await {
            self.inner
                .events
                .emit(Event::OperationProgress { snapshot: progress })
                .await;
        }
    }

    async fn fail_zapret_sweep(&self, id: OperationId, error: PublicError) {
        if let Ok(failed) = self.inner.operations.fail(id, error).await {
            self.inner
                .events
                .emit(Event::OperationFinished { snapshot: failed })
                .await;
        }
    }

    pub(crate) async fn finish_operation(&self, id: OperationId, message: String) {
        if let Ok(finished) = self.inner.operations.finish(id, Some(message)).await {
            self.inner
                .events
                .emit(Event::OperationFinished { snapshot: finished })
                .await;
        }
    }

    /// Finish an operation that completed **with** an error — the partial-restore outcome
    /// (snapshot handbook §9.2 T11, §13.7).
    pub(crate) async fn finish_operation_with_error(
        &self,
        id: OperationId,
        message: String,
        error: PublicError,
    ) {
        if let Ok(finished) = self
            .inner
            .operations
            .finish_with_error(id, Some(message), error)
            .await
        {
            self.inner
                .events
                .emit(Event::OperationFinished { snapshot: finished })
                .await;
        }
    }

    /// Finish an operation the task cancelled (snapshot handbook §10.6).
    pub(crate) async fn finish_operation_cancelled(&self, id: OperationId, message: String) {
        if let Ok(finished) = self
            .inner
            .operations
            .finish_cancelled(id, Some(message))
            .await
        {
            self.inner
                .events
                .emit(Event::OperationFinished { snapshot: finished })
                .await;
        }
    }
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
#[cfg(feature = "warp")]
const SIDECAR_SUPERVISOR_TICK: std::time::Duration = std::time::Duration::from_secs(2);

/// The least time between two heal passes for the same sidecars (ADR-0134).
#[cfg(feature = "warp")]
const SIDECAR_HEAL_COOLDOWN: std::time::Duration = std::time::Duration::from_secs(15);

/// How often a live sidecar is asked whether it is still a tunnel (ADR-0144).
///
/// Twenty seconds, and not the two-second tick, because the question costs an HTTPS request through
/// the tunnel: asking it thirty times more often would spend the tunnel's own bandwidth on the
/// question and would make a momentarily slow link look like a dead one. It is also the number that
/// decides how long a machine stays broken after a wake, which is why it is not minutes.
#[cfg(feature = "warp")]
const SIDECAR_PROBE_INTERVAL: std::time::Duration = std::time::Duration::from_secs(20);

/// How many consecutive failed probes make a sidecar count as dead (ADR-0144).
///
/// Two, not one. A single `Unreachable` is what a congested link, a sleeping machine's radio coming
/// back, or a Cloudflare edge having a bad second looks like — and tearing down a working tunnel on
/// that would turn a transient into a reconnect. Two consecutive failures twenty seconds apart is a
/// statement about the tunnel rather than about the moment.
#[cfg(feature = "warp")]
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
fn carried_tun_target(current: &RuntimeSnapshot) -> Option<u16> {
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
        | ErrorCode::IoError => None,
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
#[cfg(feature = "warp")]
fn member_hop(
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
mod tests {
    use super::*;

    /// Promoting a fallback Primary never creates the two roles the plan forbids at once.
    ///
    /// `normalize` refuses a member that is both `primary` and a third-level child. The old
    /// last-resort promoted `connections[0]` blindly, so an AUX-only set whose first row happened to
    /// be a child became an invalid plan. The root row is chosen instead, and its parent is cleared
    /// if the set has no root at all.
    #[test]
    fn a_fallback_primary_is_a_root_and_never_a_child() {
        let mut desired = DesiredRuntime {
            generation: 1,
            profile_id: ProfileId::new(),
            socks_enabled: true,
            tun_enabled: true,
            tun_aux_port: None,
            connections: vec![RuntimeConnection {
                group_id: GroupId::new(),
                server_id: ServerId::new(),
                profile_id: ProfileId::new(),
                socks_port: Some(3081),
                primary: false,
                share_lan: false,
                parent_port: Some(2081),
            }],
            chain: None,
        };
        assert!(AppService::promote_first_connection(&mut desired));
        let promoted = &desired.connections[0];
        assert!(promoted.primary);
        assert_eq!(
            promoted.socks_port, None,
            "a Primary owns the preferred port"
        );
        assert_eq!(
            promoted.parent_port, None,
            "the two roles are mutually exclusive"
        );

        assert!(
            !AppService::promote_first_connection(&mut DesiredRuntime {
                connections: Vec::new(),
                ..desired
            }),
            "nothing to promote"
        );
    }

    /// Closing a group removes its nodes and everything chained **through their ports**
    /// (`ADR-0252`).
    ///
    /// A third-level child names its parent by port, not by server id, so a plan walk that only
    /// matched server ids would leave a child dialling a listener that the same operation just
    /// removed. The walk repeats for the same reason one level deeper.
    #[test]
    fn a_closed_group_takes_its_chained_children_with_it() {
        let group = GroupId::new();
        let other = GroupId::new();
        let profile = ProfileId::new();
        let primary = ServerId::new();
        let aux = ServerId::new();
        let child = ServerId::new();
        let grandchild = ServerId::new();
        let unrelated = ServerId::new();
        let connection =
            |group_id, server_id, socks_port, primary, parent_port| RuntimeConnection {
                group_id,
                server_id,
                profile_id: profile,
                socks_port,
                primary,
                share_lan: false,
                parent_port,
            };
        let connections = vec![
            connection(other, primary, Some(2080), true, None),
            connection(group, aux, Some(2081), false, None),
            connection(group, child, Some(3081), false, Some(2081)),
            connection(other, grandchild, Some(3082), false, Some(3081)),
            connection(other, unrelated, Some(2082), false, None),
        ];
        let nodes = std::collections::HashSet::from([aux]);
        let (kept, primary_removed) = AppService::reduce_group_connections(&connections, &nodes);

        let kept_ids = kept.iter().map(|c| c.server_id).collect::<Vec<_>>();
        assert_eq!(
            kept_ids,
            vec![primary, unrelated],
            "the AUX went, and so did both levels chained through its port"
        );
        assert!(
            !primary_removed,
            "the Primary lives in another group, so the runtime survives"
        );

        let nodes = std::collections::HashSet::from([primary]);
        let (kept, primary_removed) = AppService::reduce_group_connections(&connections, &nodes);
        assert!(
            primary_removed,
            "a closed group that held the Primary stops the plan"
        );
        assert_eq!(
            kept.len(),
            4,
            "everything except the Primary: nothing hangs off its port"
        );
    }

    /// The three answers of [`member_hop`] (`ADR-0248`).
    ///
    /// The Primary never hops — chaining it through its own `chain-in` is the loop `CD-04` forbids.
    /// An AUX hops into the Primary. A **third-level child** hops into its **parent AUX's** `mega-in`,
    /// which is what makes its sidecar keep the chain instead of dialling the node directly.
    #[cfg(feature = "warp")]
    #[test]
    fn a_member_hops_to_its_own_level_and_a_child_without_a_port_is_refused() {
        let profile = Profile {
            id: ProfileId::new(),
            name: "p".into(),
            selected_group_id: None,
            selected_server_id: None,
            ports: Vec::new(),
            active: true,
        };
        let primary_id = ServerId::new();
        let aux_id = ServerId::new();
        let child_id = ServerId::new();
        let session = neko_domain::ChainSession {
            port: 20_000,
            password: neko_domain::SecretString::new("session-secret"),
            generation: 1,
        };
        let desired = DesiredRuntime {
            generation: 2,
            profile_id: profile.id,
            socks_enabled: true,
            tun_enabled: false,
            tun_aux_port: None,
            connections: vec![
                RuntimeConnection {
                    group_id: GroupId::new(),
                    server_id: primary_id,
                    profile_id: profile.id,
                    socks_port: Some(2080),
                    primary: true,
                    share_lan: false,
                    parent_port: None,
                },
                RuntimeConnection {
                    group_id: GroupId::new(),
                    server_id: aux_id,
                    profile_id: profile.id,
                    socks_port: Some(2081),
                    primary: false,
                    share_lan: false,
                    parent_port: None,
                },
                RuntimeConnection {
                    group_id: GroupId::new(),
                    server_id: child_id,
                    profile_id: profile.id,
                    socks_port: Some(3081),
                    primary: false,
                    share_lan: false,
                    parent_port: Some(2081),
                },
            ],
            chain: Some(session),
        };
        let aux_hop = Some(ChainHop {
            port: 20_000,
            password: neko_domain::SecretString::new("session-secret"),
            epoch: 4,
        });
        let mega_ins = HashMap::from([(3081, 20_017)]);
        let hop = |id: ServerId| {
            let connection = desired
                .connections
                .iter()
                .find(|connection| connection.server_id == id)
                .expect("the member");
            member_hop(&desired, connection, &mega_ins, aux_hop.clone(), 4)
        };
        assert_eq!(hop(primary_id).expect("primary"), None);
        assert_eq!(
            hop(aux_id).expect("aux").expect("a hop").port,
            20_000,
            "an AUX enters the Primary"
        );
        let child = hop(child_id).expect("child").expect("a hop");
        assert_eq!(child.port, 20_017, "the child enters its parent AUX");
        assert_eq!(child.password.expose(), "session-secret");
        assert_eq!(child.epoch, 4);

        // A chained child with no internal port must never start un-hopped: it would dial its node
        // directly, outside the chain.
        let refusal = member_hop(&desired, &desired.connections[2], &HashMap::new(), None, 4)
            .expect_err("no port, no hop");
        assert_eq!(refusal.code, ErrorCode::SidecarUnreachable);
        assert!(refusal.message.contains("internal entry"), "{refusal:?}");
    }

    /// The completion message names what changed, so a manual refresh that found a newer source does
    /// not read like one that received the same body.
    #[test]
    fn a_refresh_message_names_what_changed() {
        let changed = neko_store::SubscriptionReplaceResult {
            inserted: 12,
            updated: 3,
            removed: 4,
            revision: 9,
        };
        assert_eq!(
            AppService::subscription_refresh_message(&changed),
            "subscription refreshed: +12 ~3 -4"
        );
        let unchanged = neko_store::SubscriptionReplaceResult {
            inserted: 0,
            updated: 0,
            removed: 0,
            revision: 9,
        };
        assert_eq!(
            AppService::subscription_refresh_message(&unchanged),
            "subscription unchanged"
        );
    }

    /// The live-colo persistence gate: the first observation and a real change are written; a repeat
    /// of what this process already stored is not. That is what keeps an unchanged 20 s supervisor
    /// pass off the database (`ADR-0219`).
    #[cfg(feature = "warp")]
    #[test]
    fn the_live_colo_write_gate_only_fires_on_a_new_code() {
        assert!(live_colo_changed(None, "DME"));
        assert!(!live_colo_changed(Some("DME"), "DME"));
        assert!(live_colo_changed(Some("DME"), "ARN"));
        assert!(live_colo_changed(Some("ARN"), "DME"));
    }

    /// A supervisor trace may publish its colo only when it says the request came through the
    /// tunnel. `warp=off` is an edge of some other path, and a plain WireGuard link never reaches
    /// this helper at all (`ADR-0224`).
    #[cfg(feature = "warp")]
    #[test]
    fn only_a_tunnelled_trace_names_the_tunnels_colo() {
        let report = |verdict| neko_domain::WarpProbeReport {
            variant: "wg:188.114.97.196:854".to_owned(),
            at_ms: 0,
            verdict,
            latency_ms: None,
            colo: Some("ARN".to_owned()),
            loc: None,
            ip: None,
            detail: None,
        };
        assert_eq!(
            observed_colo(&report(neko_domain::WarpVerdict::On)),
            Some("ARN".to_owned())
        );
        assert_eq!(
            observed_colo(&report(neko_domain::WarpVerdict::Plus)),
            Some("ARN".to_owned())
        );
        assert_eq!(
            observed_colo(&report(neko_domain::WarpVerdict::Off)),
            None,
            "a reachable edge that is not the tunnel must not name it"
        );
        assert_eq!(
            observed_colo(&report(neko_domain::WarpVerdict::Unreachable)),
            None
        );
    }

    fn runtime_conn(server_id: ServerId, primary: bool) -> RuntimeConnection {
        RuntimeConnection {
            group_id: GroupId::new(),
            server_id,
            profile_id: ProfileId::new(),
            socks_port: None,
            primary,
            share_lan: false,
            parent_port: None,
        }
    }

    fn summary_group(kind: GroupKind, warp_label: bool, name: &str) -> GroupSummary {
        GroupSummary {
            id: GroupId::new(),
            name: name.to_owned(),
            kind,
            revision: 1,
            server_count: 0,
            zapret_strategy_count: 0,
            warp_label,
            last_test_at_ms: None,
            last_test_kind: None,
            subscription_valid: None,
            last_opened_at_ms: None,
            traffic_up_total: 0,
            traffic_down_total: 0,
            last_update_at_ms: None,
            last_error: None,
        }
    }

    /// A one-node local file is a node, not a subscription. A multi-node file and a URL keep the
    /// source-import behaviour.
    #[test]
    fn a_one_node_local_file_is_not_a_subscription() {
        assert!(is_single_node_file(Some(SourceKind::File), 1));
        assert!(!is_single_node_file(Some(SourceKind::File), 2));
        assert!(!is_single_node_file(Some(SourceKind::Url), 1));
        assert!(!is_single_node_file(Some(SourceKind::Clipboard), 1));
    }

    /// The WARP and zapret groups refuse an imported WireGuard/AmneziaWG node; an ordinary group
    /// accepts it (ADR-0206). The rule is about the **destination**, so a preview without a `Wg`
    /// draft is never refused by this check.
    #[test]
    fn a_wgx_draft_is_refused_only_by_the_warp_and_zapret_groups() {
        let ordinary = summary_group(GroupKind::Manual, false, "ordinary");
        assert!(
            wgx_import_destination_refusal(true, &ordinary).is_none(),
            "an ordinary group is the destination this path exists for"
        );

        let warp = summary_group(GroupKind::Manual, true, "WARP");
        assert!(
            wgx_import_destination_refusal(false, &warp).is_none(),
            "a preview without a Wg draft is not refused"
        );
        let error =
            wgx_import_destination_refusal(true, &warp).expect("the WARP group refuses the node");
        assert!(
            error.message.contains("cannot be imported"),
            "{}",
            error.message
        );
        assert!(error.detail.unwrap_or_default().contains("WARP group"));

        let zapret = summary_group(GroupKind::Zapret, false, "zapret");
        let error = wgx_import_destination_refusal(true, &zapret).expect("zapret refuses");
        assert!(error.detail.unwrap_or_default().contains("zapret group"));
    }

    /// P0.1: a plan with no Primary keeps every AUX channel when a Primary is connected.
    #[test]
    fn with_primary_keeps_every_aux_when_the_plan_has_no_primary() {
        let (a, b, c) = (ServerId::new(), ServerId::new(), ServerId::new());
        let conns = with_primary(
            vec![runtime_conn(a, false), runtime_conn(b, false)],
            runtime_conn(c, true),
        );
        let ids: Vec<ServerId> = conns.iter().map(|conn| conn.server_id).collect();
        assert_eq!(ids, vec![c, a, b]);
        assert!(conns[0].primary && !conns[1].primary && !conns[2].primary);
    }

    /// The old Primary is replaced, and an AUX that becomes the Primary leaves its AUX slot.
    #[test]
    fn with_primary_replaces_the_primary_and_promotes_an_aux_in_place() {
        let (p, a, c) = (ServerId::new(), ServerId::new(), ServerId::new());
        let conns = with_primary(
            vec![
                runtime_conn(p, true),
                runtime_conn(a, false),
                runtime_conn(c, false),
            ],
            runtime_conn(c, true),
        );
        let ids: Vec<ServerId> = conns.iter().map(|conn| conn.server_id).collect();
        assert_eq!(ids, vec![c, a]);
        assert!(conns[0].primary && !conns[1].primary);
    }

    /// A suspend is read off the wall clock, and the threshold is the product's own apply budget
    /// rather than a guess (`ADR-0144`).
    ///
    /// This is the test that would have caught the original defect's *second* half: even with the
    /// liveness probe in place, a machine that slept leaves every monotonic schedule saying
    /// "recently", so the probe that would find the dead tunnel is not due. The detector is what
    /// makes the first probe after a wake immediate, and it is pure, so the boundary can be pinned
    /// without a stand. The upstream supervisor shares it (`ADR-0151`), so the test is not gated on
    /// the WARP feature.
    #[test]
    fn a_late_tick_is_a_suspend_only_when_it_is_later_than_any_apply_could_be() {
        let tick_ms = 2_000;
        // A merely late tick is not a sleep. The bound is not arbitrary: one command is allowed up to
        // forty seconds, so a tick that spans an apply is forty-odd seconds late with nothing wrong.
        assert!(!was_suspended(0, tick_ms), "a tick on time");
        assert!(!was_suspended(2_500, tick_ms), "a tick a little late");
        assert!(
            !was_suspended(40_000, tick_ms),
            "the apply budget is not a suspend: a false positive here spends a probe on a healthy tunnel"
        );
        assert!(
            !was_suspended(60_000, tick_ms),
            "the threshold itself is not past it"
        );
        // A machine that was away for a minute or more is, and that is every sleep a user reports.
        assert!(was_suspended(60_001, tick_ms), "just past the threshold");
        assert!(was_suspended(3_600_000, tick_ms), "an hour");
        assert!(
            was_suspended(24 * 60 * 60 * 1_000, tick_ms),
            "the reported case: a day away"
        );
        // A clock that moved backwards is not a sleep: nothing about the runtime is stale, so treating
        // it as one would spend a probe and clear counts for nothing.
        assert!(!was_suspended(-5_000, tick_ms), "a backwards clock");
    }

    /// A refused chained measurement is **not** a node verdict (`S-I′`, `R2`).
    ///
    /// The assertion names `Error` because `Error` is the value both arms used to write, and it is the
    /// value a future edit will reach for again: it is the only status in the vocabulary that reads as
    /// "the measurement went wrong", and a refusal *is* a measurement going wrong — just not this
    /// node's. What the row must keep is whatever it last earned, which is `None` here: no probe ran,
    /// so there is nothing to write and nothing to overwrite. `table.rs` renders `Error` as a red
    /// `error`, which is why the difference is visible to a user rather than a matter of taste.
    #[test]
    fn a_refused_measurement_leaves_the_rows_verdict_alone() {
        let status = status_after_a_refused_measurement();
        assert_ne!(
            status,
            Some(TestStatus::Error),
            "a policy refusal must not paint the node red: no probe ran"
        );
        assert_eq!(
            status, None,
            "`None` is `leave the mark alone`, and it is the only honest answer here"
        );
    }

    /// A sidecar that ran but did not reach the tunnel is **`unavailable`**, not `error`.
    ///
    /// The row is evidence about the node. A remote that did not answer is a node that is out of
    /// reach — the same verdict a direct probe of it would write — while `error` is reserved for a
    /// configuration or installation this build refused before any packet could be sent. Conflating
    /// the two makes the user debug a config that is fine.
    #[test]
    /// A per-probe release keeps the plan **and** the probes still running (`ADR-0244`).
    #[test]
    fn a_release_keeps_the_plan_and_every_probe_still_running() {
        let keep = sidecar_keep_set(
            vec!["plan-a".into(), "plan-b".into()],
            vec!["plan-a".into(), "probe-c".into()],
        );
        assert_eq!(keep, vec!["plan-a", "plan-b", "probe-c"]);
        assert_eq!(
            sidecar_keep_set(Vec::new(), Vec::new()),
            Vec::<String>::new(),
            "nothing in the plan and nothing running releases everything"
        );
    }

    fn a_sidecar_that_never_reached_the_tunnel_is_unavailable_not_error() {
        let unreachable = PublicError::new(
            ErrorCode::SidecarUnreachable,
            "the sidecar for node x did not reach the tunnel",
        );
        assert_eq!(
            verdict_after_a_sidecar_failure(&unreachable),
            Some(TestStatus::Unavailable),
            "the tunnel carried nothing: the node is out of reach, not misconfigured"
        );

        // A busy actor means no probe ran at all, so the row keeps the verdict it last earned.
        let busy = PublicError::new(
            ErrorCode::RuntimeBusy,
            "the WARP sidecar engine is already working on a command",
        );
        assert_eq!(
            verdict_after_a_sidecar_failure(&busy),
            None,
            "queue contention must not paint a node that was never dialled"
        );

        // An engine that never came up leaves the row alone: nothing was dialled, and a sweep can
        // produce these from memory pressure or a lost port race (`ADR-0244`).
        for code in [
            ErrorCode::ExternalProcessFailed,
            ErrorCode::Timeout,
            ErrorCode::IoError,
        ] {
            let error = PublicError::new(code, "the engine did not start");
            assert_eq!(
                verdict_after_a_sidecar_failure(&error),
                None,
                "{code:?} is the machine's, not the node's: no probe ran"
            );
        }

        // A refusal that names this build's own limit stays `error`: retrying will not help, and the
        // detail is what the user acts on.
        for code in [
            ErrorCode::SidecarEngineUnavailable,
            ErrorCode::UnsupportedProtocol,
            ErrorCode::SingBoxCheckFailed,
        ] {
            let error = PublicError::new(code, "refused");
            assert_eq!(
                verdict_after_a_sidecar_failure(&error),
                Some(TestStatus::Error),
                "{code:?} is a property of the configuration or the install, not of the remote end"
            );
        }
    }

    fn test_summary(
        group_id: GroupId,
        id: ServerId,
        sort_order: i64,
        name: &'static str,
    ) -> neko_domain::ServerSummary {
        neko_domain::ServerSummary {
            id,
            group_id,
            protocol: neko_domain::ProtocolKind::Socks,
            required_backend: neko_domain::RequiredBackend::SingBox,
            address: "127.0.0.1".into(),
            port: 1080,
            name: name.into(),
            geo_country_code: None,
            geo_city: None,
            test_status: TestStatus::Unknown,
            latency_ms: None,
            speed_down_mbps: None,
            speed_up_mbps: None,
            traffic_up_total: 0,
            traffic_down_total: 0,
            sort_order,
            search_key: name.to_ascii_lowercase().into(),
            update_rev: 0,
            measured_via_chain: false,
            unencrypted: false,
            test_degree: None,
            colo: None,
        }
    }

    fn flow(slot: RuntimeSlot) -> RuntimeFlowSummary {
        RuntimeFlowSummary {
            id: String::new(),
            slot,
            network: Some("tcp".into()),
            source: Some("127.0.0.1:50123".into()),
            destination: Some("1.1.1.1:443".into()),
            host: Some("example.com".into()),
            process: Some("gh (user)".into()),
            inbound: Some("tun-in".into()),
            rule: Some("final:proxy".into()),
            upload: 10,
            download: 20,
            chains: vec!["proxy".into()],
        }
    }

    #[test]
    fn process_path_falls_back_to_basename() {
        assert_eq!(
            process_path_basename(r"C:\Program Files\GitHub CLI\gh.exe").as_deref(),
            Some("gh.exe")
        );
        assert_eq!(
            process_path_basename("/usr/bin/curl").as_deref(),
            Some("curl")
        );
    }

    // -----------------------------------------------------------------------------------------
    // The zapret sweep's walk
    // -----------------------------------------------------------------------------------------

    /// A catalog of `names.len()` strategies, in the given order.
    fn sweep_catalog(names: &[&str]) -> ZapretCatalog {
        ZapretCatalog {
            groups: vec![crate::zapret::ZapretGroup {
                id: GroupId::new(),
                name: "zapret".into(),
                strategies: names
                    .iter()
                    .map(|name| neko_domain::ZapretStrategySummary {
                        id: ZapretStrategyId::new(),
                        group_id: GroupId::new(),
                        name: (*name).to_owned(),
                        tier: neko_domain::CapabilityTier::RawRequired,
                        platforms: neko_domain::PlatformMask::ALL,
                        active: false,
                        engine: neko_domain::EngineFamily::Nfqws1,
                        last_test: None,
                        last_test_at_ms: None,
                        last_test_degree: None,
                        update_rev: 1,
                    })
                    .collect(),
            }],
        }
    }

    /// The walk starts at the cursor and runs to the end — not the whole catalog, and not the rows
    /// above the cursor.
    #[test]
    fn a_sweep_walks_from_the_cursor_to_the_end_of_the_catalog() {
        let catalog = sweep_catalog(&["a", "b", "c", "d"]);
        let ids: Vec<ZapretStrategyId> = catalog
            .strategies()
            .iter()
            .map(|strategy| strategy.id)
            .collect();

        let all = zapret_sweep_selectors(&catalog, None).expect("the whole catalog");
        assert_eq!(all, ids.iter().map(ToString::to_string).collect::<Vec<_>>());

        let from_second = zapret_sweep_selectors(&catalog, Some(ids[1])).expect("from the cursor");
        assert_eq!(
            from_second,
            ids[1..].iter().map(ToString::to_string).collect::<Vec<_>>(),
            "the cursor's own row is included, and nothing above it is"
        );

        let from_last = zapret_sweep_selectors(&catalog, Some(ids[3])).expect("one row");
        assert_eq!(from_last.len(), 1);
    }

    /// A row that already carries a verdict stays in the walk.
    ///
    /// The regression the maintainer reported as `l` "skipping" rows was not a hole in this list —
    /// it was §9.4's window answering those rows from the database in the same tick as their
    /// `testing…` announcement. Both halves are now pinned: the list never drops a measured row, and
    /// `ZapretService::sweep_step` passes `refresh = true` so the row is actually measured again
    /// (`ADR-0196`). A filter here would be a second, quieter way to skip.
    #[test]
    fn a_sweep_keeps_rows_that_were_already_tested() {
        let mut catalog = sweep_catalog(&["fresh", "tested", "harmful"]);
        let now = 1_700_000_000_000_i64;
        let rows = &mut catalog.groups[0].strategies;
        rows[1].last_test = Some(neko_domain::TestOutcome::Reachable);
        rows[1].last_test_at_ms = Some(now);
        rows[1].last_test_degree = Some(neko_domain::ZapretTestDegree {
            answered: 9,
            total: 9,
            clear_groups: Vec::new(),
            partial_groups: Vec::new(),
        });
        rows[2].last_test = Some(neko_domain::TestOutcome::Harmful);
        rows[2].last_test_at_ms = Some(now);
        let ids: Vec<ZapretStrategyId> = rows.iter().map(|strategy| strategy.id).collect();

        let selected = zapret_sweep_selectors(&catalog, Some(ids[1])).expect("from the cursor");
        assert_eq!(
            selected,
            ids[1..].iter().map(ToString::to_string).collect::<Vec<_>>(),
            "the measured row and the harmful row are both walked, in order"
        );
    }

    /// A sweep of an empty catalog is a named state, not a silent no-op: pressing the key on a fresh
    /// install has to say what to do about it.
    #[test]
    fn sweeping_an_empty_catalog_is_refused_with_the_fix() {
        let error =
            zapret_sweep_selectors(&ZapretCatalog::default(), None).expect_err("nothing to sweep");
        assert_eq!(error.code, ErrorCode::NotFound);
        assert!(
            error
                .detail
                .as_deref()
                .is_some_and(|detail| detail.contains("import")),
            "the refusal has to name the command that fixes it: {error:?}"
        );
    }

    /// A start id that is no longer in the catalog is refused rather than rounded to the first row —
    /// the user's cursor pointed at a strategy that has since been deleted, and sweeping from
    /// somewhere else would measure a different set than the one they asked for.
    #[test]
    fn a_stale_cursor_is_refused_rather_than_moved() {
        let catalog = sweep_catalog(&["a", "b"]);
        let error = zapret_sweep_selectors(&catalog, Some(ZapretStrategyId::new()))
            .expect_err("a strategy that is not in the catalog");
        assert_eq!(error.code, ErrorCode::NotFound);
    }

    /// The in-flight announcement moves nothing and clears the numbers.
    ///
    /// Both halves are silent when they are wrong, which is why they are pinned here rather than
    /// left to the renderer: a revision of its own would make the row claim a change no store made
    /// and would let a stale observation from a concurrent writer through the guard the patch
    /// applies, and a degree left in place would draw the previous run's `x/y` beside `testing…`.
    #[test]
    fn the_in_flight_announcement_moves_nothing_and_clears_the_numbers() {
        let strategy = ZapretStrategySummary {
            id: ZapretStrategyId::new(),
            group_id: GroupId::new(),
            name: "general-alt9".to_owned(),
            tier: neko_domain::CapabilityTier::RawRequired,
            platforms: neko_domain::PlatformMask::ALL,
            active: false,
            engine: neko_domain::EngineFamily::Nfqws1,
            last_test: Some(neko_domain::TestOutcome::Reachable),
            last_test_at_ms: Some(1_700_000_000_000),
            last_test_degree: Some(neko_domain::ZapretTestDegree {
                answered: 9,
                total: 9,
                clear_groups: Vec::new(),
                partial_groups: Vec::new(),
            }),
            update_rev: 7,
        };
        let Event::ZapretStrategyChanged {
            id,
            update_rev,
            outcome,
            degree,
        } = zapret_testing_patch(&strategy)
        else {
            panic!("the announcement is a strategy-row patch, not a whole-catalog invalidation");
        };
        assert_eq!(id, strategy.id);
        assert_eq!(update_rev, 7, "the announcement must not invent a revision");
        assert_eq!(outcome, Some(neko_domain::TestOutcome::Testing));
        assert!(
            degree.is_none(),
            "the previous run's numbers must not survive into `testing…`"
        );
    }

    #[test]
    fn semantic_connection_log_preserves_process_target_chain_and_rule() {
        let item = flow(RuntimeSlot::Tun);
        let line = connection_log_line(&item).expect("connection line");
        assert!(line.contains("conn: gh (user) -> example.com:443"));
        assert!(line.contains("via proxy"));
        assert!(line.contains("rule=final:proxy"));
        assert!(!stable_flow_id(&item).is_empty());
    }

    #[test]
    fn primary_tun_bridge_is_not_double_logged() {
        let mut item = flow(RuntimeSlot::Primary);
        item.inbound = Some("tun-bridge-in".into());
        assert!(is_internal_tun_bridge(&item));
        assert!(connection_log_line(&item).is_none());
    }

    #[test]
    fn traffic_graph_sampler_emits_one_second_rates_for_every_source() {
        let t0 = Instant::now();
        let mut sampler = TrafficGraphSampler::new();
        let none = HashMap::new();
        assert!(
            sampler
                .observe(Some((1_000, 2_000)), Some((500, 700)), &none, t0)
                .is_none(),
            "the first poll only seeds baselines"
        );
        assert!(
            sampler
                .observe(
                    Some((1_250, 2_500)),
                    Some((625, 875)),
                    &none,
                    t0 + Duration::from_millis(250),
                )
                .is_none(),
            "no bar before a full second"
        );

        let rates = sampler
            .observe(
                Some((2_000, 4_000)),
                Some((1_000, 1_400)),
                &none,
                t0 + Duration::from_secs(1),
            )
            .expect("one-second sample");
        assert_eq!(rates.primary_up, 1_000);
        assert_eq!(rates.primary_down, 2_000);
        assert_eq!(rates.aux_up, 500);
        assert_eq!(rates.aux_down, 700);
        assert_eq!(rates.zapret_up, 0);
        assert_eq!(rates.zapret_down, 0);
    }

    #[test]
    fn traffic_graph_sampler_uses_actual_elapsed_time_for_the_primary_rate() {
        let t0 = Instant::now();
        let mut sampler = TrafficGraphSampler::new();
        assert!(
            sampler
                .observe(Some((0, 0)), None, &HashMap::new(), t0)
                .is_none()
        );
        let rates = sampler
            .observe(
                Some((1_250, 2_500)),
                None,
                &HashMap::new(),
                t0 + Duration::from_millis(1_250),
            )
            .expect("a closed interval");
        assert_eq!(rates.primary_up, 1_000);
        assert_eq!(rates.primary_down, 2_000);
    }

    #[test]
    fn traffic_graph_sampler_sums_exits_and_survives_one_restarting() {
        let t0 = Instant::now();
        let mut sampler = TrafficGraphSampler::new();
        let first = HashMap::from([("2081".to_owned(), (1_000, 2_000))]);
        assert!(sampler.observe(Some((0, 0)), None, &first, t0).is_none());
        let rates = sampler
            .observe(
                Some((0, 0)),
                None,
                &HashMap::from([("2081".to_owned(), (3_000, 6_000))]),
                t0 + Duration::from_secs(1),
            )
            .expect("one exit interval");
        assert_eq!(rates.zapret_up, 2_000);
        assert_eq!(rates.zapret_down, 4_000);

        // The container restarted on the same port: the counter is back to nearly zero. One empty
        // interval, then the new baseline is the truth — not a negative delta.
        let restarted = sampler
            .observe(
                Some((0, 0)),
                None,
                &HashMap::from([("2081".to_owned(), (10, 20))]),
                t0 + Duration::from_secs(2),
            )
            .expect("a boundary still happens");
        assert_eq!(restarted.zapret_up, 0);
        assert_eq!(restarted.zapret_down, 0);
        let resumed = sampler
            .observe(
                Some((0, 0)),
                None,
                &HashMap::from([("2081".to_owned(), (1_010, 2_020))]),
                t0 + Duration::from_secs(3),
            )
            .expect("the restarted interval");
        assert_eq!(resumed.zapret_up, 1_000);
        assert_eq!(resumed.zapret_down, 2_000);
    }

    #[test]
    fn traffic_graph_sampler_drops_a_source_that_stops_answering() {
        let t0 = Instant::now();
        let mut sampler = TrafficGraphSampler::new();
        assert!(
            sampler
                .observe(Some((0, 0)), Some((0, 0)), &HashMap::new(), t0)
                .is_none()
        );
        let first = sampler
            .observe(
                Some((1_000, 1_000)),
                Some((1_000, 1_000)),
                &HashMap::new(),
                t0 + Duration::from_secs(1),
            )
            .expect("first graph sample");
        assert_eq!(first.aux_up, 1_000);

        // A missed tick is not a repeat: the elapsed bytes were already reported, so the next
        // boundary has nothing new to add.
        let missed = sampler
            .observe(
                Some((2_000, 2_000)),
                None,
                &HashMap::new(),
                t0 + Duration::from_secs(2),
            )
            .expect("primary boundary");
        assert_eq!(missed.aux_up, 0);

        // Gone for longer than the freshness window. The return seeds a baseline and reports
        // nothing for that interval, rather than averaging the bytes of the gap.
        let returned = sampler
            .observe(
                Some((4_000, 4_000)),
                Some((9_000, 9_000)),
                &HashMap::new(),
                t0 + Duration::from_secs(4),
            )
            .expect("primary continues");
        assert_eq!(returned.aux_up, 0);

        let recovered = sampler
            .observe(
                Some((5_000, 5_000)),
                Some((10_000, 10_000)),
                &HashMap::new(),
                t0 + Duration::from_secs(5),
            )
            .expect("a full recovered interval");
        assert_eq!(recovered.aux_up, 1_000);
    }

    #[test]
    fn the_all_scope_is_a_union_and_a_chain_does_not_count_aux_twice() {
        let rates = TrafficGraphRates {
            primary_up: 100,
            primary_down: 200,
            aux_up: 40,
            aux_down: 80,
            zapret_up: 10,
            zapret_down: 20,
        };
        assert_eq!(all_scope_rates(rates, false), (150, 300));
        // In a chain every AUX byte is carried by the Primary (`CD-03`): the two scopes still show
        // it (overlap is the point), but `All` must not add it a second time.
        assert_eq!(all_scope_rates(rates, true), (110, 220));
    }

    #[test]
    fn a_zapret_connection_line_names_the_destination_and_skips_the_exits_own_resolver() {
        let mut item = flow(RuntimeSlot::Aux);
        item.source = Some("172.17.0.1:50000".to_owned());
        item.destination = Some("93.184.216.34:443".to_owned());
        item.host = Some("example.com".to_owned());
        item.chains = vec!["direct".to_owned()];
        item.rule = Some("final".to_owned());
        assert_eq!(
            zapret_connection_log_line(&item).as_deref(),
            Some("conn: -> example.com:443")
        );

        // The exit's DoT lookup happens before anything can be desynchronised; it is plumbing, not
        // traffic a user asked about.
        item.destination = Some("1.1.1.1:853".to_owned());
        item.host = None;
        assert!(zapret_connection_log_line(&item).is_none());
    }

    #[test]
    fn test_selection_starts_at_cursor_and_never_includes_rows_above_it() {
        let group_id = GroupId::new();
        let first = ServerId::new();
        let cursor = ServerId::new();
        let third = ServerId::new();
        let rows = vec![
            test_summary(group_id, third, 30, "third"),
            test_summary(group_id, first, 10, "first"),
            test_summary(group_id, cursor, 20, "cursor"),
        ];

        let selected =
            test_rows_from(rows, Some(cursor), TestOrder::Original).expect("cursor must exist");
        assert_eq!(
            selected.iter().map(|row| row.id).collect::<Vec<_>>(),
            vec![cursor, third]
        );
        assert!(!selected.iter().any(|row| row.id == first));
    }

    #[test]
    fn clash_flow_parser_maps_process_path_inbound_and_rule() {
        let raw = serde_json::json!({
            "id": "",
            "metadata": {
                "network": "tcp",
                "type": "socks/aux-socks-in-2",
                "sourceIP": "127.0.0.1",
                "sourcePort": "50123",
                "destinationIP": "1.1.1.1",
                "destinationPort": "443",
                "host": "example.com",
                "processPath": "/usr/bin/curl"
            },
            "chains": ["aux-proxy-2"],
            "rule": "final",
            "rulePayload": "proxy",
            "upload": 10,
            "download": 20
        });
        let parsed = parse_runtime_flow(&raw, RuntimeSlot::Aux);
        assert_eq!(parsed.process.as_deref(), Some("curl"));
        assert_eq!(parsed.inbound.as_deref(), Some("aux-socks-in-2"));
        assert_eq!(parsed.rule.as_deref(), Some("final:proxy"));
        assert!(!parsed.id.is_empty());
        assert_eq!(
            parsed.inbound.as_deref().and_then(parse_aux_runtime_index),
            Some(2)
        );
    }

    // ---------------------------------------------------------------------------------------------
    // `with_primary`: Enter changes the Primary role and nothing else
    // ---------------------------------------------------------------------------------------------

    /// A connection in the shape `connect_primary` builds one.
    fn conn(
        server: ServerId,
        port: Option<u16>,
        primary: bool,
        share_lan: bool,
    ) -> RuntimeConnection {
        RuntimeConnection {
            group_id: GroupId::new(),
            server_id: server,
            profile_id: ProfileId::new(),
            socks_port: port,
            primary,
            share_lan,
            parent_port: None,
        }
    }

    /// The server ids of a set, in order, so an assertion reads as the order the user sees.
    fn order(conns: &[RuntimeConnection]) -> Vec<ServerId> {
        conns.iter().map(|conn| conn.server_id).collect()
    }

    /// The ports of a set, in order. `None` is "the coordinator will allocate one".
    fn ports_of(conns: &[RuntimeConnection]) -> Vec<Option<u16>> {
        conns.iter().map(|conn| conn.socks_port).collect()
    }

    #[test]
    fn a_runtime_owned_aux_port_does_not_need_the_zapret_lookup() {
        // A live node has already been enabled with `+` on 2081. Replacing that slot with a
        // `shift+1` request must recognize our own listener from the desired plan; the port being
        // busy is not evidence that a Zapret exit owns it.
        let applied = |port| AppliedConnection {
            server_id: ServerId::new(),
            socks_addr: std::net::SocketAddr::from(([127, 0, 0, 1], port)),
            primary: false,
            share_lan: false,
        };
        let active = applied(2081);
        let others = [applied(2082)];

        assert!(runtime_owns_applied_port(&[active], 2081));
        assert!(!runtime_owns_applied_port(&others, 2081));
    }

    fn only_primary_is_first(conns: &[RuntimeConnection]) {
        for (index, conn) in conns.iter().enumerate() {
            assert_eq!(
                conn.primary,
                index == 0,
                "index {index} of {conns:?} claims the wrong role"
            );
        }
    }

    #[test]
    fn switching_the_primary_keeps_the_aux_set_and_its_ports() {
        // The reported symptom, as an invariant: the AUX servers must still be there afterwards,
        // on the ports they were on. The old body built `vec![one]`, so this failed by construction
        // — the incoming set was never read.
        let (a, b, c, incoming) = (
            ServerId::new(),
            ServerId::new(),
            ServerId::new(),
            ServerId::new(),
        );
        let before = vec![
            conn(a, Some(2080), true, false),
            conn(b, Some(2081), false, false),
            conn(c, Some(2082), false, false),
        ];
        let after = with_primary(before, conn(incoming, Some(2080), true, false));

        assert_eq!(order(&after), vec![incoming, b, c]);
        assert_eq!(
            ports_of(&after),
            vec![Some(2080), Some(2081), Some(2082)],
            "the AUX members keep their own ports; only the role port moves"
        );
        only_primary_is_first(&after);
        // The former Primary is released, so the set does not grow on a switch — which is what keeps
        // the 16-connection limit unreachable by pressing Enter repeatedly.
        assert_eq!(after.len(), 3);
    }

    #[test]
    fn promoting_an_aux_member_releases_the_former_primary() {
        let (a, b, c) = (ServerId::new(), ServerId::new(), ServerId::new());
        let before = vec![
            conn(a, Some(2080), true, false),
            conn(b, Some(2081), false, false),
            conn(c, Some(2082), false, false),
        ];
        // `b` was an AUX member on 2081 and takes the role port; `a` is gone rather than demoted.
        let after = with_primary(before, conn(b, Some(2080), true, false));

        assert_eq!(order(&after), vec![b, c]);
        assert_eq!(ports_of(&after), vec![Some(2080), Some(2082)]);
        assert!(
            !after.iter().any(|conn| conn.server_id == a),
            "the former Primary must be released, not moved into an AUX slot: {after:?}"
        );
        assert_eq!(after.len(), 2, "promoting a member costs exactly one slot");
        only_primary_is_first(&after);
    }

    #[test]
    fn connecting_a_new_server_keeps_the_aux_set_and_the_size() {
        let (a, b, c, incoming) = (
            ServerId::new(),
            ServerId::new(),
            ServerId::new(),
            ServerId::new(),
        );
        let before = vec![
            conn(a, Some(2080), true, false),
            conn(b, Some(2081), false, false),
            conn(c, Some(2082), false, false),
        ];
        let after = with_primary(before, conn(incoming, Some(2080), true, false));

        assert_eq!(order(&after), vec![incoming, b, c]);
        assert_eq!(after.len(), 3, "one in, one out: the set never grows");
        assert!(!after.iter().any(|conn| conn.server_id == a));
        only_primary_is_first(&after);
    }

    #[test]
    fn making_the_current_primary_primary_again_changes_nothing() {
        let (a, b) = (ServerId::new(), ServerId::new());
        let before = vec![
            conn(a, Some(2080), true, true),
            conn(b, Some(2081), false, false),
        ];
        let after = with_primary(before, conn(a, Some(2080), true, true));

        assert_eq!(order(&after), vec![a, b]);
        assert_eq!(ports_of(&after), vec![Some(2080), Some(2081)]);
        only_primary_is_first(&after);
    }

    #[test]
    fn the_role_port_and_lan_flag_travel_with_the_role() {
        // `connect_primary` reads both off the applied Primary and puts them on the incoming
        // connection, so the port applications are pointed at keeps working across a switch. This is
        // the same rule `toggle_aux` applies when it promotes a member.
        let (a, b, incoming) = (ServerId::new(), ServerId::new(), ServerId::new());
        let before = vec![
            conn(a, Some(2080), true, true),
            conn(b, Some(2081), false, false),
        ];
        // `incoming` carries the role's attributes; `b` is untouched and keeps its own.
        let after = with_primary(before, conn(incoming, Some(2080), true, true));

        assert_eq!(after[0].socks_port, Some(2080));
        assert!(after[0].share_lan, "the role's LAN exposure is inherited");
        assert_eq!(after[1].socks_port, Some(2081));
        assert!(
            !after[1].share_lan,
            "an AUX member's LAN setting is its own, not the Primary's"
        );
    }

    #[test]
    fn a_switch_never_grows_the_set_past_the_connection_limit() {
        // The limit is 16 (`neko-domain/src/runtime.rs`). Under `Р2 = B` a switch is one-in-one-out,
        // so the way to reach it is `+`, never Enter — which is what makes "press Enter a lot"
        // harmless.
        let servers: Vec<ServerId> = (0..16).map(|_| ServerId::new()).collect();
        let before: Vec<RuntimeConnection> = servers
            .iter()
            .enumerate()
            .map(|(index, id)| {
                conn(
                    *id,
                    Some(2080 + u16::try_from(index).expect("small")),
                    index == 0,
                    false,
                )
            })
            .collect();
        assert_eq!(before.len(), 16);

        let mut current = before;
        for incoming in (0..8).map(|_| ServerId::new()) {
            let len_before = current.len();
            current = with_primary(current, conn(incoming, Some(2080), true, false));
            assert!(
                current.len() <= len_before,
                "a switch grew the set: {len_before} -> {}",
                current.len()
            );
            only_primary_is_first(&current);
        }
        assert_eq!(current.len(), 16);
    }

    #[test]
    fn a_switch_from_an_empty_set_is_just_the_new_connection() {
        // The first connection of a session has no former Primary to release, and the incoming set
        // is empty rather than absent — the two must not be confused, which is why this is its own
        // case rather than the degenerate branch of another one.
        let incoming = ServerId::new();
        let after = with_primary(Vec::new(), conn(incoming, None, true, false));
        assert_eq!(order(&after), vec![incoming]);
        assert_eq!(after[0].socks_port, None);
        only_primary_is_first(&after);
    }

    // ── the upstream supervisor's arithmetic (`ADR-0151`) ────────────────────────────────────────

    /// The retry ladder doubles and then stops. A loop that retried every tick would turn a router
    /// reboot into a process-start loop; a loop that gave up would be the bug this fixes.
    #[test]
    fn the_upstream_retry_ladder_doubles_from_fifteen_seconds_and_caps_at_five_minutes() {
        let expected = [
            (0, 15),
            (1, 30),
            (2, 60),
            (3, 120),
            (4, 240),
            (5, 300),
            (6, 300),
            (99, 300),
        ];
        for (failed_heals, seconds) in expected {
            assert_eq!(
                upstream_heal_delay(failed_heals).as_secs(),
                seconds,
                "after {failed_heals} failed heals"
            );
        }
    }

    /// Two strikes, not one: a single request can fail because one endpoint is blocked while the
    /// tunnel itself works, and a reconnect there is a self-inflicted outage.
    #[test]
    fn two_consecutive_probe_failures_are_required_before_reconnecting() {
        assert!(!upstream_strikes_reached(0));
        assert!(!upstream_strikes_reached(1));
        assert!(upstream_strikes_reached(2));
        assert!(upstream_strikes_reached(3));
    }

    /// A generation change is a new plan and resets every deadline and the ladder; a suspend does
    /// the same. Both must make the next probe and the next heal due immediately.
    #[test]
    fn a_new_generation_forgets_the_probe_schedule_and_the_retry_ladder() {
        let now = Instant::now();
        let mut state = UpstreamSupervisorState::default();
        assert!(state.probe_due(now), "the first probe is immediate");
        assert!(state.heal_due(now), "the first heal is immediate");

        state.last_probe = Some(now);
        state.last_heal = Some(now);
        state.strikes = 1;
        state.failed_heals = 3;
        assert!(!state.probe_due(now));
        assert!(
            !state.heal_due(now),
            "the ladder says two minutes, not zero"
        );

        state.observe_generation(7);
        assert_eq!(state.generation, Some(7));
        assert!(state.probe_due(now));
        assert!(state.heal_due(now));
        assert_eq!(state.strikes, 0);
        assert_eq!(state.failed_heals, 0);

        state.strikes = 2;
        state.failed_heals = 4;
        state.reset();
        assert_eq!(state.generation, None);
        assert_eq!(state.strikes, 0);
        assert_eq!(state.failed_heals, 0);
        assert!(state.probe_due(now));
    }

    /// An AUX-only plan is valid and must not be read as a dead Primary: restarting it every
    /// backoff tick would bump the generation and restart the AUX for no reason.
    #[test]
    fn only_a_plan_with_a_primary_is_supervised() {
        let mut desired = DesiredRuntime {
            generation: 1,
            profile_id: ProfileId::new(),
            socks_enabled: true,
            tun_enabled: false,
            tun_aux_port: None,
            connections: vec![runtime_conn(ServerId::new(), false)],
            chain: None,
        };
        assert!(!upstream_is_supervised(&desired), "AUX-only");
        desired
            .connections
            .push(runtime_conn(ServerId::new(), true));
        assert!(upstream_is_supervised(&desired));
        desired.socks_enabled = false;
        assert!(!upstream_is_supervised(&desired), "stopped");
        desired.socks_enabled = true;
        desired.connections.clear();
        assert!(!upstream_is_supervised(&desired), "disconnected");
    }

    /// The Primary is found by its role, not by its position: AUX ordering is not a contract and a
    /// supervisor that assumed index 0 would probe somebody else's port.
    #[test]
    fn the_applied_primary_is_found_by_role_not_by_position() {
        let primary = ServerId::new();
        let aux = ServerId::new();
        let connection = |server_id, primary: bool| AppliedConnection {
            server_id,
            socks_addr: "127.0.0.1:2080".parse().expect("a literal address"),
            primary,
            share_lan: false,
        };
        let snapshot = RuntimeSnapshot {
            desired: None,
            applied: neko_domain::AppliedRuntime {
                connections: vec![connection(aux, false), connection(primary, true)],
                ..neko_domain::AppliedRuntime::default()
            },
            observed: neko_domain::ObservedRuntime::default(),
            chain: neko_domain::ChainSnapshot::default(),
        };
        assert_eq!(
            applied_primary(&snapshot).map(|found| found.server_id),
            Some(primary)
        );

        let without_primary = RuntimeSnapshot {
            applied: neko_domain::AppliedRuntime {
                connections: vec![connection(aux, false)],
                ..neko_domain::AppliedRuntime::default()
            },
            ..snapshot
        };
        assert!(applied_primary(&without_primary).is_none());
    }
}

/// The WARP terms gate (`ADR-0104`, handbook §11.4).
///
/// Gated with the function it tests (`ADR-0084`). What it pins is not "the flag is checked" but the
/// two facts a refactor would quietly lose: that the **only** accepted value is `true` — no default,
/// no "absent means yes" — and that the refusal carries the error code a client already handles.
#[cfg(all(test, feature = "warp"))]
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
