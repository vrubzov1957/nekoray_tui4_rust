use crate::{
    action::Action,
    chain_view::ChainIntercept,
    input::{is_actionable, map_key},
    reducer::reduce_local,
    render, server_details,
    state::{
        BackendTransitionRequest, ConnectOrigin, FlashSeverity, ModalState, ShareStage, ShareState,
        UiState, share_stage,
    },
};
use crossterm::{
    event::{Event as CEvent, KeyCode, KeyModifiers},
    execute,
    terminal::{EnterAlternateScreen, LeaveAlternateScreen, disable_raw_mode, enable_raw_mode},
};
use neko_api::Client;
use neko_domain::{
    BackendMode, ErrorCode, Event, GroupKind, GroupSummary, OperationKind, OperationState,
    RuntimeStatus, ServerId, ServiceAction, SourceKind, SystemProxyStatus, TestOrder,
};
use ratatui::{Terminal, backend::CrosstermBackend};
use std::{
    io,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};
use tokio::sync::mpsc;

const GRAPH_FRAME_INTERVAL: Duration = Duration::from_millis(100);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum UiInvalidation {
    None,
    Traffic,
    Full,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RunOutcome {
    Quit,
    BackendTransition {
        target: BackendMode,
        uninstall_service: bool,
    },
}

/// An in-flight import/preview fetch running on the Tokio runtime instead of the render thread.
///
/// `preview_import` can reach out to an arbitrary URL (`SourceKind::Url`, or a single-line
/// `http(s)://` pasted through `Manual`/`Clipboard`). A slow or non-responding custom host would
/// otherwise stall this whole loop for up to the client's connect/read timeouts, freezing input
/// handling and rendering along with it — GitHub's raw/CDN endpoints just happen to answer fast
/// enough that the stall was never noticed there. The fetch now runs on a spawned task and this
/// handle is polled from `run_blocking` each tick instead of being awaited inline.
struct PendingImport {
    handle: tokio::task::JoinHandle<Result<neko_domain::ImportPreview, neko_domain::PublicError>>,
}

/// A plane transition — the raw tier's enable/disable, a TUN flip, or the confirmed exchange
/// between the two — running on the Tokio runtime instead of the render thread.
///
/// The same reason as [`PendingImport`], with a much larger constant. Bringing `zapretd` up means
/// spawning a privileged process and waiting for its control socket; taking it down means
/// signalling a rooted daemon and reaping it. Both used to be awaited inline in the event loop, so
/// the interface froze — no input, no repaint — for as long as the engine took, which is the lag
/// that was reported. Nothing here is a *decision*: the caller has already made it, including
/// whether the user had to confirm the exchange first.
struct PendingPlane {
    handle: tokio::task::JoinHandle<Result<PlaneOutcome, neko_domain::PublicError>>,
}

/// A confirmed chain toggle, running on the Tokio runtime instead of the render thread.
///
/// The last move that still called `rt.block_on` where the user pressed Enter. Turning the chain off
/// releases its AUX channels and restarts the Primary; turning it on runs a pre-flight and may stop
/// the raw tier — and either direction waits on the runtime's move gate, which a WARP speed/latency
/// sweep can hold for minutes. Awaiting it on the render thread is the reported freeze: no frame, no
/// `q`, no `Ctrl+C` until the backend answered. The shape is [`PendingPlane`]'s.
struct PendingChain {
    handle: tokio::task::JoinHandle<Result<neko_domain::RuntimeSnapshot, neko_domain::PublicError>>,
    /// Which way the toggle asked, so the flash names what actually happened.
    enable: bool,
}

/// One third-level gesture (`ADR-0243`), running off the render thread.
///
/// `toggle_mega` compiles and applies one process per child plus the parent's `mega-in` listener, so
/// it is a runtime move like any other. The slot is separate from [`PendingChain`] because its
/// success is a **child**, not the mode: the chain itself is untouched, and a flash that said
/// "chain mode on" over an attached exit would name the wrong subject.
struct PendingMega {
    handle: tokio::task::JoinHandle<Result<neko_domain::RuntimeSnapshot, neko_domain::PublicError>>,
    /// What the landed gesture did, in the words the flash prints.
    success: String,
}

/// A runtime move — a Primary connect, an AUX toggle, or a LAN share — running on the Tokio runtime
/// instead of the render thread.
///
/// The same reason as [`PendingPlane`], and the constant is why it was not obvious that this one
/// needed it. For an ordinary server the whole call is a compile and an apply, which is
/// milliseconds, so awaiting it inline was never noticed. A `WGx`/`MASQUEx` node is different: the plan
/// dials a loopback SOCKS port that a sidecar process of ours has to be listening on (`ADR-0117`), so
/// `connect_primary` starts that process first — stop the previous one under `STOP_GRACE`, wait for
/// the new one to bind under `READY_TIMEOUT`, then prove it tunnels under `PROBE_TIMEOUT`, once per
/// variant, under a 40-second budget.
///
/// Awaiting that on the render thread is the reported freeze: no input and no frame for as long as
/// the tunnel takes to come up. It was **intermittent** for a reason worth writing down, because it
/// is the whole shape of the bug report — a sidecar that is *already up* is answered out of the
/// actor's own map without touching a process, so the second connect to a node is instant and the
/// first one is not.
struct PendingConnect {
    handle: tokio::task::JoinHandle<Result<neko_domain::RuntimeSnapshot, neko_domain::PublicError>>,
    /// Where the move was started from, so that a failure lands on the surface that started it
    /// (`D-07`).
    ///
    /// The slot is taken when the task finishes, and the task's own result carries no memory of who
    /// asked for it — so the answer has to travel beside the handle. Without it, a refused enable
    /// from the Share modal would be reported by **replacing** the modal with the error screen, which
    /// is the defect the field exists to close.
    origin: ConnectOrigin,
}

/// A container-router availability check running on the Tokio runtime.
///
/// The same reason as [`PendingPlane`], with a strict time budget: the check shells out to the
/// container runtime's CLI, which can hang for as long as its own timeout when a daemon is wedged.
/// Opening the `Zapret` view must not wait for that, so the answer is collected from here with a
/// couple of seconds' grace and anything later is reported as "did not answer".
struct PendingRouter {
    handle: tokio::task::JoinHandle<RouterCheck>,
    /// Whether an unavailable result should raise the warning modal. Set when the check was caused by
    /// the user opening the view; the periodic check updates the control's colour silently rather
    /// than interrupting whatever the user is doing.
    notify: bool,
}

/// What a finished router check found.
struct RouterCheck {
    /// The probe, for the state to record. `Silent` on a timeout or a refusal.
    probe: crate::state::RouterProbe,
    /// The modal body when the router cannot serve, composed in the task so the render thread does
    /// no formatting and no second call.
    unavailable: Option<String>,
}

/// A read of the raw tier's two surfaces — the strategy catalog and the engine snapshot — running on
/// the Tokio runtime instead of the render thread.
///
/// Opening the virtual `Zapret` group used to do **two blocking round trips on the keystroke**: the
/// view entry called `refresh_zapret_state`, whose two halves each `rt.block_on(client.…)`. The
/// catalog read is a store query plus a catalog read, and on a large corpus that is where the
/// reported half-second went — a group switch between ordinary groups is one `set_current_group`, so
/// it is under 100 ms, and this path has to meet that budget too. The comment on the router check two
/// functions away already stated the rule this obeys: opening the view must not wait for a read.
///
/// The reads are landed asynchronously and the cursor is placed when the catalog arrives, so the
/// first frame after the keypress is drawn from whatever the TUI already held rather than from a
/// round trip. Both halves are best-effort: a transient API failure must not stop the view opening.
struct PendingZapret {
    handle: tokio::task::JoinHandle<ZapretReads>,
}

/// What a finished [`PendingZapret`] hands back.
///
/// Two `Option`s rather than a `Result`, because the halves fail independently and either one
/// arriving is useful on its own.
struct ZapretReads {
    catalog: Option<neko_control::ZapretCatalog>,
    engine: Option<neko_domain::ZapretEngineSnapshot>,
}

/// A read of the live flow list for the `m` window, running on the Tokio runtime instead of the
/// render thread.
///
/// The third instance of one rule, after [`PendingZapret`] and [`PendingRouter`]: **opening a view
/// must not wait for a read**. Here the read is `AppService::runtime_flows`, which queries up to three
/// sing-box clash controllers with a 1.2 s budget each, and it was awaited inline both when the window
/// opened and again on its one-second tick. That is the reported freeze, and its size has nothing to
/// do with how many flows there are — which is why "there is only one chain and ten connections" was
/// the right observation and the wrong suspect.
struct PendingFlows {
    handle: tokio::task::JoinHandle<
        Result<Vec<neko_domain::RuntimeFlowSummary>, neko_domain::PublicError>,
    >,
}

/// A WARP transition — a variant sweep, or the create — running on the Tokio runtime instead of the
/// render thread.
///
/// This is the fix for the reported freeze, and the freeze was not a slow engine: a sweep walks every
/// variant in turn, a probe each under `PROBE_TIMEOUT` (8 s), and the create posts to Cloudflare's
/// registration endpoint, which on a network that blocks it runs to the client's timeout. Awaiting
/// either inline means no input and no repaint for as long as it runs, which is the "hung for a
/// minute, dead" the maintainer reported. Nothing here is a *decision*: the caller has already made
/// it, including which profile the window's cursor names, and [`apply_pending_warp`] is the only
/// place the result lands.
///
/// The refusal that guards the second press lives in [`PendingWork::warp_in_flight`], and it is a
/// correctness requirement rather than a courtesy for the same reason the plane controls refuse: two
/// sweeps of the same profile would each start that profile's sidecar and each write a verdict per
/// variant, so the loser of the race would overwrite the winner's table with its own.
#[cfg(feature = "warp")]
struct PendingWarp {
    handle: tokio::task::JoinHandle<WarpOutcome>,
}

/// What a WARP transition is for.
///
/// There is **one** arm, and the two that are gone are the point of the third pass. `Connect` went
/// with `ADR-0112`: a WARP row is an ordinary row, so `Enter` on it is `Action::SelectConnect` →
/// `AppService::connect_primary`, which starts the row's sidecar as a transparent prerequisite and
/// then moves the Primary through the ordinary `PrimarySwitch`. `Test` — the variant sweep — went
/// with `ADR-0113`, because it was a **WARP-specific tester** and the maintainer's instruction is
/// explicit: "не нужны сложные warp-тестеры". A `WGx`/`MASQUEx` node is tested by `l`/`s`, in the group,
/// through the same `test_server` a VLESS row uses; the sweep that walked a profile's transports was
/// a second, WARP-only notion of "is it reachable" and there is no longer anything for it to decide.
///
/// What is left is the one thing the interface genuinely cannot do without the subsystem: **obtain a
/// profile**. That is the whole difference between the `WARP` group and an ordinary one.
#[cfg(feature = "warp")]
enum WarpIntent {
    /// The panel's top section: register a new device. No node is written.
    CreateDevice {
        /// The transport the device registers as.
        transport: neko_domain::WarpTunnelKind,
        /// The loopback SOCKS5 port the registration is sent through. `None` is direct.
        via: Option<u16>,
    },
    /// The panel's bottom section: measure one batch of endpoint candidates.
    Scan {
        device_row: String,
        batch: usize,
        seed: u64,
        round: usize,
        /// Erase the stored list before measuring (`r`), rather than append (`n`).
        clear: bool,
    },
    /// Write a node from the selected device and endpoint.
    Accept {
        device_row: String,
        endpoint: neko_domain::WarpEndpointSummary,
    },
    /// Delete a device row; its nodes are snapshots and stay.
    DeleteDevice { id: String },
}

/// What a finished WARP acquire hands back to the render thread.
///
/// Not a `Result`, unlike [`PlaneOutcome`], and the difference is the point: every way an acquire can
/// end has its own designed words, and the refusal one needs the modal's fields as well as a message
/// — the modal has to come back with the refusal inside it.
///
/// There was a second field, `warp`, holding the subsystem snapshot the transition produced. It went
/// with the snapshot itself (`ADR-0117`): the acquire writes a `servers` row and the ordinary
/// `CatalogInvalidated` is what tells the interface, so there was nothing left for the field to carry.
#[cfg(feature = "warp")]
struct WarpOutcome {
    /// What to say.
    message: Option<WarpMessage>,
}

/// What to say once a WARP transition lands.
///
/// Two arms, both about the create. The two that went were the sweep's (`ADR-0113`): with the
/// WARP-specific tester gone there is no variant table to report on, and a `WGx`/`MASQUEx` node's
/// reachability is the ordinary `l`/`s` result the table already draws.
#[cfg(feature = "warp")]
enum WarpMessage {
    /// A device was registered or imported; the panel appends it and selects it.
    DeviceCreated {
        device: neko_domain::WarpDeviceSummary,
    },
    /// A device create was refused.
    DeviceRefused {
        error: neko_domain::PublicError,
        transport: neko_domain::WarpTunnelKind,
        via: Option<u16>,
    },
    /// A scan finished; the whole (stored) list is the answer.
    Endpoints {
        endpoints: Vec<neko_domain::WarpEndpointSummary>,
    },
    /// A scan could not run at all.
    ScanRefused { error: neko_domain::PublicError },
    /// Writing the node was refused for a reason other than a duplicate.
    AcceptRefused { error: neko_domain::PublicError },
    /// A device row was removed.
    DeviceDeleted { id: String },
    /// The accept hit an existing device × endpoint pair.
    Duplicate { message: String },
    /// The create ran, and the new profile now has its node.
    ///
    /// `server_id` travels because the cursor lands on the **node**, not on the catalogue entry: since
    /// `ADR-0112` the group lists `servers` rows, so "show the user what they just made" means
    /// selecting a row — and obtaining a tunnel and connecting to one are still two actions, the
    /// second being `Enter` on that row.
    Added {
        name: String,
        server_id: Option<neko_domain::ServerId>,
    },
}

/// A snapshot-layer call running on the Tokio runtime instead of the render thread.
///
/// The same rule as every other slot here: a keypress must not block the interface for the length of
/// a backend call. A **capture** reads the container tier under a ten-second budget, a **preview**
/// gathers the facts and plans, and a **restore start** creates an operation — none of them is a
/// decision the render thread can make, and all of them can take longer than a frame.
///
/// `intent` is kept beside the handle because the result means different things depending on what
/// was asked: a `Captured` refreshes the summary, a `Previewed` opens a modal or reports a refusal,
/// and a `RestoreStarted` hands over to the operation list. `apply_pending_layer` is the only place
/// the result lands.
struct PendingLayer {
    handle: tokio::task::JoinHandle<LayerOutcome>,
}

/// What a layer call is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LayerIntent {
    /// Save the current state; `replace` is the confirmation.
    Capture { replace: bool },
    /// Read what a restore would do.
    Preview,
    /// Start the restore transaction.
    RestoreStart { expected_generation: u64 },
}

/// What a finished layer call hands back.
///
/// One enum rather than a `Result` per arm, because the three calls answer with three different
/// types and the caller has to branch on which one it asked for anyway.
enum LayerOutcome {
    Captured(Result<neko_domain::LayerSummary, neko_domain::PublicError>),
    Previewed(Result<neko_domain::LayerPreview, neko_domain::PublicError>),
    RestoreStarted(Result<neko_domain::OperationSnapshot, neko_domain::PublicError>),
}

/// Work the render thread has handed to the Tokio runtime and not yet collected.
///
/// One struct rather than a second `&mut Option<…>` parameter threaded through every function: the
/// slots are the same kind of thing (a handle to poll) and they are consumed in the same place, so
/// they belong together.
#[derive(Default)]
struct PendingWork {
    import: Option<PendingImport>,
    plane: Option<PendingPlane>,
    /// The chain toggle. Its own slot rather than the plane slot: it replaces the runtime snapshot
    /// and the plane slot carries a whole [`PlaneOutcome`], so sharing one would make the chain's
    /// result look like a plane transition that moved something it did not.
    chain: Option<PendingChain>,
    /// The third-level gesture slot (`ADR-0243`). Ungated like [`Self::connect`]: `shift+<n>` in the
    /// mega mode exists on every build.
    mega: Option<PendingMega>,
    /// The runtime-move slot. Not gated, unlike [`Self::warp`]: the keys that fill it exist on every
    /// build, and a `WGx`/`MASQUEx` node is an ordinary catalogue row rather than a subsystem's private
    /// state.
    connect: Option<PendingConnect>,
    router: Option<PendingRouter>,
    zapret: Option<PendingZapret>,
    /// The zapret exit slot — a start/stop/move or a LAN share. Added in iteration 59 with the
    /// deferral of the two exit keys; see [`PendingExit`] for the freeze it removes.
    exit: Option<PendingExit>,
    /// The `m` window's flow read. Ungated like [`Self::connect`]: the `m` key exists on every build.
    flows: Option<PendingFlows>,
    /// The snapshot-layer slot. Ungated like [`Self::flows`]: `F` and `f` exist on every build, and a
    /// backend that does not offer the feature is refused by the capability check, not by a `cfg`.
    layer: Option<PendingLayer>,
    /// The WARP transition slot. Gated with the subsystem it drives (`ADR-0084`) — the field is an
    /// `Option`, so a default build's `Default` is the same `None` either way.
    #[cfg(feature = "warp")]
    warp: Option<PendingWarp>,
}

impl PendingWork {
    /// Whether a plane transition is in flight.
    ///
    /// The plane controls are refused while one is, and the reason is not politeness: they are
    /// *flips*. `toggle_tun` inverts whatever the runtime is currently set to, so a second press
    /// issued before the first has landed would be applied against the pre-transition state and
    /// cancel it out. The refusal is announced rather than silent.
    fn plane_in_flight(&self) -> bool {
        self.plane.is_some()
    }

    /// Whether a confirmed chain toggle is in flight.
    ///
    /// The same correctness reason as [`Self::plane_in_flight`]: `set_chain` is a read-modify-write
    /// of the plan, and a second move issued into it would be applied against the snapshot this one
    /// is about to replace.
    fn chain_in_flight(&self) -> bool {
        self.chain.is_some()
    }

    /// Whether a third-level gesture is in flight.
    ///
    /// A read-modify-write of the plan like the chain toggle, so the same rule applies: a second one
    /// issued into it would be applied against the snapshot this one is about to replace.
    fn mega_in_flight(&self) -> bool {
        self.mega.is_some()
    }

    /// Whether an exit operation is in flight.
    ///
    /// Refused rather than queued, like the plane keys and for a sharper reason: the operation reads
    /// the container list, decides, and then writes. Two of them interleaved could decide "start" from
    /// a list the other is about to change, which is how a strategy ends up answering on two ports.
    fn exit_in_flight(&self) -> bool {
        self.exit.is_some()
    }

    /// Whether a runtime move is in flight.
    ///
    /// A correctness requirement rather than a courtesy, and sharper here than for the planes: a
    /// move ends by **replacing** the runtime snapshot, so a second one issued before the first lands
    /// would be applied against the state the first is about to replace — and the loser of the race
    /// would leave the screen showing a runtime that is not the one running. Before this slot existed
    /// the race could not happen, because the first move held the render thread for its whole
    /// duration; deferring it is what makes the refusal necessary rather than merely polite.
    fn connect_in_flight(&self) -> bool {
        self.connect.is_some()
    }

    /// Where the in-flight runtime move was started from, if one is in flight (`HB` §6.5).
    ///
    /// Read by [`share_stage`], which needs it to answer "is the modal waiting" — and by nothing else,
    /// which is why it returns the reference rather than a copy of the whole [`ConnectOrigin`].
    fn connect_origin(&self) -> Option<&ConnectOrigin> {
        self.connect.as_ref().map(|connect| &connect.origin)
    }

    /// Whether a WARP transition is in flight.
    ///
    /// Cfg-free while the slot it reads is not, and that is the shape the `warp_group_shown` flag
    /// already established: a predicate that every caller goes through must not force a `cfg` on
    /// those callers. In a build without the feature the slot does not exist, so no transition can
    /// ever be in flight — which is exactly what this answers.
    /// Whether a snapshot-layer call is in flight.
    ///
    /// A correctness requirement like the others: two captures would race the singleton row, and a
    /// second preview landing after a restore started would reopen a confirmation for a plan the
    /// transaction has already replaced.
    fn layer_in_flight(&self) -> bool {
        self.layer.is_some()
    }

    fn warp_in_flight(&self) -> bool {
        #[cfg(feature = "warp")]
        let in_flight = self.warp.is_some();
        #[cfg(not(feature = "warp"))]
        let in_flight = false;
        in_flight
    }
}

/// What a plane transition is for.
///
/// Every arm moves **one** plane. There is no arm that moves two, and that is the change rather than
/// a simplification: until the container placement the raw tier and TUN could not steer at once, so
/// the interesting transition was the ordered exchange between them. An exit lives in its own network
/// namespace and TUN lives on the host, so the two are now independent — `t` flips TUN and leaves
/// zapret alone, `z` flips the tier and leaves TUN alone, and neither has an opinion about the other
/// (ADR-0048).
enum PlaneIntent {
    /// Take the raw tier down.
    ZapretOff,
    /// Enable the raw tier **without choosing a strategy**, after verifying its placement can serve.
    ///
    /// This is what `z`-on means under the container placement, and it is deliberately *not* a
    /// variant of [`Self::ZapretOn`]: that one names a strategy, and the whole point of arming is that
    /// no strategy is named. The virtual group's presence follows the armed state, so this is also
    /// what makes the strategies reachable in the first place.
    ZapretArm,
    /// Bring the raw tier up on a strategy, replacing whatever was active.
    ZapretOn {
        selector: String,
        /// The exit's published port, when the user pinned one.
        ///
        /// Carried through the transition rather than applied afterwards, because the port is
        /// chosen *while* the exit is started — `exit up <strategy> <port>` is one operation, and
        /// re-pointing an exit that is already up would restart its container for nothing.
        port: Option<u16>,
    },
    /// Flip TUN.
    TunToggle,
    /// Put the TUN on one server's **AUX channel** (`ADR-0169`, `shift+t`).
    ///
    /// A separate arm from [`Self::TunToggle`] rather than a payload on it, because the two mean
    /// different things to the user and to the service: `t` is a statement about the plane with no
    /// subject, and this one names a row. The service resolves the port, because the port is the
    /// coordinator's, and it turns the plane **off** when it is already on — which is what makes
    /// `t` and `shift+t` identical in that state.
    TunAux { server_id: ServerId },
    /// Run the resolver's enable transaction (§D7): preflight → engine → canary → apply → verify.
    ///
    /// It rides the same pending-work mechanism as the packet planes even though the resolver is
    /// **not** a plane — it owns no SOCKS channel and is not a `RuntimeSlot` (see
    /// `neko_domain::dns`). What it shares is the shape: a control action that takes seconds, must
    /// not run on the render thread, and must refuse a second press while it is in flight, because
    /// the transaction's first step reads the system resolver's current value and applying twice
    /// would snapshot the change the first run just made.
    DnsEnable,
    /// Run the resolver's disable transaction: put the system resolver back, then stop the engine.
    DnsDisable,
}

/// What to say once a transition lands.
///
/// A name rather than a finished string because one of these can only be decided *after* the new
/// state is applied: "TUN enabled" versus "TUN disabled" is a question about the runtime the task
/// produced, not about what was asked for.
enum PlaneMessage {
    Tun,
    Zapret {
        enabled: bool,
    },
    /// The tier was armed: on, placement verified, no strategy steering.
    ///
    /// Its own message rather than `Zapret { enabled: true }` because the flash has to say something
    /// the user can act on, and "zapret enabled" would describe a state where nothing is steering —
    /// which is the exact confusion this whole track exists to remove.
    ZapretArmed,
    /// The resolver's transaction finished. The direction is carried rather than read back, because
    /// the flash has to name the *outcome the transaction reached*, which for an enable may be the
    /// honest "engine is up but your system resolver was not changed" — a `bool` could not say that.
    Dns {
        outcome: DnsFlash,
    },
}

/// What an enable or disable transaction actually reached, for the flash line.
///
/// Three cases rather than a `bool` because [`neko_domain::DnsState`] has three ends that are all
/// *successful* and all mean different things to the user: `On` (their lookups go through us),
/// `Ready` (the engine answers but their system resolver still points at the provider, so they must
/// run something else), and `Off` after a disable. Collapsing `Ready` into "enabled" would be the
/// claim ADR-0037 forbids.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DnsFlash {
    /// The system resolver now points at the engine and the canary passed.
    On,
    /// The engine answers but the system resolver was not touched — an unsupported backend, or a
    /// declined elevation prompt. The user is told what to run instead.
    Ready,
    /// The system resolver was put back and the engine stopped.
    Off,
}

impl DnsFlash {
    /// The flash for a finished transaction, read off the state the transaction produced.
    ///
    /// The state, not the intent: an `enable` that ended at `Ready` must not flash "enabled", and a
    /// `disable` of something we did not own ends at `Off` whether or not there was anything to undo.
    fn of(state: neko_domain::DnsState) -> Self {
        match state {
            neko_domain::DnsState::On => Self::On,
            neko_domain::DnsState::Ready => Self::Ready,
            _ => Self::Off,
        }
    }
}

/// What a finished plane transition hands back to the render thread.
///
/// Every field is optional because the transition decides what it moved: a TUN flip returns a
/// runtime snapshot and no engine state, a strategy change the reverse. The catalog is re-read
/// *inside* the task whenever the transition wrote the persisted `active` row, so this path does no
/// I/O on the render thread at all.
struct PlaneOutcome {
    runtime: Option<neko_domain::RuntimeSnapshot>,
    zapret: Option<neko_domain::ZapretEngineSnapshot>,
    catalog: Option<neko_control::ZapretCatalog>,
    /// The exits as they stand *after* the transition, when it could have changed them.
    ///
    /// Fetched in the task for the same reason the catalog is: the `m` window shows the exits, and an
    /// enable that left the list stale would have the user open the window and read the state from
    /// before their own keystroke.
    exits: Option<neko_control::ZapretExitStatus>,
    /// The resolver's state *after* the transition, when it could have changed it.
    ///
    /// A whole snapshot rather than the state alone, so the header's button, its message and the
    /// modal that explains a failure are all written from the one value the transaction produced —
    /// the same convergence the three zapret surfaces get from this one struct.
    dns: Option<neko_domain::DnsSnapshot>,
    message: PlaneMessage,
}

/// What a termination signal asks the backend to do at the next safe point.
///
/// The distinction is the whole fix for the maintainer's report: a **daemon** backend belongs to
/// another process and outlives this one, so a closed terminal must not send it anything; an
/// **embedded** backend belongs to this process, and leaving without stopping it leaves its engines
/// holding ports and its journal claiming a runtime that no longer has an owner.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum TerminationExit {
    StopThenQuit,
    Quit,
}

#[must_use]
pub(crate) const fn termination_exit(mode: BackendMode) -> TerminationExit {
    match mode {
        BackendMode::Embedded => TerminationExit::StopThenQuit,
        BackendMode::Daemon => TerminationExit::Quit,
    }
}

/// Ask the process to leave at the next safe point instead of dying on the signal.
///
/// A terminal close delivers `SIGHUP`, and a `kill` delivers `SIGTERM`. Before this existed the
/// process died wherever it happened to be — including between "the daemon has stopped its runtime
/// for the handoff" and "the replacement embedded owner exists", which is the window in which the
/// reported installation was left without a backend. The flag is read by the render loop, which is
/// the only place that may perform a backend call, so the gesture that was already in progress
/// finishes rather than being cut in half (`ADR-0204`).
#[cfg(unix)]
fn spawn_termination_flag() -> Arc<AtomicBool> {
    let flag = Arc::new(AtomicBool::new(false));
    let raised = Arc::clone(&flag);
    tokio::spawn(async move {
        use tokio::signal::unix::{SignalKind, signal};
        let Ok(mut hup) = signal(SignalKind::hangup()) else {
            return;
        };
        let Ok(mut term) = signal(SignalKind::terminate()) else {
            return;
        };
        tokio::select! {
            _ = hup.recv() => {}
            _ = term.recv() => {}
        }
        raised.store(true, Ordering::SeqCst);
        tracing::info!(
            target: neko_domain::CHAIN_LOG_TARGET,
            "a termination signal arrived; the interface will leave at a safe point"
        );
    });
    flag
}

#[cfg(not(unix))]
fn spawn_termination_flag() -> Arc<AtomicBool> {
    // Windows reports a console close as `CTRL_CLOSE_EVENT`, which the runtime cannot turn into a
    // callback without `unsafe`; the terminal is gone either way, and the daemon is unaffected. The
    // embedded case is covered by the same journal recovery the daemon's own start performs.
    Arc::new(AtomicBool::new(false))
}

pub async fn run(client: Client) -> Result<RunOutcome, neko_domain::PublicError> {
    // The log clock's zone table is read once, here, so that no frame ever opens a file (`R-05`):
    // every log line asks for the offset in force at its own instant, and the draw path has a budget.
    crate::local_time::warm();
    let terminated = spawn_termination_flag();
    let bootstrap = client.bootstrap().await?;
    let service =
        client
            .service_status()
            .await
            .unwrap_or_else(|error| neko_domain::ServiceSnapshot {
                message: Some(format!("service status unavailable: {}", error.message)),
                ..neko_domain::ServiceSnapshot::default()
            });
    let mut events = client.events().await?;
    let (tx, rx) = mpsc::channel(512);
    let event_task = tokio::spawn(async move {
        while let Some(event) = events.recv().await {
            if tx.send(event).await.is_err() {
                break;
            }
        }
    });
    let handle = tokio::runtime::Handle::current();
    let result = tokio::task::spawn_blocking(move || {
        run_blocking(client, bootstrap, service, rx, handle, terminated)
    })
    .await
    .map_err(|e| {
        neko_domain::PublicError::new(ErrorCode::Internal, "TUI task failed").detail(e.to_string())
    });
    // Backend switching can re-enter the TUI several times in one process. Abort the old event
    // pump explicitly so a quiet SSE/local stream cannot survive forever after its UI receiver is
    // dropped and retain a stale backend connection.
    event_task.abort();
    result?
}

fn run_blocking(
    client: Client,
    bootstrap: neko_domain::BootstrapSnapshot,
    service: neko_domain::ServiceSnapshot,
    mut backend_rx: mpsc::Receiver<neko_domain::EventEnvelope>,
    rt: tokio::runtime::Handle,
    terminated: Arc<AtomicBool>,
) -> Result<RunOutcome, neko_domain::PublicError> {
    let mut guard = TerminalGuard::enter()?;
    // Declared **after** the guard so it is dropped first: the reader stops and restores the console's
    // mode while raw mode is still on, and `disable_raw_mode` then runs on a console nobody is
    // reading. The reader is the only reader of the console from here on (`ADR-0158`).
    let console = crate::console::ConsoleInput::spawn().map_err(ioe)?;
    let mut state = UiState::from_bootstrap(bootstrap);
    state.service = service;
    // Once, before the first frame — see [`seed_after_bootstrap`] for what a bootstrap cannot answer
    // and why every rebuild from one has to ask the backend for it.
    seed_after_bootstrap(&client, &rt, &mut state);
    // The bootstrap no longer reads anything WARP-specific (`ADR-0117`). The labelled group's
    // **nodes** are ordinary `servers` rows, so `groups` and the catalogue carry them like any other
    // group's — and the group itself is just a row. There was a `warp_status` read here, and it went
    // with the snapshot it filled: nothing on screen needed a second opinion about a group the
    // catalogue already describes.
    let mut pending = PendingWork::default();
    let mut dirty = true;
    let mut traffic_dirty = false;
    let mut last_graph_draw = Instant::now();
    let mut last_resort = Instant::now();
    let effects_started = Instant::now();
    let mut last_effect = Instant::now();
    let mut last_flow_refresh = Instant::now();
    // The `Scan` row's dots are drawn from the batch's own start time, so the frame has to be
    // repainted while one runs; nothing else on the panel moves meanwhile.
    #[cfg(feature = "warp")]
    let mut last_scan_dots = Instant::now();
    // How often the container router is re-checked while the raw tier is on. Slow on purpose: the
    // check shells out to the runtime's CLI, and the fact it watches (does Docker still answer) changes
    // on human timescales, not on frame timescales. It is what turns the `zapret` control red after a
    // user quits Docker, without them having to reopen the view.
    let mut last_router_check = Instant::now();
    loop {
        if terminated.load(Ordering::SeqCst) {
            // A safe point: no keystroke is being processed and no transaction is half-applied by
            // this thread. An embedded owner stops its planes before leaving, so its engines and
            // their ports go with it; a daemon owner is **not told anything** — it outlives this
            // process by design, and the reported failure was a TUI taking its backend down.
            if termination_exit(state.mode) == TerminationExit::StopThenQuit {
                // A confirmed move may still be waiting on the same gate the stop is about to take.
                // Abort it first: at shutdown the user asked to leave, not to finish the change, and
                // the journal is what the next start reconciles from.
                if let Some(chain) = pending.chain.take() {
                    chain.handle.abort();
                }
                if let Some(mega) = pending.mega.take() {
                    mega.handle.abort();
                }
                // Bounded: `stop_runtime` restores the proxy and stops every plane, and a backend
                // busy with a sweep must not make `q` wait forever. Ten seconds is enough for every
                // ordinary stop and short enough that a wedged one is reported rather than suffered.
                match rt.block_on(tokio::time::timeout(
                    Duration::from_secs(10),
                    client.stop_runtime(),
                )) {
                    Ok(Ok(runtime)) => state.replace_runtime(runtime),
                    Ok(Err(error)) => tracing::warn!(
                        message = %error.message,
                        detail = ?error.detail,
                        "the embedded runtime could not be stopped on the way out"
                    ),
                    Err(_) => tracing::warn!(
                        "the embedded runtime did not stop within 10 s; leaving it to the next start"
                    ),
                }
            }
            break;
        }
        while let Ok(env) = backend_rx.try_recv() {
            match apply_backend_event(&mut state, env, &client, &rt) {
                UiInvalidation::None => {}
                UiInvalidation::Traffic => traffic_dirty = true,
                UiInvalidation::Full => dirty = true,
            }
        }
        // Both handles are polled, never awaited: `rt.block_on` on a finished handle returns at
        // once, so the loop collects the result without ever waiting for it (see `PendingImport`
        // and `PendingPlane`). This is the only place the results are applied, which is why the
        // render thread holds no lock, no `await` and no privileged call while one is in flight.
        if let Some(import) = &pending.import
            && import.handle.is_finished()
        {
            let finished = pending.import.take().expect("checked finished above");
            apply_pending_import(&mut state, rt.block_on(finished.handle));
            dirty = true;
        }
        let plane_finished = pending
            .plane
            .as_ref()
            .is_some_and(|plane| plane.handle.is_finished());
        if plane_finished {
            let finished = pending.plane.take().expect("checked finished above");
            apply_pending_plane(&mut state, rt.block_on(finished.handle));
            dirty = true;
        }
        // The chain toggle, polled like the plane slot above. This is the move that used to hold
        // the event thread for a minute after a WARP sweep; it now only lands here once it is done.
        let chain_finished = pending
            .chain
            .as_ref()
            .is_some_and(|chain| chain.handle.is_finished());
        if chain_finished {
            let finished = pending.chain.take().expect("checked finished above");
            apply_pending_chain(&mut state, rt.block_on(finished.handle), finished.enable);
            dirty = true;
        }
        // The third-level gesture, polled the same way.
        let mega_finished = pending
            .mega
            .as_ref()
            .is_some_and(|mega| mega.handle.is_finished());
        if mega_finished {
            let finished = pending.mega.take().expect("checked finished above");
            apply_pending_mega(&mut state, rt.block_on(finished.handle), &finished.success);
            dirty = true;
        }
        // The runtime move, polled the same way and for the same reason. Its constant is not fixed:
        // it is milliseconds for an ordinary server and up to the WARP sidecar's own budget for a
        // `WGx`/`MASQUEx` node, which is why it cannot be awaited inline and why the notice it sets
        // distinguishes the two cases.
        let connect_finished = pending
            .connect
            .as_ref()
            .is_some_and(|connect| connect.handle.is_finished());
        if connect_finished {
            let finished = pending.connect.take().expect("checked finished above");
            apply_pending_connect(&mut state, rt.block_on(finished.handle), finished.origin);
            dirty = true;
        }
        let router_finished = pending
            .router
            .as_ref()
            .is_some_and(|router| router.handle.is_finished());
        if router_finished {
            let finished = pending.router.take().expect("checked finished above");
            apply_pending_router(&mut state, rt.block_on(finished.handle), finished.notify);
            dirty = true;
        }
        // The exit slot, polled the same way and for the reported reason: `docker ps` and `docker run`
        // through the carrier's CLI used to run on this thread, which is the ten-second freeze the
        // maintainer saw when starting a container exit (`ADR-0158`'s "a keystroke never waits").
        let exit_finished = pending
            .exit
            .as_ref()
            .is_some_and(|exit| exit.handle.is_finished());
        if exit_finished {
            let finished = pending.exit.take().expect("checked finished above");
            apply_pending_exit(
                &client,
                &rt,
                &mut state,
                &mut pending,
                rt.block_on(finished.handle),
            );
            dirty = true;
        }
        let zapret_read_finished = pending
            .zapret
            .as_ref()
            .is_some_and(|zapret| zapret.handle.is_finished());
        if zapret_read_finished {
            let finished = pending.zapret.take().expect("checked finished above");
            apply_pending_zapret(&mut state, rt.block_on(finished.handle));
            dirty = true;
        }
        let flows_finished = pending
            .flows
            .as_ref()
            .is_some_and(|flows| flows.handle.is_finished());
        if flows_finished {
            let finished = pending.flows.take().expect("checked finished above");
            apply_pending_flows(&mut state, rt.block_on(finished.handle));
            dirty = true;
        }
        // The snapshot slot, polled the same way. A capture is bounded by the container budget and a
        // restore start is quick, but neither may hold the render thread while it runs.
        let layer_finished = pending
            .layer
            .as_ref()
            .is_some_and(|layer| layer.handle.is_finished());
        if layer_finished {
            let finished = pending.layer.take().expect("checked finished above");
            apply_pending_layer(&mut state, rt.block_on(finished.handle));
            dirty = true;
        }
        // The WARP slot, polled the same way and for the same reason — with the largest constant of
        // the five. `up` sweeps the attempt table under a 40-second budget, so this is the handle
        // whose being awaited inline was the reported freeze; it is also the reason a notice can now
        // appear one frame after the keypress instead of after the sweep.
        #[cfg(feature = "warp")]
        if pending
            .warp
            .as_ref()
            .is_some_and(|warp| warp.handle.is_finished())
        {
            let finished = pending.warp.take().expect("checked finished above");
            // The create is the one arm that ends with the catalogue changed, and it says so rather
            // than re-reading it itself: a re-read needs a `Client`, and `apply_pending_warp` is the
            // half of this path that is tested without a backend. Best-effort — the profile exists and
            // the flash is the answer; a table left one read behind is corrected by the next `R` or
            // group switch.
            if apply_pending_warp(&mut state, rt.block_on(finished.handle)) {
                let _ = reload_current(&client, &rt, &mut state);
            }
            dirty = true;
        }
        // Keep the router's availability fresh while the tier is on — or while the strategy list is
        // open, because that view is the one whose rows would look startable on a router that is gone.
        // `request_router_check` is a no-op while one is already in flight, so a wedged daemon cannot
        // pile up tasks — and the timer resets either way, leaving the next attempt a full interval
        // away rather than a spin.
        //
        // The cadence is **faster while a doubt is open**, which is the opposite of a backoff and is
        // deliberate. A backoff is right when the cost of asking is the problem; here the problem is
        // how long a wrong screen stays wrong, and the two halves pull opposite ways: a doubt has to
        // be resolved by two more probes, so waiting five seconds between them would hold a false
        // reading — or a true one — for a quarter of a minute. Shortening the interval *only* while
        // `strikes > 0` keeps the steady-state cost where it was, which matters because the probe
        // spawns the runtime's CLI.
        let router_interval = if state.zapret_router_strikes > 0 {
            ROUTER_CONFIRM_INTERVAL
        } else {
            ROUTER_CHECK_INTERVAL
        };
        if (state.zapret_enabled() || state.zapret_view)
            && last_router_check.elapsed() >= router_interval
        {
            // Told only while the user is looking at the strategies. The header's colour follows the
            // verdict either way; a modal is for the screen whose rows are about to look startable.
            request_router_check(&client, &rt, &mut pending, state.zapret_view);
            last_router_check = Instant::now();
        }
        if traffic_dirty && last_graph_draw.elapsed() >= GRAPH_FRAME_INTERVAL {
            dirty = true;
        }
        if state.expire_flash(Instant::now()) {
            dirty = true;
        }
        // The virtual `Zapret` entry is present while the plane is live **or its last start failed**,
        // so a plane that stopped — from the `z` control, a TUN switch, or a health tick that saw the
        // engine exit — takes the entry out of the order, while a failed start leaves the group where
        // the user can retry it (ADR-0160). Reconcile here rather than at each transition: this is
        // the one place every source of the change converges (ADR-0037 decision 2).
        if state.reconcile_zapret_view() {
            dirty = true;
        }
        // The mega-chain mode follows its channel (`ADR-0243`): a chain turned off, a parent
        // disconnected or a restore that replaced the plan all arrive through the runtime snapshot,
        // and this is the one place every source converges.
        if state.reconcile_mega_control() {
            dirty = true;
        }
        // There is nothing to reconcile for the `WARP` group any more (`ADR-0112`). It is a real group
        // in `groups` with real `servers` rows, so the three things the two functions here used to
        // settle are settled by the ordinary machinery: "is the group there" is a fact about `groups`,
        // "does it have rows" is the ordinary catalogue read, and the cursor is the server cursor,
        // which `set_cursor` already keeps valid against the projection it points into.
        if state.projection_dirty && last_resort.elapsed() >= Duration::from_millis(250) {
            state.catalog.rebuild_projection(state.sort);
            state.projection_dirty = false;
            last_resort = Instant::now();
            dirty = true;
        }
        if state.effects_enabled {
            let elapsed_ms =
                u64::try_from(effects_started.elapsed().as_millis()).unwrap_or(u64::MAX);
            let tick = elapsed_ms / crate::effects::FRAME_MS;
            let cadence = if crate::effects::animation_active(tick) {
                Duration::from_millis(crate::effects::FRAME_MS)
            } else {
                Duration::from_millis(500)
            };
            if tick != state.effects_tick && last_effect.elapsed() >= cadence {
                state.effects_tick = tick;
                last_effect = Instant::now();
                dirty = true;
            }
        }
        #[cfg(feature = "warp")]
        if matches!(
            state.modal.as_ref(),
            Some(ModalState::WarpAdd {
                busy: crate::state::WarpBusy::Scanning { .. } | crate::state::WarpBusy::Cancelling,
                ..
            })
        ) && last_scan_dots.elapsed() >= Duration::from_millis(400)
        {
            last_scan_dots = Instant::now();
            dirty = true;
        }
        if matches!(state.modal.as_ref(), Some(ModalState::Connections { .. }))
            && last_flow_refresh.elapsed() >= Duration::from_secs(1)
        {
            // Issued, **not awaited**. This line used to be `rt.block_on(client.runtime_flows())` on
            // the thread that draws the interface, once a second, and that is the freeze the
            // maintainer reported: `runtime_flows` queries up to three sing-box clash controllers
            // with a 1.2 s budget each, so one unresponsive slot is a second of frozen interface per
            // refresh — with no relation to how few flows there are, which is exactly what the report
            // said. The read now lands through `apply_pending_flows` and repaints then.
            request_flows(&client, &rt, &mut pending);
            last_flow_refresh = Instant::now();
        }
        if state.exit_requested {
            break;
        }
        #[cfg(feature = "warp")]
        if hydrate_warp_panel(&client, &rt, &mut state) {
            dirty = true;
        }
        if dirty {
            guard
                .terminal
                .draw(|f| render::draw(f, &mut state, pending.connect_origin().copied()))
                .map_err(ioe)?;
            dirty = false;
            traffic_dirty = false;
            last_graph_draw = Instant::now();
        } // The console is read by its own thread, which owns the input mode for the whole session:
        // this loop draws, decides and applies, and never waits inside a console read. A key pressed
        // while a frame is being drawn can no longer be translated by a mode the frame had not
        // re-asserted — the reported stutter (`ADR-0158`).
        if let Some(event) = console.next_event(Duration::from_millis(25)).map_err(ioe)? {
            match event {
                CEvent::Resize(_, _) => dirty = true,
                CEvent::Key(key) => {
                    let mapped = map_key(key, state.modal.is_some());
                    if mapped == Some(Action::Quit) {
                        // `UI-2`/`F-17`: in embedded mode the TUI owns the process, so quitting
                        // mid-apply would kill the transaction with the runtime half replaced. In
                        // daemon mode the daemon carries the restore to its end, so quitting is
                        // allowed and the operation finishes without us.
                        if quit_refused(&state) {
                            state.set_notice(
                                "a snapshot restore is running; wait for it to finish".to_owned(),
                            );
                            dirty = true;
                            continue;
                        }
                        // Any live plane the embedded runtime owns has to be stopped *before* the
                        // process exits, not left to the actor's drop: dropping the handle only
                        // closes the command channel, and the teardown that follows is a task the
                        // exiting runtime never awaits. The raw tier owns no proxy connection, so
                        // counting connections alone let a `zapretd` child outlive the TUI
                        // (ADR-0037 decision 1).
                        if state.mode == neko_domain::BackendMode::Embedded
                            && state.runtime_owns_live_plane()
                        {
                            state.modal = Some(ModalState::QuitRuntime);
                            dirty = true;
                            continue;
                        }
                        break;
                    }
                    if state.modal.is_some() {
                        // `ADR-0247`: a refusal inside a window is a sentence in that window, never the
                        // end of the event loop. `handle_modal_key` takes the modal before it can
                        // fail, so the clone restores it; an operation that failed has changed
                        // nothing, which is exactly the state the restored modal shows.
                        let before = state.modal.clone();
                        match handle_modal_key(&client, &rt, &mut state, &mut pending, key) {
                            Ok(true) => {
                                dirty = true;
                                if state.exit_requested {
                                    break;
                                }
                                continue;
                            }
                            Ok(false) => {}
                            Err(err) => {
                                state.modal = before;
                                show_error(&mut state, err);
                                dirty = true;
                                continue;
                            }
                        }
                    }
                    if let Some(action) = mapped {
                        let viewport = crate::layout::navigation_rows(
                            guard.terminal.size().map_err(ioe)?.into(),
                        );
                        reduce_local(&mut state, action, viewport);
                        if is_backend_action(action)
                            && let Err(err) =
                                perform_action(&client, &rt, &mut state, &mut pending, action)
                        {
                            show_error(&mut state, err);
                        }
                        dirty = true;
                    }
                }
                _ => {}
            }
        }
    }
    Ok(state
        .backend_transition
        .map_or(RunOutcome::Quit, |request| RunOutcome::BackendTransition {
            target: request.target,
            uninstall_service: request.uninstall_service,
        }))
}

fn is_backend_action(action: Action) -> bool {
    // `w` is here even though revealing the group is a local decision: it also re-reads the snapshot,
    // and a group that opened on a catalogue the backend has since changed would show rows that are
    // gone (`ADR-0104`). The local half runs in `reduce_local`, which the caller always runs first.
    #[cfg(feature = "warp")]
    if action == Action::WarpGroup {
        return true;
    }
    matches!(
        action,
        Action::SelectConnect
            | Action::ToggleAux
            | Action::ToggleAuxPinned(_)
            | Action::ToggleLan
            | Action::Paste
            | Action::Details
            | Action::Edit
            | Action::CopyServerUri
            | Action::CopyGroupUris
            | Action::ExportJson
            | Action::ImportJson
            | Action::Latency
            | Action::LatencyAll
            | Action::Speed
            | Action::SpeedAll
            | Action::Dedupe
            | Action::GlobalDedupe
            | Action::DropUnavailable
            | Action::SystemProxy
            | Action::SystemProxyAux
            | Action::Tun
            | Action::TunAux
            | Action::Zapret
            | Action::Dns
            // The snapshot keys call the backend, and `Esc` on the main screen cancels a running
            // restore (snapshot handbook §13.1, `F-16`) — which is a backend call, so it has to
            // reach `perform_action` rather than being dropped as an unhandled local action.
            | Action::LayerCapture
            | Action::LayerRestore
            | Action::Cancel
            | Action::Service
            | Action::Engine
            | Action::Autostart
            | Action::Info
            | Action::Connections
            // `P` needs one read per router to fill the always-visible rule table and the red-name
            // check, so opening it is a backend step, not a pure state change (`ADR-0247`).
            | Action::ProfileManager
            // `n` reaches `perform_action` for the same reason the `m` window does — it opens a modal
            // and samples the machine's interfaces on the keystroke — not because it calls the
            // backend. The capability check is the only backend fact it reads, and it reads it from
            // the status snapshot the TUI already holds.
            | Action::Share
            | Action::PrevGroup
            | Action::NextGroup
            | Action::RefreshSubscription
            | Action::RefreshAll
    )
}

/// Why the toggle has no strategy to activate, said in terms of what the user can do about it.
///
/// The two reasons are different states of the world with different fixes: an empty catalog is
/// answered by importing, and a catalog nobody has chosen from is answered by choosing. Collapsing
/// them — which is what `no zapret strategies installed` did once the default was removed — sends a
/// user who has already imported seventy strategies looking for a missing import.
fn zapret_no_selector_notice(state: &UiState) -> String {
    if state.zapret_catalog.strategies().is_empty() {
        "no zapret strategies installed; import one with `nekotui zapret import`".to_owned()
    } else {
        "no strategy chosen: open the Zapret group, put the cursor on one and press `+`, or \
         `shift+<n>` for a specific AUX slot"
            .to_owned()
    }
}

/// The notice a refused `w` shows, chosen by the error's code.
///
/// One sentence per code, because the codes are states with different fixes (handbook §14.5): not
/// registered is `warp setup`; TOS is the confirmation; no engine is the release bundle or
/// `xray_path`; unreachable is the network or `--via`. A single "WARP failed" would send every one
/// of those users to the same place, which is the wrong place for three of them.
///
/// Gated with the four error codes it reads (`ADR-0084`): `ErrorCode::Warp*` does not exist without
/// the feature, and a notice for a key that cannot be pressed is unreachable code by construction.
#[cfg(feature = "warp")]
fn warp_notice(error: &neko_domain::PublicError) -> String {
    use neko_domain::ErrorCode;
    match error.code {
        ErrorCode::WarpNotRegistered => {
            "WARP не настроен: выполните `nekotui warp setup --accept-tos`".to_owned()
        }
        ErrorCode::WarpTosRequired => {
            "WARP требует согласия с условиями Cloudflare: повторите создание через `a` или выполните `nekotui warp setup --accept-tos`".to_owned()
        }
        ErrorCode::WarpEngineUnavailable => {
            "движок WARP (xray) не найден: установите релизный архив или задайте `xray_path`"
                .to_owned()
        }
        ErrorCode::WarpUnreachable => {
            "WARP недостижим: проверьте сетевой доступ к Cloudflare и повторите получение через `a`"
                .to_owned()
        }
        _ => format!("WARP: {}", error.message),
    }
}

/// Read back everything [`UiState::from_bootstrap`] cannot answer, at **every** point the TUI builds
/// itself from a bootstrap.
///
/// # What a bootstrap is, and what it therefore cannot say
///
/// `BootstrapSnapshot` is the **coordinator's** account of itself: the plan it has applied, the
/// catalogue the user is looking at, the groups, the profiles, the layer summary, and the slots *it*
/// owns. It is deliberately not a snapshot of the machine, and the two things it leaves out are
/// exactly the two this function fetches:
///
/// * the **raw tier**, because it can be live from a session that has already ended — a container
///   exit outlives the TUI that started it, and a service daemon outlives its client (ADR-0037,
///   ADR-0041). The engine's own report is what decides the `z` control's colour and whether the
///   virtual group exists at all.
/// * the **names** of the servers the applied connections point at, because the runtime snapshot
///   carries ids and the catalogue may be showing a different group.
///
/// # Why this is a function and not three copies of two calls
///
/// It was three copies, and one of them was missing. `Event::ResyncRequired` — which a fresh daemon
/// client receives on **every** connect, because opening the stream without a cursor against a ring
/// whose front is far ahead is a replay gap (`neko-api`'s `events`) — rebuilt the whole state from the
/// bootstrap and re-read nothing. `UiState::from_bootstrap` sets the raw tier to
/// `ZapretEngineSnapshot::default()`, whose status is `Idle`, so the interface came up claiming the
/// tier was **off** over a container exit that was steering: the virtual group absent and the `z`
/// control white. The next `z` then read the row, saw `running`, and stopped a tier the user was
/// trying to start — the reported "the button lights blue for a second and then white, and my
/// container is gone".
///
/// The trap is that the omission was invisible *in the code that made it*: `from_bootstrap` is a
/// complete-looking constructor, and a caller that forgets one field looks exactly like a caller that
/// forgot none. Naming the read-back is what makes it checkable — `scripts/verify-static.py` asserts
/// that every `from_bootstrap` call site in this crate goes through here — and it is also the place a
/// future subsystem that lives outside the bootstrap is added, once, rather than at three sites.
///
/// Blocking on purpose, and it is not a violation of "the draw path awaits nothing": every caller is
/// already on a path that blocks (startup's preamble, an event arm that has just read the bootstrap,
/// a confirmed config import), and none of them is the draw path or the keystroke path.
fn seed_after_bootstrap(client: &Client, rt: &tokio::runtime::Handle, state: &mut UiState) {
    resolve_runtime_servers(state, client, rt);
    refresh_zapret_state(client, rt, state);
}

/// Fill the acquire panel's two catalogues the first time it is drawn (`ADR-0217`).
///
/// The devices and the selected device's endpoints are small reads, and they happen **once per
/// panel** (and once per device switch), not per frame: the two `*_loaded`/`*_for` fields say what is
/// already in hand. A failure is written into the panel's error line rather than reported as a notice:
/// the panel is the thing that needs the answer, and a user who sees the list empty has to know why.
///
/// Answers whether anything changed, so the caller repaints.
#[cfg(feature = "warp")]
fn hydrate_warp_panel(client: &Client, rt: &tokio::runtime::Handle, state: &mut UiState) -> bool {
    let Some(mut modal) = state.modal.take() else {
        return false;
    };
    let ModalState::WarpAdd {
        devices,
        device_index,
        devices_loaded,
        endpoints,
        endpoints_for,
        endpoint_index,
        bottom_row,
        picking,
        busy,
        error,
        ..
    } = &mut modal
    else {
        state.modal = Some(modal);
        return false;
    };
    if busy.in_flight() {
        state.modal = Some(modal);
        return false;
    }
    let mut changed = false;
    if !*devices_loaded {
        match rt.block_on(client.warp_devices()) {
            Ok(list) => {
                *devices = list;
                *device_index = 0;
                endpoints.clear();
                *endpoints_for = None;
                *endpoint_index = 0;
                *bottom_row = 0;
                *picking = false;
                *error = None;
            }
            Err(failure) => {
                *error = Some(warp_notice(&failure));
            }
        }
        *devices_loaded = true;
        changed = true;
    }
    let selected = devices.get(*device_index).map(|device| device.id.clone());
    match selected {
        Some(id) if endpoints_for.as_deref() != Some(id.as_str()) => {
            match rt.block_on(client.warp_endpoints(&id)) {
                Ok(list) => {
                    *endpoints = state.sorted_warp_endpoints(&list);
                    *endpoints_for = Some(id);
                    *endpoint_index = 0;
                    *bottom_row = 0;
                    *picking = false;
                    *error = None;
                }
                Err(failure) => {
                    *error = Some(warp_notice(&failure));
                    *endpoints_for = Some(id);
                }
            }
            changed = true;
        }
        None => {
            if !endpoints.is_empty() || endpoints_for.is_some() {
                endpoints.clear();
                *endpoints_for = None;
                *endpoint_index = 0;
                *bottom_row = 0;
                *picking = false;
                changed = true;
            }
        }
        Some(_) => {}
    }
    state.modal = Some(modal);
    changed
}

/// Load the zapret catalog and engine snapshot, best-effort.
///
/// Both reads are non-fatal: a machine with no engine, or a transient API failure, must not stop the
/// `z` control from at least reporting what it can. The catalog is what supplies a strategy for the
/// toggle (`z` has no selection of its own until the virtual group exists); the snapshot decides
/// which way the toggle goes and what the flash says.
///
/// A failure leaves the snapshot as it found it rather than clearing it, which matters at the
/// resync: a read that did not happen is not an answer, and turning one into "the tier is off" would
/// be the same lie this module's [`seed_after_bootstrap`] exists to stop telling.
fn refresh_zapret_state(client: &Client, rt: &tokio::runtime::Handle, state: &mut UiState) {
    refresh_zapret_catalog(client, rt, state);
    refresh_zapret_engine(client, rt, state);
}

/// Read the engine's own snapshot, best-effort.
///
/// Split out from [`refresh_zapret_state`] because it is the half the *conflict decision* needs:
/// whether a plane is live is a question about the machine, and answering it from a snapshot the
/// caller did not just read is how the confirmation modal went missing. It is a read — small and
/// bounded — not a transition, which is why it may stay on the render thread while the transition
/// itself does not (see [`PendingPlane`]).
fn refresh_zapret_engine(client: &Client, rt: &tokio::runtime::Handle, state: &mut UiState) {
    if let Ok(snapshot) = rt.block_on(client.zapret_engine()) {
        state.zapret = snapshot;
    }
}

/// Re-read the catalog, which is the only record of the persisted `active` strategy.
///
/// Needed after a toggle and not only before it: `enable`/`disable` write the row, but the copy the
/// TUI holds is what `active_zapret_selector` falls back to, and leaving it stale would offer the
/// next `z` the strategy that *was* active. The engine snapshot is not read here — a caller that
/// just acted already holds the authoritative one.
fn refresh_zapret_catalog(client: &Client, rt: &tokio::runtime::Handle, state: &mut UiState) {
    if let Ok(catalog) = rt.block_on(client.zapret_catalog()) {
        // Through the funnel, not a plain assignment: a catalog read while a sweep is mid-step does
        // not carry `testing…` (the store never persists it), and the row would otherwise fall back
        // to its previous verdict while the probe is still running (`ADR-0197`).
        state.replace_zapret_catalog(catalog);
    }
}

/// Land the raw tier's catalog and engine reads on the Tokio runtime, unless one is already in
/// flight.
///
/// This is [`refresh_zapret_state`] without the wait: the two reads still happen, they just no longer
/// hold the render thread while they do. The catalog half is what actually has to arrive — the
/// engine half decides which way `z` goes — and both are folded into one task so a finished read
/// writes the two surfaces together rather than at two different moments (ADR-0037's point, arrived
/// at by a different route).
fn request_zapret_read(client: &Client, rt: &tokio::runtime::Handle, pending: &mut PendingWork) {
    if pending.zapret.is_some() {
        return;
    }
    let client = client.clone();
    let handle = rt.spawn(async move {
        ZapretReads {
            catalog: client.zapret_catalog().await.ok(),
            engine: client.zapret_engine().await.ok(),
        }
    });
    pending.zapret = Some(PendingZapret { handle });
}

/// Apply a finished [`PendingZapret`], polled from `run_blocking`.
///
/// The cursor is placed here when the catalog arrived after the view opened: the entry path could not
/// choose a row from a catalog it was not waiting for, so it left `zapret_cursor` as it found it, and
/// this is where the strategy the engine is on (or the first row) becomes the cursor.
fn apply_pending_zapret(state: &mut UiState, joined: Result<ZapretReads, tokio::task::JoinError>) {
    let Ok(reads) = joined else {
        return;
    };
    if let Some(catalog) = reads.catalog {
        state.replace_zapret_catalog(catalog);
    }
    if let Some(engine) = reads.engine {
        state.zapret = engine;
    }
    if state.zapret_view {
        place_zapret_cursor(state);
    }
}

/// Point the `Zapret` view's cursor at a sensible row, once, when nothing has chosen one yet.
///
/// Land on the strategy that is already running, so the cursor starts on the row the plane is on
/// rather than on a row the catalog merely remembered. Falls back to the persisted choice and then to
/// the first, because an engine that reports no strategy id (a daemon started by something other than
/// this build) is still a plane the user wants to browse. A no-op when a cursor already exists, which
/// is what makes it safe to call both on entry and when a late catalog arrives.
fn place_zapret_cursor(state: &mut UiState) {
    if state.zapret_cursor.is_some() {
        return;
    }
    let strategies = state.zapret_strategies();
    state.zapret_cursor = state
        .zapret_running_strategy()
        .or_else(|| {
            strategies
                .iter()
                .find(|strategy| strategy.active)
                .map(|s| s.id)
        })
        .or_else(|| strategies.first().map(|strategy| strategy.id));
}

/// Actions that act on the **server** row under the cursor, and therefore mean nothing while the
/// `Zapret` view is current.
///
/// # The three keys that are deliberately absent
///
/// `ToggleAux`, `ToggleAuxPinned` and — since ADR-0047 — `ToggleLan` were on this list until the
/// `Zapret` view grew its own arm for them, and leaving them there made that arm dead code: the guard
/// below runs *before* the dispatch, so the key inside the view produced "that acts on a server row ·
/// ] to go back to a server group first" — the key telling the user to leave the one view where it
/// was supposed to work. They are not server-row actions any more: on a strategy row they mean what
/// they mean on a server row (`+`/`shift+<n>` make the strategy reachable as an AUX channel, `shift+-`
/// opens that channel to the network), and the *channel* is a container exit instead of a runtime
/// slot.
///
/// `Action::Latency` stays on the list and is still never refused in this view, because it is
/// special-cased *above* the guard: in the `Zapret` view `l` is the strategy sweep, and it needs the
/// `UiState` as well as the action to decide that. The rule the cases share is the one worth stating
/// — a key that has a zapret-shaped meaning must not be refused by a rule written for keys that do
/// not — and this function names the keys that have no zapret meaning at all.
///
/// What stays: every action that genuinely has no meaning for a strategy. A strategy has no address
/// to copy, no latency of its own to probe and no dedupe key, so those keys are refused out loud
/// rather than silently dropped.
fn is_server_row_action(action: Action) -> bool {
    matches!(
        action,
        Action::Details
            | Action::Edit
            | Action::CopyServerUri
            | Action::Latency
            | Action::Speed
            | Action::DropUnavailable
            | Action::Dedupe
    )
}

/// The warning a paste gets in the WARP group, or `None` in an ordinary one.
///
/// **One function, two callers** (`ADR-0110` decision 4): the key (`Action::Paste`) and the import
/// commit (`ModalState::ImportPreview` + `Enter`). Both read this sentence, because a guard that
/// exists in two places and reads from two places is a guard that will drift. The commit is guarded
/// too because it is reachable without the key — a preview opened before the view was entered — and
/// it is the only place that turns text into servers.
///
/// `ADR-0112`: the group the user is looking at is the question, and [`UiState::in_warp_group`] is the
/// one place it is answered — the same argument as the two callers: a guard that exists in two places
/// and reads from two places is a guard that will drift.
///
/// The predicate is `cfg`-free, so this function is too, and the key guard can therefore sit *above*
/// the `cfg`-gated dispatch in [`perform_action`] rather than inside it. In a default build no group is
/// ever named `WARP` to the predicate, so the guard is inert rather than absent.
///
/// Before iteration 38 this was a **defect**, not a missing guard: `Action::Paste` ended at
/// `state.status.current_group_id`, which the virtual view deliberately left naming the last *real*
/// group (`ADR-0106`), so `p` imported servers into a group the user was not looking at.
fn paste_refusal(state: &UiState) -> Option<String> {
    state
        .in_warp_group()
        .then(|| "the WARP group takes no pasted servers · `a` creates a tunnel".to_owned())
}

/// What a runtime move is for.
///
/// The four keys that move the runtime are one shape — resolve the row, call the backend, land the
/// snapshot — and they differ only in which call that is. Naming the call rather than passing a
/// closure keeps the arm list exhaustively checkable, and it lets the notice say which of them is
/// running.
enum ConnectIntent {
    /// `Enter`: move the Primary role to this row.
    Primary(neko_domain::ServerId),
    /// `+` / `shift+<n>`: add or remove an AUX channel. `port` is `None` for the next free slot.
    Aux {
        id: neko_domain::ServerId,
        port: Option<u16>,
    },
    /// `_`: toggle LAN sharing on a connection that is already held.
    Lan(neko_domain::ServerId),
    /// The Share modal: state the LAN-sharing intent **absolutely** (`HB` `D-03`).
    ///
    /// A variant of its own rather than a reuse of [`Self::Lan`], and the difference is the whole
    /// point of the decision: `_` flips whatever the plan holds, while the modal acts on the applied
    /// state the user is looking at and must therefore say which way it wants to go. Sharing a
    /// variant would mean the modal's request could be interpreted as a flip — which is how a retry
    /// after a refused enable turned the feature *off*.
    LanSet {
        server_id: neko_domain::ServerId,
        enabled: bool,
    },
    /// `Enter` on the row that already holds the role: drop the Primary and keep everything else
    /// (`§7.3` `OFF` п.1, `§7.5` M-8).
    ///
    /// It carries the row even though the call does not take one, because the notice names it and
    /// because "the row this move acts on" is what makes the intent one shape rather than two.
    DisconnectPrimary(neko_domain::ServerId),
}

impl ConnectIntent {
    /// The row this move acts on.
    ///
    /// Every arm names one, which is what lets the notice's "is this a WARP node" question be a
    /// single lookup instead of one per arm — and it is the arm-independent half of the intent, so it
    /// belongs to the intent rather than to the caller.
    fn server(&self) -> neko_domain::ServerId {
        match self {
            Self::Primary(id)
            | Self::Lan(id)
            | Self::Aux { id, .. }
            | Self::DisconnectPrimary(id) => *id,
            Self::LanSet { server_id, .. } => *server_id,
        }
    }
}

/// Whether the row `id` names is a WARP node.
///
/// The question the notice has to ask, and the reason the freeze looked intermittent. A `WGx`/`MASQUEx`
/// node carries a **sidecar prerequisite** (`ADR-0117`): the plan dials a loopback SOCKS port that a
/// process this product owns has to be listening on, so the connect starts that process first. An
/// ordinary server has no such step — its connect is a compile and an apply — which is why the same
/// key is instant on a VLESS row and not on a WARP one, and why the wait is worth naming rather than
/// leaving the user to guess from a slow screen.
///
/// The `cfg`-free predicate is deliberate, like [`paste_refusal`]'s: `ProtocolKind` names the node
/// kind on every build, so this answers on every build.
fn is_warp_node(state: &UiState, id: neko_domain::ServerId) -> bool {
    state.catalog.row(id).is_some_and(|row| {
        matches!(
            row.protocol,
            neko_domain::ProtocolKind::Wg | neko_domain::ProtocolKind::Masque
        )
    })
}

/// The confirmation a request to **promote `id` to Primary** must pass (`§7.5` M-4).
///
/// `None` when the row already holds the role: a rebuild of the same plan is not a plan change, and
/// asking about it would train the user to confirm without reading.
///
/// The Primary is read from the **chain's own record** (`ChainSnapshot::primary`), not from the
/// runtime's applied connections. The two agree whenever a chain is applied — the snapshot field is
/// set exactly then, and `None` otherwise — but the chain's answer is the one this modal is about, and
/// it does not depend on the runtime slot's liveness the way `primary_connection` does.
///
/// The two names come from the catalogue, which holds the **current group's** rows, so a Primary in
/// another group is legitimately unnamed and falls back to a phrase rather than to an empty string.
fn primary_switch_intercept(state: &UiState, id: neko_domain::ServerId) -> Option<ChainIntercept> {
    let current = state.runtime.chain.primary?;
    if current == id {
        return None;
    }
    // The conditional QUIC line (`§7.5`'s last paragraph). The pairing that matters is the **new**
    // primary and the AUX members the chain will carry, and the predicate is the view-model's
    // (`crate::chain_view::quic_over_quic`), which is the same one M-2 uses — so the two modals cannot
    // disagree about what "QUIC over QUIC" means.
    let quic_over_quic = crate::chain_view::quic_over_quic(
        protocol_of(state, id),
        state
            .runtime
            .desired
            .as_ref()
            .into_iter()
            .flat_map(neko_domain::DesiredRuntime::aux)
            .filter_map(|connection| protocol_of(state, connection.server_id)),
    );
    Some(ChainIntercept::SwitchPrimary {
        id,
        from: server_name_or(state, current, "the primary"),
        to: server_name_or(state, id, "this server"),
        quic_over_quic,
    })
}

/// The protocol a catalogue row runs, for the one conditional line that needs it.
///
/// `None` for a row the catalogue does not hold — the current group's rows are all it has — and the
/// QUIC verdict then reads as "not known to be QUIC", which is the safe direction for a warning.
fn protocol_of(state: &UiState, id: neko_domain::ServerId) -> Option<neko_domain::ProtocolKind> {
    state.catalog.row(id).map(|row| row.protocol)
}

/// The confirmation a request to **add `id` as an AUX** must pass (`§7.5` M-10).
///
/// Only while the intent is on, and only when the row is genuinely being **added**: the same key
/// removes a member, and warning about a removal would be the interface answering a question nobody
/// asked. The "is this QUIC" question is [`neko_domain::is_quic_protocol`]'s — the policy table's own
/// predicate (`R12`) — and the per-session memory is [`UiState::chain_quic_warned`], because the
/// handbook asks for the warning **once per session per node** (`§7.5` M-10).
fn aux_intercept(
    state: &UiState,
    id: neko_domain::ServerId,
    port: Option<u16>,
) -> Option<ChainIntercept> {
    if !state.runtime.chain.intent {
        return None;
    }
    // "Is this row genuinely being **added**" is the plan model's own question, asked with the plan
    // model's own function (`R12`: one predicate, two callers). It is not `plan.aux().any(…)` written
    // out again, because the two answers differ on the case that matters — a row holding the
    // **Primary** role is not an add, and warning about it here would raise M-10 for a connect the
    // daemon refuses with M-9. Asking the daemon's question is what makes the interface's own warning
    // land on the right presses.
    let intent = state
        .runtime
        .desired
        .as_ref()
        .map_or(neko_domain::AuxKeyIntent::Add, |plan| {
            plan.aux_key_intent(id)
        });
    if intent != neko_domain::AuxKeyIntent::Add {
        return None;
    }
    let quic = state
        .catalog
        .row(id)
        .is_some_and(|row| neko_domain::is_quic_protocol(row.protocol));
    if quic && !state.chain_quic_warned.contains(&id) {
        return Some(ChainIntercept::QuicInChain { id, port });
    }
    None
}

/// The confirmation a pinned AUX key must pass when the channel it takes carries third-level chains
/// (`ADR-0243`).
///
/// `shift+<n>` on another row **replaces the node**, not the channel: the port keeps its number and
/// every child enters by port (`ADR-0237`), so the children survive and are rebuilt against the new
/// node. That is what makes this a statement rather than a refusal, and the count is the one fact the
/// user cannot see from the row they are on.
///
/// `None` when nothing would be rebuilt — no chain intent, no channel on that port, the row already
/// on it, or no children — because a confirmation over an ordinary AUX connect is the modal fatigue
/// `§7.5` warns against.
fn aux_replace_intercept(state: &UiState, id: ServerId, port: u16) -> Option<ChainIntercept> {
    if !state.runtime.chain.intent {
        return None;
    }
    let plan = state.runtime.desired.as_ref()?;
    let occupant = plan.aux().find(|conn| conn.socks_port == Some(port))?;
    if occupant.server_id == id {
        return None;
    }
    let children = plan.mega_children(port).count();
    (children > 0).then(|| ChainIntercept::AuxRebuilds {
        id,
        port,
        name: server_name_or(state, id, "this server"),
        children,
    })
}

/// A row's name, or `fallback` when the catalogue does not hold it.
fn server_name_or(state: &UiState, id: neko_domain::ServerId, fallback: &str) -> String {
    state
        .catalog
        .row(id)
        .map_or_else(|| fallback.to_owned(), |row| row.name.to_string())
}

/// Hand a runtime move to the backend and say so immediately.
///
/// The same arrangement as [`request_plane`], and the constant is the whole reason it exists. The
/// call used to be awaited inline on the render thread, which is the reported freeze: no input and
/// no repaint for as long as the tunnel took to come up.
///
/// **Nothing about the move itself changes.** The same call runs, in the same order, against the
/// same state, and it is still the backend that decides what replaces what and which port is
/// released; the only thing that moves is *where the wait happens*. The refusal for a second press
/// lives here rather than at the keys, unlike [`request_plane`]'s, because the four keys that reach
/// this function are dispatched from three separate match arms and a guard that has to be repeated
/// three times is a guard that will eventually be repeated twice.
fn request_connect(
    client: &Client,
    rt: &tokio::runtime::Handle,
    state: &mut UiState,
    pending: &mut PendingWork,
    intent: ConnectIntent,
) {
    if pending.connect_in_flight() {
        state.set_notice("a connection change is already in progress…".to_owned());
        return;
    }
    // `UI-1`: a restore replaces every connection, so a move issued into it would be applied against
    // a plan the transaction is about to replace. The guard is here rather than at the four callers
    // because `Enter`, `+`, `shift+<n>` and `_` all reach the runtime through this one function.
    if state.layer_restore_running() {
        state.set_notice("a snapshot restore is in progress…".to_owned());
        return;
    }
    let warp = is_warp_node(state, intent.server());
    let notice = match (&intent, warp) {
        // No sidecar step: a disconnect starts nothing, whatever the row's protocol is. The `_` on
        // the WARP half says so rather than repeating the arm twice.
        (ConnectIntent::DisconnectPrimary(_), _) => "disconnecting the primary…",
        (ConnectIntent::Primary(_), true) => "starting the WARP sidecar, then connecting…",
        (ConnectIntent::Primary(_), false) => "connecting…",
        (ConnectIntent::Aux { .. }, true) => "starting the WARP sidecar, then the AUX channel…",
        (ConnectIntent::Aux { .. }, false) => "switching the AUX channel…",
        (ConnectIntent::Lan(_), true) => "starting the WARP sidecar, then LAN sharing…",
        (ConnectIntent::Lan(_), false) => "switching LAN sharing…",
        // Unreachable from here: the modal's arm is [`try_request_lan`], which owns its own notice
        // because it owns its own refusal. Kept exhaustive rather than `_`-wildcarded so that a new
        // intent has to make the same decision rather than inheriting this one silently.
        (ConnectIntent::LanSet { .. }, true) => "starting the WARP sidecar, then LAN sharing…",
        (ConnectIntent::LanSet { .. }, false) => "switching LAN sharing…",
    };
    let client = client.clone();
    let handle = rt.spawn(async move { run_connect(&client, intent).await });
    pending.connect = Some(PendingConnect {
        handle,
        // Every caller of this function is a key (`Enter`, `+`, `shift+<n>`, `_`): the modal reaches
        // the backend through [`try_request_lan`], which is where the other origin is set.
        origin: ConnectOrigin::Key,
    });
    state.set_notice(notice.to_owned());
}

/// Run one runtime move to completion, on the runtime rather than the render thread.
async fn run_connect(
    client: &Client,
    intent: ConnectIntent,
) -> Result<neko_domain::RuntimeSnapshot, neko_domain::PublicError> {
    match intent {
        ConnectIntent::Primary(id) => client.connect_primary(id).await,
        ConnectIntent::Aux { id, port } => client.toggle_aux(id, port).await,
        ConnectIntent::Lan(id) => client.toggle_lan(id).await,
        // The modal's absolute call. `Lan` above keeps the toggling meaning of `_` (`D-02`); this one
        // states the target, so a retry after a refused enable enables rather than disables (`D-03`).
        ConnectIntent::LanSet { server_id, enabled } => client.set_lan(server_id, enabled).await,
        ConnectIntent::DisconnectPrimary(_) => client.disconnect_primary().await,
    }
}

/// Open the Share modal with freshly sampled addresses (`HB` §9.1, `D-08`).
///
/// The sampling happens **here**, on the keystroke, and never in a draw (`R-05`): enumerating the
/// machine's interfaces is a syscall plus a UDP socket, and running one per frame is the freeze the
/// `m` window already had to be fixed for. The list is therefore a snapshot — the address does not
/// follow a network change while the modal is open, and `r` re-samples. That is the trade `D-08`
/// records, chosen over a timer because a network change is rare and a per-frame syscall is not free.
///
/// `return_scroll` is the `m` window's offset when the modal is opened from there, carried so that
/// `Esc` can put the user back where they were (`U5`).
fn open_share_modal(state: &mut UiState, return_scroll: Option<u16>) {
    let addresses = neko_platform::net::lan_addresses();
    state.modal = Some(ModalState::Share(ShareState {
        addresses,
        return_scroll,
        ..ShareState::default()
    }));
}

/// Hand a Share-modal LAN move to the backend, or say why it cannot be started (`HB` §10.2, `D-07`).
///
/// The modal's counterpart of [`request_connect`], and it differs in the two ways that matter:
///
/// * it **returns** the refusal instead of writing a notice, because the modal shows it inside itself
///   — a footer notice behind a modal is a message the user cannot see, and §10.2 requires the modal
///   to stay on Pick with the reason;
/// * it checks all three busy states itself. `request_connect` checks two of them and the third
///   (`plane_in_flight`) is checked at the plane keys, which the modal never passes through — and a
///   move issued into a plane switch would be applied against a runtime that switch is about to
///   replace.
///
/// A refusal creates **no** pending work and changes no stage (`HB` §10.2): the modal is exactly as it
/// was, plus a sentence.
fn try_request_lan(
    client: &Client,
    rt: &tokio::runtime::Handle,
    state: &mut UiState,
    pending: &mut PendingWork,
    server_id: neko_domain::ServerId,
    enabled: bool,
) -> Result<(), String> {
    if pending.connect_in_flight() {
        return Err("Wait for the current connection change to finish, then try again.".to_owned());
    }
    if state.layer_restore_running() {
        return Err("A snapshot restore is in progress. Try again when it finishes.".to_owned());
    }
    if pending.plane_in_flight() {
        return Err("A plane switch is in progress. Try again when it finishes.".to_owned());
    }
    let client = client.clone();
    let intent = ConnectIntent::LanSet { server_id, enabled };
    let handle = rt.spawn(async move { run_connect(&client, intent).await });
    pending.connect = Some(PendingConnect {
        handle,
        origin: ConnectOrigin::Share { enabled },
    });
    state.set_notice(if enabled {
        "enabling LAN sharing…".to_owned()
    } else {
        "stopping LAN sharing…".to_owned()
    });
    Ok(())
}

/// Land a finished runtime move.
///
/// A failure is reported exactly as the inline version reported it — the caller of
/// [`perform_action`] hands an `Err` to `show_error`, and so does this — so what a user sees when a
/// connect fails does not depend on which side of the deferral the error was produced on.
/// Land a finished runtime move, reporting a failure where the move was started (`HB` §10.3, `D-07`).
///
/// The success half is unchanged from the inline version: `replace_runtime`, after which the Share
/// modal computes Ready from `applied` on the next frame. The failure half is the new part, and it is
/// the whole reason [`PendingConnect`] carries an origin.
fn apply_pending_connect(
    state: &mut UiState,
    joined: Result<
        Result<neko_domain::RuntimeSnapshot, neko_domain::PublicError>,
        tokio::task::JoinError,
    >,
    origin: ConnectOrigin,
) {
    match joined {
        Ok(Ok(runtime)) => state.replace_runtime(runtime),
        Ok(Err(error)) => report_move_failure(state, error, origin),
        Err(join_error) => report_move_failure(
            state,
            neko_domain::PublicError::new(ErrorCode::Internal, "connect task failed")
                .detail(join_error.to_string()),
            origin,
        ),
    }
}

/// Report a failed runtime move on the surface that started it.
///
/// Two surfaces, two behaviours, and the difference is deliberate rather than incidental:
///
/// * a **key** has no window of its own to stay in, so the error replaces what is on screen — the
///   behaviour every move has always had, and what a user pressing `Enter` expects;
/// * the **Share modal** stays open, because it holds the connection list, the address and the URI the
///   user was in the middle of using, and because the refusal is usually something they can correct
///   (a busy runtime, a port in use). The text goes into `ShareState.error`, which the modal renders
///   — and the stage falls back to Pick by itself, because `applied` did not change (`F-3`).
///
/// If the modal is **not** open — `Esc` during Enabling closes it while the operation keeps running
/// (`HB` §9.4) — the failure falls back to the key path. A silent drop would be the one outcome the
/// user cannot act on, and the operation genuinely did fail.
fn report_move_failure(
    state: &mut UiState,
    error: neko_domain::PublicError,
    origin: ConnectOrigin,
) {
    let message = match error.detail.as_ref() {
        Some(detail) => format!("{}\n\n{detail}", error.message),
        None => error.message.clone(),
    };
    if matches!(origin, ConnectOrigin::Share { .. })
        && let Some(ModalState::Share(share)) = state.modal.as_mut()
    {
        share.error = Some(message);
        return;
    }
    show_error(state, error);
}

/// Hand a plane transition to the runtime and say so immediately.
///
/// The notice is set *before* the transition lands, because the whole point of the arrangement is
/// that the interface keeps working while it runs: a user who gets no feedback would press the key
/// again. [`PendingWork::plane_in_flight`] is what actually stops that second press from racing the
/// first; the notice is what explains the wait.
fn request_plane(
    client: &Client,
    rt: &tokio::runtime::Handle,
    state: &mut UiState,
    pending: &mut PendingWork,
    intent: PlaneIntent,
) {
    let notice = match &intent {
        PlaneIntent::ZapretOff => "stopping the zapret raw tier…",
        PlaneIntent::ZapretArm => "checking the container-router subsystem…",
        PlaneIntent::ZapretOn { .. } => "starting the zapret raw tier…",
        PlaneIntent::TunToggle => "switching TUN…",
        PlaneIntent::TunAux { .. } => "installing TUN on the AUX channel…",
        // The enable transaction starts a container, waits for it to answer, sweeps upstreams and
        // runs two canaries, so its wait is the longest of the five and the notice says what it is
        // waiting on rather than leaving the user to guess from a frozen button.
        PlaneIntent::DnsEnable => "starting the DNS resolver and verifying it answers…",
        PlaneIntent::DnsDisable => "restoring the system resolver…",
    };
    let client = client.clone();
    let handle = rt.spawn(async move { run_plane_intent(&client, intent).await });
    pending.plane = Some(PendingPlane { handle });
    state.set_notice(notice.to_owned());
}

/// Run one plane transition to completion, on the runtime rather than the render thread.
///
/// The catalog is re-read *here* whenever the transition wrote the persisted `active` row: leaving
/// it stale would offer the next `z` the strategy that *was* active (ADR-0037 decision 3), and
/// doing it in the task keeps that obligation off the render thread. A failed re-read is not a
/// failed transition — the write already happened — so it is dropped exactly as the render-thread
/// version dropped it.
async fn run_plane_intent(
    client: &Client,
    intent: PlaneIntent,
) -> Result<PlaneOutcome, neko_domain::PublicError> {
    match intent {
        PlaneIntent::ZapretOff => {
            let zapret = client.zapret_disable().await?;
            Ok(PlaneOutcome {
                runtime: None,
                zapret: Some(zapret),
                catalog: client.zapret_catalog().await.ok(),
                // `disable` tears the exits down too (ADR-0044), so the list this window shows has
                // just changed and re-reading it is part of finishing the transition.
                exits: client.zapret_exits().await.ok(),
                dns: None,
                message: PlaneMessage::Zapret { enabled: false },
            })
        }
        PlaneIntent::ZapretArm => {
            let outcome = client.zapret_arm().await?;
            Ok(PlaneOutcome {
                runtime: None,
                zapret: Some(outcome.snapshot),
                // Arming does not touch the catalog's `active` row — it records no choice — so unlike
                // the enable arms below there is nothing to re-read for the strategy rows. The exit
                // list *is* re-read: the readiness report the arm just produced is the same data the
                // `m` window shows, and throwing it away would have the window read it again.
                catalog: None,
                exits: Some(outcome.status),
                dns: None,
                message: PlaneMessage::ZapretArmed,
            })
        }
        PlaneIntent::ZapretOn { selector, port } => {
            let outcome = client.zapret_enable_at(&selector, port).await?;
            Ok(PlaneOutcome {
                runtime: None,
                zapret: Some(outcome.snapshot),
                catalog: client.zapret_catalog().await.ok(),
                exits: client.zapret_exits().await.ok(),
                dns: None,
                message: PlaneMessage::Zapret { enabled: true },
            })
        }
        PlaneIntent::TunToggle => Ok(PlaneOutcome {
            runtime: Some(client.toggle_tun().await?),
            zapret: None,
            catalog: None,
            exits: None,
            dns: None,
            message: PlaneMessage::Tun,
        }),
        // One call, and it is the service that decides which of the two things the gesture means:
        // with the plane already on it takes it down, and otherwise it attaches it to the channel.
        // The same message as `TunToggle`, because it is the same plane and the header must not
        // learn a second way to say "TUN".
        PlaneIntent::TunAux { server_id } => Ok(PlaneOutcome {
            runtime: Some(client.toggle_tun_aux(server_id).await?),
            zapret: None,
            catalog: None,
            exits: None,
            dns: None,
            message: PlaneMessage::Tun,
        }),
        // The resolver's two directions. Each is **one** call that returns the state the transaction
        // reached, so unlike the zapret arms there is no follow-up read: `enable_dns`/`disable_dns`
        // already answer with the whole snapshot, and re-reading `status()` afterwards could only
        // disagree with the transaction that just ran.
        PlaneIntent::DnsEnable => {
            let dns = client.enable_dns().await?;
            let message = PlaneMessage::Dns {
                outcome: DnsFlash::of(dns.state),
            };
            Ok(PlaneOutcome {
                runtime: None,
                zapret: None,
                catalog: None,
                exits: None,
                dns: Some(dns),
                message,
            })
        }
        PlaneIntent::DnsDisable => {
            let dns = client.disable_dns().await?;
            let message = PlaneMessage::Dns {
                outcome: DnsFlash::of(dns.state),
            };
            Ok(PlaneOutcome {
                runtime: None,
                zapret: None,
                catalog: None,
                exits: None,
                dns: Some(dns),
                message,
            })
        }
    }
}

/// Apply the result of a finished [`PendingPlane`], polled from `run_blocking`.
///
/// The three surfaces that describe the raw tier — the engine snapshot behind the `z` control and
/// the bar, the runtime slots behind the header and the virtual group's presence, and the catalog
/// behind the strategy rows — are all written from the one outcome here, so a transition cannot
/// leave them disagreeing about what happened. That convergence is the point: the state-tracking
/// confusion the user reported was three readers updated at three different moments.
fn apply_pending_plane(
    state: &mut UiState,
    joined: Result<Result<PlaneOutcome, neko_domain::PublicError>, tokio::task::JoinError>,
) {
    let outcome = match joined {
        Ok(outcome) => outcome,
        Err(join_error) => Err(neko_domain::PublicError::new(
            ErrorCode::Internal,
            "plane transition task failed",
        )
        .detail(join_error.to_string())),
    };
    let outcome = match outcome {
        Ok(outcome) => outcome,
        Err(error) => {
            show_error(state, error);
            return;
        }
    };
    if let Some(runtime) = outcome.runtime {
        state.replace_runtime(runtime);
    }
    if let Some(zapret) = outcome.zapret {
        state.zapret = zapret;
    }
    if let Some(catalog) = outcome.catalog {
        state.replace_zapret_catalog(catalog);
    }
    if let Some(exits) = outcome.exits {
        // Recorded rather than adopted, so a transition that re-read the list cannot be the moment an
        // uncorroborated refusal reaches the screen. A transition that *succeeded* answered `ready`,
        // so this is also what clears the strikes after a router that came back.
        state.record_router_probe(crate::state::RouterProbe::Answered(exits));
    }
    if let Some(dns) = outcome.dns {
        // Written through the one funnel, verbatim: the transaction that just ran is the authority on
        // what the resolver's state is, and a TUI that adjusted it here would be painting a state it
        // invented (ADR-0037).
        state.set_dns(dns);
    }
    // "TUN enabled" versus "TUN disabled" is a question about the runtime that just landed, not
    // about the intent, so it is answered here rather than in the task.
    let flash: String = match outcome.message {
        PlaneMessage::Tun => {
            if state.tun_active() {
                "TUN enabled".to_owned()
            } else {
                "TUN disabled".to_owned()
            }
        }
        PlaneMessage::Zapret { enabled: true } => "zapret enabled".to_owned(),
        PlaneMessage::Zapret { enabled: false } => "zapret disabled".to_owned(),
        // The armed flash names the next action rather than the state, because "armed" is not a word
        // the user has been taught and the thing they will want to do next is start a strategy.
        PlaneMessage::ZapretArmed => {
            "zapret armed · container router ready · `+` on a strategy starts its exit".to_owned()
        }
        // Three endings, and the middle one is why this is not a `bool`: a transaction can *succeed*
        // and still leave the system resolver untouched, and calling that "enabled" would send a user
        // away believing their lookups go through a resolver that never sees them.
        //
        // The second clause is the disclosure §D9 requires and the reason ADR-0066 exists: this
        // subsystem changes **who sees the names**, and nothing about whether DPI sees the traffic.
        // Saying it here, at the moment the user causes it, is the only place it is a fact about a
        // change rather than a paragraph in a manual — and a user who read "unblocked" and concluded
        // "the tunnel is on" would be wrong in a way that matters.
        PlaneMessage::Dns {
            outcome: DnsFlash::On,
        } => format!(
            "DNS resolver on · the system resolver now points at {} · the encrypted resolver's \
             operator sees your names now, not your provider",
            // The address is named rather than spelled out, because it is not one address: where the
            // container runtime runs on this machine it is `127.0.0.1:53`, and where the runtime is a
            // virtual machine it is that machine's own (ADR-0071). The snapshot carries the endpoint
            // the apply actually produced, so this is the one place the user is told where their
            // lookups now go — and it is told from an observation rather than from a constant.
            state.dns.endpoint.map_or_else(
                || "the resolver".to_owned(),
                |endpoint| endpoint.to_string()
            )
        ),
        // The `Ready` flash names the *backend*, because that is the answer to the only question the
        // user will have ("why was nothing changed?") — and it must not point at `Z`, which retries
        // the apply rather than explaining it. The paragraph-length reason is in `i`.
        PlaneMessage::Dns {
            outcome: DnsFlash::Ready,
        } => format!(
            "DNS engine is up, but the system resolver was not changed (backend: {}) · see `i`",
            state.dns.backend.as_str()
        ),
        PlaneMessage::Dns {
            outcome: DnsFlash::Off,
        } => "DNS resolver off · the system resolver was restored".to_owned(),
    };
    state.set_flash(flash);
}

/// Apply the result of a finished [`PendingChain`], polled from the event loop.
///
/// A success replaces the snapshot and names the direction; a failure goes through the one error
/// funnel every other move uses, so a refused chain change reads exactly like a refused connect.
fn apply_pending_chain(
    state: &mut UiState,
    joined: Result<
        Result<neko_domain::RuntimeSnapshot, neko_domain::PublicError>,
        tokio::task::JoinError,
    >,
    enable: bool,
) {
    match joined {
        Ok(Ok(runtime)) => {
            state.replace_runtime(runtime);
            state.set_flash(if enable {
                "chain mode on · the primary is the entry point for every aux".to_owned()
            } else {
                "chain mode off".to_owned()
            });
        }
        Ok(Err(error)) => show_error(state, error),
        Err(join_error) => show_error(
            state,
            neko_domain::PublicError::new(ErrorCode::Internal, "chain change task failed")
                .detail(join_error.to_string()),
        ),
    }
}

/// Land one third-level gesture's answer.
///
/// The success flash is the one the request composed — add, remove or rebuild — because the reply is
/// a runtime snapshot and cannot say which of the four it was. A refusal is shown the way every
/// other runtime refusal is: the error modal, with the daemon's sentence.
fn apply_pending_mega(
    state: &mut UiState,
    joined: Result<
        Result<neko_domain::RuntimeSnapshot, neko_domain::PublicError>,
        tokio::task::JoinError,
    >,
    success: &str,
) {
    match joined {
        Ok(Ok(runtime)) => {
            state.replace_runtime(runtime);
            state.set_flash(success.to_owned());
        }
        Ok(Err(error)) => show_error(state, error),
        Err(join_error) => show_error(
            state,
            neko_domain::PublicError::new(ErrorCode::Internal, "third-level change task failed")
                .detail(join_error.to_string()),
        ),
    }
}

/// How often the container router is probed while the tier is on or the strategy list is open.
///
/// Five seconds is about how long it takes a user to act on a screen they just opened, so a change
/// that happens while they are looking is reflected before they finish deciding — and it is long
/// enough that the probe (three or four runtime CLI spawns) is not the machine's main load.
const ROUTER_CHECK_INTERVAL: Duration = Duration::from_secs(5);

/// How often the container router is probed **while a doubt is open**.
///
/// Shorter than [`ROUTER_CHECK_INTERVAL`] because the doubt has to be resolved, and it can only be
/// resolved by probing: at five seconds the three strikes [`crate::state::ROUTER_UNAVAILABLE_STRIKES`]
/// requires would take a quarter of a minute, and a window that is either falsely alarming or falsely
/// reassuring for that long is the defect this whole mechanism exists to remove. It is only ever used
/// while `strikes > 0`, so the steady-state cadence is unchanged.
const ROUTER_CONFIRM_INTERVAL: Duration = Duration::from_secs(2);

/// Start a container-router availability check, unless one is already in flight.
///
/// Off the render thread, always: the check runs the container runtime's CLI, and a wedged daemon
/// must not freeze the interface. `notify` decides whether a *corroborated* unavailable result raises
/// the modal — true while the user is looking at the strategy list, where every row is about to look
/// startable, false otherwise, where the header's colour is the whole of the notice owed.
fn request_router_check(
    client: &Client,
    rt: &tokio::runtime::Handle,
    pending: &mut PendingWork,
    notify: bool,
) {
    if pending.router.is_some() {
        return;
    }
    let client = client.clone();
    let handle = rt.spawn(async move { check_router(client).await });
    pending.router = Some(PendingRouter { handle, notify });
}

/// The check itself: read the exit list within a few seconds and compose the refusal, if any.
///
/// # Why a timeout is a silence and not an answer
///
/// The budget bounds *how long this session waits before it records a failed probe*, not what the
/// machine is. It used to be the second thing, and that was the bug behind the intermittent red: a
/// probe spawns the container runtime's CLI three or four times, a busy daemon can take longer than a
/// couple of seconds for the set, and the timeout was read as "the router is gone" — a claim about the
/// machine made from one reading of it, on a machine where nothing had changed. It is now recorded as
/// [`RouterProbe::Silent`], which is one strike, and `ROUTER_UNAVAILABLE_STRIKES` of those are needed
/// before anything is said at all.
///
/// The budget is generous rather than tight for the same reason: a probe that is *systematically*
/// slower than the budget would strike out on every read and turn a working router permanently red,
/// which is the same false alarm arriving by a different route.
///
/// The three failure shapes are folded into one message because they have one fix between them: start
/// or install the container runtime, then run the ecosystem setup.
///
/// The budget every container-runtime probe gets, wherever it is made — module-level rather than a
/// local of this function, because the `m` window's own probe uses the same number and the reason it is
/// generous applies to both: a probe spawns the container runtime's CLI three or four times, and a busy
/// daemon can take longer than a couple of seconds for the set. Two copies of this constant would drift
/// the day one of them is tuned.
const ROUTER_CHECK_BUDGET: Duration = Duration::from_secs(5);

/// Issue a read of the live flow list for the `m` window, **without waiting for it**.
///
/// The window's own half of the rule [`request_router_check`] states: opening a view must not wait for
/// a read. `AppService::runtime_flows` queries up to three sing-box clash controllers with a 1.2 s
/// budget each, so awaiting it inline — which is what this replaces, both on open and on the window's
/// one-second tick — is a frozen interface whose duration is set by the **timeouts** and not by how
/// many flows come back. That is why "there is only one chain and ten connections" was the right
/// observation and the wrong suspect.
///
/// A no-op while a read is already in flight, so a slow controller cannot queue a second read behind
/// the first.
/// Hand a snapshot-layer call to the Tokio runtime (snapshot handbook §13.4).
///
/// The notice is set here rather than after the result, because the calls take long enough to be
/// worth announcing and the answer arrives as a modal or a flash of its own.
fn request_layer(
    client: &Client,
    rt: &tokio::runtime::Handle,
    state: &mut UiState,
    pending: &mut PendingWork,
    intent: LayerIntent,
) {
    let notice = match intent {
        LayerIntent::Capture { .. } => "saving the snapshot…",
        LayerIntent::Preview => "reading the snapshot…",
        LayerIntent::RestoreStart { .. } => "starting the restore…",
    };
    let client = client.clone();
    let handle = rt.spawn(async move {
        match intent {
            LayerIntent::Capture { replace } => {
                LayerOutcome::Captured(client.capture_layer(replace).await)
            }
            LayerIntent::Preview => LayerOutcome::Previewed(client.layer_preview().await),
            LayerIntent::RestoreStart {
                expected_generation,
            } => LayerOutcome::RestoreStarted(client.restore_layer(expected_generation).await),
        }
    });
    pending.layer = Some(PendingLayer { handle });
    state.set_notice(notice.to_owned());
}

/// Land a finished snapshot-layer call.
///
/// A **preview** is the interesting arm: it is where the plan becomes one of the three things the
/// user can see — a confirmation (complete or partial), a refusal, or the "no snapshot" modal when
/// the row went away between the button and the read. A refusal is a modal rather than a flash
/// because it has to be *actionable*: it names a profile to switch to, or a key to press.
fn apply_pending_layer(state: &mut UiState, result: Result<LayerOutcome, tokio::task::JoinError>) {
    // The join itself can fail — a task that panicked or was aborted. It is reported rather than
    // ignored because every arm below would otherwise be unreachable with no explanation on screen.
    let outcome = match result {
        Ok(outcome) => outcome,
        Err(error) => {
            state.set_error_flash(format!("the snapshot operation did not complete: {error}"));
            return;
        }
    };
    match outcome {
        LayerOutcome::Captured(Ok(summary)) => {
            state.set_flash(format!(
                "snapshot saved: {}",
                crate::layer_view::summary_line(&summary)
            ));
            // The second line's hint is drawn from this, so it becomes a button the moment the save
            // lands — no second read, and no window in which the interface shows "no snapshot" over
            // one that exists.
            state.layer = Some(summary);
        }
        LayerOutcome::Captured(Err(error)) => {
            state.set_error_flash(format!("snapshot not saved: {}", error.message));
        }
        LayerOutcome::Previewed(Ok(preview)) => match &preview.verdict {
            neko_domain::RestoreVerdict::Ready(_) => {
                let body = crate::layer_view::restore_confirm_body(&preview);
                state.modal = Some(ModalState::LayerRestoreConfirm {
                    body,
                    expected_generation: preview.expected_generation,
                });
            }
            neko_domain::RestoreVerdict::Refused(refusal) => {
                state.modal = Some(ModalState::LayerRefused {
                    body: crate::layer_view::refusal_body(refusal),
                });
            }
        },
        LayerOutcome::Previewed(Err(error)) => {
            if error.code == neko_domain::ErrorCode::NotFound {
                state.modal = Some(ModalState::LayerNoSnapshot);
            } else {
                state.set_error_flash(format!("the snapshot could not be read: {}", error.message));
            }
        }
        LayerOutcome::RestoreStarted(Ok(operation)) => {
            upsert_operation(state, operation);
            state.set_notice("restoring the snapshot…".to_owned());
        }
        LayerOutcome::RestoreStarted(Err(error)) => state.set_error_flash(error.message),
    }
}

fn request_flows(client: &Client, rt: &tokio::runtime::Handle, pending: &mut PendingWork) {
    if pending.flows.is_some() {
        return;
    }
    let client = client.clone();
    let handle = rt.spawn(async move { client.runtime_flows().await });
    pending.flows = Some(PendingFlows { handle });
}

/// Land a finished flow read on the state the window draws from.
///
/// The read is stored whether or not the window is open, so reopening it shows the last answer
/// immediately instead of a blank list. A **join failure** is dropped rather than reported: a cancelled
/// task and a read that never happened are the same thing to the window, which keeps saying
/// `reading…` rather than inventing an empty list.
fn apply_pending_flows(
    state: &mut UiState,
    joined: Result<
        Result<Vec<neko_domain::RuntimeFlowSummary>, neko_domain::PublicError>,
        tokio::task::JoinError,
    >,
) {
    match joined {
        Ok(Ok(flows)) => {
            state.live_flows = Some(flows);
            if let Some(ModalState::Connections { error, .. }) = state.modal.as_mut() {
                *error = None;
            }
        }
        Ok(Err(error)) => {
            if let Some(ModalState::Connections { error: slot, .. }) = state.modal.as_mut() {
                *slot = Some(error.message);
            }
        }
        Err(_) => {}
    }
}

async fn check_router(client: Client) -> RouterCheck {
    match tokio::time::timeout(ROUTER_CHECK_BUDGET, client.zapret_exits()).await {
        Ok(Ok(status)) => {
            let unavailable =
                (!status.ready()).then(|| router_unavailable_message(Some(&status), None));
            RouterCheck {
                probe: crate::state::RouterProbe::Answered(status),
                unavailable,
            }
        }
        Ok(Err(error)) => RouterCheck {
            probe: crate::state::RouterProbe::Silent,
            unavailable: Some(router_unavailable_message(
                None,
                Some(&public_error_text(&error)),
            )),
        },
        Err(_) => RouterCheck {
            probe: crate::state::RouterProbe::Silent,
            unavailable: Some(router_unavailable_message(
                None,
                Some("the container runtime did not answer within a few seconds"),
            )),
        },
    }
}

/// The modal body for a router that cannot serve: what the state is, then what to run.
///
/// The advice line comes from [`neko_control::ZapretExitStatus::advice`] when there is a status — it
/// names the exact missing piece (no runtime, a stopped daemon, a missing image) — and the cause
/// otherwise. The commands are [`neko_control::container_router_guidance`] when there is no status to
/// carry its own block, so the two halves are always present: what is wrong and what to do.
fn router_unavailable_message(
    status: Option<&neko_control::ZapretExitStatus>,
    cause: Option<&str>,
) -> String {
    let advice = status.map_or_else(
        || {
            cause
                .unwrap_or("the container router is not available")
                .to_owned()
        },
        neko_control::ZapretExitStatus::advice,
    );
    let guidance = status
        .and_then(|status| status.guidance.clone())
        .unwrap_or_else(|| neko_control::container_router_guidance().to_owned());
    format!("{advice}\n\n{guidance}")
}

/// Apply a finished [`PendingRouter`].
///
/// The probe is recorded rather than adopted, which is the whole of the damping: [`UiState::record_router_probe`]
/// keeps the last corroborated answer while a failure is still uncorroborated, so neither the `m`
/// window's rows nor the header's colour move on one bad reading.
///
/// The modal is raised only on the probe that **turns** the router unavailable, only when the caller
/// asked to be told, and only when nothing else is on screen: a warning that replaced a confirmation
/// the user was reading would lose their input, and a warning that re-raised itself every few seconds
/// over a router that stayed down would be a permanent interruption rather than a notice.
fn apply_pending_router(
    state: &mut UiState,
    joined: Result<RouterCheck, tokio::task::JoinError>,
    notify: bool,
) {
    let Ok(check) = joined else {
        return;
    };
    let verdict = state.record_router_probe(check.probe);
    if notify
        && verdict.turned_unavailable()
        && let Some(message) = check.unavailable
        && state.modal.is_none()
    {
        state.modal = Some(ModalState::ZapretEngineUnavailable { message });
    }
}

/// Whether `z` means **stop** the raw tier rather than arm it.
///
/// The decision is a pair of predicates rather than one, and each half earns its place:
///
/// * [`UiState::zapret_enabled`] is the wide "is the tier on" — which under the container placement
///   includes an **armed** tier, so the second `z` after an arm stops instead of arming again.
/// * [`UiState::zapret_plane_held`] catches the transitions. A tier in `Starting` or `Stopping` is
///   neither enabled nor armed by the snapshot's own account of itself, and arming on top of a start
///   already in flight would be a second start stacked on the first.
///
/// A named function rather than an inline `if` because this is the *whole* of the gesture's
/// semantics, and the semantics changed: until ADR-0045 `z`-on meant "activate the strategy the user
/// last chose", so a user pressing it after an arm would have started an exit on a strategy they
/// never named. A test on the four states is the cheapest way to keep that from coming back.
fn zapret_toggle_stops(state: &UiState) -> bool {
    state.zapret_enabled() || state.zapret_plane_held()
}

/// Whether `Z` should turn the resolver **off** rather than on.
///
/// The mirror of [`zapret_toggle_stops`], and it reads one predicate rather than two: the resolver has
/// no separate "plane held" notion, because its state *is* the transaction's outcome — a transaction
/// in flight shows `Busy`, and [`PendingWork::plane_in_flight`] refuses the second press before this
/// is consulted at all.
///
/// [`neko_domain::DnsState::is_engaged`] covers `On` **and** `Degraded`, so a resolver that is applied
/// but failing is turned off by the next `Z` rather than re-enabled on top of itself — which is the
/// only useful direction for the one state the user has to act on. `Ready` is deliberately *not*
/// engaged: the engine is up but the machine's DNS does not go through it, so the next `Z` retries the
/// apply rather than trying to undo something that was never done.
fn dns_toggle_disables(state: &UiState) -> bool {
    state.dns.state.is_engaged()
}

/// One line for the `i` modal describing the resolver, in the shape of the lines around it.
///
/// Every part is a fact the user can act on, and together they answer the question a colour cannot:
/// **which** failure this is. The four are the state, the backend that was (or was not) driven, the
/// upstreams actually in use, and the canary's verdict. The incident, when there is one, is appended
/// **by name**, because the name is the diagnosis (§D6): `upstream_blocked` is a provider forging
/// answers and `docker_down` is a daemon that is off, and they are different next steps.
///
/// Coverage is printed only when there is one, because `0/0` on a resolver that was never applied
/// would read as "nothing is covered" rather than as "nothing was attempted".
fn describe_dns_line(dns: &neko_domain::DnsSnapshot) -> String {
    let endpoint = dns.endpoint.map_or_else(
        || "system resolver untouched".to_owned(),
        |value| value.to_string(),
    );
    let upstreams = if dns.upstreams.is_empty() {
        "none discovered".to_owned()
    } else {
        dns.upstreams.join(", ")
    };
    let canary = match (dns.checked_at_ms.is_some(), dns.canary_ok) {
        (true, true) => "pass",
        (true, false) => "FAIL",
        (false, _) => "not run",
    };
    let coverage = dns.coverage.map_or_else(String::new, |value| {
        format!(" · coverage {}/{}", value.applied, value.total)
    });
    let incident = dns
        .last_incident
        .as_ref()
        .map_or_else(String::new, |value| {
            format!(
                " · last incident: {} ({})",
                value.reason.as_str(),
                value.detail
            )
        });
    format!(
        "{:?} · backend {} · {endpoint} · upstreams: {upstreams} · canary {canary}{coverage}{incident}",
        dns.state,
        dns.backend.as_str(),
    )
}

// ── `shift+t`: the TUN's AUX target (`ADR-0169`) ────────────────────────────────────────────────

/// The row's name, cut to 24 **characters** — the width the maintainer asked the prompt to hold.
///
/// Characters, not bytes: a name is user text and may be Cyrillic, and a byte-wise cut would panic
/// on a boundary or split a letter in half.
fn short_server_name(name: &str) -> String {
    const LIMIT: usize = 24;
    if name.chars().count() <= LIMIT {
        return name.to_owned();
    }
    let mut cut: String = name.chars().take(LIMIT.saturating_sub(1)).collect();
    cut.push('…');
    cut
}

/// The three lines every `shift+t` prompt prints about the row: its name, its group, its endpoint.
///
/// Pure, and separate from the lookup below, because the **shape** is the thing worth asserting —
/// a name cut to 24 characters, the group in parentheses, one `address:port` — and a test that had to
/// build a whole catalogue row to check it would be asserting the fixture instead.
fn tun_aux_subject_lines(name: &str, group: &str, address: &str, port: Option<u16>) -> String {
    let endpoint = port.map_or_else(|| address.to_owned(), |port| format!("{address}:{port}"));
    format!(
        "  name     {}\n  group    ({group})\n  address  {endpoint}\n",
        short_server_name(name),
    )
}

/// The same three lines for a row of the catalogue, or the id when the session has never resolved it.
fn aux_channel_subject(state: &UiState, server_id: ServerId) -> String {
    let Some(summary) = state
        .catalog
        .summaries
        .iter()
        .find(|summary| summary.id == server_id)
    else {
        // The row can be one this session has never resolved — a restored snapshot puts a server
        // into the plan before its group is opened. The id is all that is left, and printing it is
        // better than printing nothing.
        return format!("  name     {server_id}\n");
    };
    let group = state
        .groups
        .iter()
        .find(|group| group.id == summary.group_id)
        .map_or_else(String::new, |group| group.name.clone());
    tun_aux_subject_lines(
        summary.name.as_ref(),
        &group,
        summary.address.as_ref(),
        Some(summary.port),
    )
}

/// The prompt that asks before the TUN is attached to a channel.
///
/// A confirmation and not an immediate action, because the TUN captures **everything** the machine
/// sends and the exit it leaves through changes: the user pressed a key on a row and would otherwise
/// have moved a system-wide datapath without being told. The body names the channel, its port and the
/// consequence, in that order — the facts first, then what they mean.
///
/// The `title` is the **border title** — the verdict, in the contour, the way `Restore the snapshot?`
/// and `Active connections / live flows` are — and the keys are a separate pinned line (`hint`). The
/// heading spent one revision as a line inside the box, which made this modal look like a different
/// kind of screen from the rest of them; the contour is where the family puts its subject.
fn tun_aux_confirm_modal(state: &UiState, server_id: ServerId, port: u16) -> ModalState {
    ModalState::TunAuxConfirm {
        server_id,
        title: " AUX TUN: Confirmation ".to_owned(),
        body: format!(
            "Attempting TUN for server\n\n{}  channel  socks5 127.0.0.1:{port}\n\n\
             Every packet this machine sends will leave through this AUX channel instead of the \
             Primary's. The connection keeps its own SOCKS listener, so a client can keep using \
             `127.0.0.1:{port}` — `m` shows which channel carries the TUN.",
            aux_channel_subject(state, server_id),
        ),
        hint: " Enter installs TUN on this channel · Esc cancels ".to_owned(),
    }
}

/// The prompt that asks before the machine's proxy is pointed at a channel (`ADR-0200`).
///
/// A confirmation for the same reason `shift+t`'s is: the OS proxy is what every application on the
/// machine dials, and the key was pressed on a row — so the row, its port and the consequence are
/// named before anything moves. The shape is the TUN modal's: verdict in the border title, prose in
/// the body, keys on a pinned footer line.
fn system_proxy_aux_confirm_modal(state: &UiState, server_id: ServerId, port: u16) -> ModalState {
    ModalState::SystemProxyAuxConfirm {
        server_id,
        title: " AUX system proxy: Confirmation ".to_owned(),
        body: format!(
            "Attempting system proxy for server\n\n{}  channel  socks5 127.0.0.1:{port}\n\n\
             Every application that reads the OS proxy will dial this AUX channel instead of the \
             Primary's. A client already pointed at `127.0.0.1:{port}` keeps working unchanged — \
             `m` shows which channel serves the system proxy.",
            aux_channel_subject(state, server_id),
        ),
        hint: " Enter points the system proxy at this channel · Esc cancels ".to_owned(),
    }
}

/// The refusal for a row with no AUX channel, in the same words the TUN refusal uses, because it is
/// the same fact: the fix is `+` or `shift+<n>`, and then the key again.
fn system_proxy_aux_needs_aux_modal(state: &UiState, server_id: ServerId) -> ModalState {
    ModalState::SystemProxyAuxNeedsAux {
        title: " AUX system proxy: Not applicable ".to_owned(),
        body: format!(
            "Attempting system proxy for server\n\n{}\n\
             This server has no AUX channel, so there is nothing to point the system proxy at.\n\n\
             Connect it on an AUX channel first:\n\n  \
             +          the next free slot\n  \
             shift+<n>  the n-th slot\n\n\
             Then press `shift+o` again.",
            aux_channel_subject(state, server_id),
        ),
        hint: " Esc closes this message ".to_owned(),
    }
}

/// The refusal for a row with no AUX channel: the answer is two keystrokes away, so the body names
/// them. `Esc` is the only key — there is nothing to confirm.
fn tun_aux_needs_aux_modal(state: &UiState, server_id: ServerId) -> ModalState {
    ModalState::TunAuxNeedsAux {
        title: " AUX TUN: Not applicable ".to_owned(),
        body: format!(
            "Attempting TUN for server\n\n{}\n\
             This server has no AUX channel, so there is nothing to attach the TUN to.\n\n\
             Connect it on an AUX channel first:\n\n  \
             +          the next free slot\n  \
             shift+<n>  the n-th slot\n\n\
             Then press `shift+t` again.",
            aux_channel_subject(state, server_id),
        ),
        hint: " Esc closes this message ".to_owned(),
    }
}

/// The refusal for a zapret strategy (`ADR-0169`): the one placement this product cannot serve.
///
/// The exit's egress is a container, and that container's own traffic already leaves through the
/// TUN, so pointing the TUN at the exit would close a loop rather than open a path. Naming the
/// loop is what makes the refusal credible; naming the exit's own SOCKS port is what makes it
/// useful, because that is the reachability the user asked `shift+t` for.
fn tun_aux_zapret_modal(state: &UiState) -> ModalState {
    let strategy = state
        .zapret_cursor_pos()
        .and_then(|position| state.zapret_row_at(position))
        .map(|row| row.name.clone());
    let Some(strategy) = strategy else {
        return ModalState::TunAuxZapret {
            title: " AUX TUN: Not available with zapret ".to_owned(),
            body: "A TUN cannot exit through the zapret raw tier: the exit's own traffic already \
                   leaves through the TUN, so pointing the TUN at it would close a loop instead of \
                   opening a path.\n\n\
                   Put the cursor on a strategy first, or press `+` on one to publish its exit on a \
                   local port and point the SOCKS5 client at `127.0.0.1:<port>` — `m` shows the \
                   endpoint."
                .to_owned(),
            hint: " Esc closes this message ".to_owned(),
        };
    };
    // The published port of the exit running this strategy, when there is one. `None` is a real
    // answer: an exit that is not up has no endpoint to name, and the body then says how to get one.
    let endpoint = state
        .zapret_exits
        .as_ref()
        .and_then(|status| {
            status
                .exits
                .iter()
                .find(|row| row.strategy.as_deref() == Some(strategy.as_str()) && row.running)
                .and_then(|row| row.host_port)
        })
        .map(|port| format!("127.0.0.1:{port}"));
    let reach = endpoint.map_or_else(
        || {
            "Press `+` (or `shift+<n>`) on this row to publish the exit, then `m` shows the \
             `127.0.0.1:<port>` it listens on — that address is what a SOCKS5 client is pointed at."
                .to_owned()
        },
        |endpoint| {
            format!(
                "This exit is published on `{endpoint}`. Point the SOCKS5 client at that address — \
                 the same reachability a TUN would give, without capturing the machine."
            )
        },
    );
    ModalState::TunAuxZapret {
        title: " AUX TUN: Not available with zapret ".to_owned(),
        body: format!(
            "{strategy} is a zapret strategy, and a TUN cannot exit through the raw tier.\n\n\
             The exit runs in a container whose own traffic already leaves through the TUN, so \
             pointing the TUN at the exit would close a loop instead of opening a path. This is the \
             one placement the product cannot serve.\n\n{reach}"
        ),
        hint: " Esc closes this message ".to_owned(),
    }
}

/// `Enter` on a row of the `Zapret` view: refuse, and name the keys that do work.
///
/// The refusal is a check that exists for one server kind, which ADR-0042 accepted as the price of
/// the AUX-only rule. It is raised as a **modal** rather than a notice because the user pressed a key
/// that did nothing and needs to be told what to press instead, in the same place their attention
/// already is.
///
/// Infallible on purpose: it performs no I/O. Everything that can fail is the *transition*, which
/// [`request_plane`] hands to the runtime and [`apply_pending_plane`] reports.
fn zapret_row_refuse_primary(state: &mut UiState) {
    let Some(strategy) = state
        .zapret_cursor_pos()
        .and_then(|position| state.zapret_row_at(position))
    else {
        state.set_notice(zapret_no_selector_notice(state));
        return;
    };
    state.modal = Some(ModalState::ZapretAuxOnly {
        strategy: strategy.name.clone(),
    });
}

/// `+` / `shift+<n>` on a row of the `Zapret` view: put the strategy's exit on a local port, or take
/// it off again.
///
/// # Why this key carries over and `Enter` does not
///
/// `+` means on a strategy row exactly what it means on a server row — "make this reachable as an AUX
/// channel", pressed again to take it away — so the two views do not teach different hands. `Enter` is
/// the one that cannot carry over, because it means "make this the Primary" and a zapret exit can
/// never be one (ADR-0042 decision 1). Leaving `Enter` as an alias for this key was the worse of the
/// two options: it would make the single key that must never promote a strategy the quickest way to
/// start one.
///
/// # What actually goes up
///
/// A container exit, not a runtime slot. The strategy is compiled, a container is published on a
/// loopback port, and that port is what an application points at — so it is also the exit's identity,
/// which is why `shift+<n>` can name one and `+` accepts the first free one.
///
/// # The list is re-read before deciding
///
/// Whether this keystroke starts or stops depends on whether an exit already runs the strategy, and
/// the cached list can be from before the user's last action — or absent entirely, on a session that
/// never opened the `m` window. Deciding from a stale list would start a *second* exit for a strategy
/// that already had one, which is the one outcome this toggle must not have. One container listing per
/// keystroke is the price, and it is a keystroke.
fn zapret_aux_toggle(
    client: &Client,
    rt: &tokio::runtime::Handle,
    state: &mut UiState,
    pending: &mut PendingWork,
    pinned_slot: Option<u8>,
) {
    if refuse_while_switching(state, pending) {
        return;
    }
    let Some((selector, name, engine)) = state
        .zapret_cursor_pos()
        .and_then(|position| state.zapret_row_at(position))
        .map(|strategy| {
            (
                strategy.id.to_string(),
                strategy.name.clone(),
                strategy.engine,
            )
        })
    else {
        state.set_notice(zapret_no_selector_notice(state));
        return;
    };

    // A slot the product cannot express is refused rather than quietly demoted to "choose one": the
    // user named a slot, and starting the exit somewhere else would leave them reading a port number
    // they did not ask for.
    let target = match pinned_slot {
        Some(slot) => match neko_control::exit_slot_port(state.base_port, slot) {
            Some(port) => Some(port),
            None => {
                state.set_notice(format!("shift+{slot} is not a zapret exit slot"));
                return;
            }
        },
        None => None,
    };

    // The decision and the action both live in the task, because both need a **fresh** read of the
    // container list: `docker ps` through the carrier's CLI, which on Windows is a `wsl.exe` spawn and
    // held the render thread for a whole round trip until iteration 59.
    //
    // The no-TUN rule travels with it: an exit's packets enter through its own published SOCKS port
    // and leave through the container's network namespace, so a TUN route on the host never touches
    // them and there is no conflict to ask about (ADR-0048).
    request_exit(
        client,
        rt,
        state,
        pending,
        ExitIntent {
            selector,
            name,
            engine,
            action: ExitAction::Toggle { target },
        },
    );
}

/// `shift+-` on a row of the `Zapret` view: share the strategy's exit to the LAN, or take it back.
///
/// # Why this key now carries over
///
/// Exactly [`zapret_aux_toggle`]'s argument, one keystroke further: `shift+-` means on a strategy row
/// what it means on a server row — "let other devices on this network use this channel" — so the two
/// views keep teaching one hand. The exit is a SOCKS listener published on a host port, and LAN
/// sharing is the same decision for it as for a sing-box inbound: bind the wildcard instead of
/// loopback. `ADR-0047`.
///
/// # It shares, it does not connect
///
/// The exit has to be running first. A share key that started an exit would be a second, hidden way
/// to connect a strategy, and a user pressing `shift+-` on a row with no exit would get a datapath
/// they did not ask for. So a not-connected row is told to press `+` instead.
///
/// # The state is read before it is flipped
///
/// `shift+-` toggles the way the exit is *now*, and the cached exit list can be from before the
/// user's last action — or absent entirely, on a session that never opened the `m` window. So the
/// list is re-read before deciding, and again after the write, because the marker in the `C` column
/// is the only feedback the key gets.
fn zapret_lan_toggle(
    client: &Client,
    rt: &tokio::runtime::Handle,
    state: &mut UiState,
    pending: &mut PendingWork,
) {
    if refuse_while_switching(state, pending) {
        return;
    }
    let Some((selector, name, engine)) = state
        .zapret_cursor_pos()
        .and_then(|position| state.zapret_row_at(position))
        .map(|strategy| {
            (
                strategy.id.to_string(),
                strategy.name.clone(),
                strategy.engine,
            )
        })
    else {
        state.set_notice(zapret_no_selector_notice(state));
        return;
    };
    // The share re-creates the container (`ZapretService::exit_share` → `exit_up_with`), which is the
    // reported ten-second freeze: `docker run` on the render thread. It is a task now, and the
    // decision is made inside it from a fresh read, for the same reason the AUX toggle's is.
    request_exit(
        client,
        rt,
        state,
        pending,
        ExitIntent {
            selector,
            name,
            engine,
            action: ExitAction::Share,
        },
    );
}

/// An exit operation (a start, a stop, a move, or a LAN share) running on the Tokio runtime.
///
/// # Why this slot exists
///
/// The two keys that act on a strategy's exit — `+`/`shift+<n>` and `shift+-` — used to re-read the
/// container list on the render thread (`docker ps` through `wsl.exe`) and, for the share, re-create
/// the container there as well (`docker run`, measured at about ten seconds). That is the same defect
/// [`PendingZapret`], [`PendingRouter`] and [`PendingFlows`] were introduced to remove from the views;
/// the exit path was the one left behind, and it is the one the user reported as a frozen interface.
///
/// The task decides nothing the interface could show before it ran: whether the key means start, stop
/// or move depends on what the runtime holds *now*, so the decision belongs beside the read it depends
/// on. [`apply_pending_exit`] is where the outcome lands, and it is also where a start hands over to
/// the plane slot.
struct PendingExit {
    handle: tokio::task::JoinHandle<ExitOutcome>,
}

/// What an exit key asked the runtime to do.
///
/// `name` travels beside `selector` because every notice, label match and error mentions the strategy
/// by the name the user sees, while the API names it by id.
struct ExitIntent {
    selector: String,
    name: String,
    engine: neko_domain::EngineFamily,
    /// What the key means.
    action: ExitAction,
}

/// The two gestures, as the task receives them.
enum ExitAction {
    /// `+` / `shift+<n>`: on, off, or moved to `target` (which is `None` for `+`).
    Toggle { target: Option<u16> },
    /// `shift+-`: open or close the exit's port to the network.
    Share,
}

/// What an exit operation decided, and what the render thread should do about it.
struct ExitOutcome {
    /// The exit list the task last read, for the router probe the inline version recorded.
    exits: Option<neko_control::ZapretExitStatus>,
    next: ExitNext,
}

/// The one thing an exit operation leaves for the render thread.
enum ExitNext {
    /// Say this in the footer without severity.
    Notice(String),
    /// Say this in the footer.
    Flash(String),
    /// The slot was cleared and the plane has to be asked to publish the exit.
    Start { selector: String, port: Option<u16> },
    /// Report this.
    Failed(neko_domain::PublicError),
}

/// What `+`/`shift+<n>` means once the running exits are known.
///
/// The rule is the one the inline version carried, lifted out so it can be tested without a runtime:
/// `+` on a connected row stops it; a pinned slot stops only when the exit already sits on **that**
/// slot, and otherwise moves it there.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ExitPlan {
    Start,
    Stop,
    Move,
}

fn exit_plan(target: Option<u16>, existing: Option<u16>) -> ExitPlan {
    match (target, existing) {
        (Some(port), Some(current)) if port == current => ExitPlan::Stop,
        (Some(_), Some(_)) => ExitPlan::Move,
        (_, Some(_)) => ExitPlan::Stop,
        (_, None) => ExitPlan::Start,
    }
}

/// The row of `status` that runs `name` on `engine`.
///
/// The pair is the identity (`ADR-0086`): the same strategy name exists once per engine, so matching on
/// the name alone would let a `z1` exit answer for a `z2` row.
fn exit_row_of<'a>(
    status: &'a neko_control::ZapretExitStatus,
    name: &str,
    engine: neko_domain::EngineFamily,
) -> Option<&'a neko_control::ZapretExitRow> {
    status
        .exits
        .iter()
        .find(|row| row.strategy.as_deref() == Some(name) && row.engine == Some(engine))
}

/// The port a **connected channel** for `(name, engine)` is published on, if any.
fn exit_port_of(
    status: &neko_control::ZapretExitStatus,
    name: &str,
    engine: neko_domain::EngineFamily,
) -> Option<u16> {
    exit_row_of(status, name, engine)
        .filter(|row| row.is_connected_channel())
        .and_then(|row| row.host_port)
}

/// The API target for "the exit running this strategy".
fn exit_target(name: &str, engine: neko_domain::EngineFamily) -> neko_control::ZapretExitTarget {
    neko_control::ZapretExitTarget::Strategy {
        name: name.to_owned(),
        engine,
    }
}

/// The sentence the share key leaves in the footer.
///
/// Three outcomes, because they are three different facts and the user has to be able to tell them
/// apart: a working network address, a share that did not get one (with the reason), and a machine
/// with no address to publish on. The old version printed the machine's LAN address whenever the
/// label said `lan=1`, which is exactly the claim the maintainer disproved from another device.
fn share_flash(
    name: &str,
    share: bool,
    port: u16,
    endpoint: Option<&str>,
    error: Option<&str>,
) -> String {
    if !share {
        return format!("{name} is loopback-only again · 127.0.0.1:{port}");
    }
    match (endpoint, error) {
        (Some(endpoint), _) => format!("{name} shared to the network · {endpoint}"),
        (None, Some(error)) => {
            format!(
                "{name} is shared inside the container runtime, but not published to the network: {error} · 127.0.0.1:{port}"
            )
        }
        (None, None) => format!(
            "{name} is shared inside the container runtime, but this machine has no network address to publish it on · 127.0.0.1:{port}"
        ),
    }
}

/// Hand an exit operation to the runtime and say so immediately.
///
/// The notice is set before the task lands for the same reason [`request_plane`]'s is: an interface
/// that gives no sign of having heard a key is an interface the user presses twice.
fn request_exit(
    client: &Client,
    rt: &tokio::runtime::Handle,
    state: &mut UiState,
    pending: &mut PendingWork,
    intent: ExitIntent,
) {
    let notice = match intent.action {
        ExitAction::Toggle { .. } => format!("{} · reading its exit…", intent.name),
        ExitAction::Share => format!("{} · changing the network share…", intent.name),
    };
    let client = client.clone();
    let handle = rt.spawn(async move { run_exit_intent(&client, intent).await });
    pending.exit = Some(PendingExit { handle });
    state.set_notice(notice);
}

/// Run one exit operation to completion, off the render thread.
async fn run_exit_intent(client: &Client, intent: ExitIntent) -> ExitOutcome {
    let ExitIntent {
        selector,
        name,
        engine,
        action,
    } = intent;
    let exits = client.zapret_exits().await.ok();
    match action {
        ExitAction::Toggle { target } => {
            let existing = exits
                .as_ref()
                .and_then(|status| exit_port_of(status, &name, engine));
            match exit_plan(target, existing) {
                ExitPlan::Start => ExitOutcome {
                    exits,
                    next: ExitNext::Start {
                        selector,
                        port: target,
                    },
                },
                ExitPlan::Stop => {
                    match client.zapret_exit_down(&exit_target(&name, engine)).await {
                        Ok(removed) => ExitOutcome {
                            exits: client.zapret_exits().await.ok(),
                            next: ExitNext::Flash(format!(
                                "{name} stopped · {} container(s)",
                                removed.len()
                            )),
                        },
                        Err(error) => ExitOutcome {
                            exits,
                            next: ExitNext::Failed(error),
                        },
                    }
                }
                ExitPlan::Move => {
                    // The old container has to go before the new one is published, or the strategy
                    // would answer on two ports and the `m` window would show it twice.
                    if let Err(error) = client.zapret_exit_down(&exit_target(&name, engine)).await {
                        return ExitOutcome {
                            exits,
                            next: ExitNext::Failed(error),
                        };
                    }
                    ExitOutcome {
                        exits,
                        next: ExitNext::Start {
                            selector,
                            port: target,
                        },
                    }
                }
            }
        }
        ExitAction::Share => {
            let not_connected = format!(
                "{name} is not connected · press `+` (or shift+<n>) to start its exit first"
            );
            let Some(row) = exits
                .as_ref()
                .and_then(|status| exit_row_of(status, &name, engine))
                .filter(|row| row.is_connected_channel())
            else {
                return ExitOutcome {
                    exits,
                    next: ExitNext::Notice(not_connected),
                };
            };
            let share = !row.share_lan;
            match client.zapret_exit_lan(&selector, share).await {
                Ok(exit) => {
                    let after = client.zapret_exits().await.ok();
                    let row = after
                        .as_ref()
                        .and_then(|status| exit_row_of(status, &name, engine)); // Only the **published** endpoint. A fallback to the machine's own address here
                    // would reinstate the reported lie: the row says nothing about reachability, and
                    // the footer would print an address a device cannot dial.
                    let endpoint = row.and_then(|row| row.lan_endpoint.clone());
                    let error = row.and_then(|row| row.lan_error.clone());
                    ExitOutcome {
                        exits: after,
                        next: ExitNext::Flash(share_flash(
                            &name,
                            share,
                            exit.host_port,
                            endpoint.as_deref(),
                            error.as_deref(),
                        )),
                    }
                }
                Err(error) => ExitOutcome {
                    exits,
                    next: ExitNext::Failed(error),
                },
            }
        }
    }
}

/// Apply a finished [`PendingExit`], polled from `run_blocking`.
fn apply_pending_exit(
    client: &Client,
    rt: &tokio::runtime::Handle,
    state: &mut UiState,
    pending: &mut PendingWork,
    joined: Result<ExitOutcome, tokio::task::JoinError>,
) {
    let outcome = match joined {
        Ok(outcome) => outcome,
        Err(join_error) => {
            show_error(
                state,
                neko_domain::PublicError::new(ErrorCode::Internal, "exit operation task failed")
                    .detail(join_error.to_string()),
            );
            return;
        }
    };
    if let Some(exits) = outcome.exits {
        state.record_router_probe(crate::state::RouterProbe::Answered(exits));
    }
    match outcome.next {
        ExitNext::Notice(text) => state.set_notice(text),
        ExitNext::Flash(text) => state.set_flash(text),
        ExitNext::Failed(error) => show_error(state, error),
        // The start itself is the plane slot's job, exactly as it was when this decision was made
        // inline: freeing a slot and starting an exit are one transition and it already has a home.
        ExitNext::Start { selector, port } => request_plane(
            client,
            rt,
            state,
            pending,
            PlaneIntent::ZapretOn { selector, port },
        ),
    }
}

/// `l` on the `Zapret` view: walk the strategies from the cursor down, activating and probing each.
///
/// A sweep rather than a plain probe because the probe is an ordinary HTTPS request through the OS
/// stack: it measures whatever datapath is steering at that moment, so testing a strategy without
/// activating it would report the *incumbent's* result under the candidate's name. Activating first
/// is what makes the number mean what the row says it means, and it is why a sweep is minutes long
/// and gets an operation of its own instead of a spinner.
///
/// Infallible for the same reason as [`zapret_row_refuse_primary`]: the walk runs on the backend and
/// reports through events, so the only outcomes reachable here are the two refusals and the start
/// itself, and each is said out loud rather than returned.
fn zapret_sweep(
    client: &Client,
    rt: &tokio::runtime::Handle,
    state: &mut UiState,
    pending: &PendingWork,
) {
    if let Some(id) = active_zapret_sweep(state) {
        match rt.block_on(client.cancel_operation(id)) {
            Ok(operation) => {
                upsert_operation(state, operation);
                state.set_notice("zapret sweep cancelled".to_owned());
            }
            Err(error) => show_error(state, error),
        }
        return;
    }
    if refuse_while_switching(state, pending) {
        return;
    }
    // The engine's own snapshot is refreshed because the refusal below is a question about the
    // machine, and a snapshot this session did not just read is how the check went stale before.
    refresh_zapret_engine(client, rt, state);
    // TUN is *not* consulted, and its absence is the point. The sweep's probe travels through the
    // strategy's own exit (ADR-0046), so it measures the exit's datapath rather than the host's —
    // and a TUN route on the host cannot reach inside the container's namespace to distort it. Until
    // the probe entered the exit this had to refuse while TUN was up, because every step would have
    // measured TUN instead; with the route fixed, refusing would be a lock on a door that is open
    // (ADR-0048).
    if state.zapret_catalog.is_empty() {
        state.set_notice(zapret_no_selector_notice(state));
        return;
    }
    // The cursor's **id**, not its name: the catalog can legitimately hold two strategies under one
    // name, and the request addresses a row. `None` means "start at the top", which is what an empty
    // cursor means.
    let start = state
        .zapret_cursor_pos()
        .and_then(|position| state.zapret_row_at(position))
        .map(|strategy| strategy.id);
    match rt.block_on(client.start_zapret_test_from(start)) {
        Ok(operation) => {
            upsert_operation(state, operation.clone());
            state.set_notice(format!("zapret sweep started · {}", operation.id));
        }
        Err(error) => show_error(state, error),
    }
}

/// The zapret sweep in flight, if any.
///
/// Deliberately not routed through [`operation_matches_action`]: `l` means a server latency test
/// everywhere except the `Zapret` view, and one action naming both operations would let the two
/// cancel paths reach for each other's work — pressing `l` on a server group would stop a sweep.
fn active_zapret_sweep(state: &UiState) -> Option<neko_domain::OperationId> {
    state
        .status
        .operations
        .iter()
        .find(|operation| {
            matches!(
                operation.state,
                OperationState::Pending | OperationState::Running
            ) && operation.kind == OperationKind::ZapretTest
        })
        .map(|operation| operation.id)
}

/// Refuse a plane control while a transition is already in flight, and say why.
///
/// See [`PendingWork::plane_in_flight`] for why the refusal is a correctness requirement rather
/// than a courtesy. Returns whether the caller should stop.
///
/// The WARP half is checked here rather than only at the WARP keys, because the two directions race
/// the same fact: the emergency channel *is* a plane, `up` is the longest transition in the product,
/// and its down leg restores the Primary (§22.16) — so a TUN or tier flip issued into that window
/// would be applied against a Primary that is about to move. The check is cfg-free because
/// [`PendingWork::warp_in_flight`] is.
fn refuse_while_switching(state: &mut UiState, pending: &PendingWork) -> bool {
    // Snapshot handbook §13.3 UI-1: while a restore runs every key that would change the runtime is
    // refused, and so is a second snapshot operation. The two checks are separate because they are
    // different facts — "our own call is in flight" versus "the daemon is running a transaction" —
    // and a restore started by another client (or by a daemon this TUI reconnected to) is only the
    // second.
    if pending.layer_in_flight() {
        state.set_notice("a snapshot operation is already in progress…".to_owned());
        return true;
    }
    if state.layer_restore_running() {
        state.set_notice("a snapshot restore is in progress…".to_owned());
        return true;
    }
    if pending.plane_in_flight() {
        state.set_notice("a plane switch is already in progress…".to_owned());
        return true;
    }
    if pending.chain_in_flight() {
        state.set_notice("a chain change is already in progress…".to_owned());
        return true;
    }
    if pending.mega_in_flight() {
        state.set_notice("a third-level change is already in progress…".to_owned());
        return true;
    }
    if pending.exit_in_flight() {
        state.set_notice("an exit change is already in progress…".to_owned());
        return true;
    }
    if pending.warp_in_flight() {
        state.set_notice("a WARP transition is already in progress…".to_owned());
        return true;
    }
    // A runtime move is checked here for the same reason the WARP one is, and it is the mirror of
    // the refusal [`request_connect`] makes on its own side: a plane flip applied while a connect is
    // in flight would be applied against a snapshot the connect is about to replace. The window is
    // new — before the move was deferred it held the render thread, so nothing could interleave with
    // it — which is why closing it belongs with the deferral rather than with the plane keys.
    if pending.connect_in_flight() {
        state.set_notice("a connection change is already in progress…".to_owned());
        return true;
    }
    false
}

/// The third-level gesture a number performs while the mega-chain mode is armed (`ADR-0243`,
/// `ADR-0246`).
///
/// The mode **stays armed** across the gesture. Arming once and then adding `shift+1`, `shift+2`,
/// `shift+3` is one session, not three: the maintainer's report was that the mode left after every
/// number, so a chain of exits meant re-arming between each one. Only `shift+m` and `Esc` end it, and
/// the two facts that genuinely invalidate it — the `Zapret` view and a channel that left the plan —
/// are [`UiState::reconcile_mega_control`]'s.
///
/// The meaning of the act is [`neko_domain::DesiredRuntime::mega_key_intent`]'s, the same function
/// the daemon's `toggle_mega` asks — the TUI reads it here only to decide between an immediate call
/// and a confirmation, never to choose a different outcome.
///
/// A refusal from the model is said as a notice rather than raised as an error modal: the row is
/// still under the cursor and the mode is still armed, so the fix is the next key.
fn mega_gesture(
    client: &Client,
    rt: &tokio::runtime::Handle,
    state: &mut UiState,
    pending: &mut PendingWork,
    parent_port: u16,
    digit: u8,
) {
    let Some(server_id) = state.cursor_id else {
        mega_still_armed_notice(state, "no server under the cursor", parent_port);
        return;
    };
    let Some(target_port) = neko_domain::ports::mega_port(state.base_port, u16::from(digit)) else {
        mega_still_armed_notice(
            state,
            &format!("shift+{digit} is not a third-level slot"),
            parent_port,
        );
        return;
    };
    let Some(plan) = state.runtime.desired.clone() else {
        mega_still_armed_notice(
            state,
            "there is no runtime plan to attach a third level to",
            parent_port,
        );
        return;
    };
    match plan.mega_key_intent(parent_port, target_port, server_id) {
        neko_domain::MegaKeyIntent::RefuseParentMissing => {
            mega_still_armed_notice(
                state,
                &format!("the AUX channel :{parent_port} is gone"),
                parent_port,
            );
        }
        neko_domain::MegaKeyIntent::RefusePrimaryRole => mega_still_armed_notice(
            state,
            "this row is the primary · a third-level exit is neither the primary nor an AUX channel",
            parent_port,
        ),
        neko_domain::MegaKeyIntent::RefuseAuxRole => mega_still_armed_notice(
            state,
            "this row is an AUX channel · move it out of its AUX slot before using it as an exit",
            parent_port,
        ),
        neko_domain::MegaKeyIntent::Remove { .. } | neko_domain::MegaKeyIntent::Add => {
            perform_mega(
                client,
                rt,
                state,
                pending,
                server_id,
                parent_port,
                target_port,
            );
        }
        neko_domain::MegaKeyIntent::Move { .. } => {
            if let Some(occupant) = plan.mega_occupant(target_port) {
                // Move + rebuild is one act and one confirmation (`ADR-0243`). The row leaves its
                // current chain and takes over the target channel; the chain already there is
                // rebuilt on this row rather than lost.
                state.modal = Some(mega_confirm_modal(
                    state,
                    server_id,
                    parent_port,
                    target_port,
                    Some(occupant.server_id),
                ));
            } else {
                perform_mega(
                    client,
                    rt,
                    state,
                    pending,
                    server_id,
                    parent_port,
                    target_port,
                );
            }
        }
        neko_domain::MegaKeyIntent::Replace { .. } => {
            // `Replace` is answered only when the port is held by **another** row's chain, so the
            // occupant exists; passing it through keeps the modal's sentence truthful if it does not.
            let occupant = plan.mega_occupant(target_port).map(|conn| conn.server_id);
            state.modal = Some(mega_confirm_modal(
                state,
                server_id,
                parent_port,
                target_port,
                occupant,
            ));
        }
    }
}

/// Say that a number could not act, and that the mode is still armed on its channel
/// (`ADR-0246`).
///
/// The mode is **not** the thing that changed: the reason comes first and the channel it is still
/// armed on comes last, so the next key is not a mystery. Sticky on purpose — a refusal about one row
/// must not cost the user the arming of the channel.
fn mega_still_armed_notice(state: &mut UiState, detail: &str, parent_port: u16) {
    state.set_notice(format!(
        "{detail} · the mode is still armed on :{parent_port} · Esc leaves it"
    ));
}

/// Raise the one confirmation the mega mode can ask (`ADR-0243`).
///
/// `parent_port` is named in the body because the mode was armed on it and a row can be moved between
/// channels: "through the AUX channel, on :3083" is the whole of what the user chose.
fn mega_confirm_modal(
    state: &UiState,
    server_id: ServerId,
    parent_port: u16,
    target_port: u16,
    occupant: Option<ServerId>,
) -> ModalState {
    use std::fmt::Write as _;
    let name = server_name_or(state, server_id, "this server");
    let mut body = format!(
        "Attach \"{name}\" as a third-level exit through the AUX channel :{parent_port}, dialled on \
         127.0.0.1:{target_port}?\n\nThe chain restarts, and the exit's traffic leaves through the \
         AUX first."
    );
    if let Some(occupant) = occupant {
        let occupant = server_name_or(state, occupant, "another row");
        let _ = write!(
            body,
            "\n\nThe chain already on :{target_port} (\"{occupant}\") is replaced and rebuilt for \
             this row."
        );
    }
    if state.mega_parent_port(server_id).is_some() {
        body.push_str(
            "\n\nThis row is already a third-level exit elsewhere: it moves, and the AUX channel \
             it leaves keeps its other chains.",
        );
    }
    ModalState::MegaConfirm {
        server_id,
        parent_port,
        target_port,
        title: " Third-level chain: Confirmation ".to_owned(),
        body,
        hint: " Enter applies · Esc cancels ".to_owned(),
    }
}

/// Hand one third-level gesture to the backend, and say what it will do.
///
/// The success sentence is composed here because the reply is a runtime snapshot: it carries the new
/// chains, not the verb that made them. The intent is read once more from the plan, which is the same
/// answer `toggle_mega` will reach — a modal left open while the plan moved releases the user's
/// choice, not a stale command (`§5.4`).
fn perform_mega(
    client: &Client,
    rt: &tokio::runtime::Handle,
    state: &mut UiState,
    pending: &mut PendingWork,
    server_id: ServerId,
    parent_port: u16,
    target_port: u16,
) {
    if refuse_while_switching(state, pending) {
        return;
    }
    let success = match state
        .runtime
        .desired
        .as_ref()
        .map(|plan| plan.mega_key_intent(parent_port, target_port, server_id))
    {
        Some(neko_domain::MegaKeyIntent::Remove { .. }) => {
            format!("third-level chain removed · :{target_port} is free")
        }
        Some(
            neko_domain::MegaKeyIntent::Move { .. } | neko_domain::MegaKeyIntent::Replace { .. },
        ) => format!("third-level chain rebuilt on :{target_port}"),
        _ => format!("third-level chain attached on :{target_port}"),
    };
    let client = client.clone();
    let handle = rt.spawn(async move {
        client
            .toggle_mega(server_id, parent_port, target_port)
            .await
    });
    pending.mega = Some(PendingMega { handle, success });
    state.set_notice(format!("applying the third-level chain on :{target_port}…"));
}

/// The body of the reset confirmation, or `None` when a reset would stop nothing.
///
/// The planes are read from the *held* predicates rather than from a fixed list, so the prompt names
/// what is actually up at the moment the key is pressed. This matters more than it looks: the
/// complaint this whole track answers was "we enabled something and could not tell what changed", and
/// a confirmation that asks "reset everything?" without naming a subject is the same opacity one
/// layer earlier. The AUX count is the effective connection count minus the Primary, because a
/// connection whose slot is not ready is not something the reset is going to stop.
fn reset_confirmation_body(state: &UiState) -> Option<String> {
    let primary = state.primary_connection();
    let mut stops: Vec<String> = Vec::new();
    if let Some(connection) = primary {
        stops.push(format!("Primary  {}", connection.server_id));
    }
    // The third level is its own line (`ADR-0243`): a chain is not an AUX channel, and folding the
    // two would say two channels are going down when one of them is an exit hanging off the other.
    let mega = state.mega_connection_count();
    let aux = state.effective_connection_count() - usize::from(primary.is_some()) - mega;
    if aux > 0 {
        stops.push(format!("AUX      × {aux}"));
    }
    if mega > 0 {
        stops.push(format!("MEGA     × {mega}"));
    }
    if state.tun_active() {
        stops.push("TUN".to_owned());
    }
    if state.zapret_active() {
        stops.push("zapret   raw tier".to_owned());
    }
    if stops.is_empty() {
        return None;
    }
    Some(format!(
        "This stops every plane and drops every connection:\n\n  {}\n\nThe system proxy is restored if this app turned it on, and the running processes are stopped. Servers, strategies and settings are kept — only the runtime is reset.\n\nEnter / F2  reset all\nEsc        cancel",
        stops.join("\n  ")
    ))
}

fn perform_action(
    client: &Client,
    rt: &tokio::runtime::Handle,
    state: &mut UiState,
    pending: &mut PendingWork,
    action: Action,
) -> Result<(), neko_domain::PublicError> {
    // The `P` window needs every router's rules before it can draw a table or mark a bad target
    // (`ADR-0247`). The modal is opened by `reduce_local`; this is the one read that completes it.
    if action == Action::ProfileManager {
        load_profile_rules(client, rt, state)?;
        return Ok(());
    }
    // `l` inside the `Zapret` view is the strategy sweep, not a server latency test. It has to be
    // decided *before* the "acts on a server row" guard below, because that guard exists precisely to
    // stop `l` from firing at a server row the user cannot see in this view — the same reason applies
    // here, and the answer is to do the zapret-shaped thing rather than nothing.
    if state.zapret_view && action == Action::Latency {
        zapret_sweep(client, rt, state, pending);
        return Ok(());
    }
    // Inert while the `Zapret` view is current: these act on the *server* row under the cursor, and
    // in that view the row under the cursor is a strategy while `cursor_id` points at a server the
    // user cannot see. Firing one would act on an invisible row — the exact class of lie the "the UI
    // must not claim a state it is not in" rule exists to prevent. Said out loud rather than dropped.
    if state.zapret_view && is_server_row_action(action) {
        state.set_notice(
            "that acts on a server row · ] to go back to a server group first".to_owned(),
        );
        return Ok(());
    }
    // Inside the `WARP` group the paste guard above is the whole of the special handling
    // (`ADR-0112`). Iterations 36–38 re-pointed six keys here — `Enter`, `+`, `shift+<n>`, `l`, `s` and
    // `i` — because the group was a second table whose cursor indexed the profile catalogue while
    // `cursor_id` named a row the user could not see. The pivot removed the cause rather than the
    // symptoms: the group's nodes are ordinary `servers` rows, so `cursor_id` names the row under the
    // cursor and every one of those keys means here what it means anywhere. What is left is the three
    // differences the maintainer listed — `a` (routed in `reduce_local`), the paste refusal below, and
    // the hide on `w`.
    //
    // `ADR-0112` decision 2, and it is checked *above* the dispatch because it must not be a thing only
    // an all-features build can do: the predicate is `cfg`-free and so is this guard. The commit is
    // guarded a second time in the modal handler, because a preview can be opened before the group is
    // entered and the commit is the only place text becomes servers.
    if action == Action::Paste
        && let Some(warning) = paste_refusal(state)
    {
        state.set_notice(warning);
        return Ok(());
    }
    // `a`/`i`/`d` are not here: they open or decide a modal and touch no backend, so they are routed
    // in `reduce_local`, which the caller runs before this.
    match action {
        Action::SelectConnect => {
            // `Enter` in the `Zapret` view used to activate the strategy under the cursor. It does
            // not any more, and the refusal is the feature: a zapret exit is AUX-only (ADR-0042
            // decision 1), so the key that means "make this the Primary" has no meaning here — and
            // leaving it as an alias for the AUX toggle was worse than removing it, because it made
            // the one key that must never promote a strategy the quickest way to start one.
            if state.zapret_view {
                zapret_row_refuse_primary(state);
                return Ok(());
            }
            let Some(id) = state.cursor_id else {
                return Ok(());
            };
            // `Enter` makes a row the Primary, and a third-level exit holds one role (`ADR-0243`):
            // promoting it would dismantle the chain it is part of, one keypress away and with the
            // confirmation describing an AUX switch. The mode is where a third-level role is moved
            // or dropped, and the notice names it — the same answer `+` gives.
            if state.mega_parent_port(id).is_some() {
                state.set_notice(
                    "this row is a third-level exit · press shift+m on its AUX channel to move or \
                     remove it, then Enter can make it the primary"
                        .to_owned(),
                );
                return Ok(());
            }
            if state.selected_id == Some(id) {
                // Enter changes the Primary role and nothing else. It used to fall through to
                // `stop_runtime` when the cursor server was the sole active Primary — which made the
                // most-pressed key in the interface the one that tore down TUN, the zapret plane and
                // every AUX connection. Resetting is its own confirmed key (`shift+enter` / `\`, see
                // `Action::ResetRuntime`).
                //
                // On the row that already holds the role it is now the **inverse** — the disconnect
                // (`§7.3` `OFF` п.1) — rather than the no-op-with-a-notice it used to be. A no-op
                // left the product with no way to disconnect only the Primary, which is the action
                // `§7.5` M-8 and `§8.3`'s delete route both need; and the key that set the role is
                // the key a user reaches for to unset it, exactly as `+` already toggles an AUX.
                if state
                    .primary_connection()
                    .is_some_and(|connection| connection.server_id == id)
                {
                    // `M-8`: with the chain intent on, the AUX servers that run through this row go
                    // down with it — not discoverable afterwards, so it is confirmed. With no chain
                    // there is nothing to warn about: the disconnect is cheap and the key can be
                    // pressed again.
                    if state.runtime.chain.intent {
                        state.modal = Some(ModalState::ChainIntercept(
                            ChainIntercept::DisconnectPrimary {
                                id,
                                name: server_name_or(state, id, "the primary"),
                                and_delete: false,
                            },
                        ));
                        return Ok(());
                    }
                    request_connect(
                        client,
                        rt,
                        state,
                        pending,
                        ConnectIntent::DisconnectPrimary(id),
                    );
                    return Ok(());
                }
                // `M-4`: while the chain is applied, moving the Primary re-points every AUX and
                // restarts the chain, so it is confirmed rather than immediate (`§7.5`).
                if let Some(intercept) = primary_switch_intercept(state, id) {
                    state.modal = Some(ModalState::ChainIntercept(intercept));
                    return Ok(());
                }
                request_connect(client, rt, state, pending, ConnectIntent::Primary(id));
            } else {
                rt.block_on(client.select_server(id))?;
                state.selected_id = Some(id);
                state.set_notice("selection saved · press Enter again to connect".into());
            }
        }
        Action::ToggleAux => {
            // In the `Zapret` view the key has no server to act on, and the row under the cursor is a
            // strategy: the AUX channel it can be given is a container exit. Same key, same meaning —
            // see `zapret_aux_toggle` for why it is this key rather than `Enter`.
            if state.zapret_view {
                zapret_aux_toggle(client, rt, state, pending, None);
                return Ok(());
            }
            if let Some(id) = state.cursor_id {
                // `M-10`: a QUIC AUX inside a chain is warned about once per session (`§7.5`).
                if let Some(intercept) = aux_intercept(state, id, None) {
                    state.modal = Some(ModalState::ChainIntercept(intercept));
                    return Ok(());
                }
                request_connect(
                    client,
                    rt,
                    state,
                    pending,
                    ConnectIntent::Aux { id, port: None },
                );
            }
        }
        Action::ToggleAuxPinned(digit) => {
            // The `Zapret` view answers first, and not out of politeness: `shift+<n>` there means the
            // strategy under the cursor, while `cursor_id` still names a server row the user cannot
            // see. The mode is armed on a *server's* channel, so a number in this view must never
            // reach `mega_gesture` — it would attach a third level to an invisible row.
            //
            // The mode is cleared when this view is entered (`reconcile_mega_control`), so this is
            // the second barrier rather than the only one.
            if state.zapret_view {
                zapret_aux_toggle(client, rt, state, pending, Some(digit));
                return Ok(());
            }
            // The mega-chain mode takes the number **before** the AUX meaning does (`ADR-0243`). The
            // order is the whole guard: `shift+<n>` is an AUX key by default, and a branch below this
            // one would add an AUX channel where the user asked for a third-level exit.
            if let Some(control) = state.mega_control {
                mega_gesture(client, rt, state, pending, control.parent_port, digit);
                return Ok(());
            }
            if let Some(id) = state.cursor_id {
                // The base is the **owner's** value ([`UiState::base_port`]), not the Primary's
                // current port: on an AUX-only runtime there is no Primary connection to read a port
                // off, and the derivation must not silently become 2080 on the one screen where the
                // whole point is that the AUX block is where the sockets are.
                let Some(port) = neko_domain::ports::aux_port(state.base_port, u16::from(digit))
                else {
                    state.set_notice(format!("shift+{digit} is not an AUX slot"));
                    return Ok(());
                };
                // `ADR-0243`: replacing a node on a channel that carries third-level chains says so
                // before the act. It is checked before the QUIC warning because it is the sharper
                // fact — the QUIC line is a caveat about one node, this is a statement about a chain
                // that will be dialled again.
                if let Some(intercept) = aux_replace_intercept(state, id, port) {
                    state.modal = Some(ModalState::ChainIntercept(intercept));
                    return Ok(());
                }
                // The same warning as the unpinned key's: the slot a QUIC member lands in does not
                // change what may go wrong with it.
                if let Some(intercept) = aux_intercept(state, id, Some(port)) {
                    state.modal = Some(ModalState::ChainIntercept(intercept));
                    return Ok(());
                }
                request_connect(
                    client,
                    rt,
                    state,
                    pending,
                    ConnectIntent::Aux {
                        id,
                        port: Some(port),
                    },
                );
            }
        }
        Action::ToggleLan => {
            // In the `Zapret` view the key shares the strategy's exit with the LAN — the same key,
            // the same meaning as on a server row, and it is the only way to open an exit to another
            // machine (ADR-0047). It was refused by `is_server_row_action` until the exit grew a
            // publish mapping to open; see that function's doc for why the guard had to lose it.
            if state.zapret_view {
                zapret_lan_toggle(client, rt, state, pending);
                return Ok(());
            }
            if let Some(id) = state.cursor_id {
                request_connect(client, rt, state, pending, ConnectIntent::Lan(id));
            }
        }
        Action::Paste => {
            let text = neko_platform::clipboard::read_text()?;
            request_import(
                client,
                rt,
                state,
                pending,
                text,
                SourceKind::Clipboard,
                None,
            );
        }
        Action::Details => {
            if let Some(id) = state.cursor_id {
                let details = rt.block_on(client.server_details(id))?;
                let title = details.summary.name.to_string();
                let body = server_details::format(&details, state.live.get(&id));
                let amnezia_conf = match &details.spec {
                    neko_domain::ServerSpec::Wg(node) => Some(node.to_amnezia_wg_conf()),
                    // An AWG node's lossless export is its `.conf` too (`ADR-0209`); the action's
                    // hint and the clipboard secret handling are the same ones (`ADR-0206`).
                    neko_domain::ServerSpec::Awg(node) => Some(node.to_awg_conf()),
                    _ => None,
                };
                state.modal = Some(ModalState::ServerDetails {
                    server_id: id,
                    title,
                    body,
                    canonical_uri: details.canonical_uri,
                    amnezia_conf,
                });
            }
        }
        Action::Edit => {
            if let Some(id) = state.cursor_id {
                let d = rt.block_on(client.server_details(id))?;
                state.modal = Some(ModalState::EditServer {
                    server_id: id,
                    input: d.canonical_uri.unwrap_or_default(),
                });
            }
        }
        Action::CopyServerUri => {
            if let Some(id) = state.cursor_id {
                let d = rt.block_on(client.server_details(id))?;
                let uri = d.canonical_uri.ok_or_else(|| {
                    neko_domain::PublicError::new(
                        ErrorCode::UnsupportedProtocol,
                        "this normalized server cannot be exported losslessly as a canonical URI",
                    )
                })?;
                neko_platform::clipboard::write_text(&uri)?;
                state.set_flash("canonical server URI copied".into());
            }
        }
        Action::CopyGroupUris => {
            if let Some(group) = state.status.current_group_id {
                let result = rt.block_on(client.group_uris(group))?;
                neko_platform::clipboard::write_text(&result.text)?;
                state.set_flash(format!("group URIs copied · {} skipped", result.skipped));
            }
        }
        Action::ExportJson => {
            let json = rt.block_on(client.export_json_v1())?;
            let path = neko_platform::transfer::save_private_json_export(&json)?;
            let clipboard = neko_platform::clipboard::write_text(&json);
            let copy_status = if clipboard.is_ok() {
                " · copied to clipboard"
            } else {
                " · clipboard unavailable"
            };
            state.set_flash(format!(
                "config backup saved: {}{} · contains credentials",
                path.display(),
                copy_status
            ));
        }
        Action::ImportJson => {
            let clipboard = neko_platform::clipboard::read_text()?;
            let source = neko_platform::transfer::read_json_import_source(&clipboard)?;
            let bytes = source.contents.len();
            state.modal = Some(ModalState::ConfigImportConfirm {
                source: source.label,
                json: source.contents,
                bytes,
            });
        }
        Action::Latency => {
            if let Some(id) = active_test_operation(state, Action::Latency) {
                let operation = rt.block_on(client.cancel_operation(id))?;
                upsert_operation(state, operation);
                state.set_notice("latency test cancelled".into());
            } else {
                let operation = rt.block_on(
                    client.start_latency_current_from(state.cursor_id, test_order(state.sort)),
                )?;
                upsert_operation(state, operation.clone());
                state.set_notice(format!(
                    "latency test started from cursor · {}",
                    operation.id
                ));
            }
        }
        Action::LatencyAll => {
            if let Some(id) = active_test_operation(state, Action::LatencyAll) {
                let operation = rt.block_on(client.cancel_operation(id))?;
                upsert_operation(state, operation);
                state.set_notice("latency test cancelled".into());
            } else {
                let operation = rt.block_on(client.start_latency_all())?;
                upsert_operation(state, operation.clone());
                state.set_notice(format!("latency all started · {}", operation.id));
            }
        }
        Action::Speed => {
            if let Some(id) = active_test_operation(state, Action::Speed) {
                let operation = rt.block_on(client.cancel_operation(id))?;
                upsert_operation(state, operation);
                state.set_notice("speed test cancelled".into());
            } else {
                let operation = rt.block_on(
                    client.start_speed_current_from(state.cursor_id, test_order(state.sort)),
                )?;
                upsert_operation(state, operation.clone());
                state.set_notice(format!("speed test started from cursor · {}", operation.id));
            }
        }
        Action::SpeedAll => {
            if let Some(id) = active_test_operation(state, Action::SpeedAll) {
                let operation = rt.block_on(client.cancel_operation(id))?;
                upsert_operation(state, operation);
                state.set_notice("speed test cancelled".into());
            } else {
                let operation = rt.block_on(client.start_speed_all())?;
                upsert_operation(state, operation.clone());
                state.set_notice(format!("speed all started · {}", operation.id));
            }
        }
        Action::Dedupe => {
            if let Some(group) = state.status.current_group_id {
                let result = rt.block_on(client.dedupe_group(group, state.catalog.revision))?;
                reload_current(client, rt, state)?;
                state.set_flash(format!("dedupe complete · {} removed", result.changed));
            }
        }
        Action::GlobalDedupe => {
            let changed = rt.block_on(client.dedupe_all())?;
            reload_current(client, rt, state)?;
            state.set_flash(format!("global dedupe complete · {changed} removed"));
        }
        Action::DropUnavailable => {
            if let Some(group) = state.status.current_group_id {
                let result = rt.block_on(client.drop_unavailable(group, state.catalog.revision))?;
                reload_current(client, rt, state)?;
                state.set_flash(format!("dropped {} unavailable server(s)", result.changed));
            }
        }
        Action::SystemProxy => {
            let enable = state.status.system_proxy.status != SystemProxyStatus::Enabled;
            state.status.system_proxy = rt.block_on(client.set_system_proxy(enable))?;
            state.set_flash(if enable {
                "system proxy enabled".into()
            } else {
                "system proxy restored".into()
            });
        }
        // `shift+o` — the machine-wide dial, pointed at a row (`ADR-0200`). Mirrors `shift+t`
        // exactly: the same subject resolution, the same two answers, the same "already on means
        // off" rule, and a confirmation before a system-wide setting moves.
        Action::SystemProxyAux => {
            if refuse_while_switching(state, pending) {
                return Ok(());
            }
            // A zapret strategy is not a server and owns no AUX channel, so the cursor names
            // nothing this gesture can act on. Said as a notice rather than as the TUN's modal: the
            // TUN modal exists because the *combination* is a loop, while here there is simply no
            // row to point at.
            if state.zapret_view {
                state.set_notice(
                    "a zapret strategy is not a channel · put the cursor on a server".to_owned(),
                );
                return Ok(());
            }
            let Some(server_id) = state.cursor_id else {
                state.set_notice("no server under the cursor".to_owned());
                return Ok(());
            };
            // Both keys turn a running proxy off: there is nothing to say about *where* to point a
            // proxy that is already pointed, and moving a live machine-wide dial must not happen
            // silently on a second press.
            if state.status.system_proxy.status == SystemProxyStatus::Enabled {
                state.status.system_proxy = rt.block_on(client.set_system_proxy(false))?;
                state.set_flash("system proxy restored".into());
                return Ok(());
            }
            let Some(port) = state.aux_channel_port(server_id) else {
                state.modal = Some(system_proxy_aux_needs_aux_modal(state, server_id));
                return Ok(());
            };
            state.modal = Some(system_proxy_aux_confirm_modal(state, server_id, port));
        }
        Action::Tun => {
            if refuse_while_switching(state, pending) {
                return Ok(());
            }
            // TUN is its own plane and this key only ever moves it. It used to ask first, because
            // enabling it meant stopping the zapret raw tier: both planes steered the same packets
            // and the combination was refused (§1 п.11, ADR-0030). Under the container placement
            // that premise is gone — an exit's `nfqws` sees only its own network namespace, so the
            // host's TUN route is irrelevant to it — and the confirmation was the *only* thing
            // stopping zapret. Deleting it is therefore the whole of "the two now coexist": no
            // modal, no auto-disable, and no predicate to consult (ADR-0048).
            request_plane(client, rt, state, pending, PlaneIntent::TunToggle);
        }
        Action::TunAux => {
            if refuse_while_switching(state, pending) {
                return Ok(());
            }
            // The row the gesture is about, resolved before anything is asked. A zapret strategy is
            // not a channel at all, so it gets its own answer instead of "you have no AUX channel"
            // (`ADR-0169`: the container's egress goes through the TUN, so pointing the TUN at the
            // exit closes a loop).
            if state.zapret_view {
                state.modal = Some(tun_aux_zapret_modal(state));
                return Ok(());
            }
            let Some(server_id) = state.cursor_id else {
                state.set_notice("no server under the cursor".to_owned());
                return Ok(());
            };
            // `t` and `shift+t` are the same gesture once the plane is up: the second one only says
            // *where* to put it, and there is nothing to say about where to put something that is
            // already there. Both take it down.
            if state.tun_active() {
                request_plane(client, rt, state, pending, PlaneIntent::TunToggle);
                return Ok(());
            }
            let Some(port) = state.aux_channel_port(server_id) else {
                state.modal = Some(tun_aux_needs_aux_modal(state, server_id));
                return Ok(());
            };
            state.modal = Some(tun_aux_confirm_modal(state, server_id, port));
        }
        Action::ResetRuntime => {
            if refuse_while_switching(state, pending) {
                return Ok(());
            }
            // Reset is the only action that stops every plane at once, and it is one keystroke away
            // from Enter, so it is confirmed rather than immediate. When nothing is running there is
            // nothing to confirm either — a modal that exists to say "this will do nothing" is noise.
            let Some(body) = reset_confirmation_body(state) else {
                state.set_notice("nothing is running · there is nothing to reset".to_owned());
                return Ok(());
            };
            state.modal = Some(ModalState::ResetRuntimeConfirm { body });
        }
        Action::Zapret => {
            if refuse_while_switching(state, pending) {
                return Ok(());
            }
            refresh_zapret_engine(client, rt, state);
            // "On" is the wide predicate, so an armed tier is turned **off** by the next `z` rather
            // than armed again. `zapret_plane_held` is consulted alongside it because a plane that is
            // starting or stopping still has to be told to stop: asking it to arm again on top of a
            // transition in flight would be a second start on top of the first.
            // A hidden live tier is revealed by its own key (`ADR-0252`): the row is put away, not
            // stopped, and `z` is the only way back to it. Revealing is not a toggle, so the tier
            // keeps steering and the next `z` asks what to do with it.
            if state.zapret_hidden {
                state.set_zapret_hidden(false);
                state.set_notice("zapret tier shown · z asks before closing".to_owned());
                return Ok(());
            }
            if zapret_toggle_stops(state) {
                // The same question `w` asks over a live WARP group: closing tears the tier down,
                // hiding only takes the entry away.
                state.modal = Some(ModalState::GroupClose {
                    group_id: None,
                    name: "zapret".to_owned(),
                    cursor: 0,
                });
            } else {
                // `M-6` (`R7`, `CD-13`): zapret never goes through the chain. Confirming connects it
                // **directly**, which is the fact the user has to have before it starts — the tier is
                // unaffected by the mode, and a user who turned chain on to keep an address out of the
                // path would otherwise get exactly the traffic they were avoiding, silently.
                if state.runtime.chain.intent {
                    state.modal = Some(ModalState::ChainIntercept(ChainIntercept::ZapretBypasses));
                    return Ok(());
                }
                // Arming asks nothing about TUN, and that is now true of the whole gesture rather
                // than only of this arm: an exit steers inside its own namespace, so the tier and
                // the host's TUN route never contend (ADR-0048). The only refusal left on the arming
                // path is the container router's own readiness, which `arm` reports.
                //
                // No selector is read, and that is the change rather than a simplification: under the
                // container placement there is no host-side engine to configure *from* a strategy, so
                // the tier can be on with nothing chosen — and picking one on the user's behalf would
                // pick a traffic path on their behalf (ADR-0045).
                request_plane(client, rt, state, pending, PlaneIntent::ZapretArm);
            }
        }
        Action::Dns => {
            // The same refusal as the packet planes, and for the same reason: the enable transaction's
            // first step *snapshots* the system resolver, so a second press landing before the first
            // finished would snapshot the change the first one had just made and then treat it as the
            // value to restore — leaving the machine pointed at a resolver nobody is running.
            if refuse_while_switching(state, pending) {
                return Ok(());
            }
            if dns_toggle_disables(state) {
                request_plane(client, rt, state, pending, PlaneIntent::DnsDisable);
            } else {
                // Enabling is gated: the system resolver is pointed at a local container, and the
                // write is the one effect this product cannot undo after an unexpected exit. The
                // transaction itself is unchanged — it still canaries before the write and restores
                // on any failure — but the user confirms the preconditions and that consequence
                // first. Disabling needs no gate: it only puts the machine back.
                state.modal = Some(ModalState::DnsEnableConfirm);
            }
        }
        // The snapshot keys (snapshot handbook §13.1, §13.3). Both are behind the capability, so a
        // daemon that does not offer the feature answers with a notice rather than with a key that
        // appears to do nothing (`UI-5`).
        Action::LayerCapture => {
            if !state.layer_capable() {
                state.set_notice("this backend does not offer snapshots".to_owned());
                return Ok(());
            }
            if refuse_while_switching(state, pending) {
                return Ok(());
            }
            match state.layer.clone() {
                // A snapshot is already saved: ask before overwriting it (`§13.5`). The body is
                // composed here, from the state the key was pressed against.
                Some(existing) => {
                    let body = crate::layer_view::save_confirm_body(&existing, &state.runtime);
                    state.modal = Some(ModalState::LayerSaveConfirm { body });
                }
                None => request_layer(
                    client,
                    rt,
                    state,
                    pending,
                    LayerIntent::Capture { replace: false },
                ),
            }
        }
        Action::LayerRestore => {
            if !state.layer_capable() {
                state.set_notice("this backend does not offer snapshots".to_owned());
                return Ok(());
            }
            if refuse_while_switching(state, pending) {
                return Ok(());
            }
            // No snapshot: say so without asking the daemon (`§14` — the request is never sent).
            if state.layer.is_none() {
                state.modal = Some(ModalState::LayerNoSnapshot);
                return Ok(());
            }
            request_layer(client, rt, state, pending, LayerIntent::Preview);
        }
        Action::Cancel => {
            // `Esc` leaves the mega-chain mode before it means anything else (`ADR-0243`): the mode
            // owns the numbers, and leaving it is the only way back to the ordinary AUX keys. Said
            // out loud because the footer chip disappears with the mode, and a state that vanishes
            // silently is the one thing `ADR-0037` forbids.
            if state.mega_control.take().is_some() {
                state.set_flash(
                    "mega-chain management off · press shift+m to arm it again".to_owned(),
                );
                return Ok(());
            }
            // `F-16`: `Esc` on the main screen cancels a restore that is still cancellable. Which
            // stage the transaction is in is the daemon's fact, so the answer — `Cancelled`, or
            // `RuntimeBusy` once the apply has begun — is read from the refusal rather than guessed.
            if let Some(id) = running_layer_restore_operation(state) {
                match rt.block_on(client.cancel_operation(id)) {
                    Ok(_) => state.set_notice("restore cancelled".to_owned()),
                    Err(error) => state.set_notice(error.message),
                }
            }
        }
        // Gated with the `Action` variants they handle and the client methods they call
        // (`ADR-0084`). An arm for an `Action` that no key can produce would be unreachable, and the
        // compiler says so — which is why the `cfg` belongs on the arm rather than on the body.
        #[cfg(feature = "warp")]
        Action::WarpGroup => {
            // `w` shows or puts away the group (`ADR-0104`, `ADR-0117`). Nothing is read first any
            // more: the group's **nodes** are ordinary `servers` rows the catalogue already carries,
            // and the group itself is a row in `groups`. The read that used to be here existed to
            // refresh a subsystem snapshot, and the snapshot is gone.
            toggle_warp_group(client, rt, state, pending)?;
        }
        Action::Service => {
            let current = rt.block_on(client.service_status())?;
            let supported = current.supported;
            let installed = current.installed;
            state.service = current;
            if !supported {
                return Err(neko_domain::PublicError::new(
                    ErrorCode::UnsupportedEnvironment,
                    "background service is not supported on this platform",
                ));
            }
            if !installed {
                let updated = rt.block_on(client.service_action(ServiceAction::Install))?;
                let note = restore_note(updated.restore_on_start);
                state.service = updated;
                state.set_flash(format!("service installed · autostart enabled{note}"));
            } else if state.mode == BackendMode::Daemon {
                state.modal = Some(ModalState::BackendTransition {
                    target: BackendMode::Embedded,
                    uninstall_service: true,
                });
            } else {
                let updated = rt.block_on(client.service_action(ServiceAction::Uninstall))?;
                state.service = updated;
                state.set_flash("service removed".into());
            }
        }
        Action::Engine => {
            let current = rt.block_on(client.service_status())?;
            let supported = current.supported;
            let installed = current.installed;
            state.service = current;
            if !supported {
                return Err(neko_domain::PublicError::new(
                    ErrorCode::UnsupportedEnvironment,
                    "background service is not supported on this platform",
                ));
            }
            let target = match state.mode {
                BackendMode::Embedded => BackendMode::Daemon,
                BackendMode::Daemon => BackendMode::Embedded,
            };
            // Switching **to** Background needs a registration, and a missing one is installed here
            // rather than refused. The Embedded switch withdraws the registration on purpose — that
            // is what stops the daemon returning at the next login — so a user who switched away and
            // back would otherwise have to find the install key in between to undo a keystroke the
            // product made. The other direction needs nothing: switching away from a service that is
            // not registered is a stop that finds nothing to stop.
            if target == BackendMode::Daemon && !installed {
                let updated = rt.block_on(client.service_action(ServiceAction::Install))?;
                state.service = updated;
            }
            state.modal = Some(ModalState::BackendTransition {
                target,
                uninstall_service: false,
            });
        }
        Action::Autostart => {
            let current = rt.block_on(client.service_status())?;
            let installed = current.installed;
            let autostart = current.autostart;
            state.service = current;
            if !installed {
                return Err(neko_domain::PublicError::new(
                    ErrorCode::InvalidArgument,
                    "install the daemon service before changing autostart",
                ));
            }
            let action = if autostart {
                ServiceAction::DisableAutostart
            } else {
                ServiceAction::EnableAutostart
            };
            let updated = rt.block_on(client.service_action(action))?;
            let autostart = updated.autostart;
            let note = if autostart {
                restore_note(updated.restore_on_start)
            } else {
                ""
            };
            state.service = updated;
            state.set_flash(if autostart {
                format!("service autostart enabled{note}")
            } else {
                "service autostart disabled".into()
            });
        }
        Action::Connections => {
            // The window opens on this keystroke and nothing is awaited to open it. Both of its data
            // sources are **issued** and land later: the exits are containers this product started
            // (read by spawning the container runtime's CLI), the flows are sing-box's view (read by
            // querying up to three clash controllers). Awaiting either inline is what made the window
            // freeze before it appeared, and again on its one-second tick — the same rule the `Zapret`
            // view and the router check already obey.
            //
            // The LAN interface is sampled here because it is a syscall the draw path must not make:
            // it used to run once per frame while the window was up.
            //
            // An exit read that does not answer is recorded as a probe, not as an empty list, so the
            // last corroborated rows stay on screen rather than the window claiming there are none.
            request_router_check(client, rt, pending, false);
            request_flows(client, rt, pending);
            state.lan_interface = neko_platform::net::lan_interface();
            state.modal = Some(ModalState::Connections {
                error: None,
                scroll: 0,
            });
        }
        Action::Share => {
            // `D-17`: a daemon that does not announce `lan_share` gets a sentence rather than a window
            // whose keys would do nothing. The modal is not opened at all — the same shape the
            // snapshot layer's capability check uses, and the reason the capability exists rather
            // than a version comparison.
            if !state.lan_share_capable() {
                state.set_notice("LAN sharing needs an updated daemon.".to_owned());
                return Ok(());
            }
            // Opened from the main screen: there is no `m` window to return to, so `Esc` in Pick
            // closes the modal (`HB` §9.4).
            open_share_modal(state, None);
        }
        Action::Info => {
            let info = rt.block_on(client.info())?;
            let diag = rt.block_on(client.diagnostics())?;
            state.modal = Some(ModalState::Info {
                body: format!(
                    "Mode: {:?}\nApp: {}\nAPI: {}.{}\nBackend: {}\nsing-box: {}\nXray: {}\nRuntime: {:?}\nPrimary: {}\nAUX: {}\nTUN: {:?}\nSystem proxy: {:?}\nDNS: {}\nCatalog: {} rows / rev {}\nDB queue: {}\nEvent seq/replay: {}/{}\nRendered rows last frame: {}",
                    info.mode,
                    info.app_version,
                    info.api_major,
                    info.api_minor,
                    info.instance_id,
                    info.sing_box_version.as_deref().unwrap_or("unresolved"),
                    info.xray_version.as_deref().unwrap_or("unresolved"),
                    state.runtime.applied.status,
                    state
                        .primary_connection()
                        .map_or("-".into(), |connection| connection.socks_addr.to_string()),
                    state
                        .runtime
                        .applied
                        .connections
                        .iter()
                        .filter(|connection| {
                            !connection.primary
                                && state.effective_connection(connection.server_id).is_some()
                        })
                        .count(),
                    if state.tun_active() {
                        neko_domain::RuntimeStatus::Running
                    } else {
                        neko_domain::RuntimeStatus::Stopped
                    },
                    state.status.system_proxy.status,
                    // The resolver's own line, and it carries the four facts a user needs to tell
                    // "the engine is down" apart from "the provider is forging answers": the state,
                    // the backend that was (or was not) driven, the upstreams actually in use, and the
                    // canary's verdict. `describe_dns_line` composes it so the `i` modal stays a
                    // `format!` rather than growing a branch.
                    describe_dns_line(&state.dns),
                    diag.catalog_size,
                    diag.catalog_revision,
                    diag.db_queue_depth,
                    diag.event_seq,
                    diag.event_replay_size,
                    state.rows_formatted_this_frame,
                ),
            });
        }
        Action::PrevGroup => switch_group(client, rt, state, pending, -1)?,
        Action::NextGroup => switch_group(client, rt, state, pending, 1)?,
        Action::RefreshSubscription => {
            if let Some(id) = state.status.current_group_id {
                let operation = rt.block_on(client.start_refresh_subscription(id))?;
                upsert_operation(state, operation.clone());
                state.set_notice(format!("subscription refresh started · {}", operation.id));
            }
        }
        Action::RefreshAll => {
            let operation = rt.block_on(client.start_refresh_all_subscriptions())?;
            upsert_operation(state, operation.clone());
            state.set_notice(format!("refresh all started · {}", operation.id));
        }
        _ => {}
    }
    Ok(())
}

/// Kick off `preview_import` in the background instead of blocking the render thread on it.
///
/// A URL source (explicit `SourceKind::Url`, or a single-line `http(s)://` pasted through
/// `Manual`/`Clipboard`) fetches over the network inside this call, on a host we don't control —
/// see the `PendingImport` doc comment. Every other source (pasted config text, a local file) is
/// spawned the same way for uniformity; it just finishes on the very next tick.
///
/// Any previous still-running preview is abandoned (its task is detached, not aborted, so an
/// in-flight fetch is not cancelled mid-request) in favour of the newest one the user asked for.
fn request_import(
    client: &Client,
    rt: &tokio::runtime::Handle,
    state: &mut UiState,
    pending: &mut PendingWork,
    text: String,
    kind: SourceKind,
    name: Option<String>,
) {
    let client = client.clone();
    let handle = rt.spawn(async move { client.preview_import(text, kind, name).await });
    pending.import = Some(PendingImport { handle });
    state.set_notice(match kind {
        SourceKind::Url => "import requested · fetching subscription URL…".into(),
        _ => "import requested · processing…".into(),
    });
}

/// Apply the result of a finished [`PendingImport`], polled from `run_blocking`.
fn apply_pending_import(
    state: &mut UiState,
    joined: Result<
        Result<neko_domain::ImportPreview, neko_domain::PublicError>,
        tokio::task::JoinError,
    >,
) {
    let outcome = match joined {
        Ok(outcome) => outcome,
        Err(join_error) => Err(neko_domain::PublicError::new(
            ErrorCode::Internal,
            "import task failed",
        )
        .detail(join_error.to_string())),
    };
    match outcome {
        Ok(preview) => {
            let valid = preview.servers.len();
            let invalid = preview.invalid.len();
            let duplicates = preview.duplicates_in_input;
            // Keep the importer's reason, not only the count: the modal is the only place the user
            // can read why an entry was refused (`ADR-0206`). The machine code adds nothing here —
            // the message is already written for a person.
            let invalid_reasons = preview
                .invalid
                .iter()
                .map(|entry| entry.message.clone())
                .collect::<Vec<_>>();
            state.modal = Some(ModalState::ImportPreview {
                token: preview.token,
                format: format!("{:?}", preview.detected_format),
                valid,
                invalid,
                duplicates,
                warnings: preview
                    .warnings
                    .into_iter()
                    .map(|w| format!("{}: {}", w.code, w.message))
                    .collect(),
                invalid_reasons,
            });
            state.set_flash(format!(
                "import preview · {valid} valid · {duplicates} duplicates · {invalid} invalid"
            ));
        }
        Err(err) => show_error(state, err),
    }
}

/// The severity an operation's outcome is reported with (snapshot handbook §13.7).
///
/// An operation that **finished with an error attached** is red, whatever its state says: a partial
/// restore is exactly that shape — `Finished` plus a `LayerPartial` error — and a severity read from
/// the state alone would paint it green.
///
/// The rule is general rather than scoped to `LayerRestore`: no other path sends `Finished` with an
/// error today (`finish` clears it, `fail` sets `Failed`), so the broader rule changes nothing for
/// them and cannot be forgotten by the next operation that needs it. A path that ever does send one
/// wants this reading anyway.
fn operation_flash_severity(snapshot: &neko_domain::OperationSnapshot) -> FlashSeverity {
    if snapshot.error.is_some() {
        return FlashSeverity::Error;
    }
    match snapshot.state {
        OperationState::Finished => FlashSeverity::Success,
        OperationState::Failed => FlashSeverity::Error,
        OperationState::Cancelled | OperationState::Pending | OperationState::Running => {
            FlashSeverity::Neutral
        }
    }
}

/// Whether `q` must be refused right now (`UI-2`, `F-17`).
///
/// Embedded mode owns the process, so quitting mid-apply would kill the transaction with the runtime
/// half replaced. A daemon carries the restore to its end without us, so there the key is allowed.
fn quit_refused(state: &UiState) -> bool {
    state.mode == neko_domain::BackendMode::Embedded && state.layer_restore_running()
}

/// The restore the `Esc` key would cancel, if one is still running (`§13.1`, `F-16`).
///
/// Whether it may *still* be cancelled is the daemon's fact — the stage is not on the wire — so this
/// answers "is there one to ask about" and the refusal carries the rest.
fn running_layer_restore_operation(state: &UiState) -> Option<neko_domain::OperationId> {
    state
        .status
        .operations
        .iter()
        .find(|operation| {
            operation.kind == OperationKind::LayerRestore
                && matches!(
                    operation.state,
                    OperationState::Pending | OperationState::Running
                )
        })
        .map(|operation| operation.id)
}

/// Whether a log entry belongs in the panel (iteration 63).
///
/// `debug` does not. It is where the runtime's per-query chatter lands — sing-box logs
/// `dns: lookup succeed` for every domain a connection resolves, and the level is decided once in
/// `neko_control::runtime_log_level` — and the panel is a *screen*, not the record: the file log
/// keeps every line. One line per DNS query would push everything a person actually reads out of the
/// 5000-line buffer.
fn visible_in_log_panel(entry: &neko_domain::PublicLogEntry) -> bool {
    entry.level != neko_domain::LogLevel::Debug
}

/// What a service flash adds about the start that follows a restart (iteration 63).
///
/// Built from the **stored** policy (`ServiceSnapshot::restore_on_start`), not from the variable that
/// happens to be set in this shell: the flash describes what the next boot will do, and the next boot
/// reads the configuration. A sentence built from `NEKOTUI_RESTORE` would promise a restore that a
/// launch without the variable does not perform — which is exactly the confusion the stored field
/// exists to remove.
///
/// Empty for `Off`, so the flash the product has always shown is unchanged for a machine that asked
/// for nothing.
fn restore_note(policy: neko_domain::RestoreOnStart) -> &'static str {
    match policy {
        neko_domain::RestoreOnStart::Off => "",
        neko_domain::RestoreOnStart::Containers => " · containers will be restored after a restart",
        neko_domain::RestoreOnStart::Full => " · connections will be restored after a restart",
    }
}

fn active_test_operation(state: &UiState, action: Action) -> Option<neko_domain::OperationId> {
    state
        .status
        .operations
        .iter()
        .find(|operation| {
            matches!(
                operation.state,
                OperationState::Pending | OperationState::Running
            ) && operation_matches_action(state, operation, action)
        })
        .map(|operation| operation.id)
}

fn operation_matches_action(
    state: &UiState,
    operation: &neko_domain::OperationSnapshot,
    action: Action,
) -> bool {
    let current_group_scope = state
        .status
        .current_group_id
        .map(|id| format!("group:{id}"));
    match action {
        Action::Latency => {
            operation.kind == OperationKind::LatencyTest
                && operation.scope.as_deref() == current_group_scope.as_deref()
        }
        Action::LatencyAll => {
            operation.kind == OperationKind::LatencyTest
                && operation.scope.as_deref() == Some("all-groups")
        }
        Action::Speed => {
            operation.kind == OperationKind::SpeedTest
                && operation.scope.as_deref() == current_group_scope.as_deref()
        }
        Action::SpeedAll => {
            operation.kind == OperationKind::SpeedTest
                && operation.scope.as_deref() == Some("all-groups")
        }
        _ => false,
    }
}

fn test_order(sort: crate::state::ServerSort) -> TestOrder {
    match sort {
        crate::state::ServerSort::Original => TestOrder::Original,
        crate::state::ServerSort::Name => TestOrder::Name,
        crate::state::ServerSort::Latency => TestOrder::Latency,
        crate::state::ServerSort::Speed => TestOrder::Speed,
        crate::state::ServerSort::Traffic => TestOrder::Traffic,
    }
}

fn switch_group(
    client: &Client,
    rt: &tokio::runtime::Handle,
    state: &mut UiState,
    pending: &mut PendingWork,
    delta: isize,
) -> Result<(), neko_domain::PublicError> {
    let total = state.group_count();
    // The order walked by `[`/`]` is `GroupRef` — the virtual `Zapret` entry first, then every real
    // group — so the count includes the virtual one even when `groups` is empty.
    let next = match state.current_group_ref() {
        Some(reference) => {
            // `None` only for a stored group the walk order does not hold, which cannot happen while
            // the order is a permutation of `groups`. Doing nothing beats stepping to row 0.
            let Some(i) = state.group_ref_position(reference) else {
                return Ok(());
            };
            if delta < 0 {
                i.saturating_sub(delta.unsigned_abs())
            } else {
                i.saturating_add(delta as usize).min(total - 1)
            }
        }
        // No group is selected at all (a fresh install): land on the entry this direction asks for
        // rather than refusing, because the virtual entry exists whether or not any real one does.
        None if delta < 0 => total.saturating_sub(1),
        None => 0,
    };
    switch_group_position(client, rt, state, pending, next)
}
/// Move to a position in the [`crate::state::GroupRef`] order: the virtual `Zapret` view (no API call —
/// it is a view, not a selection), or the real group the entry names.
///
/// The virtual entry is the first position, present only when its own predicate says so — which is why
/// the arm is on the [`crate::state::GroupRef`] the position resolves to and never on the position
/// itself (`ADR-0104`).
///
/// There is no `Warp` arm any more (`ADR-0112`): the `WARP` group is a real group, so a position that
/// resolves to it is [`crate::state::GroupRef::Real`] and the ordinary selection runs.
fn switch_group_position(
    client: &Client,
    rt: &tokio::runtime::Handle,
    state: &mut UiState,
    pending: &mut PendingWork,
    position: usize,
) -> Result<(), neko_domain::PublicError> {
    // The `GroupRef` carries the real group's *index*, so the caller must not re-derive it from the
    // position: the virtual entry shifts every real one while it is present, and subtracting a
    // constant here would select the wrong group the moment it stops (ADR-0037 decision 2).
    match state.group_ref_at(position) {
        Some(crate::state::GroupRef::Zapret) => {
            enter_zapret_view(client, rt, state, pending);
            Ok(())
        }
        Some(crate::state::GroupRef::Real(index)) => switch_group_index(client, rt, state, index),
        None => Ok(()),
    }
}
/// Open the virtual `Zapret` view.
///
/// Deliberately *not* a `set_current_group` call: the virtual group has no `GroupId`, must not be
/// written to `groups`, and must not disturb `status.current_group_id` — leaving the view therefore
/// restores the server catalog with no round trip (`zapret-open-work.md` §4.2).
fn enter_zapret_view(
    client: &Client,
    rt: &tokio::runtime::Handle,
    state: &mut UiState,
    pending: &mut PendingWork,
) {
    // The catalog and the engine are read on the Tokio runtime, not here: the keystroke must not
    // wait for two round trips (see `PendingZapret`). The cursor is placed from what the TUI already
    // holds, and `apply_pending_zapret` places it again if the catalog arrives after this runs.
    request_zapret_read(client, rt, pending);
    // The strategy list is a view over a placement, and the placement can be gone — the user closed
    // Docker between two sessions, or its daemon stopped. Ask *asynchronously* whether it can serve:
    // the check runs the runtime's CLI, and a wedged daemon would freeze the interface for as long as
    // its own timeout. When the answer is "no" the user is told here, in the view whose rows are
    // about to look startable and would not be.
    request_router_check(client, rt, pending, true);
    if !state.zapret_view {
        state.zapret_view = true;
        state.focus = crate::state::FocusPanel::Servers;
        place_zapret_cursor(state);
        state.set_notice(
            "Zapret strategies · Enter activates · l tests this row and below · ] leaves the group"
                .to_owned(),
        );
    }
}

/// Show or put away the `WARP` group (`ADR-0104`, `ADR-0106`, `ADR-0112`).
///
/// # What `w` moves now
///
/// One flag, and it is a fact about the **session**: [`UiState::warp_hidden`]. The group itself is
/// ordinary storage — a `GroupKind::Manual` row named `WARP` holding ordinary `servers` rows — so
/// "is the group there" is a question about `groups` that the walk order answers directly, and the
/// only thing left for this key to own is "I do not want to see it right now". Iterations 36–38 also
/// moved a second flag here (`warp_view`, which table the cursor was on); there is no second table any
/// more, so there is no second flag.
///
/// # Showing it is a write, and that is the one asymmetry
///
/// Putting the group away touches nothing but the flag. Showing it has to make sure there is
/// something to show, and the group and its nodes are created by the subsystem rather than by the
/// interface (`ADR-0112`): the same `ensure` an `Enter` on a node runs. Without it, a machine that has
/// profiles but has never connected would answer `w` with a group row leading to an empty table — a
/// promise the interface cannot keep — and the user would read the empty table as a broken key.
///
/// # Errors
///
/// Whatever the `ensure` or the selection reports. Both are ordinary backend calls with ordinary
/// diagnostics, and swallowing one here would leave the user on a group the interface only *thinks* it
/// selected.
#[cfg(feature = "warp")]
fn toggle_warp_group(
    client: &Client,
    rt: &tokio::runtime::Handle,
    state: &mut UiState,
    pending: &mut PendingWork,
) -> Result<(), neko_domain::PublicError> {
    if state.warp_hidden {
        return reveal_warp_group(client, rt, state);
    }
    // A live group is not hidden on one keystroke (`ADR-0252`): hiding and disconnecting are
    // different operations, and the reported defect was `w` leaving WARP connected on a row the
    // user could no longer find. Ask first when there is anything running behind the group.
    let warp = state.groups.iter().find(|group| group.warp_label);
    if let Some(group) = warp
        && group_has_plan_connection(state, group.id)
    {
        state.modal = Some(ModalState::GroupClose {
            group_id: Some(group.id),
            name: group.name.clone(),
            cursor: 0,
        });
        return Ok(());
    }
    hide_warp_group(client, rt, state, pending)
}

/// Whether `group_id` has a connection in the applied plan.
///
/// The plan is the answer, not the group's `server_count`: a group can hold rows that were never
/// connected, and asking about those would be a confirmation over an operation with nothing to
/// undo. `RuntimeConnection::group_id` is recorded at connect time, so this is exactly "one of this
/// group's nodes is part of what is running".
#[cfg(feature = "warp")]
fn group_has_plan_connection(state: &UiState, group_id: neko_domain::GroupId) -> bool {
    state.runtime.desired.as_ref().is_some_and(|plan| {
        plan.connections
            .iter()
            .any(|connection| connection.group_id == group_id)
    })
}

/// What `w` says when it puts the group away.
///
/// A free function rather than a literal at the call site for the reason `zapret_no_selector_notice`
/// is one: the sentence is the whole of what the user is told, it is the answer to a maintainer
/// report ("no notice when the group is enabled or disabled"), and a sentence inside a function that
/// needs a `Client` is a sentence no test can read. The three notices below are the three ways this
/// key can end.
#[cfg(feature = "warp")]
const fn warp_hidden_notice() -> &'static str {
    "WARP group hidden · w shows it again"
}

/// What `w` says when it shows the group, with the number of nodes the ensure produced.
#[cfg(feature = "warp")]
fn warp_shown_notice(nodes: usize) -> String {
    format!("WARP group shown · {nodes} node(s) · Enter connects · a creates a tunnel")
}

/// What `w` says when the group it was asked for has no profiles yet.
///
/// Its own sentence rather than "shown" with a zero in it, because the two states differ in what the
/// user has to do next: an empty group needs a profile, and the key that makes one is named here.
#[cfg(feature = "warp")]
const fn warp_empty_notice() -> &'static str {
    "no WARP profiles yet · `a` adds one — the group appears with its first profile"
}

/// Reveal the labelled group and put the cursor on it (`ADR-0117`).
///
/// The notice is set **before** the selection, so a machine that has never acquired anything still
/// says why: asking to show a group that does not exist yet would otherwise say "shown" over an
/// unchanged bar, which is the state a fresh install is in and the one a user who pressed `w` and saw
/// nothing would read as a broken key.
#[cfg(feature = "warp")]
fn reveal_warp_group(
    client: &Client,
    rt: &tokio::runtime::Handle,
    state: &mut UiState,
) -> Result<(), neko_domain::PublicError> {
    state.set_warp_hidden(false);
    // The group is an ordinary stored group (`ADR-0117`): revealing it is a reload, and there is
    // no catalogue to "ensure" behind it any more.
    let groups = rt.block_on(client.groups())?;
    state.set_groups(groups);
    let Some(index) = state.groups.iter().position(|group| group.warp_label) else {
        state.set_notice(warp_empty_notice().to_owned());
        return Ok(());
    };
    state.set_notice(warp_shown_notice(state.groups[index].server_count as usize));
    switch_group_index(client, rt, state, index)
}

/// Put the `WARP` group away, and step off it if the cursor was on it (`ADR-0112`).
///
/// Stepping off is not a courtesy. The group is a **real selection**, so hiding it leaves
/// `status.current_group_id` naming a row the walk order no longer holds — the bar would say "no
/// groups" over a table of the hidden group's nodes. The position is read *before* the flag moves,
/// because after it the walk has one fewer entry and the same index names a different group; the
/// entry that took its place is exactly where the user should land, and the clamp covers hiding the
/// last one.
#[cfg(feature = "warp")]
fn hide_warp_group(
    client: &Client,
    rt: &tokio::runtime::Handle,
    state: &mut UiState,
    pending: &mut PendingWork,
) -> Result<(), neko_domain::PublicError> {
    let left_at = state
        .current_group_ref()
        .and_then(|reference| state.group_ref_position(reference));
    state.set_warp_hidden(true);
    state.set_notice(warp_hidden_notice().to_owned());
    if state.current_group_ref().is_some() {
        return Ok(());
    }
    let total = state.group_count();
    if total == 0 {
        return Ok(());
    }
    let target = left_at.map_or(total - 1, |position| position.min(total - 1));
    switch_group_position(client, rt, state, pending, target)
}

/// Hand a WARP transition to the runtime and say so immediately.
///
/// The notice is set *before* the transition lands, because the whole point of the arrangement is
/// that the interface keeps working while it runs: `up` can take the full 40-second budget, and a
/// user who gets no feedback presses the key again. [`PendingWork::warp_in_flight`] is what actually
/// stops that second press from racing the first; the notice is what explains the wait.
///
/// This is also the answer to the "no notice while a config is being obtained" half of the report:
/// the request now has a place to speak from one frame after the keypress, rather than after the
/// sweep — which is where the previous inline version had to stay silent, because there was no frame
/// in between for a message to be drawn in.
#[cfg(feature = "warp")]
fn request_warp(
    client: &Client,
    rt: &tokio::runtime::Handle,
    state: &mut UiState,
    pending: &mut PendingWork,
    intent: WarpIntent,
) {
    let notice = match &intent {
        WarpIntent::CreateDevice { .. } => "obtaining a WARP device from Cloudflare…".to_owned(),
        WarpIntent::Scan { round, batch, .. } => {
            format!("scanning endpoints… batch {}, up to {batch}", round + 1)
        }
        WarpIntent::Accept { .. } => "creating the WARP node…".to_owned(),
        WarpIntent::DeleteDevice { .. } => "deleting the WARP device…".to_owned(),
    };
    // The panel's own busy state, so the working section is grey and the first `Esc` knows to
    // cancel (`ADR-0217`).
    if let Some(ModalState::WarpAdd { busy, .. }) = state.modal.as_mut() {
        *busy = match &intent {
            WarpIntent::CreateDevice { .. } => crate::state::WarpBusy::CreatingDevice,
            WarpIntent::Scan { batch, .. } => crate::state::WarpBusy::Scanning {
                scanned: 0,
                budget: *batch,
                started: std::time::Instant::now(),
            },
            WarpIntent::Accept { .. } => crate::state::WarpBusy::Accepting,
            WarpIntent::DeleteDevice { .. } => crate::state::WarpBusy::Idle,
        };
    }
    let client = client.clone();
    let handle = rt.spawn(async move { run_warp_intent(&client, intent).await });
    pending.warp = Some(PendingWarp { handle });
    state.set_notice(notice);
}

/// Run one WARP transition to completion, on the runtime rather than the render thread.
///
/// What changed when the work moved off the render thread is *where* it runs, not what it does: each
/// arm is the call the inline version made. The snapshot an arm answers with is carried out rather
/// than applied, because the render thread owns the state and this task must not be a second writer
/// of it.
#[cfg(feature = "warp")]
async fn run_warp_intent(client: &Client, intent: WarpIntent) -> WarpOutcome {
    match intent {
        WarpIntent::CreateDevice { transport, via } => {
            let via_url = via.map(|port| format!("socks5h://127.0.0.1:{port}"));
            match client
                .warp_device_create(transport, via_url.as_deref(), true)
                .await
            {
                Ok(device) => WarpOutcome {
                    message: Some(WarpMessage::DeviceCreated { device }),
                },
                Err(error) => WarpOutcome {
                    message: Some(WarpMessage::DeviceRefused {
                        error,
                        transport,
                        via,
                    }),
                },
            }
        }
        WarpIntent::Scan {
            device_row,
            batch,
            seed,
            round,
            clear,
        } => match client
            .warp_scan(&device_row, batch, seed, round, clear)
            .await
        {
            Ok(endpoints) => WarpOutcome {
                message: Some(WarpMessage::Endpoints { endpoints }),
            },
            Err(error) => WarpOutcome {
                message: Some(WarpMessage::ScanRefused { error }),
            },
        },
        WarpIntent::Accept {
            device_row,
            endpoint,
        } => match client.warp_accept_endpoint(&device_row, endpoint).await {
            Ok(added) => {
                let row = added.id.parse::<neko_domain::ServerId>().ok();
                WarpOutcome {
                    message: Some(WarpMessage::Added {
                        name: added.name,
                        server_id: row,
                    }),
                }
            }
            Err(error) if error.code == ErrorCode::WarpEndpointDuplicate => WarpOutcome {
                message: Some(WarpMessage::Duplicate {
                    message: warp_notice(&error),
                }),
            },
            Err(error) => WarpOutcome {
                message: Some(WarpMessage::AcceptRefused { error }),
            },
        },
        WarpIntent::DeleteDevice { id } => match client.warp_device_delete(&id).await {
            Ok(()) => WarpOutcome {
                message: Some(WarpMessage::DeviceDeleted { id }),
            },
            Err(error) => WarpOutcome {
                message: Some(WarpMessage::ScanRefused { error }),
            },
        },
    }
}

/// Apply the result of a finished [`PendingWarp`], polled from `run_blocking`.
///
/// The one place an acquire's result reaches the interface, for the same reason
/// [`apply_pending_plane`] is the one place a plane transition's does: the rows the table draws and
/// the footer's flash are two readers of one event, and updating them at two moments is the
/// disagreement this track exists to remove.
///
/// The join error is a panic in the task rather than a refusal from the backend, and it is reported
/// as such: it has no `ErrorCode` of the subsystem's and it must not be dressed as one.
///
/// Answers whether the **catalogue** moved. The acquire always does: it ends with a new node row and
/// a group whose count grew. The caller re-reads the catalogue when this is `true`, because the
/// re-read needs a `Client` — and keeping it out of here is what keeps this function testable
/// without a backend, which is the same trade `apply_pending_zapret` makes.
#[cfg(feature = "warp")]
fn apply_pending_warp(
    state: &mut UiState,
    joined: Result<WarpOutcome, tokio::task::JoinError>,
) -> bool {
    // A task that ended without a message has ended all the same: the panel must not stay grey,
    // and a cancelled scan must not stay `Cancelling` because its answer never arrived. This is the
    // one place every ending passes through, which is why the reset lives here rather than in each
    // message arm.
    fn settle(state: &mut UiState) {
        if let Some(ModalState::WarpAdd { busy, .. }) = state.modal.as_mut() {
            *busy = crate::state::WarpBusy::Idle;
        }
    }
    let outcome = match joined {
        Ok(outcome) => outcome,
        Err(join_error) => {
            settle(state);
            state.set_error_flash(format!("WARP task failed: {join_error}"));
            return false;
        }
    };
    // A transition that ends with nothing to say says nothing — the shape the next quiet transition
    // will want, and the alternative (`message: Option<…>` with a fallback string) would have made
    // silence a special case of speech.
    let Some(message) = outcome.message else {
        settle(state);
        return false;
    };
    match message {
        WarpMessage::DeviceCreated { device } => {
            if let Some(ModalState::WarpAdd {
                devices,
                device_index,
                endpoints,
                endpoints_for,
                endpoint_index,
                bottom_row,
                picking,
                busy,
                error,
                ..
            }) = state.modal.as_mut()
            {
                let existing = devices.iter().position(|row| row.id == device.id);
                *device_index = match existing {
                    Some(index) => index,
                    None => {
                        devices.push(device.clone());
                        devices.len() - 1
                    }
                };
                endpoints.clear();
                *endpoints_for = None;
                *endpoint_index = 0;
                *bottom_row = 0;
                *picking = false;
                *busy = crate::state::WarpBusy::Idle;
                *error = None;
            }
            state.set_flash(format!("WARP device added: {}", device.name));
            false
        }
        WarpMessage::DeviceRefused {
            error,
            transport,
            via,
        } => {
            let notice = warp_notice(&error);
            if let Some(ModalState::WarpAdd {
                error: slot,
                busy,
                transport: current_transport,
                via: current_via,
                ..
            }) = state.modal.as_mut()
            {
                *slot = Some(notice);
                *busy = crate::state::WarpBusy::Idle;
                *current_transport = transport;
                *current_via = via;
            } else {
                // The panel is normally still there; this covers the one case where it is not — the
                // refusal has to land somewhere the user can fix it, and rebuilding it from the
                // fields the task carried back is what makes that true without a second read.
                state.modal = Some(ModalState::WarpAdd {
                    transport,
                    via,
                    field: 3,
                    error: Some(notice),
                    section: 0,
                    devices: Vec::new(),
                    device_index: 0,
                    devices_loaded: false,
                    endpoints: Vec::new(),
                    endpoints_for: None,
                    endpoint_index: 0,
                    bottom_row: 0,
                    picking: false,
                    busy: crate::state::WarpBusy::Idle,
                    seed: 1,
                    round: 0,
                });
            }
            false
        }
        WarpMessage::Endpoints { endpoints } => {
            let sorted = state.sorted_warp_endpoints(&endpoints);
            if let Some(ModalState::WarpAdd {
                endpoints: stored,
                endpoint_index,
                bottom_row,
                picking,
                busy,
                round,
                ..
            }) = state.modal.as_mut()
            {
                // The list was replaced, so no row of the old one can still be highlighted. The
                // cursor goes back to `Scan`, and the chosen endpoint stays the top desirable row:
                // a scan is the user's answer to "measure", not a browse of the list.
                *stored = sorted;
                *endpoint_index = 0;
                *bottom_row = 0;
                *picking = false;
                *busy = crate::state::WarpBusy::Idle;
                *round += 1;
            }
            false
        }
        WarpMessage::ScanRefused { error } => {
            if let Some(ModalState::WarpAdd {
                error: slot, busy, ..
            }) = state.modal.as_mut()
            {
                *slot = Some(warp_notice(&error));
                *busy = crate::state::WarpBusy::Idle;
            }
            false
        }
        WarpMessage::AcceptRefused { error } => {
            if let Some(ModalState::WarpAdd {
                error: slot, busy, ..
            }) = state.modal.as_mut()
            {
                *slot = Some(warp_notice(&error));
                *busy = crate::state::WarpBusy::Idle;
            }
            false
        }
        WarpMessage::DeviceDeleted { id } => {
            if let Some(ModalState::WarpAdd {
                devices,
                device_index,
                endpoints,
                endpoints_for,
                endpoint_index,
                bottom_row,
                picking,
                busy,
                ..
            }) = state.modal.as_mut()
            {
                devices.retain(|row| row.id != id);
                *device_index = 0;
                endpoints.clear();
                *endpoints_for = None;
                *endpoint_index = 0;
                *bottom_row = 0;
                *picking = false;
                *busy = crate::state::WarpBusy::Idle;
            }
            false
        }
        WarpMessage::Duplicate { message } => {
            if let Some(mut panel) = state.modal.take() {
                // The panel underneath is the place to choose another pair, so it must come back
                // ready for a key — not stuck in the `Accepting` state the refusal ended.
                if let ModalState::WarpAdd { busy, error, .. } = &mut panel {
                    *busy = crate::state::WarpBusy::Idle;
                    *error = None;
                }
                state.modal = Some(ModalState::WarpNotice {
                    title: "Duplicate device × endpoint".to_owned(),
                    message,
                    previous: Box::new(panel),
                });
            }
            false
        }
        WarpMessage::Added { name, server_id } => {
            // The profile is **not** made active: obtaining a tunnel and connecting to one are two
            // actions, and the second is `Enter` on the node. Switching the active profile here would
            // connect the user to a tunnel they have not chosen yet — and would silently replace
            // whichever profile was already chosen.
            //
            // The cursor is placed here and the catalogue is re-read by the caller, in that order.
            // `UiCatalog::replace` keeps the cursor when the row it names is still in the projection,
            // and the row was just created — so naming it before the re-read is what makes the
            // placement survive it. Doing the re-read here instead would be the same two calls, but it
            // would need a `Client`, and this function is tested without one.
            if let Some(row) = server_id {
                state.cursor_id = Some(row);
            }
            // The panel's job is done: the node is the row the cursor now names. Leaving it open
            // would hide the table the user just changed and offer an accept of the same pair again.
            state.modal = None;
            state.set_flash(format!("WARP profile added: {name}"));
            true
        }
    }
}

fn switch_group_index(
    client: &Client,
    rt: &tokio::runtime::Handle,
    state: &mut UiState,
    index: usize,
) -> Result<(), neko_domain::PublicError> {
    let Some(group) = state.groups.get(index) else {
        return Ok(());
    };
    let id = group.id;
    let c = rt.block_on(client.set_current_group(id))?;
    // Selecting a real group ends the `Zapret` view — it is a different table, and leaving it set
    // would render strategies under a server header. The `WARP` group needs nothing here any more
    // (`ADR-0112`): it *is* a real group, so selecting it is this same path, and the hide flag is not
    // cleared by it — `w` put the group in the walk and selecting it is not a request to take it out.
    state.zapret_view = false;
    state.status.current_group_id = Some(id);
    state.status.current_group_revision = Some(c.revision);
    state.status.current_group_server_count = u32::try_from(c.total).unwrap_or(u32::MAX);
    state.cursor_id =
        state.install_catalog(c.revision, c.rows, state.sort, state.cursor_id, c.live);
    state.viewport_start = 0;
    Ok(())
}
fn reload_current(
    client: &Client,
    rt: &tokio::runtime::Handle,
    state: &mut UiState,
) -> Result<(), neko_domain::PublicError> {
    if let Some(group) = state.status.current_group_id {
        let c = rt.block_on(client.catalog(group))?;
        state.status.current_group_revision = Some(c.revision);
        state.status.current_group_server_count = u32::try_from(c.total).unwrap_or(u32::MAX);
        state.cursor_id =
            state.install_catalog(c.revision, c.rows, state.sort, state.cursor_id, c.live);
    }
    state.set_groups(rt.block_on(client.groups())?);
    Ok(())
}

fn refresh_group_lists(
    client: &Client,
    rt: &tokio::runtime::Handle,
    state: &mut UiState,
) -> Result<(), neko_domain::PublicError> {
    state.set_groups(rt.block_on(client.groups())?);
    state.subscriptions = rt.block_on(client.subscriptions())?;
    Ok(())
}

fn refresh_group_context(
    client: &Client,
    rt: &tokio::runtime::Handle,
    state: &mut UiState,
) -> Result<(), neko_domain::PublicError> {
    refresh_group_lists(client, rt, state)?;
    let status = rt.block_on(client.status())?;
    let runtime = status.runtime.clone();
    state.selected_id = status.selected_primary_server_id;
    state.status = status;
    state.replace_runtime(runtime);
    if let Some(group_id) = state.status.current_group_id {
        let c = rt.block_on(client.catalog(group_id))?;
        state.status.current_group_revision = Some(c.revision);
        state.status.current_group_server_count = u32::try_from(c.total).unwrap_or(u32::MAX);
        state.cursor_id =
            state.install_catalog(c.revision, c.rows, state.sort, state.cursor_id, c.live);
        state.viewport_start = 0;
    }
    Ok(())
}

fn move_group_transactional(
    client: &Client,
    rt: &tokio::runtime::Handle,
    state: &mut UiState,
    index: &mut usize,
    delta: isize,
) -> Result<bool, neko_domain::PublicError> {
    if state.groups.len() <= 1 || *index >= state.groups.len() {
        return Ok(false);
    }
    let next = if delta < 0 {
        (*index).saturating_sub(delta.unsigned_abs())
    } else {
        (*index)
            .saturating_add(delta as usize)
            .min(state.groups.len() - 1)
    };
    if next == *index {
        return Ok(false);
    }
    let mut reordered = state.groups.clone();
    reordered.swap(*index, next);
    rt.block_on(client.reorder_groups(reordered.iter().map(|group| group.id).collect()))?;
    state.set_groups(reordered);
    *index = next;
    Ok(true)
}

/// The `G` modal's cursor position for a stored group.
///
/// The modal's cursor is a **position in the walk order**, and a `groups` index is not one: the group
/// sort permutes the two, and the virtual `Zapret` entry shifts every position by one while it is
/// present. Every place that reopens the modal after acting on a group holds an index, so the
/// conversion lives here rather than being spelled out at each of them — the failure it prevents is a
/// cursor that opens on a group the user did not act on, which is the row `Enter` would then switch to.
fn group_manager_position(state: &UiState, group_index: usize) -> usize {
    state
        .group_ref_position(crate::state::GroupRef::Real(group_index))
        .unwrap_or_else(|| group_index.saturating_add(usize::from(state.zapret_entry_present())))
        .min(state.group_count().saturating_sub(1))
}

/// Keep a modal cursor position inside the row list, which can shrink under it.
///
/// `group_count()` is the walk order's length — the stored groups plus the virtual entry when it is
/// present — so its last index is the last row the modal renders. Clamping against `groups.len()`
/// instead would pull the cursor off the virtual row by one, which is where it lands right after `z`.
fn clamp_group_position(state: &UiState, position: usize) -> usize {
    position.min(state.group_count().saturating_sub(1))
}

/// The entry the `G` modal's cursor is on, as a walk-order reference.
///
/// The modal's cursor is a **position in the walk order**, which is the order
/// `modal::group_manager_rows` draws: the virtual `Zapret` entry first while it is present, then the
/// stored groups in [`UiState::group_order`]'s order. That order is a *permutation* of `groups` as
/// soon as a sort is applied, and *shorter* than `groups` while the `WARP` group is hidden, so a
/// position and a `groups` index are two different numbers that happen to agree only in the default
/// view.
///
/// Reading `groups[position - offset]` — what the per-group keys used to do — is therefore right by
/// accident: under a sort it names some other group, and with `WARP` hidden it is off by one for
/// every row after it. That is how `D` came to confirm the deletion of a group the cursor was not
/// on. The rows come from `group_order()`, so the row the cursor is on has to be read from the same
/// walk; this is the one place that does it.
#[must_use]
fn manager_group_ref(state: &UiState, index: usize) -> Option<crate::state::GroupRef> {
    state.group_ref_at(index)
}

/// The stored group the cursor is on, cloned — what every per-group action needs.
///
/// `None` on the virtual entry and past the end of the list, so a caller cannot act on a row the
/// walk does not hold.
#[must_use]
fn manager_group(state: &UiState, index: usize) -> Option<GroupSummary> {
    let crate::state::GroupRef::Real(stored) = manager_group_ref(state, index)? else {
        return None;
    };
    state.groups.get(stored).cloned()
}

/// What `D` says when the row it was pressed on cannot be deleted.
///
/// Two rows, and both are rows a user asks to delete by mistake: the virtual `Zapret` entry is a
/// view with no row behind it, and the `WARP` group is a real row whose deletion would not switch
/// WARP off — it would drop the tunnels and leave the subsystem with nowhere to put the next one.
/// Each answer names the key that does what the user actually wanted, because "cannot be deleted"
/// alone leaves them nowhere to go.
#[must_use]
fn group_delete_refusal(state: &UiState, index: usize) -> Option<(String, String)> {
    let reference = manager_group_ref(state, index)?;
    // Which of the three it is decides the key the body names, so it is answered here rather than
    // by a caller that would have to repeat the two predicates.
    let kind = match reference {
        crate::state::GroupRef::Zapret => ProtectedRow::Zapret,
        crate::state::GroupRef::Real(stored) => {
            let group = state.groups.get(stored)?;
            if group.warp_label {
                ProtectedRow::Warp(group.name.clone())
            } else if group.kind.is_user_group() {
                return None;
            } else {
                ProtectedRow::Zapret
            }
        }
    };
    Some((kind.title(), kind.body()))
}

/// Which protected row a refusal is about — the one thing that decides what the body says.
enum ProtectedRow {
    /// The virtual `Zapret` entry, or a raw-tier storage partition that reached the list.
    Zapret,
    /// The `WARP` group: a real, deletable-looking row that is the subsystem's storage.
    Warp(String),
}

impl ProtectedRow {
    #[must_use]
    fn title(&self) -> String {
        match self {
            Self::Zapret => " Zapret cannot be deleted ".to_owned(),
            Self::Warp(_) => " WARP cannot be deleted ".to_owned(),
        }
    }

    #[must_use]
    fn body(&self) -> String {
        match self {
            Self::Zapret => "Zapret is the raw tier's surface, not a group you manage: the entry is \
                             a view over its strategies, and the row behind it is the storage the \
                             strategies hang from. Deleting either would take the tier's own catalog \
                             with it.\n\nTo take Zapret out of this list, press z: that turns the \
                             raw tier off, and the entry goes with it. Press z again to bring it \
                             back.\n\nEnter / Esc  back to the group list"
                .to_owned(),
            Self::Warp(name) => format!(
                "'{name}' is the group the WARP subsystem keeps its acquired nodes in. Deleting it \
                 would not switch WARP off — it would drop the tunnels and leave the next acquire \
                 with nowhere to put a node.\n\nTo take the group out of this list, press w: that \
                 hides it. Press w again to bring it back.\n\nEnter / Esc  back to the group list"
            ),
        }
    }
}

fn public_error_text(error: &neko_domain::PublicError) -> String {
    error.detail.as_deref().map_or_else(
        || error.message.clone(),
        |detail| format!("{}\n{}", error.message, detail),
    )
}

/// The other transport, for the `a` modal's transport row.
///
/// A named function rather than the inline `if`/`else` it replaces, because the row is now flipped
/// from **two** places — `Enter` on the row and `Left`/`Right`/`Space` on it — and two inline copies
/// of a two-arm match is exactly how a third transport would come to be added to one of them.
#[cfg(feature = "warp")]
const fn flip_transport(current: neko_domain::WarpTunnelKind) -> neko_domain::WarpTunnelKind {
    use neko_domain::WarpTunnelKind;
    match current {
        WarpTunnelKind::WireGuard => WarpTunnelKind::Masque,
        WarpTunnelKind::Masque => WarpTunnelKind::WireGuard,
    }
}

/// The next row of the acquire form: `0` device, `1` transport, `2` via, `3` action.
///
/// Four rows are always drawn. For a **generated** device the ring visits all four; for a stored one
/// only Device and the action are choices, because transport and via are facts about the stored
/// credential and are drawn read-only. Leaving the cursor on a read-only row would draw no highlight
/// at all, which reads as a lost cursor.
///
/// A named function rather than the arithmetic at two call sites because the row indices are the
/// contract: a reordered row that kept an old index would activate the wrong thing, and only a pure
/// function can be tested for that (`ADR-0109`).
#[cfg(feature = "warp")]
const fn warp_add_next_field(field: u8, direction: i8, generated: bool) -> u8 {
    if !generated {
        return if field == 0 { 3 } else { 0 };
    }
    const ROWS: u8 = 4;
    if direction < 0 {
        (field + ROWS - 1) % ROWS
    } else {
        (field + 1) % ROWS
    }
}

#[cfg(all(test, feature = "warp"))]
mod warp_add_navigation_tests {
    use super::warp_add_next_field;

    /// For a generated device the ring visits the four rows in order and wraps at both ends. For a
    /// stored device only Device and the action are choices, because the other two are read-only.
    #[test]
    fn the_row_ring_visits_every_drawn_row_and_wraps() {
        let mut field = 0;
        let mut seen = vec![field];
        for _ in 0..4 {
            field = warp_add_next_field(field, 1, true);
            seen.push(field);
        }
        assert_eq!(seen, [0, 1, 2, 3, 0]);
        assert_eq!(
            warp_add_next_field(0, -1, true),
            3,
            "and `Up` wraps to the action"
        );

        assert_eq!(warp_add_next_field(0, 1, false), 3);
        assert_eq!(warp_add_next_field(3, 1, false), 0);
        assert_eq!(warp_add_next_field(0, -1, false), 3);
    }

    /// The endpoint half's ring is the three buttons and nothing else: the measured rows are only
    /// reachable through the selection mode.
    #[test]
    fn the_bottom_ring_has_three_buttons_and_no_measured_rows() {
        use super::warp_bottom_next_row;

        let mut row = 0;
        let mut seen = vec![row];
        for _ in 0..3 {
            row = warp_bottom_next_row(row, 1, 3);
            seen.push(row);
        }
        assert_eq!(seen, [0, 1, 2, 0], "Scan → Select node → Create → Scan");
        assert_eq!(warp_bottom_next_row(0, -1, 3), 2, "Up wraps to Create");
    }
}

/// The next row of the endpoint half: `0` Scan, `1` Select node, `2` Create.
///
/// The measured rows are deliberately absent: the list is walked only in the selection mode, and
/// the caller handles the two ends by crossing into the device half (`Scan` ↔ the device action).
/// The wrap here is a guard for a malformed starting row, not the edge behaviour the user sees.
#[cfg(feature = "warp")]
const fn warp_bottom_next_row(row: usize, direction: i8, rows: usize) -> usize {
    if direction < 0 {
        if row == 0 { rows - 1 } else { row - 1 }
    } else {
        (row + 1) % rows
    }
}

/// Move the acquire modal's via choice by `step`, over `—` followed by every live port.
///
/// The default is `—` (direct). A stored port that is no longer in `ports` is treated as the
/// default for the purpose of stepping, so a plan that changed under a reopened modal cannot leave
/// the cursor on a listener that is gone.
fn cycle_warp_via(via: &mut Option<u16>, ports: &[u16], step: isize) {
    let current = via
        .and_then(|port| ports.iter().position(|candidate| *candidate == port))
        .map_or(0, |index| index + 1);
    // Computed in `i64` so `Left` can step below zero without a signed cast of the list length. The
    // list comes from the applied plan and is bounded far below `i64::MAX`, so both conversions are
    // total in practice; `unwrap_or` keeps the function total if that ever stops being true.
    let len = i64::try_from(ports.len() + 1).unwrap_or(i64::MAX);
    let current = i64::try_from(current).unwrap_or(0);
    let step = i64::try_from(step).unwrap_or(0);
    let next = usize::try_from((current + step).rem_euclid(len)).unwrap_or(0);
    *via = if next == 0 {
        None
    } else {
        Some(ports[next - 1])
    };
}

fn handle_modal_key(
    client: &Client,
    rt: &tokio::runtime::Handle,
    state: &mut UiState,
    pending: &mut PendingWork,
    key: crossterm::event::KeyEvent,
) -> Result<bool, neko_domain::PublicError> {
    // A release is the other half of a press, not a second one (`ADR-0155`). The check is before
    // `state.modal.take()` on purpose: a key-up must not be able to close, submit or edit a modal,
    // and the modal has to survive the event untouched. `map_key` refuses a release too, so the
    // caller's fall-through to the global action path cannot act on it either.
    if !is_actionable(&key) {
        return Ok(false);
    }
    let mapped = map_key(key, true);
    let Some(mut modal) = state.modal.take() else {
        return Ok(false);
    };
    if key.code == KeyCode::Esc {
        // The Share modal has an `Esc` per stage (`HB` §9.4), and it is the one modal whose `Esc`
        // depends on what it is showing: back to Pick from Ready, out of the window from Pick and
        // Enabling. Handled before the generic block because the generic block restores nothing and
        // would drop the state on the floor.
        if let ModalState::Share(mut share) = modal {
            // Bound to a local rather than matched on directly: a `match` scrutinee's temporaries live
            // for the whole match, and `pending.connect_origin()` borrows `pending` — which the Pick
            // arm then needs mutably, to re-issue the `m` window's reads.
            let phase = share_stage(&share, &state.runtime.applied, pending.connect_origin());
            match phase {
                // Ready → Pick. The modal stays open: the user is looking at the address and asked to
                // go back one step, not to leave (`HB` §9.4).
                ShareStage::Ready => {
                    share.selected = None;
                    share.error = None;
                    state.modal = Some(ModalState::Share(share));
                }
                // Pick → close, or back into the `m` window the modal was opened from (`U5`). The
                // window's data is re-read rather than restored, which is what "по существующим
                // правилам окна" means: the flows and the address are as current as the window's own
                // open path makes them.
                ShareStage::Pick => {
                    if let Some(scroll) = share.return_scroll {
                        request_router_check(client, rt, pending, false);
                        request_flows(client, rt, pending);
                        state.lan_interface = neko_platform::net::lan_interface();
                        state.modal = Some(ModalState::Connections {
                            error: None,
                            scroll,
                        });
                    }
                }
                // Enabling → close. The operation is **not** cancelled (`HB` §8.2): it is already in
                // the daemon's hands, and its result lands in `applied` and the journal. `Esc` never
                // changes sharing, and this arm is the one that would have to, to cancel — so it does
                // nothing but close.
                ShareStage::Enabling { .. } => {}
            }
            return Ok(true);
        }
        #[cfg(feature = "warp")]
        if let ModalState::WarpNotice { previous, .. } = modal {
            state.modal = Some(*previous);
            return Ok(true);
        }
        // The selection mode owns `Esc`: it leaves the list and puts the cursor back on
        // `Select node`, so the same key that entered the mode leaves it. The panel is not closed
        // and nothing in flight is cancelled, because nothing is running.
        #[cfg(feature = "warp")]
        let warp_picking = matches!(&modal, ModalState::WarpAdd { picking: true, .. });
        #[cfg(feature = "warp")]
        if warp_picking {
            if let ModalState::WarpAdd {
                picking,
                bottom_row,
                ..
            } = &mut modal
            {
                *picking = false;
                *bottom_row = 1;
            }
            state.modal = Some(modal);
            return Ok(true);
        }
        #[cfg(feature = "warp")]
        if let ModalState::WarpAdd { busy, .. } = &mut modal {
            if busy.in_flight() {
                // `Esc` cancels the work, not the panel (`ADR-0217`). A scan is stopped through the
                // one cancel flag; a create or an accept is a spawned task, so its handle is aborted
                // — a registration that arrives after the abort is not stored, which is what "a
                // cancelled create writes no device" means.
                match *busy {
                    crate::state::WarpBusy::Scanning { .. } => {
                        let _ = rt.block_on(client.warp_scan_cancel());
                        // The scan is still in flight until its sidecars are stopped and it answers
                        // with the rows it got. Saying "idle" here would let a second `Esc` close the
                        // panel over live processes and let a new scan start beside them.
                        *busy = crate::state::WarpBusy::Cancelling;
                    }
                    crate::state::WarpBusy::CreatingDevice | crate::state::WarpBusy::Accepting => {
                        if let Some(finished) = pending.warp.take() {
                            finished.handle.abort();
                        }
                        *busy = crate::state::WarpBusy::Idle;
                    }
                    // The cancel is already on its way; a second `Esc` waits rather than closing.
                    crate::state::WarpBusy::Cancelling | crate::state::WarpBusy::Idle => {}
                }
                state.modal = Some(modal);
                return Ok(true);
            }
            // Nothing in flight: the generic block below closes it.
        }
        // Nested windows (`ADR-0247`): `Esc` leaves one level, never the whole stack. The rule
        // dialog returns to the settings screen with the rules section focused, the settings screen
        // leaves an entered table half before it leaves the screen, and only the form itself returns
        // to the list. The list's own `Esc` falls through to the generic arm below and closes the
        // window.
        if let ModalState::ProfileEdit { section, .. } = &mut modal
            && *section != 0
        {
            *section = 0;
            state.modal = Some(modal);
            return Ok(true);
        }
        match &modal {
            ModalState::SplitRuleEdit {
                profile_id,
                rule_id,
                ..
            } => {
                let profile_id = *profile_id;
                // Put the cursor back on the rule that was being edited, not at the top: the screen
                // the user returns to should be the one they left (`ADR-0247`).
                let index = rule_id
                    .and_then(|id| {
                        state
                            .profile_rules
                            .get(&profile_id)
                            .and_then(|rules| rules.iter().position(|rule| rule.id == id))
                    })
                    .unwrap_or(0);
                open_router_settings(state, Some(profile_id), 2, index, None);
                return Ok(true);
            }
            ModalState::ProfileEdit { profile_id, .. } => {
                let index = profile_id.map_or(0, |id| state.router_position(id));
                state.modal = Some(ModalState::ProfileManager {
                    index,
                    scroll: 0,
                    error: None,
                });
                return Ok(true);
            }
            _ => {}
        }
        match &modal {
            ModalState::NewGroup {
                manager_index: Some(index),
                ..
            }
            | ModalState::EditGroup {
                manager_index: Some(index),
                ..
            } => {
                state.modal = Some(ModalState::GroupManager {
                    index: clamp_group_position(state, *index),
                    scroll: 0,
                    error: None,
                });
            }
            ModalState::GroupDeleteConfirm { manager_index, .. }
            | ModalState::GroupDeleteRefused { manager_index, .. } => {
                state.modal = Some(ModalState::GroupManager {
                    index: clamp_group_position(state, *manager_index),
                    scroll: 0,
                    error: None,
                });
            }
            _ => {}
        }
        return Ok(true);
    }
    // The one modal with three answers rather than a confirm (`ADR-0252`). Handled before the
    // generic confirm table because `Enter` means "the highlighted answer", and a number key means
    // that answer directly — the two-keystroke shape a destructive question deserves. `Esc` was
    // already accepted above and dropped the modal, which is the cancel answer.
    if let ModalState::GroupClose {
        group_id,
        name,
        cursor,
    } = &modal
    {
        let mut chosen = *cursor;
        let mut activate = key.code == KeyCode::Enter;
        match key.code {
            KeyCode::Up => chosen = chosen.saturating_sub(1),
            KeyCode::Down => chosen = (chosen + 1).min(2),
            KeyCode::Char('1') => {
                chosen = 0;
                activate = true;
            }
            KeyCode::Char('2') => {
                chosen = 1;
                activate = true;
            }
            KeyCode::Char('3') => {
                chosen = 2;
                activate = true;
            }
            KeyCode::Enter => {}
            _ => {
                state.modal = Some(ModalState::GroupClose {
                    group_id: *group_id,
                    name: name.clone(),
                    cursor: chosen,
                });
                return Ok(true);
            }
        }
        if !activate {
            state.modal = Some(ModalState::GroupClose {
                group_id: *group_id,
                name: name.clone(),
                cursor: chosen,
            });
            return Ok(true);
        }
        // A destructive answer must not stack on a plane or snapshot move already in flight; the
        // modal stays open so the user can answer again when it settles.
        if chosen != 2 && refuse_while_switching(state, pending) {
            state.modal = Some(ModalState::GroupClose {
                group_id: *group_id,
                name: name.clone(),
                cursor: chosen,
            });
            return Ok(true);
        }
        match (chosen, group_id) {
            // Close: the backend owns the dependency walk, because a third-level child names its
            // parent by port and only the plan knows that link (`ADR-0252`).
            (0, Some(group_id)) => {
                let snapshot = rt.block_on(client.close_group(*group_id))?;
                state.replace_runtime(snapshot);
                state.set_flash(format!("group closed: {name}"));
            }
            (0, None) => {
                request_plane(client, rt, state, pending, PlaneIntent::ZapretOff);
                state.set_flash("zapret tier stopping".to_owned());
            }
            // Hide only. The WARP group steps off itself if it was the selection; the zapret entry
            // leaves the walk and the tier keeps steering. A build without the subsystem can never
            // reach the `Some` answer (nothing creates it), so the arm simply does not exist there.
            #[cfg(feature = "warp")]
            (1, Some(_)) => {
                hide_warp_group(client, rt, state, pending)?;
            }
            (1, None) => {
                state.set_zapret_hidden(true);
                state.reconcile_zapret_view();
                state.set_notice("zapret tier hidden · z shows it again".to_owned());
            }
            // Cancel, and any pair that is not one of the three answers. `Esc` also lands here as a
            // modal the caller has already dropped.
            _ => {}
        }
        return Ok(true);
    }
    let submit = mapped == Some(Action::Submit)
        || (key.code == KeyCode::Enter
            && matches!(
                &modal,
                ModalState::ImportPreview { .. }
                    | ModalState::ConfigImportConfirm { .. }
                    | ModalState::ConfirmDelete
                    | ModalState::GroupDeleteConfirm { .. }
                    // The four snapshot modals are one- and two-button prompts with no fields, so
                    // plain `Enter` is their confirm — the shape `ConfirmDelete` already has.
                    | ModalState::LayerNoSnapshot
                    | ModalState::LayerSaveConfirm { .. }
                    | ModalState::LayerRestoreConfirm { .. }
                    | ModalState::LayerRefused { .. }
                    // `shift+t`'s confirmation is the same shape: one subject, no fields, so plain
                    // `Enter` is its confirm.
                    | ModalState::TunAuxConfirm { .. }
                    // The mega mode's one confirmation (`ADR-0243`) is the same shape again.
                    | ModalState::MegaConfirm { .. }
            ));
    // The `WARP` add modal is **not** in this generic submit list: plain `Enter` activates the row
    // under the cursor, which is what the cursor list is for, and the row that creates is a row the
    // user has to be *on* — it is drawn with its own marker and its own line. `Ctrl+Enter`/`F2` still
    // creates from any row, preserving the earlier shortcut.
    match &mut modal {
        ModalState::ServerDetails {
            server_id,
            canonical_uri,
            amnezia_conf,
            ..
        } => {
            match key.code {
                KeyCode::Char('y' | 'Y') => {
                    let Some(uri) = canonical_uri.as_deref() else {
                        state.modal = Some(ModalState::Error {
                            message: "this normalized server has no lossless canonical URI to copy"
                                .into(),
                        });
                        return Ok(true);
                    };
                    if let Err(error) = neko_platform::clipboard::write_text(uri) {
                        state.modal = Some(ModalState::Error {
                            message: error.message,
                        });
                        return Ok(true);
                    }
                    state.set_flash("canonical server URI copied".into());
                }
                // The export is the node's own text, and it contains the private key: the notice
                // says so, because a clipboard is not a private file (ADR-0206).
                KeyCode::Char('c' | 'C') => {
                    let Some(conf) = amnezia_conf.as_deref() else {
                        state.modal = Some(modal);
                        return Ok(true);
                    };
                    if let Err(error) = neko_platform::clipboard::write_text(conf) {
                        state.modal = Some(ModalState::Error {
                            message: error.message,
                        });
                        return Ok(true);
                    }
                    state.set_flash(
                        "AmneziaWG .conf copied — it carries the private key; paste it into an \
                         ordinary group to import"
                            .into(),
                    );
                }
                KeyCode::Char('e' | 'E') => {
                    let input = canonical_uri.clone().unwrap_or_default();
                    state.modal = Some(ModalState::EditServer {
                        server_id: *server_id,
                        input,
                    });
                    return Ok(true);
                }
                KeyCode::Char('D') | KeyCode::Delete => {
                    state.cursor_id = Some(*server_id);
                    state.modal = Some(ModalState::ConfirmDelete);
                    return Ok(true);
                }
                _ => {}
            }
            state.modal = Some(modal);
        }
        ModalState::AddServers {
            input, source_kind, ..
        } => {
            if mapped == Some(Action::Paste) {
                match neko_platform::clipboard::read_text() {
                    Ok(text) => input.push_str(&text),
                    Err(err) => {
                        state.modal = Some(ModalState::Error {
                            message: err.message,
                        });
                        return Ok(true);
                    }
                }
            } else if submit {
                let text = std::mem::take(input);
                let kind = *source_kind;
                request_import(client, rt, state, pending, text, kind, None);
                return Ok(true);
            } else {
                edit_text(input, key, true);
            }
            state.modal = Some(modal);
        }
        ModalState::NewGroup {
            name,
            subscription,
            url,
            field,
            manager_index,
            error,
        } => {
            if submit {
                let kind = if *subscription {
                    GroupKind::Subscription
                } else {
                    GroupKind::Manual
                };
                let sub_url = (*subscription)
                    .then(|| url.trim().to_owned())
                    .filter(|value| !value.is_empty());
                match rt.block_on(client.create_group(name.trim().to_owned(), kind, sub_url)) {
                    Ok(group) => {
                        let mut refresh_error = refresh_group_lists(client, rt, state)
                            .err()
                            .map(|err| public_error_text(&err));
                        let new_index = state
                            .groups
                            .iter()
                            .position(|candidate| candidate.id == group.id)
                            .unwrap_or_else(|| state.groups.len().saturating_sub(1));
                        if state.status.current_group_id.is_none()
                            && let Err(err) = switch_group_index(client, rt, state, new_index)
                        {
                            refresh_error = Some(public_error_text(&err));
                        }
                        state.set_flash(format!("group created: {}", group.name));
                        if manager_index.is_some() {
                            state.modal = Some(ModalState::GroupManager {
                                index: group_manager_position(state, new_index),
                                scroll: 0,
                                error: refresh_error,
                            });
                        } else if let Some(message) = refresh_error {
                            state.set_error_flash(message);
                        }
                        return Ok(true);
                    }
                    Err(err) => {
                        *error = Some(public_error_text(&err));
                    }
                }
            } else {
                match key.code {
                    KeyCode::Tab | KeyCode::Enter => {
                        *field = (*field + 1) % 3;
                        *error = None;
                    }
                    KeyCode::BackTab => {
                        *field = (*field + 2) % 3;
                        *error = None;
                    }
                    KeyCode::Left | KeyCode::Right | KeyCode::Char(' ') if *field == 1 => {
                        *subscription = !*subscription;
                        *error = None;
                    }
                    _ => match *field {
                        0 => {
                            edit_text(name, key, false);
                            *error = None;
                        }
                        2 if *subscription => {
                            edit_text(url, key, false);
                            *error = None;
                        }
                        _ => {}
                    },
                }
            }
            state.modal = Some(modal);
        }
        // The `a` modal of the `WARP` group (`ADR-0104`). Four rows in the device half and three
        // buttons in the endpoint half — Scan, Select node, and Create — plus the list that
        // `Select node` opens.
        //
        // `Ctrl+Enter` creates a device from anywhere on the form; `Enter` on a value row never
        // submits: registering a device accepts Cloudflare's terms and writes a secrets file, so
        // every action is its own row.
        //
        // Importing a `.conf` is the ordinary importer's job and lands in an ordinary group: the
        // WARP panel only generates, which is why there is no source row and no path row to skip
        // over. A **selected** device keeps the Transport and Get Via rows on screen, read-only, so
        // the form does not appear to lose fields when the user switches to an existing account.
        #[cfg(feature = "warp")]
        ModalState::WarpAdd {
            transport,
            via,
            field,
            error,
            section,
            devices,
            device_index,
            devices_loaded: _,
            endpoints,
            endpoints_for: _,
            endpoint_index,
            bottom_row,
            picking,
            busy,
            seed,
            round,
        } => {
            // `Esc` is handled before this arm: it cancels the work in flight, or closes a panel
            // with nothing in flight. While work is in flight the panel draws grey and refuses a
            // second start, which is this guard.
            if busy.in_flight() {
                state.modal = Some(modal);
                return Ok(true);
            }
            let selected_device = devices.get(*device_index).cloned();
            let is_new = selected_device.is_none();
            let endpoint_count = endpoints.len();
            // The endpoint half has three rows: `0` Scan, `1` Select node, `2` Create. The measured
            // rows are **not** on this ring: they are entered by activating `Select node`, because a
            // cursor that brushed past a measured row used to choose it, and choosing is a decision
            // (`ADR-0217` decision 9b).
            let select_row = 1;
            let accept_row = 2;
            let bottom_rows = 3;
            // A row that no longer exists — the list shrank under a cursor that was in the selection
            // mode when a message arrived — puts the cursor back on the buttons.
            if *picking && endpoint_count == 0 {
                *picking = false;
                *bottom_row = select_row;
            }
            if *picking {
                // A list that shrank under a message cannot leave the highlight past its end.
                *bottom_row = (*bottom_row).min(endpoint_count - 1);
                // Navigation **inside** the list: `↑`/`↓` move the highlight, `Enter` stars the row
                // and leaves the mode, `Esc` leaves without choosing. Every other key is refused
                // here: the mode is for choosing a node and nothing else.
                match key.code {
                    KeyCode::Up => {
                        *bottom_row = if *bottom_row == 0 {
                            endpoint_count - 1
                        } else {
                            *bottom_row - 1
                        };
                    }
                    KeyCode::Down => {
                        *bottom_row = (*bottom_row + 1) % endpoint_count;
                    }
                    KeyCode::Enter => {
                        // The star moves **only** here, never because the cursor walked over a row.
                        *endpoint_index = (*bottom_row).min(endpoint_count - 1);
                        *picking = false;
                        *bottom_row = select_row;
                    }
                    _ => {}
                }
                *section = 1;
                state.modal = Some(modal);
                return Ok(true);
            }
            *bottom_row = (*bottom_row).min(bottom_rows - 1);
            // `s` and `Enter` on the Select row open the list; the cursor lands on the row the star
            // is already on, so the mode starts where the user left off.
            let wants_select = key.code == KeyCode::Char('s')
                || (*section == 1 && *bottom_row == select_row && key.code == KeyCode::Enter);
            if wants_select && endpoint_count > 0 {
                *picking = true;
                *section = 1;
                *bottom_row = (*endpoint_index).min(endpoint_count - 1);
                state.modal = Some(modal);
                return Ok(true);
            }
            // `y` and `Enter` on the Create row are one action. The row exists so the bottom of the
            // panel shows what completes the form, instead of leaving `y` to a footer line only.
            let wants_accept = key.code == KeyCode::Char('y')
                || (*section == 1 && *bottom_row == accept_row && key.code == KeyCode::Enter);
            if wants_accept {
                let Some(device) = selected_device else {
                    state.modal = Some(ModalState::WarpNotice {
                        title: "Device and endpoint required".to_owned(),
                        message: "A WARP node is one device plus one measured endpoint.\n\nObtain \
                                  or select a device in the top section, then scan and select an \
                                  endpoint below; the Create row makes the node only when both are \
                                  chosen."
                            .to_owned(),
                        previous: Box::new(modal),
                    });
                    return Ok(true);
                };
                let Some(endpoint) = endpoints.get(*endpoint_index).cloned() else {
                    state.modal = Some(ModalState::WarpNotice {
                        title: "Endpoint required".to_owned(),
                        message: "This device has no measured endpoint selected.\n\nMove to the \
                                  Scan row to measure a small batch; a row that answers is listed, \
                                  and the top desirable row is selected for you. Then choose \
                                  Create again."
                            .to_owned(),
                        previous: Box::new(modal),
                    });
                    return Ok(true);
                };
                let accept = WarpIntent::Accept {
                    device_row: device.id,
                    endpoint,
                };
                state.modal = Some(modal);
                request_warp(client, rt, state, pending, accept);
                return Ok(true);
            }
            // `n`/`r` and `Enter` on the Scan row are one action. They work from either half: the
            // visible button lives in the endpoint half, but a user reading the device list should
            // not have to walk the cursor down first to start the work the panel is asking for.
            let wants_scan = matches!(key.code, KeyCode::Char('n' | 'r'))
                || (*section == 1 && *bottom_row == 0 && key.code == KeyCode::Enter);
            if wants_scan {
                let Some(device) = selected_device else {
                    state.modal = Some(ModalState::WarpNotice {
                        title: "Device required".to_owned(),
                        message: "Endpoints are measured for one device, and this panel has none \
                                  selected.\n\nObtain a device with Create device, or use ←/→ on \
                                  the Device row to select a stored one; then scan again."
                            .to_owned(),
                        previous: Box::new(modal),
                    });
                    return Ok(true);
                };
                if device.kind == neko_domain::WarpTunnelKind::Masque {
                    state.modal = Some(ModalState::WarpNotice {
                        title: "MASQUE endpoint scanning".to_owned(),
                        message:
                            "This build scans WireGuard endpoints.\n\nA MASQUE device has two \
                                  fixed Cloudflare addresses rather than the measured pool, and \
                                  choosing one is a later step; the device can still be selected \
                                  and an existing endpoint accepted."
                                .to_owned(),
                        previous: Box::new(modal),
                    });
                    return Ok(true);
                }
                let clear = key.code == KeyCode::Char('r');
                if clear {
                    endpoints.clear();
                    *endpoint_index = 0;
                    *seed = seed.wrapping_add(0x9E37_79B9_7F4A_7C15);
                    *round = 0;
                }
                // The row that started the work is the row the cursor stays on while the bottom half
                // is grey, so `Esc` and the footer describe the thing that is actually running. A
                // selection mode cannot survive a list that is about to be replaced.
                *section = 1;
                *bottom_row = 0;
                *picking = false;
                let scan = WarpIntent::Scan {
                    device_row: device.id,
                    batch: 20,
                    seed: *seed,
                    round: *round,
                    clear,
                };
                state.modal = Some(modal);
                request_warp(client, rt, state, pending, scan);
                return Ok(true);
            }
            if *section == 0 {
                // `Ctrl+Enter` is the create from anywhere on the form; `Enter` on the action row is
                // the same call. A selected device has nothing to create, so both do nothing.
                if is_new && (submit || (key.code == KeyCode::Enter && *field == 3)) {
                    let transport_value = *transport;
                    let via = state.warp_via_selected(*via);
                    state.modal = Some(modal);
                    let create = WarpIntent::CreateDevice {
                        transport: transport_value,
                        via,
                    };
                    request_warp(client, rt, state, pending, create);
                    return Ok(true);
                }
                match key.code {
                    // One ring over both halves: the device rows, then `Scan`, the measured rows,
                    // `Create`, and back to the first device row. There is no `Tab` split to
                    // remember, and the two edges are the only places the cursor changes halves.
                    KeyCode::Up => {
                        if *field == 0 {
                            *section = 1;
                            *bottom_row = bottom_rows - 1;
                        } else {
                            *field = warp_add_next_field(*field, -1, is_new);
                        }
                        *error = None;
                    }
                    KeyCode::Down => {
                        if *field == 3 {
                            *section = 1;
                            *bottom_row = 0;
                        } else {
                            *field = warp_add_next_field(*field, 1, is_new);
                        }
                        *error = None;
                    }
                    // Device row: `←`/`→` and `[`/`]` walk the stored devices and then `New` (the
                    // last slot). The bracket keys are the ones the group bar uses, so the
                    // horizontal selector answers to the same gesture everywhere.
                    KeyCode::Left | KeyCode::Right | KeyCode::Char('[' | ']') if *field == 0 => {
                        let len = devices.len();
                        if len > 0 {
                            *device_index =
                                if matches!(key.code, KeyCode::Left | KeyCode::Char('[')) {
                                    (*device_index + len) % (len + 1)
                                } else {
                                    (*device_index + 1) % (len + 1)
                                };
                            // A stored device has no editable transport or via, so the cursor goes
                            // back to the row that is always a choice. Leaving it on a read-only
                            // row would draw no highlight at all.
                            *field = 0;
                        }
                        *error = None;
                    }
                    // `d` removes the selected device. Its nodes are snapshots and stay.
                    KeyCode::Char('d') if !is_new => {
                        if let Some(device) = &selected_device {
                            let id = device.id.clone();
                            state.modal = Some(modal);
                            request_warp(
                                client,
                                rt,
                                state,
                                pending,
                                WarpIntent::DeleteDevice { id },
                            );
                            return Ok(true);
                        }
                    }
                    // A generated device's two settings. A stored device shows its own transport and
                    // `—` for via, and neither can be changed: the credential is what it is.
                    KeyCode::Enter | KeyCode::Left | KeyCode::Right | KeyCode::Char(' ')
                        if is_new && *field == 1 =>
                    {
                        *transport = flip_transport(*transport);
                        *error = None;
                    }
                    KeyCode::Left if is_new && *field == 2 => {
                        let ports = state.warp_via_ports();
                        cycle_warp_via(via, &ports, -1);
                        *error = None;
                    }
                    KeyCode::Enter | KeyCode::Right | KeyCode::Char(' ')
                        if is_new && *field == 2 =>
                    {
                        let ports = state.warp_via_ports();
                        cycle_warp_via(via, &ports, 1);
                        *error = None;
                    }
                    _ => {}
                }
                state.modal = Some(modal);
                return Ok(true);
            }
            // The endpoint half: `Scan`, `Select node`, `Create`. Outside the selection mode the
            // measured rows are not on the ring at all, so an arrow can never star a row by
            // accident; `Enter` inside the list is the only thing that chooses.
            match key.code {
                KeyCode::Up => {
                    if *bottom_row == 0 {
                        *section = 0;
                        *field = 3;
                    } else {
                        *bottom_row = warp_bottom_next_row(*bottom_row, -1, bottom_rows);
                    }
                }
                KeyCode::Down => {
                    if *bottom_row == accept_row {
                        *section = 0;
                        *field = 0;
                    } else {
                        *bottom_row = warp_bottom_next_row(*bottom_row, 1, bottom_rows);
                    }
                }
                _ => {}
            }
            state.modal = Some(modal);
        }
        ModalState::EditGroup {
            group_id,
            revision,
            name,
            subscription,
            url,
            field,
            manager_index,
            error,
        } => {
            if submit {
                let kind = if *subscription {
                    GroupKind::Subscription
                } else {
                    GroupKind::Manual
                };
                let subscription_url = (*subscription)
                    .then(|| url.trim().to_owned())
                    .filter(|value| !value.is_empty());
                match rt.block_on(client.update_group(
                    *group_id,
                    name.trim().to_owned(),
                    kind,
                    subscription_url,
                    *revision,
                )) {
                    Ok(updated) => {
                        let refresh_error = refresh_group_lists(client, rt, state)
                            .err()
                            .map(|err| public_error_text(&err));
                        let updated_index = state
                            .groups
                            .iter()
                            .position(|candidate| candidate.id == updated.id)
                            .or(*manager_index)
                            .unwrap_or(0)
                            .min(state.groups.len().saturating_sub(1));
                        state.set_flash(format!("group updated: {}", updated.name));
                        if manager_index.is_some() {
                            state.modal = Some(ModalState::GroupManager {
                                index: group_manager_position(state, updated_index),
                                scroll: 0,
                                error: refresh_error,
                            });
                        } else if let Some(message) = refresh_error {
                            state.set_error_flash(message);
                        }
                        return Ok(true);
                    }
                    Err(err) => {
                        *error = Some(public_error_text(&err));
                    }
                }
            } else {
                match key.code {
                    KeyCode::Tab | KeyCode::Enter => {
                        *field = (*field + 1) % 3;
                        *error = None;
                    }
                    KeyCode::BackTab => {
                        *field = (*field + 2) % 3;
                        *error = None;
                    }
                    KeyCode::Left | KeyCode::Right | KeyCode::Char(' ') if *field == 1 => {
                        *subscription = !*subscription;
                        *error = None;
                    }
                    _ => match *field {
                        0 => {
                            edit_text(name, key, false);
                            *error = None;
                        }
                        2 if *subscription => {
                            edit_text(url, key, false);
                            *error = None;
                        }
                        _ => {}
                    },
                }
            }
            state.modal = Some(modal);
        }
        ModalState::ConfigImportConfirm { json, .. } if submit || key.code == KeyCode::Enter => {
            let result = match rt.block_on(client.import_json_v1(json.clone())) {
                Ok(result) => result,
                Err(error) => {
                    state.modal = Some(ModalState::Error {
                        message: error.message,
                    });
                    return Ok(true);
                }
            };
            let bootstrap = rt.block_on(client.bootstrap())?;
            let service = state.service.clone();
            let mut fresh = UiState::from_bootstrap(bootstrap);
            fresh.service = service;
            *state = fresh;
            // The same rebuild as the resync's, and for the same reason: a config import replaces the
            // groups, the servers, the profiles and the rules, and says nothing at all about the raw
            // tier — so the tier has to be read back or the interface starts claiming it is off.
            seed_after_bootstrap(client, rt, state);
            let restart = if result.restart_required {
                " · restart backend to apply restored settings"
            } else {
                ""
            };
            state.set_flash(format!(
                "config restored · {} groups · {} servers · {} profiles · {} rules{}",
                result.groups, result.servers, result.profiles, result.rules, restart
            ));
            return Ok(true);
        }
        ModalState::ImportPreview { token, valid, .. } if key.code == KeyCode::Enter => {
            // A preview with nothing valid is a report, not a pending action: applying it would
            // consume the token and flash "imported 0", which reads like a failure of the import
            // rather than an answer about the file.
            if *valid == 0 {
                state.set_notice(
                    "nothing to import · the preview has no valid entry; the reasons are in the window"
                        .into(),
                );
                return Ok(true);
            }
            // The second guard (`ADR-0110` decision 4): the commit is reachable without the key, and
            // it is the only place that turns text into servers.
            if let Some(warning) = paste_refusal(state) {
                state.set_notice(warning);
                return Ok(true);
            }
            let Some(group) = state.status.current_group_id else {
                state.modal = Some(ModalState::Error {
                    message: "create/select a destination group before applying import".into(),
                });
                return Ok(true);
            };
            let result =
                rt.block_on(client.apply_import(group, state.catalog.revision, token.clone()))?;
            state.set_groups(rt.block_on(client.groups())?);
            let runtime_active = state.runtime.desired.is_some()
                || state.runtime.applied.status != RuntimeStatus::Stopped
                || state.runtime.observed.slots.iter().any(|slot| slot.ready);
            if result.group_id != group && !runtime_active {
                if let Some(index) = state
                    .groups
                    .iter()
                    .position(|item| item.id == result.group_id)
                {
                    switch_group_index(client, rt, state, index)?;
                } else {
                    reload_current(client, rt, state)?;
                }
            } else {
                reload_current(client, rt, state)?;
            }
            state.set_flash(format!(
                "imported {} · duplicates {} · invalid {}{}",
                result.imported,
                result.duplicates,
                result.invalid,
                if result.group_created {
                    " · subscription group created"
                } else {
                    ""
                }
            ));
        }
        ModalState::EditServer { server_id, input } => {
            if submit {
                let Some(group_id) = state.status.current_group_id else {
                    state.modal = Some(ModalState::Error {
                        message: "no current group".into(),
                    });
                    return Ok(true);
                };
                let text = input.trim().to_owned();
                if text.is_empty() {
                    state.modal = Some(ModalState::Error {
                        message: "paste or type exactly one supported URI/config before saving"
                            .into(),
                    });
                    return Ok(true);
                }
                let details = rt.block_on(client.update_server_from_text(
                    group_id,
                    *server_id,
                    state.catalog.revision,
                    text,
                ))?;
                reload_current(client, rt, state)?;
                state.cursor_id = Some(details.summary.id);
                state.set_flash(format!("server saved: {}", details.summary.name));
                return Ok(true);
            }
            if mapped == Some(Action::Paste) {
                match neko_platform::clipboard::read_text() {
                    Ok(text) => {
                        input.clear();
                        input.push_str(&text);
                    }
                    Err(err) => {
                        state.modal = Some(ModalState::Error {
                            message: err.message,
                        });
                        return Ok(true);
                    }
                }
            } else {
                edit_text(input, key, true);
            }
            state.modal = Some(modal);
        }
        ModalState::ConfirmDelete if key.code == KeyCode::Enter => {
            let (Some(group), Some(server)) = (state.status.current_group_id, state.cursor_id)
            else {
                return Ok(true);
            };
            // `§8.3`: deleting the **Primary** while the chain intent is on goes through M-8 first.
            // The reason is the one M-8 states — the AUX servers that run through the row go down with
            // it — and the modal remembers the delete as its **intent** (`§5.4`), so the confirm
            // performs both acts rather than leaving the user to press `D` again on a row that is no
            // longer there. The group is not carried in the modal: the delete that was interrupted
            // read it from the same place this arm would, and a row cannot change group while the
            // modal is open.
            if state.runtime.chain.intent
                && state
                    .primary_connection()
                    .is_some_and(|connection| connection.server_id == server)
            {
                state.modal = Some(ModalState::ChainIntercept(
                    ChainIntercept::DisconnectPrimary {
                        id: server,
                        name: server_name_or(state, server, "the primary"),
                        and_delete: true,
                    },
                ));
                return Ok(true);
            }
            rt.block_on(client.delete_server(group, server, state.catalog.revision))?;
            reload_current(client, rt, state)?;
            state.set_flash("server deleted".into());
        }
        // The snapshot layer's four modals (snapshot handbook §13.5). Each carries the text it
        // prints; the two that decide an action send the call and close, and the two that only
        // inform close on Enter.
        ModalState::LayerNoSnapshot | ModalState::LayerRefused { .. } => {
            if submit {
                return Ok(true);
            }
            state.modal = Some(modal);
        }
        ModalState::LayerSaveConfirm { .. } => {
            if submit {
                request_layer(
                    client,
                    rt,
                    state,
                    pending,
                    LayerIntent::Capture { replace: true },
                );
                return Ok(true);
            }
            state.modal = Some(modal);
        }
        ModalState::LayerRestoreConfirm {
            expected_generation,
            ..
        } => {
            if submit {
                request_layer(
                    client,
                    rt,
                    state,
                    pending,
                    LayerIntent::RestoreStart {
                        expected_generation: *expected_generation,
                    },
                );
                return Ok(true);
            }
            state.modal = Some(modal);
        }
        ModalState::TunAuxConfirm { server_id, .. } => {
            if submit {
                request_plane(
                    client,
                    rt,
                    state,
                    pending,
                    PlaneIntent::TunAux {
                        server_id: *server_id,
                    },
                );
                return Ok(true);
            }
            state.modal = Some(modal);
        }
        ModalState::SystemProxyAuxConfirm { server_id, .. } => {
            if submit {
                // One synchronous call: the service resolves the channel, refuses a row without one,
                // applies the OS setting, journals it and announces the change. It is the same call
                // the remote arm makes, so the TUI cannot disagree with the daemon about it.
                state.status.system_proxy = rt.block_on(client.set_system_proxy_aux(*server_id))?;
                state.set_flash(
                    if state.status.system_proxy.status == SystemProxyStatus::Enabled {
                        "system proxy enabled on the AUX channel".into()
                    } else {
                        "system proxy restored".into()
                    },
                );
                return Ok(true);
            }
            state.modal = Some(modal);
        }
        // The two refusals have nothing to confirm, so `Enter` dismisses them exactly as Esc does —
        // the same rule `ZapretAuxOnly` follows. Leaving them on `Esc` alone would trap the user in
        // the one interaction where the obvious key does nothing.
        ModalState::SystemProxyAuxNeedsAux { .. }
        | ModalState::TunAuxNeedsAux { .. }
        | ModalState::TunAuxZapret { .. }
            if submit || key.code == KeyCode::Enter =>
        {
            return Ok(true);
        }
        ModalState::BackendTransition {
            target,
            uninstall_service,
        } if submit || key.code == KeyCode::Enter => {
            let active_operations = state
                .status
                .operations
                .iter()
                .filter(|operation| {
                    matches!(
                        operation.state,
                        OperationState::Pending | OperationState::Running
                    )
                })
                .map(|operation| operation.id)
                .collect::<Vec<_>>();
            for operation_id in active_operations {
                match rt.block_on(client.cancel_operation(operation_id)) {
                    Ok(snapshot) => upsert_operation(state, snapshot),
                    Err(error) if error.code == ErrorCode::NotFound => {}
                    Err(error) => return Err(error),
                }
            }
            // Switching ownership is intentionally a disconnect/reconnect boundary. Stopping the
            // current AppService runtime before the outer process handoff keeps owner-lock and
            // system-proxy semantics transactional without teaching the TUI platform details.
            //
            // The **handoff** stop rather than the user's: the process that starts next is the one
            // that brings the session back, so the observation of what was live has to survive this
            // stop (`ADR-0166`). A plain `stop_runtime` here would clear it, and `b` would end with
            // the user's tunnel silently gone — which is also why the daemon's own shutdown uses the
            // same call.
            let runtime = rt.block_on(client.stop_runtime_for_handoff())?;
            state.replace_runtime(runtime);
            state.backend_transition = Some(BackendTransitionRequest {
                target: *target,
                uninstall_service: *uninstall_service,
            });
            state.exit_requested = true;
            return Ok(true);
        }
        ModalState::ResetRuntimeConfirm { .. } if submit || key.code == KeyCode::Enter => {
            // The confirmation is the only way this happens. `stop_runtime` restores the system proxy
            // if we enabled it and stops every plane, including the zapret raw tier; cancelling (Esc,
            // handled above) leaves everything exactly as it was, which is what makes the modal a
            // real choice rather than a notification.
            let runtime = rt.block_on(client.stop_runtime())?;
            state.replace_runtime(runtime);
            state.set_flash("runtime reset · every plane stopped".into());
            return Ok(true);
        }
        ModalState::DnsEnableConfirm if submit || key.code == KeyCode::Enter => {
            // Confirmed. This is deliberately the same call the key made directly before the gate
            // existed: the modal adds an acknowledgement, not a second transaction path. Cancelling
            // (Esc, handled above) leaves the machine exactly as it was — nothing was touched when
            // the modal was raised.
            request_plane(client, rt, state, pending, PlaneIntent::DnsEnable);
            return Ok(true);
        }
        ModalState::Chain(prompt) if submit || key.code == KeyCode::Enter => {
            // The transaction the confirmation gates (handbook §5.4, `§8.1` ChainOn/ChainOff). The
            // generation quoted is the one the snapshot held when the modal was raised — read here
            // from the same snapshot the body was composed from — so a plan that moved while the
            // modal was open is refused with `StaleRevision` rather than applied to a different plan
            // than the one the user read. A plane switch already in flight is refused the same way
            // every other runtime move is: the apply would land against a snapshot the in-flight move
            // is about to replace.
            if refuse_while_switching(state, pending) {
                state.modal = Some(ModalState::Chain(prompt.clone()));
                return Ok(true);
            }
            let generation = crate::chain_view::plan_generation(&state.runtime);
            let enable = prompt.enable;
            // Hand the transaction to the runtime and return to the keys. `set_chain` may wait on
            // the move gate for as long as a WARP sweep holds it; awaiting that here was the
            // reported minute-long freeze, including `q` and `Ctrl+C`. The flash is written when the
            // task lands (`apply_pending_chain`), not here, so it describes the result.
            let client = client.clone();
            let handle = rt.spawn(async move { client.set_chain(enable, Some(generation)).await });
            pending.chain = Some(PendingChain { handle, enable });
            state.set_notice(if enable {
                "enabling chain mode…".to_owned()
            } else {
                "disabling chain mode…".to_owned()
            });
            return Ok(true);
        }
        ModalState::ChainIntercept(intercept) if submit || key.code == KeyCode::Enter => {
            // The action is re-derived from the intercept's own data (`§5.4`: the modal remembers the
            // **intent**, not the command), so a modal left open while the plan moved releases the
            // user's choice rather than a snapshot of the world that has since changed.
            let intercept = intercept.clone();
            match intercept {
                // The three refusals have nothing to release: the daemon already refused, and `Enter`
                // closing them is what stops the modal trapping the user in the one interaction where
                // the obvious key does nothing. Same rule as `ZapretAuxOnly`.
                ChainIntercept::AuxNeedsPrimary
                | ChainIntercept::Unsupported { .. }
                | ChainIntercept::AuxIsPrimary { .. } => {}
                ChainIntercept::SwitchPrimary { id, .. } => {
                    request_connect(client, rt, state, pending, ConnectIntent::Primary(id));
                }
                ChainIntercept::DisconnectPrimary {
                    id,
                    and_delete: false,
                    ..
                } => {
                    request_connect(
                        client,
                        rt,
                        state,
                        pending,
                        ConnectIntent::DisconnectPrimary(id),
                    );
                }
                ChainIntercept::DisconnectPrimary {
                    id,
                    and_delete: true,
                    ..
                } => {
                    // `§8.3`: the delete the user set out to do happens **after** the disconnect, and
                    // it blocks here rather than deferring for the reason `ConfirmDelete` does — the
                    // two calls are one transaction from the user's point of view, and the second must
                    // not race the first. A failed disconnect aborts the delete: the row is still the
                    // Primary, and deleting it would leave the plan naming a server that is gone.
                    let runtime = rt.block_on(client.disconnect_primary())?;
                    state.replace_runtime(runtime);
                    if let Some(group) = state.status.current_group_id {
                        rt.block_on(client.delete_server(group, id, state.catalog.revision))?;
                    }
                    state.set_flash("the primary was disconnected and deleted".into());
                    return Ok(true);
                }
                ChainIntercept::ZapretBypasses => {
                    request_plane(client, rt, state, pending, PlaneIntent::ZapretArm);
                }
                ChainIntercept::QuicInChain { id, port } => {
                    // M-10 is asked **once per session per node** (`§7.5`). Remembering it here rather
                    // than where the modal was raised is what makes that true: a modal the user
                    // cancelled has still been read, and re-asking on the next press would be the
                    // warning that never goes away.
                    state.chain_quic_warned.insert(id);
                    request_connect(client, rt, state, pending, ConnectIntent::Aux { id, port });
                }
                // `ADR-0243`: the channel keeps its port and its children, and the new node takes
                // both. The gesture is the ordinary pinned AUX connect, because the chains enter by
                // port and the next apply rebuilds each of them against this row.
                ChainIntercept::AuxRebuilds { id, port, .. } => {
                    request_connect(
                        client,
                        rt,
                        state,
                        pending,
                        ConnectIntent::Aux {
                            id,
                            port: Some(port),
                        },
                    );
                }
            }
            return Ok(true);
        }
        // The mega mode's two prompts (`ADR-0243`). The confirmation re-issues the gesture from the
        // three facts it was raised with; the warning has nothing to release and `Enter` closes it,
        // exactly as the refusal intercepts do.
        ModalState::MegaConfirm {
            server_id,
            parent_port,
            target_port,
            ..
        } if submit || key.code == KeyCode::Enter => {
            perform_mega(
                client,
                rt,
                state,
                pending,
                *server_id,
                *parent_port,
                *target_port,
            );
            return Ok(true);
        }
        ModalState::MegaWarning { .. } if submit || key.code == KeyCode::Enter => {
            return Ok(true);
        }
        ModalState::QuitRuntime if submit || key.code == KeyCode::Enter => {
            let runtime = rt.block_on(client.stop_runtime())?;
            state.replace_runtime(runtime);
            state.exit_requested = true;
            state.set_flash("runtime stopped safely".into());
            return Ok(true);
        }
        // A refusal is dismissed by the key that raised it as well as by Esc. Nothing is confirmed
        // here — there is nothing to confirm — so `Enter` closing it is what stops the modal from
        // trapping the user in the one interaction where the obvious key does nothing.
        ModalState::ZapretAuxOnly { .. } if submit || key.code == KeyCode::Enter => {
            return Ok(true);
        }
        // A warning is dismissed by Enter as well as Esc: there is nothing to confirm, and the user
        // has read it. Same rule as the AUX-only refusal above.
        ModalState::ZapretEngineUnavailable { .. } if submit || key.code == KeyCode::Enter => {
            return Ok(true);
        }
        // A refusal has nothing to confirm, so `Enter` dismisses it exactly as Esc does — the same
        // rule the other two refusals above follow. It returns to the group manager rather than
        // closing outright: the user was doing something in that list and the row they were on is
        // where they belong.
        ModalState::GroupDeleteRefused { manager_index, .. }
            if submit || key.code == KeyCode::Enter =>
        {
            state.modal = Some(ModalState::GroupManager {
                index: clamp_group_position(state, *manager_index),
                scroll: 0,
                error: None,
            });
            return Ok(true);
        }
        ModalState::GroupDeleteConfirm {
            group_id,
            revision,
            name,
            manager_index,
            error,
        } => {
            if submit {
                match rt.block_on(client.delete_group(*group_id, *revision)) {
                    Ok(()) => {
                        let refresh_error = refresh_group_context(client, rt, state)
                            .err()
                            .map(|err| public_error_text(&err));
                        let next_index = clamp_group_position(state, *manager_index);
                        state.set_flash(format!("group deleted: {name}"));
                        state.modal = Some(ModalState::GroupManager {
                            index: next_index,
                            scroll: 0,
                            error: refresh_error,
                        });
                        return Ok(true);
                    }
                    Err(err) => {
                        *error = Some(public_error_text(&err));
                    }
                }
            }
            state.modal = Some(modal);
        }
        ModalState::GroupManager {
            index,
            error,
            scroll: _,
        } => {
            // The row order is `group_manager_rows`'s — the virtual `Zapret` entry first while the
            // raw tier is enabled, then the stored groups in `state.group_order()`'s order — so
            // `index` is a POSITION in that order, exactly what it is for `[`/`]`
            // (`group_ref_position`). Everything below that acts on a stored group maps the position
            // through the walk order first; position 0 below the offset has no stored group to act
            // on, and says so rather than acting on the wrong one.
            //
            // The mapping is [`manager_group_ref`] and nothing else. `groups[index - offset]` is the
            // row the *database* holds at that slot, which is the row the modal draws only while the
            // list is unsorted and nothing is hidden: a sort permutes the two, and `w` makes the
            // walk one shorter than `groups`. Under either, `D` and `e` used to act on a group the
            // cursor was not on.
            let offset = usize::from(state.zapret_entry_present());
            // The walk's length, not `groups.len() + offset`: hiding the `WARP` group removes a row
            // from the list without removing it from `groups`, and a cursor allowed to wrap into the
            // gap would sit on a row no group is drawn for.
            let positions = state.group_count();
            let reorder_delta = match key.code {
                KeyCode::Up if key.modifiers.contains(KeyModifiers::SHIFT) => Some(-1),
                KeyCode::Down if key.modifiers.contains(KeyModifiers::SHIFT) => Some(1),
                KeyCode::Char('K') => Some(-1),
                KeyCode::Char('J') => Some(1),
                _ => None,
            };
            if let Some(delta) = reorder_delta {
                if *index < offset {
                    // The virtual entry is a view over strategies, not a stored row: reordering it
                    // would mean rewriting `groups` around something that is not in the list.
                    *error = Some("the Zapret entry is virtual and cannot be reordered".into());
                } else if state.group_sort.is_sorted() {
                    // A manual move writes the *database* order, and a non-`added` view is not showing
                    // it: the row would land somewhere the user did not ask for, or appear not to move
                    // at all because the sort puts it straight back. Refused with the key that clears
                    // the sort, because "nothing happened" is the one answer that teaches nothing.
                    *error = Some(format!(
                        "the list is sorted by {} · press s until the title says 'added' to move \
                         groups by hand",
                        state.group_sort.label()
                    ));
                } else if let Some(crate::state::GroupRef::Real(mut stored)) =
                    manager_group_ref(state, *index)
                {
                    // The helper writes back the index it moved *within `groups`*, so it is handed a
                    // stored row and the cursor is re-derived from the walk order on the way back —
                    // the modal's cursor is a position, the helper's is a stored row.
                    match move_group_transactional(client, rt, state, &mut stored, delta) {
                        Ok(true) => {
                            *index = state
                                .group_ref_position(crate::state::GroupRef::Real(stored))
                                .unwrap_or(*index);
                            *error = None;
                            state.set_flash(if delta < 0 {
                                "group moved up".into()
                            } else {
                                "group moved down".into()
                            });
                        }
                        Ok(false) => {}
                        Err(err) => *error = Some(public_error_text(&err)),
                    }
                }
                state.modal = Some(modal);
                return Ok(true);
            }

            match key.code {
                // Wrap at both ends instead of clamping: the list has no visible "top"/"bottom"
                // wall once the modal scrolls (see modal::render), so stopping dead at index 0 or
                // len-1 only ever felt right when every group happened to fit on screen already.
                KeyCode::Up | KeyCode::Char('k') => {
                    if positions > 0 {
                        *index = index.checked_sub(1).unwrap_or(positions - 1);
                    }
                    *error = None;
                }
                KeyCode::Down | KeyCode::Char('j') => {
                    if positions > 0 {
                        *index = (*index + 1) % positions;
                    }
                    *error = None;
                }
                // `s` cycles the view order. The Ctrl guard is not decoration: `Ctrl+S` is the modal
                // submit key (`input.rs`), and without it a save inside this modal would silently
                // re-sort the list instead.
                KeyCode::Char('s') if !key.modifiers.contains(KeyModifiers::CONTROL) => {
                    // The cursor follows the **group**, not the position. A sort that left the cursor
                    // on row 4 would leave it pointing at a different group than the one the user had
                    // selected — the row under their eyes is the thing they are pointing at. The
                    // virtual entry is position 0 in every mode, so it has nothing to follow.
                    let followed = manager_group_ref(state, *index);
                    state.group_sort = state.group_sort.cycle();
                    if let Some(row) = followed {
                        *index = state.group_ref_position(row).unwrap_or(*index);
                    }
                    *error = None;
                    state.set_flash(format!("groups sorted by {}", state.group_sort.label()));
                }
                KeyCode::Enter => {
                    // One function for both kinds of position: it enters the virtual view (no API
                    // call — the entry is a view, not a selection) or selects the stored group the
                    // position maps to after the offset.
                    match switch_group_position(client, rt, state, pending, *index) {
                        Ok(()) => *error = None,
                        Err(err) => *error = Some(public_error_text(&err)),
                    }
                }
                KeyCode::Char('N') => {
                    if *index < offset {
                        *error =
                            Some("the Zapret entry is virtual; N creates a stored group".into());
                    } else {
                        state.modal = Some(ModalState::NewGroup {
                            name: String::new(),
                            subscription: false,
                            url: String::new(),
                            field: 0,
                            manager_index: Some(*index),
                            error: None,
                        });
                        return Ok(true);
                    }
                }
                KeyCode::Char('e' | 'v' | 'E') => {
                    if *index < offset {
                        *error = Some("the Zapret entry is virtual; it has nothing to edit".into());
                    } else if let Some(group) = manager_group(state, *index) {
                        let url = state
                            .subscriptions
                            .iter()
                            .find(|subscription| subscription.group_id == group.id)
                            .map(|subscription| subscription.url.clone())
                            .unwrap_or_default();
                        state.modal = Some(ModalState::EditGroup {
                            group_id: group.id,
                            revision: group.revision,
                            name: group.name,
                            subscription: group.kind == GroupKind::Subscription,
                            url,
                            field: 0,
                            manager_index: Some(*index),
                            error: None,
                        });
                        return Ok(true);
                    }
                }
                KeyCode::Char('D') | KeyCode::Delete => {
                    // The two rows that must not be deleted answer with a modal that names the key
                    // which does what the user wanted (`w` for the WARP group, `z` for the raw
                    // tier), rather than with a one-line error in a list they are scrolling past.
                    if let Some((title, body)) = group_delete_refusal(state, *index) {
                        state.modal = Some(ModalState::GroupDeleteRefused {
                            title,
                            body,
                            manager_index: *index,
                        });
                        return Ok(true);
                    }
                    match manager_group(state, *index) {
                        Some(group) => {
                            state.modal = Some(ModalState::GroupDeleteConfirm {
                                group_id: group.id,
                                revision: group.revision,
                                name: group.name,
                                manager_index: *index,
                                error: None,
                            });
                            return Ok(true);
                        }
                        None => *error = Some("this row holds no group to delete".into()),
                    }
                }
                KeyCode::Char('r') => {
                    if let Err(err) = refresh_group_lists(client, rt, state) {
                        *error = Some(public_error_text(&err));
                    } else {
                        // Re-derived rather than clamped against the pre-refresh count: the reload can
                        // change `groups`, and the virtual entry's presence is its own predicate.
                        *index = clamp_group_position(state, *index);
                        *error = None;
                    }
                }
                _ => {}
            }
            state.modal = Some(modal);
        }
        ModalState::ProfileManager {
            index,
            scroll,
            error,
        } => {
            // The window answers a Russian layout for its command keys, like `m` and `G`
            // (`D-18`/`R-10`); the same normalisation, for the same reason.
            let code = crate::input::normalized_code(key.code);
            // Position `0` is the virtual **Off** entry: a fixed first row, not a stored router, and
            // not deletable (`ADR-0247`). The stored routers follow in creation order — the order the
            // store returns, which is also the order the cursor was opened on — so selecting one
            // never reshuffles the list.
            let len = state.profiles.len() + 1;
            match code {
                // Wrap at both ends, the way the `G` window does: a list whose rows scroll past the
                // edge has no visible wall, so stopping dead at the first or last row reads as a
                // broken key rather than as a boundary (`ADR-0247`). A move also clears the refusal,
                // because the sentence described the row the cursor is no longer on.
                KeyCode::Up | KeyCode::Char('k') => {
                    *index = index.checked_sub(1).unwrap_or(len - 1);
                    *error = None;
                }
                KeyCode::Down | KeyCode::Char('j') => {
                    *index = (*index + 1) % len;
                    *error = None;
                }
                KeyCode::PageUp => *index = index.saturating_sub(5),
                KeyCode::PageDown => {
                    *index = (*index + 5).min(len - 1);
                }
                KeyCode::Home => *index = 0,
                KeyCode::End => *index = len - 1,
                KeyCode::Enter => {
                    if *index == 0 {
                        // The `Off` row parks the active router: the row keeps its identity, its
                        // stored ports and its remembered node, and stops applying its rules
                        // (`ADR-0247`). It is the same gesture as selecting a router, in reverse.
                        match rt.block_on(client.set_routing_off()) {
                            Ok(active) => {
                                state.status.routing_off = true;
                                state.status.active_profile_id = Some(active.id);
                                if let Err(err) = refresh_profile_cache(client, rt, state) {
                                    *error = Some(public_error_text(&err));
                                } else {
                                    *error = None;
                                }
                                state.set_flash(format!(
                                    "shuffling off · {} keeps its rules, none is applied",
                                    active.name
                                ));
                            }
                            Err(err) => *error = Some(public_error_text(&err)),
                        }
                    } else if let Some(profile) = state.router_at(*index).cloned() {
                        match rt.block_on(client.set_active_profile(profile.id)) {
                            Ok(active) => {
                                state.status.routing_off = false;
                                if let Err(err) = refresh_profile_cache(client, rt, state) {
                                    *error = Some(public_error_text(&err));
                                } else {
                                    *error = None;
                                }
                                state.status.active_profile_id = Some(active.id);
                                state.selected_id = active.selected_server_id;
                                state.set_flash(format!("shuffle: {}", active.name));
                            }
                            // `ADR-0247`: the refusal belongs beside the list. The old handler
                            // returned it out of the event loop, which is why Enter on a router
                            // could end the process.
                            Err(err) => *error = Some(public_error_text(&err)),
                        }
                    }
                }
                KeyCode::Char('N') => {
                    open_router_settings(state, None, 0, 0, None);
                    return Ok(true);
                }
                KeyCode::Char('e' | 'v') => {
                    if *index == 0 {
                        *error = Some("Off is a state, not a router: N creates one".into());
                    } else if let Some(profile) = state.router_at(*index) {
                        open_router_settings(state, Some(profile.id), 0, 0, None);
                        return Ok(true);
                    }
                }
                KeyCode::Char('D') | KeyCode::Delete => {
                    if *index == 0 {
                        *error = Some("Off is the fixed base state and cannot be deleted".into());
                    } else if let Some(profile) = state.router_at(*index).cloned() {
                        match rt.block_on(client.delete_profile(profile.id)) {
                            Ok(()) => {
                                if let Err(err) = refresh_profile_cache(client, rt, state) {
                                    *error = Some(public_error_text(&err));
                                } else {
                                    *error = None;
                                }
                                // The list lost a row, so the cursor may be one past the end: the
                                // `Off` entry is always there, which is why the clamp is against the
                                // profile count, not against zero.
                                *index = (*index).min(state.profiles.len());
                                state.set_flash(format!("shuffle deleted: {}", profile.name));
                            }
                            Err(err) => *error = Some(public_error_text(&err)),
                        }
                    }
                }
                _ => {}
            }
            // The cursor is clamped again after a mutation above, because a deleted row can leave it
            // one past the end for the frame this handler would otherwise draw.
            *index = (*index).min(len - 1);
            let _ = scroll;
            state.modal = Some(modal);
        }
        ModalState::ProfileEdit {
            profile_id,
            name,
            candidates,
            served,
            ports_index,
            rules,
            rules_index,
            section,
            field,
            scroll,
            error,
        } => {
            // `Enter` on the Save row is the same gesture as `Ctrl+Enter`/`F2`, and it works from
            // every section: the action row is where a user who has never read a footer lands
            // (`ADR-0247`).
            let save = (key.code == KeyCode::Enter
                && (key.modifiers.contains(KeyModifiers::CONTROL)
                    || (*section == 0 && *field == 3)))
                || key.code == KeyCode::F(2);
            if save {
                let profile_name = name.trim().to_owned();
                if profile_name.is_empty() {
                    *error = Some("a router needs a name".to_owned());
                    state.modal = Some(modal);
                    return Ok(true);
                }
                let saved = match *profile_id {
                    Some(id) => {
                        rt.block_on(client.update_profile(id, profile_name, served.clone()))
                    }
                    None => rt.block_on(client.create_profile(profile_name, served.clone())),
                };
                let saved = match saved {
                    Ok(saved) => saved,
                    Err(err) => {
                        *error = Some(public_error_text(&err));
                        state.modal = Some(modal);
                        return Ok(true);
                    }
                };
                // The rules are written after the profile, against the new inbound set. A target
                // that is also one of those ports is not refused: it moves every *other* inbound
                // and keeps its own listener's channel (`ADR-0247`).
                match rt.block_on(client.replace_split_rules(saved.id, rules.clone())) {
                    Ok(updated) => {
                        state.profile_rules.insert(saved.id, updated);
                    }
                    Err(err) => {
                        *error = Some(public_error_text(&err));
                        state.modal = Some(modal);
                        return Ok(true);
                    }
                }
                if let Err(err) = refresh_profile_cache(client, rt, state) {
                    *error = Some(public_error_text(&err));
                    state.modal = Some(modal);
                    return Ok(true);
                }
                // One past the virtual `Off` entry, which is always row 0 (`ADR-0247`).
                let index = state.router_position(saved.id);
                state.set_flash(format!("shuffle saved: {}", saved.name));
                state.modal = Some(ModalState::ProfileManager {
                    index,
                    scroll: 0,
                    error: None,
                });
                return Ok(true);
            }
            let code = crate::input::normalized_code(key.code);
            // `Tab` is the shortcut between the screen's three sections. `Enter` on the
            // `Inbound ports`/`Shuffle rules` row is the way the screen *teaches* (`ADR-0247`).
            if code == KeyCode::Tab {
                *section = match *section {
                    0 => 1,
                    1 => 2,
                    _ => 0,
                };
                state.modal = Some(modal);
                return Ok(true);
            }
            match *section {
                // The form: a name, two doors and Save. There is no mode and no default target.
                0 => match code {
                    KeyCode::Up | KeyCode::Char('k') => *field = field.saturating_sub(1),
                    KeyCode::Down | KeyCode::Char('j') => *field = (*field + 1).min(3),
                    KeyCode::Enter | KeyCode::Char(' ') if *field == 1 => {
                        *section = 1;
                        *ports_index = (*ports_index).min(candidates.len().saturating_sub(1));
                    }
                    KeyCode::Enter | KeyCode::Char(' ') if *field == 2 => {
                        *section = 2;
                        *rules_index = (*rules_index).min(rules.len().saturating_sub(1));
                    }
                    _ if *field == 0 => edit_text(name, key, false),
                    _ => {}
                },
                // The inbound list. `↑`/`↓` walk it, `Space`/`Enter` toggle the row under the cursor;
                // `Esc` is handled one level up and returns to the `Inbound ports` row.
                1 => match code {
                    KeyCode::Up | KeyCode::Char('k') => {
                        *ports_index = ports_index.saturating_sub(1);
                    }
                    KeyCode::Down | KeyCode::Char('j') => {
                        if !candidates.is_empty() {
                            *ports_index = (*ports_index + 1).min(candidates.len() - 1);
                        }
                    }
                    KeyCode::Char(' ') | KeyCode::Enter => {
                        if let Some(port) = candidates.get(*ports_index).copied() {
                            if let Some(position) = served.iter().position(|served| *served == port)
                            {
                                served.remove(position);
                            } else {
                                served.push(port);
                                served.sort_unstable();
                            }
                        }
                    }
                    _ => {}
                },
                // The shuffle table. Its order is the priority: the first match wins, and there is
                // no fallback row (`ADR-0247`).
                _ => match code {
                    KeyCode::Up | KeyCode::Char('k') => {
                        *rules_index = rules_index.saturating_sub(1);
                    }
                    KeyCode::Down | KeyCode::Char('j') => {
                        if !rules.is_empty() {
                            *rules_index = (*rules_index + 1).min(rules.len() - 1);
                        }
                    }
                    KeyCode::Char(' ') => {
                        if let Some(rule) = rules.get_mut(*rules_index) {
                            rule.enabled = !rule.enabled;
                        }
                        // A refusal rebuilds the screen from the store's copy: a row the write
                        // rejected must not stay drawn as applied (`ADR-0247`).
                        if persist_rule_table(client, rt, state, *profile_id, rules, *rules_index) {
                            return Ok(true);
                        }
                        *error = None;
                    }
                    KeyCode::Char('K') => {
                        if *rules_index > 0 {
                            rules.swap(*rules_index, *rules_index - 1);
                            *rules_index -= 1;
                            renumber_rules(rules);
                            if persist_rule_table(
                                client,
                                rt,
                                state,
                                *profile_id,
                                rules,
                                *rules_index,
                            ) {
                                return Ok(true);
                            }
                            *error = None;
                        }
                    }
                    KeyCode::Char('J') => {
                        if *rules_index + 1 < rules.len() {
                            rules.swap(*rules_index, *rules_index + 1);
                            *rules_index += 1;
                            renumber_rules(rules);
                            if persist_rule_table(
                                client,
                                rt,
                                state,
                                *profile_id,
                                rules,
                                *rules_index,
                            ) {
                                return Ok(true);
                            }
                            *error = None;
                        }
                    }
                    KeyCode::Char('a' | 'n') => {
                        let profile_id = *profile_id;
                        let allowed = target_ports(candidates);
                        if let Some(profile_id) = profile_id {
                            state.modal = Some(ModalState::SplitRuleEdit {
                                profile_id,
                                rule_id: None,
                                value: String::new(),
                                negate: false,
                                target_port: allowed.first().copied().unwrap_or(0),
                                enabled: true,
                                allowed,
                                field: 0,
                            });
                            return Ok(true);
                        }
                        *error = Some("save the router first, then add rules".to_owned());
                    }
                    KeyCode::Enter | KeyCode::Char('e') => {
                        if let Some(rule) = rules.get(*rules_index).cloned()
                            && let Some(profile_id) = *profile_id
                        {
                            let allowed = target_ports(candidates);
                            state.modal = Some(ModalState::SplitRuleEdit {
                                profile_id,
                                rule_id: Some(rule.id),
                                value: rule.value,
                                negate: rule.negate,
                                target_port: rule.target_port,
                                enabled: rule.enabled,
                                allowed,
                                field: 0,
                            });
                            return Ok(true);
                        }
                    }
                    KeyCode::Char('D' | 'd') | KeyCode::Delete => {
                        if *rules_index < rules.len() {
                            rules.remove(*rules_index);
                            *rules_index = rules_index.saturating_sub(1);
                            renumber_rules(rules);
                            if persist_rule_table(
                                client,
                                rt,
                                state,
                                *profile_id,
                                rules,
                                *rules_index,
                            ) {
                                return Ok(true);
                            }
                            *error = None;
                        }
                    }
                    _ => {}
                },
            }
            let _ = scroll;
            *ports_index = (*ports_index).min(candidates.len().saturating_sub(1));
            *rules_index = (*rules_index).min(rules.len().saturating_sub(1));
            state.modal = Some(modal);
        }
        ModalState::SplitRuleEdit {
            profile_id,
            rule_id,
            value,
            negate,
            target_port,
            enabled,
            allowed,
            field,
        } => {
            // `Enter` saves from any field: the dialog has one single-line text field, so Enter has
            // nothing else to mean (`ADR-0247`). `Ctrl+Enter`/`F2` stay because they are the
            // form-wide submit the other windows use.
            if submit || key.code == KeyCode::Enter || key.code == KeyCode::F(2) {
                let pattern = normalize_domain_pattern(value);
                if pattern.is_empty() {
                    state.set_flash(
                        "a domain pattern is needed · yandex.ru · .yandex.ru · ru".into(),
                    );
                    state.modal = Some(modal);
                    return Ok(true);
                }
                if *target_port == 0 || !allowed.contains(target_port) {
                    state.set_flash(
                        "a target channel is needed · choose one of the active channels".into(),
                    );
                    state.modal = Some(modal);
                    return Ok(true);
                }
                let mut rules = state
                    .profile_rules
                    .get(profile_id)
                    .cloned()
                    .unwrap_or_default();
                let id = (*rule_id).unwrap_or_else(neko_domain::RuleId::new);
                let sort_order = rules.iter().find(|rule| rule.id == id).map_or_else(
                    || {
                        i64::try_from(rules.len())
                            .unwrap_or(i64::MAX)
                            .saturating_mul(10)
                    },
                    |rule| rule.sort_order,
                );
                let edited = neko_domain::SplitRule {
                    id,
                    profile_id: *profile_id,
                    value: pattern,
                    negate: *negate,
                    enabled: *enabled,
                    sort_order,
                    target_port: *target_port,
                };
                let index = if let Some(position) = rules.iter().position(|rule| rule.id == id) {
                    rules[position] = edited;
                    position
                } else {
                    rules.push(edited);
                    rules.len() - 1
                };
                match rt.block_on(client.replace_split_rules(*profile_id, rules)) {
                    Ok(updated) => {
                        state.profile_rules.insert(*profile_id, updated);
                        open_router_settings(state, Some(*profile_id), 2, index, None);
                        state.set_flash("rule saved".to_owned());
                    }
                    Err(err) => {
                        open_router_settings(
                            state,
                            Some(*profile_id),
                            2,
                            index,
                            Some(public_error_text(&err)),
                        );
                    }
                }
                return Ok(true);
            }
            let code = crate::input::normalized_code(key.code);
            match code {
                KeyCode::Tab => *field = (*field + 1) % 4,
                KeyCode::Up | KeyCode::Char('k') => *field = field.saturating_sub(1),
                KeyCode::Down | KeyCode::Char('j') => *field = (*field + 1).min(3),
                KeyCode::Left | KeyCode::Right if *field == 0 => *negate = !*negate,
                KeyCode::Left | KeyCode::Right if *field == 2 => {
                    let delta = if code == KeyCode::Left { -1 } else { 1 };
                    *target_port = cycle_port(*target_port, allowed, delta);
                }
                KeyCode::Char(' ') if *field == 3 => *enabled = !*enabled,
                _ if *field == 1 => edit_text(value, key, false),
                _ => {}
            }
            state.modal = Some(modal);
        }
        ModalState::Connections { scroll, .. } => {
            // `D-18`/`R-10`: the command keys of this window answer a Russian layout too. `key.code` is
            // compared raw everywhere else in this function — which is correct for a text field and
            // wrong here — so the window's own keys are matched against the normalised code. `r` was
            // the reported gap (`HB` §14); `n` is new with this iteration and would have had the same
            // one.
            let code = crate::input::normalized_code(key.code);
            match code {
                KeyCode::Char('r') => {
                    // `r` refreshes every half of what the window shows, for the same reason opening it
                    // reads them all: a refresh that updated the flows and left the exit list or the LAN
                    // address alone would be a stale half inside a screen the user just asked to be made
                    // current. Both reads are **issued**, never awaited — this is the keystroke the user
                    // presses *because* something looks stale, and it must not be the one that freezes.
                    request_router_check(client, rt, pending, false);
                    request_flows(client, rt, pending);
                    state.lan_interface = neko_platform::net::lan_interface();
                }
                // `n` opens Share from here (`D-01`). This branch has to name the key: the window
                // swallows every press (`F-33`), so a key it does not name does nothing at all rather
                // than falling through to the main screen.
                //
                // The scroll travels into the modal so `Esc` returns the user to the row they were
                // reading, and the modal is **not** put back — `open_share_modal` replaces it.
                KeyCode::Char('n') => {
                    if !state.lan_share_capable() {
                        state.set_notice("LAN sharing needs an updated daemon.".to_owned());
                        state.modal = Some(modal);
                        return Ok(true);
                    }
                    open_share_modal(state, Some(*scroll));
                    return Ok(true);
                }
                // The flow list is unbounded and the window is not, so the arrows are what make the
                // rows past the bottom edge reachable at all — the maintainer's report. `PgUp`/`PgDn`
                // and `Home`/`End` come along because a screenful is the natural unit for a list this
                // shape, and because they cost one match arm each.
                //
                // `End` stores a sentinel rather than a computed maximum: the render clamps the offset
                // and writes it back every frame (`modal::render`), so a value that is too large lands
                // on the last page on its own. Nothing here needs to know how tall the view is, which
                // is the point — the key handler has no frame to measure.
                KeyCode::Up | KeyCode::Char('k') => *scroll = scroll.saturating_sub(1),
                KeyCode::Down | KeyCode::Char('j') => *scroll = scroll.saturating_add(1),
                KeyCode::PageUp => *scroll = scroll.saturating_sub(10),
                KeyCode::PageDown => *scroll = scroll.saturating_add(10),
                KeyCode::Home => *scroll = 0,
                KeyCode::End => *scroll = u16::MAX,
                _ => {}
            }
            state.modal = Some(modal);
        }
        ModalState::Share(share) => {
            // `D-18`: the modal's command keys answer a Russian layout, and this is one of the two
            // branches `R-10` allows the normalisation in. Text fields elsewhere keep the raw
            // character, which is why the mapping is per key rather than applied to the whole event.
            let code = crate::input::normalized_code(key.code);
            // Bound rather than matched on directly: the scrutinee's temporary borrows `pending`, and
            // the arms below need it mutably.
            let phase = share_stage(share, &state.runtime.applied, pending.connect_origin());
            match phase {
                ShareStage::Pick => match code {
                    // The cursor walks `UiState::shareable_connections`, which is the same list the
                    // render draws — one source, so `>` cannot point at one row while `Enter` acts on
                    // another.
                    KeyCode::Up | KeyCode::Char('k') => {
                        share.cursor = share.cursor.saturating_sub(1);
                        share.error = None;
                    }
                    KeyCode::Down | KeyCode::Char('j') => {
                        let len = state.shareable_connections().len();
                        if len > 0 {
                            share.cursor = (share.cursor + 1).min(len - 1);
                        }
                        share.error = None;
                    }
                    KeyCode::Enter => {
                        let connections = state.shareable_connections();
                        if let Some(connection) = connections.get(share.cursor) {
                            let id = connection.server_id;
                            if connection.share_lan {
                                // Already shared in `applied`: the stage becomes Ready on the next
                                // frame with no request at all (`HB` §5). Asking would be a no-op at
                                // the daemon and, on the old toggling route, a slot restart for
                                // nothing.
                                share.selected = Some(id);
                                share.error = None;
                            } else {
                                match try_request_lan(client, rt, state, pending, id, true) {
                                    Ok(()) => {
                                        share.selected = Some(id);
                                        share.error = None;
                                    }
                                    // A refusal leaves the modal on Pick with the reason and no
                                    // selection (`HB` §10.2): nothing is pending and nothing changed.
                                    Err(reason) => share.error = Some(reason),
                                }
                            }
                        }
                    }
                    _ => {}
                },
                // Every key is absorbed while a move is in flight (`HB` §9.3): a second `Enter` would
                // be a second request, and one keypress must not mean two things. `Esc` is handled
                // above and closes the modal without cancelling.
                ShareStage::Enabling { .. } => {}
                ShareStage::Ready => match code {
                    // `y` copies the canonical URI (`D-09`, `D-11`). A clipboard that cannot be
                    // written is not a failure of the address — the URI is on screen above — so the
                    // message says to select it by hand rather than pretending the copy worked.
                    KeyCode::Char('y') => {
                        if let Some(uri) = state.share_uri_for(share) {
                            match neko_platform::clipboard::write_text(&uri) {
                                Ok(()) => state.set_flash(format!("address copied: {uri}")),
                                Err(_) => {
                                    share.error = Some(
                                        "clipboard unavailable: select the address above manually"
                                            .to_owned(),
                                    );
                                }
                            }
                        }
                    }
                    // `Tab` walks the addresses sampled at open (`D-08`). It never re-enumerates, so it
                    // costs nothing and cannot block a draw; the list is a snapshot and `r` is what
                    // makes it current again.
                    KeyCode::Tab => {
                        if !share.addresses.is_empty() {
                            share.address_index = (share.address_index + 1) % share.addresses.len();
                            // The QR matrix is keyed to the URI, and the URI just changed.
                            share.qr = None;
                        }
                    }
                    KeyCode::Char('r') => {
                        share.addresses = neko_platform::net::lan_addresses();
                        share.address_index = 0;
                        share.qr = None;
                        share.error = None;
                    }
                    // `_` stops sharing — an **absolute** `false`, not a toggle (`D-03`): the key means
                    // "stop", and a flip would start sharing again on a retry after a refused stop.
                    KeyCode::Char('_') => {
                        if let Some(id) = share.selected
                            && let Err(reason) =
                                try_request_lan(client, rt, state, pending, id, false)
                        {
                            share.error = Some(reason);
                        }
                    }
                    _ => {}
                },
            }
            // The modal is put back unchanged in identity — every mutation above went through the
            // `&mut` the match holds — and the borrow of `modal` ends before this line.
            state.modal = Some(modal);
        }
        // The `?` screen is taller than its window, and this modal swallows every press (`F-33`) —
        // so before these arms the bottom of the list was **unreachable**: the arrows did nothing and
        // the last contexts (Groups, Profiles, Modal) could not be read at all. The keys are the ones
        // the `m` window already taught, so the two scrolling screens do not need two hands.
        //
        // `End` stores a sentinel rather than a computed maximum, for the reason the `m` window's does:
        // the render clamps the offset against the height it measured and writes it back, so nothing
        // here needs a frame.
        ModalState::Help { scroll } => {
            match key.code {
                KeyCode::Up | KeyCode::Char('k') => *scroll = scroll.saturating_sub(1),
                KeyCode::Down | KeyCode::Char('j') => *scroll = scroll.saturating_add(1),
                KeyCode::PageUp => *scroll = scroll.saturating_sub(10),
                KeyCode::PageDown => *scroll = scroll.saturating_add(10),
                KeyCode::Home => *scroll = 0,
                KeyCode::End => *scroll = u16::MAX,
                _ => {}
            }
            state.modal = Some(modal);
        }
        _ => {
            if key.code != KeyCode::Enter {
                state.modal = Some(modal);
            }
        }
    }
    Ok(true)
}

fn upsert_operation(state: &mut UiState, snapshot: neko_domain::OperationSnapshot) {
    // A restore is one transaction, and the raw tier is one of the surfaces it rewrites — see
    // [`UiState::restore_tier_hold`]. The hold is taken from the tier's answer **as it stands when
    // the transaction is first reported**, which is the answer the transaction has not touched yet,
    // and dropped the moment it is over; the read-back on `OperationFinished` is what settles the
    // tier itself. Taken here and not where the key is handled, so a restore this TUI did not start
    // — another client's, or a daemon's that this session reconnected to — is held too.
    if snapshot.kind == neko_domain::OperationKind::LayerRestore {
        let running = matches!(
            snapshot.state,
            neko_domain::OperationState::Pending | neko_domain::OperationState::Running
        );
        let known =
            state.status.operations.iter().any(|op| {
                op.id == snapshot.id && op.kind == neko_domain::OperationKind::LayerRestore
            });
        if running && !known {
            state.restore_tier_hold = state.zapret_enabled();
        } else if !running {
            state.restore_tier_hold = false;
        }
    }
    if let Some(existing) = state
        .status
        .operations
        .iter_mut()
        .find(|op| op.id == snapshot.id)
    {
        *existing = snapshot;
    } else {
        state.status.operations.push(snapshot);
        if state.status.operations.len() > 64 {
            let drain = state.status.operations.len() - 64;
            state.status.operations.drain(..drain);
        }
    }
}

fn edit_text(value: &mut String, key: crossterm::event::KeyEvent, multiline: bool) {
    match key.code {
        KeyCode::Char(c)
            if !key.modifiers.contains(KeyModifiers::CONTROL)
                && !key.modifiers.contains(KeyModifiers::SUPER) =>
        {
            value.push(c);
        }
        KeyCode::Backspace => {
            value.pop();
        }
        KeyCode::Enter if multiline => value.push('\n'),
        _ => {}
    }
}

/// The channels a rule may name: every active channel in the plan, **including** the router's own
/// inbound ports (`ADR-0247`).
///
/// The target is a destination, not a scope: the user picks the channel the flow should leave
/// through, and whether it is also an inbound port is a property of the rule, not of the list. Such
/// a rule is emitted on every inbound **except** the target's own listener, where it would send the
/// flow back into itself; that omission is the loop guard, not a dropped rule.
fn target_ports(candidates: &[u16]) -> Vec<u16> {
    let mut ports = candidates.to_vec();
    ports.sort_unstable();
    ports.dedup();
    ports
}

/// Walk `ports` from `current`; an empty list answers `0`, which the dialog treats as "no target".
fn cycle_port(current: u16, ports: &[u16], delta: i8) -> u16 {
    let Some(position) = ports.iter().position(|port| *port == current) else {
        return ports.first().copied().unwrap_or(0);
    };
    let len = ports.len();
    let next = if delta < 0 {
        (position + len - 1) % len
    } else {
        (position + 1) % len
    };
    ports[next]
}

/// Turn what the user typed into a sing-box `domain_suffix` value (`ADR-0247`).
///
/// `yandex.ru` matches the domain and its subdomains; `.yandex.ru` and `*.yandex.ru` match only
/// subdomains; `ru`, `.ru` and `*.ru` match every domain under the TLD. The store is a suffix either
/// way — the window deliberately writes no other rule kind.
fn normalize_domain_pattern(value: &str) -> String {
    let trimmed = value.trim().trim_end_matches('.').to_lowercase();
    if trimmed.is_empty() || trimmed.contains(' ') || trimmed.contains('/') {
        return String::new();
    }
    let pattern = trimmed
        .strip_prefix("*.")
        .map_or_else(|| trimmed.clone(), |rest| format!(".{rest}"));
    // A second `*` has no meaning in a suffix, and a bare `*` would become `.*`, which matches every
    // name. Refused rather than written: the table is the whole contract, and an accidental
    // catch-all is the one rule that silently disables every rule below it.
    if pattern.contains('*') {
        return String::new();
    }
    if pattern.starts_with('.') || pattern.contains('.') {
        pattern
    } else {
        format!(".{pattern}")
    }
}

/// Keep the stored order equal to the displayed order: it *is* the priority.
fn renumber_rules(rules: &mut [neko_domain::SplitRule]) {
    for (index, rule) in rules.iter_mut().enumerate() {
        rule.sort_order = i64::try_from(index).unwrap_or(i64::MAX).saturating_mul(10);
    }
}

/// Write the table after a local change, and rebuild the screen at the same rule if the store
/// refused (`ADR-0247`). `true` means the handler should return: the screen now carries the refusal.
fn persist_rule_table(
    client: &Client,
    rt: &tokio::runtime::Handle,
    state: &mut UiState,
    profile_id: Option<neko_domain::ProfileId>,
    rules: &mut Vec<neko_domain::SplitRule>,
    rules_index: usize,
) -> bool {
    let Some(profile_id) = profile_id else {
        return false;
    };
    match persist_rules(client, rt, state, profile_id, rules) {
        Ok(()) => false,
        Err(err) => {
            open_router_settings(
                state,
                Some(profile_id),
                2,
                rules_index,
                Some(public_error_text(&err)),
            );
            true
        }
    }
}

/// Write a router's rules and mirror the answer into the window's cache.
fn persist_rules(
    client: &Client,
    rt: &tokio::runtime::Handle,
    state: &mut UiState,
    profile_id: neko_domain::ProfileId,
    rules: &mut Vec<neko_domain::SplitRule>,
) -> Result<(), neko_domain::PublicError> {
    let updated = rt.block_on(client.replace_split_rules(profile_id, rules.clone()))?;
    rules.clone_from(&updated);
    state.profile_rules.insert(profile_id, updated);
    Ok(())
}

/// Read every router and its rules when the `P` window opens (`ADR-0247`).
fn load_profile_rules(
    client: &Client,
    rt: &tokio::runtime::Handle,
    state: &mut UiState,
) -> Result<(), neko_domain::PublicError> {
    refresh_profile_cache(client, rt, state)?;
    if let Some(ModalState::ProfileManager { index, error, .. }) = &mut state.modal {
        // Row `0` is the fixed `Off` entry, so the last position is the profile count itself
        // (`ADR-0247`).
        *index = (*index).min(state.profiles.len());
        *error = None;
    }
    Ok(())
}

/// Re-read every router and its rules (`ADR-0247`).
fn refresh_profile_cache(
    client: &Client,
    rt: &tokio::runtime::Handle,
    state: &mut UiState,
) -> Result<(), neko_domain::PublicError> {
    let profiles = rt.block_on(client.profiles())?;
    let mut rules = std::collections::HashMap::new();
    for profile in &profiles {
        rules.insert(profile.id, rt.block_on(client.split_rules(profile.id))?);
    }
    state.profiles = profiles;
    state.profile_rules = rules;
    Ok(())
}

/// Open one router's settings screen from the list or from the rule dialog.
///
/// `section` is where the cursor lands (`0` the form, `1` the port list, `2` the rule table) and
/// `rules_index` is the rule to put it on when that section is the table. `error` is what the
/// previous step refused, said in the screen it refused in.
fn open_router_settings(
    state: &mut UiState,
    profile_id: Option<neko_domain::ProfileId>,
    section: u8,
    rules_index: usize,
    error: Option<String>,
) {
    let profile = profile_id.and_then(|id| {
        state
            .profiles
            .iter()
            .find(|profile| profile.id == id)
            .cloned()
    });
    let served = profile.as_ref().map_or_else(Vec::new, |p| p.ports.clone());
    let mut candidates = state.router_candidate_ports();
    candidates.extend(served.iter().copied());
    candidates.sort_unstable();
    candidates.dedup();
    let rules = profile_id
        .and_then(|id| state.profile_rules.get(&id))
        .map_or_else(Vec::new, Clone::clone);
    state.modal = Some(ModalState::ProfileEdit {
        profile_id,
        name: profile
            .as_ref()
            .map_or_else(String::new, |p| p.name.clone()),
        candidates,
        served,
        ports_index: 0,
        rules,
        rules_index,
        section,
        // The form row that opened the section, so `Esc` returns to the row the user left
        // (`ADR-0247`).
        field: match section {
            1 => 1,
            2 => 2,
            _ => 0,
        },
        scroll: 0,
        error,
    });
}

fn ensure_traffic_connection_meta(
    state: &mut UiState,
    client: &Client,
    rt: &tokio::runtime::Handle,
) -> bool {
    let Some(primary_id) = state
        .primary_connection()
        .map(|connection| connection.server_id)
    else {
        let changed = state.traffic_connection.is_some();
        state.clear_traffic_connection();
        return changed;
    };

    let mut changed = state.sync_traffic_connection_from_catalog();
    if state
        .traffic_connection
        .as_ref()
        .is_some_and(|meta| meta.server_id == primary_id)
    {
        return changed;
    }

    // Runtime transitions are rare, so resolving one compact server snapshot here keeps rendering
    // O(1) and also works when the user browses another group while the Primary remains connected.
    if let Ok(details) = rt.block_on(client.server_details(primary_id)) {
        // The read is only reached when the meta is *not* already the Primary's, so it always changes
        // something: the meta here, and the session's memories below.
        state.set_traffic_connection_summary(&details.summary);
        // The same read answers the session's memories, so it is kept: `resolve_runtime_servers` runs
        // after this and must not read the Primary a second time to learn what this call already has.
        state.remember_endpoint(&details.summary);
        changed = true;
    }
    changed
}

/// Make this session able to name every server the runtime names.
///
/// Two halves of one job. The **graph header's** meta is the Primary's, kept because the header must
/// keep naming the Primary while the user browses another group. The **session's memories**
/// (`UiState::seen_endpoints` and `UiState::seen_labels`) are every applied connection and every hop
/// of the chain, because the `m` window prints a slot row per connection and a route per hop, and
/// both need an address rather than a hole.
///
/// This is where a **restored** snapshot becomes legible. A snapshot stores ids, and after `f` the
/// groups those ids belong to may never have been opened in this session, so neither the catalogue
/// nor the session's memory could answer: the maintainer saw `AUX 127.0.0.1:2081` with nothing after
/// it and `unknown` in the chain map, on a connection that was carrying traffic correctly. The
/// Primary was resolved and the AUX was not, which is exactly the asymmetry this closes.
///
/// Runtime transitions are rare, so resolving the handful of rows here keeps rendering O(1) and costs
/// one compact read per id this session has never seen. An id that cannot be read — a server deleted
/// since the snapshot was taken — is skipped: the window then prints the hole it really has, which is
/// the honest answer and the one `slot_designation` documents.
fn resolve_runtime_servers(
    state: &mut UiState,
    client: &Client,
    rt: &tokio::runtime::Handle,
) -> bool {
    let mut changed = ensure_traffic_connection_meta(state, client, rt);
    for id in state.unresolved_runtime_servers() {
        let Ok(details) = rt.block_on(client.server_details(id)) else {
            continue;
        };
        state.remember_endpoint(&details.summary);
        changed = true;
    }
    changed
}

fn apply_backend_event(
    state: &mut UiState,
    env: neko_domain::EventEnvelope,
    client: &Client,
    rt: &tokio::runtime::Handle,
) -> UiInvalidation {
    match env.event {
        Event::RuntimeChanged { snapshot } => {
            state.replace_runtime(snapshot);
            resolve_runtime_servers(state, client, rt);
            UiInvalidation::Full
        }
        Event::SystemProxyChanged { snapshot } => {
            state.status.system_proxy = snapshot;
            UiInvalidation::Full
        }
        Event::ZapretEngineChanged { snapshot } => {
            // The engine's own report, pushed rather than polled. It is what makes the `z` control,
            // the group bar's `engine:` field and the `*` row marker agree: all three read this
            // snapshot, and before it existed the TUI only learned of a change it had itself caused
            // — so a plane that stopped on its own kept glowing purple (ADR-0037 decision 3).
            state.zapret = snapshot;
            UiInvalidation::Full
        }
        Event::DnsStateChanged { snapshot } => {
            // The resolver's own report, pushed rather than polled, for the same reason as the
            // engine's above: the guard rolls the system resolver back on its own when Docker stops
            // or the canary starts failing, and a TUI that only learned of a change it had itself
            // caused would keep painting a lilac `DoH` button over a machine whose names had already
            // gone back to the provider. Every value the button paints comes from here.
            state.set_dns(snapshot);
            UiInvalidation::Full
        }
        Event::OperationProgress { snapshot } => {
            upsert_operation(state, snapshot);
            UiInvalidation::Full
        }
        Event::OperationFinished { snapshot } => {
            let message = snapshot
                .message
                .clone()
                .unwrap_or_else(|| format!("{:?}", snapshot.state));
            // Snapshot handbook §13.7: the severity is the rule's, not this arm's — see
            // `operation_flash_severity`, which is where the "finished *with* an error" case lives.
            let severity = operation_flash_severity(&snapshot);
            // A finished sweep has rewritten the catalog's `active` rows — one per strategy it
            // activated, plus the restore — and it is the row `active_zapret_selector` falls back to
            // outside the view. The per-strategy observations arrive on their own event, so this is
            // only about the flag the sweep moved as a side effect of measuring.
            if snapshot.kind == OperationKind::ZapretTest {
                // No future step patch can clear an in-flight row now. A cancelled or failed sweep
                // may have ended between the announcement and the step that would have replaced it,
                // so clearing **before** the read-back is what stops the overlay from painting
                // `testing…` onto a sweep that is over (`ADR-0197`).
                state.clear_zapret_in_flight();
                refresh_zapret_catalog(client, rt, state);
            }
            // A finished **restore** moved the raw tier and told nobody. Its whole zapret half is
            // container-placement writes — `zapret_prepare`'s stops, T8's `enable_at` →
            // `record_placement_running`, T10's `arm` — and the placement writes the store row and
            // emits no `ZapretEngineChanged`: the event the interface is pushed is fed by the
            // coordinator's watch, and a container exit is not a slot of that coordinator
            // (`ADR-0041`). A stop in the same window *is* reported (`disable` reaches the
            // coordinator through `zapret_stop`), so the one event that does arrive says `Idle` over
            // a tier the restore has already raised again — the reported "the control goes dark
            // while the footer says the zapret was raised". The row is the record every reader of
            // the raw tier consults and it is correct; read it back, for the same reason
            // [`seed_after_bootstrap`] exists.
            if snapshot.kind == OperationKind::LayerRestore {
                refresh_zapret_state(client, rt, state);
            }
            upsert_operation(state, snapshot);
            state.set_flash_with_severity(message, severity);
            UiInvalidation::Full
        }
        Event::ZapretStrategyChanged {
            id,
            update_rev,
            outcome,
            degree,
        } => {
            // The point patch of one strategy row (§13.3's strategy-row half), which is what makes a
            // sweep readable while it runs: each step rewrites one row and the rest of the table is
            // untouched, so the numbers land as they are measured rather than at the end.
            if state.apply_zapret_strategy_patch(&id, update_rev, outcome, degree) {
                UiInvalidation::Full
            } else {
                UiInvalidation::None
            }
        }
        Event::TrafficSample { scope, sample } => {
            let visible = state.traffic_sample_visible(scope);
            let advanced = state.traffic.push(scope, sample);
            if visible && advanced {
                UiInvalidation::Traffic
            } else {
                UiInvalidation::None
            }
        }
        Event::LogBatch { entries, .. } => {
            // `debug` lines are not shown in the panel (iteration 63). They are the runtime's
            // per-query chatter — sing-box logs `dns: lookup succeed` for every domain a connection
            // resolves, on a cache hit as well, and `found process path` for every new connection —
            // and one line per DNS query is a panel the user cannot read. The **file** log keeps
            // every one of them: the level is decided once, where the line is captured
            // (`neko_control::runtime_log_level`), and hiding is a display decision, not a decision
            // to stop recording.
            let entries: Vec<_> = entries.into_iter().filter(visible_in_log_panel).collect();
            let appended = entries.len();
            if !state.log_follow {
                // `log_scroll` is an offset from the tail. Keep the same logical lines on screen
                // while new events arrive instead of letting a paused viewport drift forward.
                state.log_scroll = state.log_scroll.saturating_add(appended);
                state.log_unseen_lines = state.log_unseen_lines.saturating_add(appended);
            }
            state.logs.extend(entries);
            if state.logs.len() > 5000 {
                let drain = state.logs.len() - 5000;
                state.logs.drain(..drain);
            }
            if state.log_follow {
                state.log_scroll = 0;
                state.log_unseen_lines = 0;
            } else {
                state.log_scroll = state.log_scroll.min(state.logs.len().saturating_sub(1));
            }
            UiInvalidation::Full
        }
        Event::ServerPatched {
            id,
            update_rev,
            patch,
        } => {
            // The mapping lives on `ServerSummary` (`neko_domain::ServerSummary::apply_patch`), not
            // here. It used to be written out in this arm and again in the daemon's active catalogue,
            // and the two disagreed: this copy applied every field except `measured_via_chain`, so a
            // row measured through a chain showed no mark until something re-installed the whole
            // catalogue — which is what a group switch does. One applier, one answer. (The mark was
            // `[C]`; a leading `↠` was tried in iteration 88 and reverted, and the suffix is now `⇉`.
            // See `table::chain_marker`.)
            let changed = state
                .catalog
                .row_mut(id)
                .is_some_and(|row| row.apply_patch(update_rev, &patch));
            if changed {
                if matches!(
                    state.sort,
                    crate::state::ServerSort::Latency
                        | crate::state::ServerSort::Speed
                        | crate::state::ServerSort::Traffic
                ) {
                    state.projection_dirty = true;
                }
                state.sync_traffic_connection_from_catalog();
                UiInvalidation::Full
            } else {
                UiInvalidation::None
            }
        }
        Event::ServerLive { entries } => {
            // A whole replacement, because the backend's set is the answer to "which sessions are
            // running now" — a merge would keep an entry for a session that stopped without an
            // event of its own (`ADR-0219`). No revision, no projection rebuild: the order of rows is
            // untouched, and only the three cells that read these facts change.
            state.live = entries
                .into_iter()
                .map(|entry| (entry.server_id, entry))
                .collect();
            UiInvalidation::Full
        }
        Event::CatalogInvalidated { group_id, .. } => {
            if state.status.current_group_id == Some(group_id)
                && let Ok(c) = rt.block_on(client.catalog(group_id))
            {
                state.cursor_id =
                    state.install_catalog(c.revision, c.rows, state.sort, state.cursor_id, c.live);
                state.status.current_group_revision = Some(c.revision);
                state.status.current_group_server_count =
                    u32::try_from(c.total).unwrap_or(u32::MAX);
                state.sync_traffic_connection_from_catalog();
                return UiInvalidation::Full;
            }
            UiInvalidation::None
        }
        Event::GroupsChanged { .. } => {
            let mut changed = false;
            if let Ok(groups) = rt.block_on(client.groups()) {
                // No separate label refresh: `set_groups` re-derives what names a group, so the two
                // cannot be made to disagree by a caller that forgets one of them.
                state.set_groups(groups);
                changed = true;
            }
            if let Ok(subscriptions) = rt.block_on(client.subscriptions()) {
                state.subscriptions = subscriptions;
                changed = true;
            }
            if changed {
                UiInvalidation::Full
            } else {
                UiInvalidation::None
            }
        }
        Event::ProfilesChanged { .. } => {
            let mut changed = false;
            if let Ok(profiles) = rt.block_on(client.profiles()) {
                state.profiles = profiles;
                changed = true;
            }
            if let Ok(status) = rt.block_on(client.status()) {
                let runtime = status.runtime.clone();
                state.selected_id = status.selected_primary_server_id;
                state.status = status;
                state.replace_runtime(runtime);
                resolve_runtime_servers(state, client, rt);
                changed = true;
            }
            if changed {
                UiInvalidation::Full
            } else {
                UiInvalidation::None
            }
        }
        Event::ResyncRequired { .. } => {
            if let Ok(b) = rt.block_on(client.bootstrap()) {
                let traffic = state.traffic.clone();
                let graph = state.graph;
                let was_active = state.effective_connection_count() > 0;
                let service = state.service.clone();
                let flash = state.flash.clone();
                let flash_severity = state.flash_severity;
                let flash_expires_at = state.flash_expires_at;
                let backend_transition = state.backend_transition;
                *state = UiState::from_bootstrap(b);
                let now_active = state.effective_connection_count() > 0;
                state.traffic = traffic;
                if was_active && now_active {
                    // Resync is not a new connection. Preserve the user's graph mode, including
                    // an explicit Off, instead of unexpectedly turning traffic telemetry back on.
                    state.graph = graph;
                }
                state.service = rt.block_on(client.service_status()).unwrap_or(service);
                state.flash = flash;
                state.flash_severity = flash_severity;
                state.flash_expires_at = flash_expires_at;
                state.backend_transition = backend_transition;
                // The rebuild above is from a source that cannot describe the raw tier, and this is
                // the arm that runs on **every** fresh daemon connection — see
                // [`seed_after_bootstrap`], which is also where the reported "the group is off after
                // a restart while the container is still up" is explained.
                seed_after_bootstrap(client, rt, state);
                UiInvalidation::Full
            } else {
                UiInvalidation::None
            }
        }
        // The one event that changes nothing on screen: it announces that the backend finished
        // starting, and the TUI only gets here by having already bootstrapped against it. Named
        // rather than folded into a `_` so that a future event cannot be dropped from the repaint
        // path by accident — this match is the list of things that can change what is drawn.
        Event::BackendReady { .. } => UiInvalidation::None,
    }
}

fn show_error(state: &mut UiState, err: neko_domain::PublicError) {
    state.set_error_flash(err.message.clone());
    if err.code == ErrorCode::TunAuthorizationRequired {
        state.modal = Some(ModalState::TunAuthorization {
            message: err.message,
        });
    } else if err.code == ErrorCode::ChainRequiresPrimary {
        // `M-5`: the daemon's fail-closed refusal, presented rather than paraphrased (`R8`). The
        // interface does **not** pre-check the state — the daemon owns that answer, and a TUI that
        // guessed would disagree with a remote client's answer to the same request.
        state.modal = Some(ModalState::ChainIntercept(ChainIntercept::AuxNeedsPrimary));
    } else if err.code == ErrorCode::ChainUnsupportedProtocol {
        // `M-7`, and the reason travels with it: the block's sentence is the actionable half and the
        // daemon built it (`neko_control::chain::refusal_text`), so the modal cannot describe the
        // block differently from the refusal that produced it.
        state.modal = Some(ModalState::ChainIntercept(ChainIntercept::Unsupported {
            reason: err.detail.unwrap_or(err.message),
        }));
    } else if err.code == ErrorCode::AuxMatchesPrimary {
        // `M-9`, the third refusal the daemon owns (`§7.5`, `R8`). The sentence is the daemon's —
        // `neko_control::chain::aux_matches_primary_text` — and it picks the reason from the chain's
        // own state, so the interface cannot tell a user about a chain of one they did not turn on.
        state.modal = Some(ModalState::ChainIntercept(ChainIntercept::AuxIsPrimary {
            reason: err.detail.unwrap_or(err.message),
        }));
    } else {
        state.modal = Some(ModalState::Error {
            message: if let Some(detail) = err.detail {
                format!("{}\n\n{}", err.message, detail)
            } else {
                err.message
            },
        });
    }
}

/// The screen half of the terminal: raw mode, the alternate screen, and the cursor.
///
/// The **input** half moved to [`crate::console::ConsoleInput`] in iteration 59 (`ADR-0158`): the
/// console mode has to be owned by the thread that reads the console, for the whole session, because
/// clearing it once per frame left a window as long as the frame time. This guard is created first
/// and dropped last, so the reader stops (and puts the console's mode back) before line editing is
/// restored.
struct TerminalGuard {
    terminal: Terminal<CrosstermBackend<io::Stdout>>,
}
impl TerminalGuard {
    fn enter() -> Result<Self, neko_domain::PublicError> {
        enable_raw_mode().map_err(ioe)?;
        let mut stdout = io::stdout();
        if let Err(error) = execute!(stdout, EnterAlternateScreen) {
            // Raw mode is already on; do not leave the user's terminal without line editing.
            let _ = disable_raw_mode();
            return Err(ioe(error));
        }
        let backend = CrosstermBackend::new(stdout);
        let terminal = Terminal::new(backend).map_err(ioe)?;
        Ok(Self { terminal })
    }
}
impl Drop for TerminalGuard {
    fn drop(&mut self) {
        let _ = disable_raw_mode();
        let _ = execute!(self.terminal.backend_mut(), LeaveAlternateScreen);
        let _ = self.terminal.show_cursor();
    }
}
fn ioe(e: io::Error) -> neko_domain::PublicError {
    neko_domain::PublicError::new(ErrorCode::IoError, "terminal operation failed")
        .detail(e.to_string())
}

#[cfg(test)]
mod reset_tests {
    use super::reset_confirmation_body;
    use crate::state::{UiState, test_state};
    use neko_domain::{
        AppliedConnection, AppliedRuntime, DesiredRuntime, GroupId, ObservedRuntime, ObservedSlot,
        ProfileId, RuntimeConnection, RuntimeOwner, RuntimeSlot, RuntimeStatus, ServerId,
        SlotStates,
    };

    fn addr(port: u16) -> std::net::SocketAddr {
        format!("127.0.0.1:{port}")
            .parse()
            .expect("a loopback address")
    }

    fn connection(id: ServerId, port: Option<u16>, primary: bool) -> RuntimeConnection {
        RuntimeConnection {
            group_id: GroupId::new(),
            server_id: id,
            profile_id: ProfileId::new(),
            socks_port: port,
            primary,
            share_lan: false,
            parent_port: None,
        }
    }

    fn applied_conn(id: ServerId, port: u16, primary: bool) -> AppliedConnection {
        AppliedConnection {
            server_id: id,
            socks_addr: addr(port),
            primary,
            share_lan: false,
        }
    }

    /// A state whose Primary slot is live, with `aux` live AUX connections behind it.
    fn running(aux: usize) -> (UiState, ServerId) {
        let mut state = test_state();
        let primary_id = ServerId::new();
        let mut desired = vec![connection(primary_id, Some(2080), true)];
        let mut applied = vec![applied_conn(primary_id, 2080, true)];
        for index in 0..aux {
            let id = ServerId::new();
            let port = 2081 + u16::try_from(index).expect("a small AUX index");
            desired.push(connection(id, Some(port), false));
            applied.push(applied_conn(id, port, false));
        }
        state.runtime = neko_domain::RuntimeSnapshot {
            desired: Some(DesiredRuntime {
                generation: 1,
                profile_id: ProfileId::new(),
                socks_enabled: true,
                tun_enabled: false,
                tun_aux_port: None,
                connections: desired,
                chain: None,
            }),
            applied: AppliedRuntime {
                generation: 1,
                plan_hash: None,
                status: RuntimeStatus::Running,
                connections: applied,
                slots: SlotStates {
                    primary: RuntimeStatus::Running,
                    aux: if aux > 0 {
                        RuntimeStatus::Running
                    } else {
                        RuntimeStatus::Stopped
                    },
                    ..SlotStates::default()
                },
                last_error: None,
                chain: None,
            },
            chain: neko_domain::ChainSnapshot::default(),
            // A ready slot needs both halves: the applied status *and* a ready observation. Setting
            // only the first is the state the "the UI must not claim a state it is not in" rule is
            // about, so the fixture sets both.
            observed: ObservedRuntime {
                owner: RuntimeOwner::EmbeddedTui,
                slots: vec![
                    ObservedSlot {
                        slot: RuntimeSlot::Primary,
                        pid: Some(1),
                        ready: true,
                    },
                    ObservedSlot {
                        slot: RuntimeSlot::Aux,
                        pid: Some(2),
                        ready: true,
                    },
                ],
                ports: Vec::new(),
                foreign_process_detected: false,
            },
        };
        (state, primary_id)
    }

    /// The prompt names what is about to stop, and counts the AUX connections rather than saying
    /// "everything": a reset that cannot say what it will do is the same opacity one layer earlier.
    #[test]
    fn the_reset_prompt_names_every_plane_that_is_up() {
        let (mut state, primary_id) = running(3);
        state.runtime.desired.as_mut().expect("desired").tun_enabled = true;
        state.runtime.applied.slots.tun = RuntimeStatus::Running;
        state.runtime.observed.slots.push(ObservedSlot {
            slot: RuntimeSlot::Tun,
            pid: Some(3),
            ready: true,
        });
        state.zapret.status = neko_domain::ZapretEngineStatus::Running;

        let body = reset_confirmation_body(&state).expect("something is running");
        assert!(body.contains(&primary_id.to_string()), "{body}");
        assert!(body.contains("AUX      × 3"), "{body}");
        assert!(body.contains("TUN"), "{body}");
        assert!(body.contains("zapret"), "{body}");
        // The keys, so the prompt doubles as the place the user learns them.
        assert!(body.contains("Enter / F2"), "{body}");
        assert!(body.contains("Esc"), "{body}");
    }

    /// The AUX line is the *count of live AUX connections*, not "the AUX plane": a plane that is
    /// stopped is not something a reset stops, and a prompt that lists it anyway would be the
    /// false-state claim the ADRs forbid.
    #[test]
    fn the_reset_prompt_counts_only_the_live_aux_connections() {
        let (state, _) = running(0);
        let body = reset_confirmation_body(&state).expect("the Primary is running");
        assert!(body.contains("Primary"), "{body}");
        assert!(!body.contains("AUX"), "{body}");

        let (state, _) = running(2);
        let body = reset_confirmation_body(&state).expect("the Primary is running");
        assert!(body.contains("AUX      × 2"), "{body}");
        assert!(!body.contains("AUX      × 3"), "{body}");
    }

    /// A third level is its own line (`ADR-0243`): it is a chain hanging off an AUX channel, not a
    /// second copy of it, and a prompt that folded the two would report one channel too many.
    #[test]
    fn the_reset_prompt_counts_a_third_level_apart_from_the_aux_channels() {
        let (mut state, primary_id) = running(1);
        let aux_id = state.runtime.applied.connections[1].server_id;
        let exit_id = ServerId::new();
        let mut desired = state.runtime.desired.clone().expect("desired");
        desired.connections.push(RuntimeConnection {
            parent_port: Some(2081),
            ..connection(exit_id, Some(3081), false)
        });
        state.runtime.desired = Some(desired);
        state
            .runtime
            .applied
            .connections
            .push(applied_conn(exit_id, 3081, false));
        // One chain started, so the aggregate is `Running`; the point of the test is the split, not
        // the aggregate, and a `Running` slot is the state where counting both would be easiest to
        // get wrong.
        state.runtime.applied.slots.mega = RuntimeStatus::Running;
        state.runtime.chain = neko_domain::ChainSnapshot {
            intent: true,
            applied: true,
            primary: Some(primary_id),
            members: vec![neko_domain::ChainMember {
                server: aux_id,
                port: 2081,
            }],
            mega: vec![neko_domain::ChainMegaMember {
                parent: aux_id,
                parent_port: 2081,
                server: exit_id,
                port: 3081,
            }],
        };

        let body = reset_confirmation_body(&state).expect("the runtime is up");
        assert!(body.contains("AUX      × 1"), "{body}");
        assert!(body.contains("MEGA     × 1"), "{body}");
        assert!(!body.contains("AUX      × 2"), "{body}");
    }

    /// Nothing running → no modal at all. A confirmation whose only content is "this will do
    /// nothing" is noise, and the caller turns `None` into a notice instead.
    #[test]
    fn there_is_nothing_to_confirm_when_nothing_is_running() {
        assert!(reset_confirmation_body(&test_state()).is_none());

        // A TUN flag with no live Primary is not a running plane either: `tun_active` requires both,
        // so the prompt must not offer to stop a TUN that is not steering anything.
        let (mut state, _) = running(0);
        state.runtime.applied.slots.primary = RuntimeStatus::Stopped;
        assert!(reset_confirmation_body(&state).is_none());
    }
}

#[cfg(test)]
mod zapret_sweep_tests {
    use super::{active_zapret_sweep, operation_matches_action};
    use crate::action::Action;
    use crate::state::test_state;
    use neko_domain::{OperationId, OperationKind, OperationSnapshot, OperationState};

    fn operation(
        kind: OperationKind,
        state: OperationState,
        scope: Option<&str>,
    ) -> OperationSnapshot {
        OperationSnapshot {
            id: OperationId::new(),
            kind,
            state,
            scope: scope.map(str::to_owned),
            completed: 0,
            total: None,
            message: None,
            error: None,
            test_progress: None,
        }
    }

    /// The sweep is found by its kind, so `l` inside the view cancels the walk it started — and a
    /// finished one is not found at all, because a second `l` must start a new sweep rather than try
    /// to cancel an operation that is over.
    #[test]
    fn the_sweep_in_flight_is_found_by_kind() {
        let mut state = test_state();
        assert_eq!(active_zapret_sweep(&state), None);

        let running = operation(
            OperationKind::ZapretTest,
            OperationState::Running,
            Some("zapret:sweep"),
        );
        let id = running.id;
        state.status.operations.push(running);
        assert_eq!(active_zapret_sweep(&state), Some(id));

        state.status.operations[0].state = OperationState::Finished;
        assert_eq!(active_zapret_sweep(&state), None);
    }

    /// The two `l` operations never reach for each other's work: a latency test in the current group
    /// is not a sweep, and the sweep's scope is not a group's, so pressing `l` on a server group
    /// cannot stop a walk that is running behind it.
    #[test]
    fn a_group_latency_test_is_not_mistaken_for_the_sweep() {
        let mut state = test_state();
        let group = neko_domain::GroupId::new();
        state.status.current_group_id = Some(group);

        let latency = operation(
            OperationKind::LatencyTest,
            OperationState::Running,
            Some(&format!("group:{group}")),
        );
        assert!(
            operation_matches_action(&state, &latency, Action::Latency),
            "the server-row meaning of `l` still finds its own operation"
        );
        assert_eq!(
            active_zapret_sweep(&state),
            None,
            "a latency test is not a sweep"
        );

        let sweep = operation(
            OperationKind::ZapretTest,
            OperationState::Running,
            Some("zapret:sweep"),
        );
        assert!(
            !operation_matches_action(&state, &sweep, Action::Latency),
            "the sweep must not be cancellable through the server-row `l`"
        );
    }
}

/// The `z` gesture's own semantics: what the key asks for, given the state it is pressed in.
///
/// This is the corrected behaviour the user described — "`z`-on shows the group after verifying the
/// container-router subsystem, `z`-off disables every zapret AUX" — and the interesting cases are the
/// two that a single-predicate implementation gets wrong: an **armed** tier must be stopped by the
/// next `z` rather than armed again, and a tier mid-transition must be stopped rather than armed on
/// top of a start already in flight.
#[cfg(test)]
mod zapret_toggle_tests {
    use super::zapret_toggle_stops;
    use crate::state::{UiState, test_state};
    use neko_domain::{ZapretEngineSnapshot, ZapretEngineStatus};

    fn with_status(mut state: UiState, status: ZapretEngineStatus) -> UiState {
        state.zapret = ZapretEngineSnapshot {
            status,
            ..ZapretEngineSnapshot::default()
        };
        state
    }

    /// `Idle` and `Failed` are the two states where `z` **arms**: the tier is off, so the gesture is
    /// the one that turns it on. `Failed` is a negative rather than an omission — a failed engine has
    /// no packet filter loaded, so it is not a plane to stop, and the retry is what a user wants.
    #[test]
    fn a_tier_that_is_off_is_armed_and_a_dead_one_is_armed_again() {
        for status in [ZapretEngineStatus::Idle, ZapretEngineStatus::Failed] {
            assert!(
                !zapret_toggle_stops(&with_status(test_state(), status)),
                "{status:?}: `z` must arm, not stop"
            );
        }
    }

    /// An armed tier is **on**: the next `z` stops it, and stopping it is `disable`, which is what
    /// tears every exit down. Arming again would be a no-op the user reads as a broken key.
    #[test]
    fn an_armed_tier_is_stopped_by_the_next_z() {
        assert!(zapret_toggle_stops(&with_status(
            test_state(),
            ZapretEngineStatus::Armed
        )));
    }

    /// A tier mid-transition stops, because `z` pressed twice in a row must not stack a second start
    /// on the first. `Running` stops for the ordinary reason: it is on.
    #[test]
    fn a_tier_between_two_states_stops_rather_than_being_armed_over() {
        for status in [
            ZapretEngineStatus::Starting,
            ZapretEngineStatus::Running,
            ZapretEngineStatus::Stopping,
        ] {
            assert!(
                zapret_toggle_stops(&with_status(test_state(), status)),
                "{status:?}: `z` must stop, not arm"
            );
        }
    }
}

/// Which keys the `Zapret` view refuses as "that acts on a server row".
///
/// The list is a *refusal*, so getting it wrong in either direction is a bug the user meets head-on.
/// Too wide, and a key that has a zapret meaning is swallowed before it can act — reported as "`+`
/// says it only works on a server row, switch to a server group", said inside the very group the key
/// was supposed to work in. Too narrow, and a key acts on a server row the user cannot see, which is
/// the class of lie the rest of this view exists to prevent.
///
/// A test on the predicate rather than on a keypress because the predicate is what the guard reads;
/// the dispatch arms behind it are exercised by the handlers' own tests.
#[cfg(test)]
mod zapret_view_refusal_tests {
    use super::is_server_row_action;
    use crate::action::Action;

    /// The AUX pair **and** the LAN key are not refused in the view: on a strategy row they mean what
    /// they mean on a server row — "make this reachable as an AUX channel" and "open that channel to
    /// the network" — and the channel is a container exit. Each sat on the refusal list after the view
    /// grew its own arm for it, which made that arm unreachable and turned the key into an instruction
    /// to leave the view. `ToggleLan` joined them with ADR-0047, when an exit gained a publish mapping
    /// that can be opened.
    #[test]
    fn the_channel_keys_reach_the_zapret_handler_instead_of_a_refusal() {
        assert!(!is_server_row_action(Action::ToggleAux));
        assert!(!is_server_row_action(Action::ToggleAuxPinned(1)));
        assert!(!is_server_row_action(Action::ToggleAuxPinned(9)));
        assert!(!is_server_row_action(Action::ToggleLan));
    }

    /// The keys a strategy genuinely has no meaning for stay refused: no address to copy, no latency
    /// of its own to probe, no dedupe key.
    #[test]
    fn the_keys_a_strategy_has_no_meaning_for_are_still_refused() {
        for action in [
            Action::Details,
            Action::Edit,
            Action::CopyServerUri,
            Action::Speed,
            Action::DropUnavailable,
            Action::Dedupe,
        ] {
            assert!(
                is_server_row_action(action),
                "{action:?} must stay refused in the Zapret view"
            );
        }
    }

    /// `l` is a server-row action everywhere else and the sweep inside the view, so the predicate
    /// answers "yes, it acts on a server row" and the *caller* is what keeps it from being refused.
    /// Asserting both halves is what keeps the two mechanisms from being collapsed into one by a
    /// later reader who only sees this list.
    #[test]
    fn latency_stays_a_server_row_action_and_is_spared_by_the_caller() {
        assert!(is_server_row_action(Action::Latency));
    }
}

/// `ADR-0169`: the `shift+t` prompts, and the three facts they have to get right.
///
/// The bodies are composed when the key is pressed, so what is worth asserting is the **shape** —
/// a name cut to 24 characters, the group in parentheses, one `address:port`, and the channel's own
/// port — rather than the prose around it.
#[cfg(test)]
mod tun_aux_prompt_tests {
    use super::{
        short_server_name, system_proxy_aux_confirm_modal, system_proxy_aux_needs_aux_modal,
        tun_aux_confirm_modal, tun_aux_subject_lines, tun_aux_zapret_modal,
    };
    use crate::state::{ModalState, test_state};

    /// The maintainer's width, and the two ways to get it wrong: not cutting at all, and cutting by
    /// bytes.
    #[test]
    fn a_long_name_is_cut_to_twenty_four_characters() {
        assert_eq!(short_server_name("short"), "short");
        let long = "a".repeat(40);
        let cut = short_server_name(&long);
        assert_eq!(cut.chars().count(), 24, "{cut}");
        assert!(cut.ends_with('…'), "{cut}");
        // A Cyrillic name is cut by **characters**: a byte-wise cut would either panic on a boundary
        // or split a letter, and a name is user text that is often not ASCII.
        let cyrillic = "сервер".repeat(6);
        assert_eq!(short_server_name(&cyrillic).chars().count(), 24);
    }

    /// The three lines: the name, the group in parentheses, and the endpoint.
    #[test]
    fn the_subject_names_the_row_its_group_and_its_address() {
        let subject = tun_aux_subject_lines("node-a", "Main", "example.com", Some(443));
        assert!(subject.contains("name     node-a"), "{subject}");
        assert!(subject.contains("group    (Main)"), "{subject}");
        assert!(subject.contains("address  example.com:443"), "{subject}");
    }

    /// A row with no port is printed as its bare address rather than as `address:None`.
    #[test]
    fn a_row_without_a_port_prints_only_its_address() {
        let subject = tun_aux_subject_lines("node-a", "Main", "example.com", None);
        assert!(subject.contains("address  example.com\n"), "{subject}");
    }

    /// The confirmation names the channel's own port, and it separates the three things the modal is
    /// made of: the heading, the prose, and the keys.
    ///
    /// The last part is the maintainer's request — `Enter`/`Esc` used to end the paragraph, which made
    /// them read as the last sentence rather than as the thing to press. They are now a `hint` the
    /// renderer pins to the bottom, so the body must **not** carry them.
    #[test]
    fn the_confirmation_names_the_channel_and_the_keys() {
        let state = test_state();
        let Some(ModalState::TunAuxConfirm {
            title, body, hint, ..
        }) = Some(tun_aux_confirm_modal(
            &state,
            neko_domain::ServerId::new(),
            2083,
        ))
        else {
            panic!("the confirmation is its own variant");
        };
        assert_eq!(
            title, " AUX TUN: Confirmation ",
            "the verdict is the border title, TUN in capitals, as asked"
        );
        assert!(body.contains("Attempting TUN for server"), "{body}");
        assert!(body.contains("127.0.0.1:2083"), "{body}");
        assert!(
            !body.contains("Enter") && !body.contains("Esc"),
            "the keys belong to the footer, not to the prose: {body}"
        );
        assert!(hint.contains("Enter installs TUN"), "{hint}");
        assert!(hint.contains("Esc cancels"), "{hint}");
    }

    /// The two refusals are `Esc`-only, and their headings say so before the prose does: the answer
    /// (`Not applicable` / `Not available with zapret`) is the first line of the box.
    #[test]
    fn the_refusals_are_titled_and_esc_only() {
        use super::tun_aux_needs_aux_modal;

        let state = test_state();
        let Some(ModalState::TunAuxNeedsAux { title, body, hint }) = Some(tun_aux_needs_aux_modal(
            &state,
            neko_domain::ServerId::new(),
        )) else {
            panic!("the no-channel refusal is its own variant");
        };
        assert_eq!(title, " AUX TUN: Not applicable ");
        assert!(body.contains("no AUX channel"), "{body}");
        assert!(!body.contains("Esc"), "the key is in the footer: {body}");
        assert!(hint.contains("Esc"), "{hint}");
        assert!(
            !hint.contains("Enter"),
            "there is nothing to confirm: {hint}"
        );

        let Some(ModalState::TunAuxZapret { title, hint, .. }) = Some(tun_aux_zapret_modal(&state))
        else {
            panic!("the zapret refusal is its own variant");
        };
        assert_eq!(title, " AUX TUN: Not available with zapret ");
        assert!(hint.contains("Esc"), "{hint}");
    }

    /// With no strategy under the cursor the zapret refusal still refuses, and still says what to do:
    /// a modal that only said "not supported" would leave the user pressing the key again.
    #[test]
    fn the_zapret_refusal_points_at_the_cursor_and_the_exit() {
        let state = test_state();
        let Some(ModalState::TunAuxZapret { body, .. }) = Some(tun_aux_zapret_modal(&state)) else {
            panic!("the zapret refusal is its own variant");
        };
        assert!(body.contains("cannot exit through"), "{body}");
        assert!(body.contains("SOCKS"), "{body}");
    }

    /// `shift+o`'s confirmation names the channel it is about and keeps the keys in the footer
    /// (`ADR-0200`). The plane is named in the title and the prose: a modal that said "TUN" while the
    /// OS proxy moved would be worse than no modal, and the keys being the last sentence of the body
    /// is the shape the family spent a revision fixing.
    #[test]
    fn the_system_proxy_confirmation_names_the_channel_and_the_keys() {
        let state = test_state();
        let Some(ModalState::SystemProxyAuxConfirm {
            title, body, hint, ..
        }) = Some(system_proxy_aux_confirm_modal(
            &state,
            neko_domain::ServerId::new(),
            2081,
        ))
        else {
            panic!("the confirmation is its own variant");
        };
        assert_eq!(title, " AUX system proxy: Confirmation ");
        assert!(
            body.contains("Attempting system proxy for server"),
            "{body}"
        );
        assert!(body.contains("socks5 127.0.0.1:2081"), "{body}");
        assert!(
            !body.contains("Enter") && !body.contains("Esc"),
            "the keys belong to the footer, not to the prose: {body}"
        );
        assert!(hint.contains("Enter points the system proxy"), "{hint}");
        assert!(hint.contains("Esc cancels"), "{hint}");
    }

    /// The no-channel refusal is `Esc`-only and names both keys that create a channel: the answer is
    /// two keystrokes away, and a refusal that did not say so would be a dead end.
    #[test]
    fn the_system_proxy_refusal_names_the_keys_that_fix_it() {
        let state = test_state();
        let Some(ModalState::SystemProxyAuxNeedsAux { title, body, hint }) = Some(
            system_proxy_aux_needs_aux_modal(&state, neko_domain::ServerId::new()),
        ) else {
            panic!("the no-channel refusal is its own variant");
        };
        assert_eq!(title, " AUX system proxy: Not applicable ");
        assert!(body.contains("no AUX channel"), "{body}");
        assert!(body.contains("shift+<n>"), "{body}");
        assert!(body.ends_with("Then press `shift+o` again."), "{body}");
        assert!(!body.contains("Esc"), "the key is in the footer: {body}");
        assert!(hint.contains("Esc"), "{hint}");
        assert!(
            !hint.contains("Enter"),
            "there is nothing to confirm: {hint}"
        );
    }
}

/// The router check's damping, at the seam where a probe becomes something on screen.
///
/// The predicate the two callers read is `notify`, and what it gates changed with the strike rule: a
/// check that came back "no" is no longer a warning, it is a doubt, and only the probe that crosses
/// `ROUTER_UNAVAILABLE_STRIKES` is worth interrupting anyone for. These tests pin both halves — the
/// modal appears on the transition, and it appears only when the user is looking at the screen whose
/// rows would otherwise all look startable.
#[cfg(test)]
mod router_probe_tests {
    use super::{RouterCheck, apply_pending_router};
    use crate::state::{ROUTER_UNAVAILABLE_STRIKES, RouterProbe, test_state};

    /// A refusal, as the task composes it: the probe's answer plus the body the modal would show.
    fn refusal() -> RouterCheck {
        RouterCheck {
            probe: RouterProbe::Answered(neko_control::ZapretExitStatus {
                runtime: None,
                daemon: false,
                image: "nekotui-zapret-exit:latest".to_owned(),
                image_present: false,
                exits: Vec::new(),
                guidance: Some("install a container runtime".to_owned()),
            }),
            unavailable: Some("no container runtime".to_owned()),
        }
    }

    /// The reported defect end to end: three refusals in a row are what it takes to raise the warning.
    ///
    /// The first two probes leave the screen exactly as it was — no modal, no adopted status — which is
    /// the whole of the fix for a window that used to print the install recipes for a couple of seconds
    /// on a machine whose router never moved.
    #[test]
    fn the_warning_is_raised_by_the_third_refusal_and_not_before() {
        let mut state = test_state();
        for strike in 1..ROUTER_UNAVAILABLE_STRIKES {
            apply_pending_router(&mut state, Ok(refusal()), true);
            assert!(
                state.modal.is_none(),
                "probe {strike} is a doubt, not a warning"
            );
            assert!(state.zapret_exits.is_none(), "and it adopts nothing");
        }

        apply_pending_router(&mut state, Ok(refusal()), true);
        assert!(
            matches!(
                state.modal,
                Some(crate::state::ModalState::ZapretEngineUnavailable { .. })
            ),
            "the third refusal is the verdict"
        );
    }

    /// A silent probe — the timeout and the refusal that never came back — is a strike like any other.
    ///
    /// This is the half a `bool` could not express, and it is the one the reported machine hit: the
    /// probe spawns the runtime's CLI, so the shape of the failure is "nothing answered in time", not
    /// "the runtime said no". A check that returned no status at all used to be indistinguishable from
    /// one that was never run.
    #[test]
    fn a_probe_that_never_answered_still_counts() {
        let mut state = test_state();
        let silent = || RouterCheck {
            probe: RouterProbe::Silent,
            unavailable: Some("the container runtime did not answer".to_owned()),
        };
        for _ in 1..ROUTER_UNAVAILABLE_STRIKES {
            apply_pending_router(&mut state, Ok(silent()), true);
            assert!(state.modal.is_none());
        }
        apply_pending_router(&mut state, Ok(silent()), true);
        assert!(state.modal.is_some());
    }

    /// The periodic check follows the colour, and never interrupts.
    ///
    /// `notify` is false for it by design: the header's control is the whole of the notice owed to a
    /// user who is not looking at the strategy list, and a modal that appeared while they were reading
    /// something else would be the product taking the screen rather than using it.
    #[test]
    fn a_check_the_user_did_not_ask_for_raises_no_modal() {
        let mut state = test_state();
        for _ in 0..=ROUTER_UNAVAILABLE_STRIKES {
            apply_pending_router(&mut state, Ok(refusal()), false);
        }
        assert!(
            state.modal.is_none(),
            "the colour is the notice; the modal is for the view that is open"
        );
        assert_eq!(
            state.zapret_router_available(),
            Some(false),
            "and the colour still follows the verdict"
        );
    }
}

#[cfg(test)]
mod dns_gesture_tests {
    use super::{DnsFlash, describe_dns_line, dns_toggle_disables};
    use crate::state::{UiState, test_state};
    use neko_domain::{DnsSnapshot, DnsState};

    /// A state with the resolver in `state`, everything else at its default.
    fn with_state(state: DnsState) -> UiState {
        let mut ui = test_state();
        ui.set_dns(DnsSnapshot {
            state,
            ..DnsSnapshot::default()
        });
        ui
    }

    /// `Z` turns the resolver **off** in exactly the two states where the machine's DNS goes through
    /// us, and on in the other three.
    ///
    /// The `Degraded` row is the one worth pinning: it is the only state a user has to act on, and the
    /// only useful action is to turn it off — a `Z` that re-enabled it would be asking the same
    /// question of the same broken engine. `Ready` is the other half: the engine is up but nothing was
    /// applied, so the next `Z` must **retry the apply** rather than try to undo something that never
    /// happened.
    #[test]
    fn the_toggle_turns_off_only_what_is_actually_applied() {
        for state in [DnsState::On, DnsState::Degraded] {
            assert!(
                dns_toggle_disables(&with_state(state)),
                "{state:?} is applied, so the next Z must take it off"
            );
        }
        for state in [DnsState::Off, DnsState::Busy, DnsState::Ready] {
            assert!(
                !dns_toggle_disables(&with_state(state)),
                "{state:?} is not applied, so the next Z must enable"
            );
        }
    }

    /// The flash names the outcome the transaction **reached**, not the direction that was asked for.
    ///
    /// `Ready` is the row that matters: an enable that left the system resolver pointing at the
    /// provider is a success, and flashing "DNS resolver on" for it would send the user away believing
    /// their lookups go through a resolver that never sees them — the claim ADR-0037 forbids.
    #[test]
    fn the_flash_follows_the_reached_state_not_the_intent() {
        assert_eq!(DnsFlash::of(DnsState::On), DnsFlash::On);
        assert_eq!(DnsFlash::of(DnsState::Ready), DnsFlash::Ready);
        assert_eq!(DnsFlash::of(DnsState::Off), DnsFlash::Off);
        assert_eq!(DnsFlash::of(DnsState::Busy), DnsFlash::Off);
        assert_eq!(DnsFlash::of(DnsState::Degraded), DnsFlash::Off);
    }

    /// The `i` modal's resolver line names the facts a colour cannot, and never prints an empty
    /// coverage as `0/0`.
    #[test]
    fn the_info_line_names_the_diagnosis_and_hides_an_empty_coverage() {
        let off = describe_dns_line(&DnsSnapshot::default());
        assert!(off.contains("Off"), "{off}");
        assert!(off.contains("system resolver untouched"), "{off}");
        assert!(off.contains("none discovered"), "{off}");
        assert!(off.contains("canary not run"), "{off}");
        assert!(
            !off.contains("coverage"),
            "nothing was applied, so coverage would read as 'nothing is covered': {off}"
        );

        let on = describe_dns_line(&DnsSnapshot {
            state: DnsState::On,
            endpoint: Some(neko_domain::loopback_endpoint()),
            upstreams: vec!["tls://1.1.1.1".to_owned()],
            coverage: Some(neko_domain::DnsCoverage {
                applied: 2,
                total: 3,
            }),
            canary_ok: true,
            checked_at_ms: Some(1),
            last_incident: Some(neko_domain::DnsIncident {
                reason: neko_domain::DnsIncidentReason::UpstreamBlocked,
                detail: "the provider forged NXDOMAIN".to_owned(),
                at_ms: 1,
            }),
            ..DnsSnapshot::default()
        });
        assert!(on.contains("tls://1.1.1.1"), "{on}");
        assert!(on.contains("127.0.0.1:53"), "{on}");
        assert!(on.contains("canary pass"), "{on}");
        assert!(on.contains("coverage 2/3"), "{on}");
        assert!(
            on.contains("upstream_blocked"),
            "the diagnosis is the name, because that is what the user acts on: {on}"
        );
    }
}

/// The `w` key's three user-facing outcomes (`ADR-0116` removes the separate `W` catalogue window).
///
/// This module exists because of a maintainer report — "no notice when the group is enabled or
/// disabled" — and the code already set one. A report and the code disagreeing is a question only a
/// test can settle, and the first version of this module is what settled it: the notice was there,
/// but `w` toggled the *view* rather than the *presence*, so from the state `]` left behind it could
/// not put the group away at all and no state change happened for a notice to be about (M6).
///
/// The key moves one `bool` on the walk order, and these tests pin the three notices that answer its
/// outcomes. The WARP rows themselves stay in the ordinary group table; this module has no profile
/// catalogue view.
#[cfg(all(test, feature = "warp"))]
mod warp_notice_tests {
    use super::{warp_empty_notice, warp_hidden_notice, warp_shown_notice};

    /// Hiding says what happened **and** names the way back, which is the half a report about a
    /// missing notice is really about: a user who put the group away and cannot find it again has
    /// been told half of what they need.
    #[test]
    fn the_hidden_notice_names_the_way_back() {
        let notice = warp_hidden_notice();
        assert!(notice.contains("hidden"), "{notice}");
        assert!(
            notice.contains('w'),
            "the key that undoes it has to be in the sentence: {notice}"
        );
    }

    /// Showing counts the nodes it produced, because that number is the answer to the question the
    /// key raises — "did it have anything in it?" — and names the two keys the group's rows answer to.
    #[test]
    fn the_shown_notice_carries_the_count_and_the_keys() {
        let notice = warp_shown_notice(3);
        assert!(notice.contains('3'), "{notice}");
        assert!(notice.contains("Enter"), "{notice}");
        assert!(notice.contains('a'), "{notice}");
        assert!(
            warp_shown_notice(0).contains('0'),
            "an empty group says zero rather than going quiet"
        );
    }

    /// An empty catalogue is the one case where the group is asked for and cannot be shown, and the
    /// notice has to say that rather than "shown" — a fresh install pressing `w` and reading "shown"
    /// over an empty bar is the report this would otherwise repeat.
    #[test]
    fn the_empty_notice_names_the_key_that_fills_it() {
        let notice = warp_empty_notice();
        assert!(notice.contains("no WARP profiles"), "{notice}");
        assert!(
            notice.contains('a'),
            "the remedy is a key, so the sentence names it: {notice}"
        );
    }
}

/// The WARP transition's landing, which is the half of the non-blocking rework that can be tested
/// without a runtime.
///
/// `run_warp_intent` is the half that needs a live `Client`; what is pinned here is
/// [`apply_pending_warp`], and that is the half where a mistake is invisible: the task runs off the
/// render thread, so a result applied at the wrong moment, with the wrong severity, or without the
/// snapshot that came with it, produces an interface that disagrees with the backend and no error
/// anywhere.
///
/// There were four endings and there is one (`ADR-0112`, `ADR-0113`). The connect went first, and
/// with it the test that asserted a landed connect was silent *and* still landed its plan: the
/// silence was a property of the WARP-specific connect, and the connect is now the ordinary `Enter`,
/// whose landing is tested where the ordinary path is. The sweep's two endings went with the
/// WARP-specific tester: a `WGx`/`MASQUEx` node is tested by the ordinary `l`/`s`, whose result lands
/// through the ordinary tester's path. What is left is the create — and it is the one that answers
/// "the catalogue moved" rather than "something was said", which is why this function returns a
/// `bool` at all.
#[cfg(all(test, feature = "warp"))]
mod warp_transition_tests {
    use super::{WarpMessage, WarpOutcome, apply_pending_warp};
    use crate::state::{FlashSeverity, test_state};

    /// The create is the **only** ending that asks the caller for a re-read, and it lands the cursor
    /// on the node it made before it does.
    ///
    /// Both halves matter and they are asserted together: a create that reported "nothing moved"
    /// would leave the user's own keystroke invisible in the table, and one that placed no cursor
    /// would leave the row it just made unselected — the group would have grown and nothing on screen
    /// would say where.
    #[test]
    fn the_create_asks_for_a_re_read_and_lands_the_cursor_on_its_node() {
        let mut state = test_state();
        let row = neko_domain::ServerId::new();
        let reload = apply_pending_warp(
            &mut state,
            Ok(WarpOutcome {
                message: Some(WarpMessage::Added {
                    name: "one".to_owned(),
                    server_id: Some(row),
                }),
            }),
        );
        assert!(reload, "the catalogue grew, so the caller has to read it");
        assert_eq!(state.cursor_id, Some(row));
        let flash = state.flash.as_deref().expect("a create must say something");
        assert!(flash.contains("one"), "{flash}");
        assert_eq!(
            state.flash_severity,
            FlashSeverity::Success,
            "a create that worked is not an error"
        );
    }

    /// A create whose `ensure` failed still added the profile, so it still asks for the re-read: the
    /// row is what §11.3 heals on the next connect, and a caller told "nothing moved" would show a
    /// group that has not grown while the profile behind it exists.
    #[test]
    fn a_create_without_a_node_still_asks_for_the_re_read() {
        let mut state = test_state();
        let reload = apply_pending_warp(
            &mut state,
            Ok(WarpOutcome {
                message: Some(WarpMessage::Added {
                    name: "one".to_owned(),
                    server_id: None,
                }),
            }),
        );
        assert!(reload);
        assert_eq!(state.cursor_id, None, "there is no row to select");
    }

    /// A refusal from the create comes back **inside the modal**, with the settings the task carried
    /// back, and it asks for no re-read: nothing was created, so the catalogue is what it was.
    #[test]
    fn a_refused_create_reopens_the_modal_with_its_settings() {
        use crate::state::ModalState;
        use neko_domain::WarpTunnelKind;

        let mut state = test_state();
        let error = neko_domain::PublicError::new(
            neko_domain::ErrorCode::WarpTosRequired,
            "the terms were not accepted",
        );
        let reload = apply_pending_warp(
            &mut state,
            Ok(WarpOutcome {
                message: Some(WarpMessage::DeviceRefused {
                    error,
                    transport: WarpTunnelKind::Masque,
                    via: Some(2085),
                }),
            }),
        );
        assert!(!reload);
        let Some(ModalState::WarpAdd {
            transport,
            via,
            error,
            ..
        }) = state.modal.as_ref()
        else {
            panic!("the refusal has to reopen the modal it came from");
        };
        assert_eq!(
            *transport,
            WarpTunnelKind::Masque,
            "the chosen transport survives, which is the property the synchronous version got by not closing"
        );
        assert_eq!(*via, Some(2085), "and so does the chosen via port");
        assert!(
            error
                .as_deref()
                .is_some_and(|text| text.contains("Cloudflare")),
            "the refusal is shown inside the modal: {error:?}"
        );
    }
    /// A panel with one device and the given rows, ready for a key.
    fn panel(endpoints: Vec<neko_domain::WarpEndpointSummary>) -> crate::state::ModalState {
        crate::state::ModalState::WarpAdd {
            transport: neko_domain::WarpTunnelKind::WireGuard,
            via: None,
            field: 3,
            error: None,
            section: 1,
            devices: vec![neko_domain::WarpDeviceSummary {
                id: "row-1".to_owned(),
                name: "2de4 (WireGuard)".to_owned(),
                kind: neko_domain::WarpTunnelKind::WireGuard,
                device_id: "dev-2de4".to_owned(),
                created_at_ms: 0,
                last_used_at_ms: None,
            }],
            device_index: 0,
            devices_loaded: true,
            endpoints,
            endpoints_for: Some("row-1".to_owned()),
            endpoint_index: 0,
            bottom_row: 1,
            picking: false,
            busy: crate::state::WarpBusy::Idle,
            seed: 1,
            round: 0,
        }
    }

    fn endpoint(
        address: &str,
        colo: Option<&str>,
        latency: u32,
    ) -> neko_domain::WarpEndpointSummary {
        neko_domain::WarpEndpointSummary {
            address: address.to_owned(),
            port: 2408,
            colo: colo.map(str::to_owned),
            latency_ms: Some(latency),
            measured_at_ms: 0,
        }
    }

    /// A duplicate is a notice **over** the panel, and closing it puts the panel back ready for a
    /// key — not stuck in the `Accepting` state the refusal ended.
    #[test]
    fn a_duplicate_wraps_the_panel_and_leaves_it_ready() {
        use crate::state::{ModalState, WarpBusy};

        let mut state = test_state();
        state.modal = Some(panel(Vec::new()));
        if let Some(ModalState::WarpAdd { busy, .. }) = state.modal.as_mut() {
            *busy = WarpBusy::Accepting;
        }
        let reload = apply_pending_warp(
            &mut state,
            Ok(WarpOutcome {
                message: Some(WarpMessage::Duplicate {
                    message: "this device and endpoint already have a node".to_owned(),
                }),
            }),
        );
        assert!(!reload);
        let Some(ModalState::WarpNotice {
            title,
            message,
            previous,
        }) = &state.modal
        else {
            panic!("a duplicate is its own modal, as the maintainer asked");
        };
        assert!(title.contains("Duplicate"), "{title}");
        assert!(message.contains("already"), "{message}");
        let ModalState::WarpAdd { busy, .. } = previous.as_ref() else {
            panic!("the panel is the state underneath");
        };
        assert_eq!(*busy, WarpBusy::Idle);
    }

    /// A finished scan lands sorted, selects the best **desirable** row, and counts the round — so
    /// `n` resumes rather than repeating the batch.
    #[test]
    fn a_finished_scan_selects_the_best_desirable_endpoint() {
        use crate::state::{ModalState, WarpBusy};

        let mut state = test_state();
        state.status.warp_unwanted_colos = vec!["DME".to_owned()];
        state.modal = Some(panel(Vec::new()));
        let rows = vec![
            endpoint("8.6.112.1", Some("DME"), 5),
            endpoint("188.114.96.96", Some("ARN"), 90),
            endpoint("162.159.195.1", Some("WAW"), 20),
        ];
        apply_pending_warp(
            &mut state,
            Ok(WarpOutcome {
                message: Some(WarpMessage::Endpoints { endpoints: rows }),
            }),
        );
        let Some(ModalState::WarpAdd {
            endpoints,
            endpoint_index,
            bottom_row,
            round,
            busy,
            ..
        }) = &state.modal
        else {
            panic!("the panel stays open after a scan");
        };
        assert_eq!(
            endpoints
                .iter()
                .map(|row| row.address.as_str())
                .collect::<Vec<_>>(),
            ["162.159.195.1", "188.114.96.96", "8.6.112.1"],
            "a DME row at 5 ms is still below a desirable one at 90 ms"
        );
        assert_eq!(*endpoint_index, 0, "the top row is selected by default");
        assert_eq!(
            *bottom_row, 0,
            "the cursor stays on Scan: the list is entered through Select node"
        );
        assert_eq!(*round, 1);
        assert_eq!(*busy, WarpBusy::Idle);
    }
}

#[cfg(test)]
mod connect_intent_tests {
    use super::{ConnectIntent, is_warp_node};
    use crate::state::{ServerSort, test_state};
    use neko_domain::{
        GroupId, ProtocolKind, RequiredBackend, ServerId, ServerSummary, TestStatus,
    };
    use std::sync::Arc;

    fn row(id: ServerId, protocol: ProtocolKind) -> ServerSummary {
        ServerSummary {
            id,
            group_id: GroupId::new(),
            protocol,
            required_backend: RequiredBackend::SingBox,
            address: Arc::from("127.0.0.1"),
            port: 2408,
            name: Arc::from("node"),
            geo_country_code: None,
            geo_city: None,
            test_status: TestStatus::Unknown,
            latency_ms: None,
            speed_down_mbps: None,
            speed_up_mbps: None,
            traffic_up_total: 0,
            traffic_down_total: 0,
            sort_order: 0,
            search_key: Arc::from("node"),
            update_rev: 1,
            measured_via_chain: false,
            unencrypted: false,
            test_degree: None,
            colo: None,
        }
    }

    /// The predicate the notice is built from answers for the two WARP kinds and for nothing else —
    /// and the "nothing else" half is the load-bearing one, because a false positive would name a
    /// sidecar on every ordinary connect, and the notice is the only thing that explains the wait.
    #[test]
    fn only_the_two_warp_kinds_are_warp_nodes() {
        let mut state = test_state();
        let wireguard = ServerId::new();
        let masque = ServerId::new();
        let ordinary = ServerId::new();
        let absent = ServerId::new();
        state.catalog.replace(
            1,
            vec![
                row(wireguard, ProtocolKind::Wg),
                row(masque, ProtocolKind::Masque),
                row(ordinary, ProtocolKind::Vless),
            ],
            ServerSort::Original,
            None,
        );
        assert!(is_warp_node(&state, wireguard));
        assert!(is_warp_node(&state, masque));
        assert!(!is_warp_node(&state, ordinary));
        assert!(
            !is_warp_node(&state, absent),
            "an id the catalogue does not hold is not a WARP node"
        );
    }

    /// Every arm of a runtime move names the row it acts on, which is what lets the notice be
    /// written once rather than once per arm.
    #[test]
    fn every_intent_names_its_row() {
        let id = ServerId::new();
        assert_eq!(ConnectIntent::Primary(id).server(), id);
        assert_eq!(ConnectIntent::Aux { id, port: None }.server(), id);
        assert_eq!(
            ConnectIntent::Aux {
                id,
                port: Some(2081)
            }
            .server(),
            id
        );
        assert_eq!(ConnectIntent::Lan(id).server(), id);
        assert_eq!(ConnectIntent::DisconnectPrimary(id).server(), id);
    }
}

/// The intercepts the key handler raises before a connect (`§7.5` M-4, M-6, M-10).
///
/// Pure functions over `UiState`, so they are asked here the way the keys ask them — without a
/// client, a service or a terminal. What the *daemon* refuses (M-5, M-7) is not here at all: it
/// arrives as an error and is presented by `show_error`, which is the `R8` split these tests share.
#[cfg(test)]
mod chain_intercept_tests {
    use super::{aux_intercept, primary_switch_intercept, server_name_or, show_error};
    use crate::chain_view::ChainIntercept;
    use crate::state::{ServerSort, test_state};
    use neko_domain::{
        ChainSnapshot, ErrorCode, GroupId, ProtocolKind, PublicError, RequiredBackend, ServerId,
        ServerSummary, TestStatus,
    };
    use std::sync::Arc;

    /// A row for the catalogue, so the intercepts can name it.
    fn row(id: ServerId, group: GroupId, name: &str, protocol: ProtocolKind) -> ServerSummary {
        ServerSummary {
            id,
            group_id: group,
            protocol,
            required_backend: RequiredBackend::SingBox,
            address: Arc::from("edge.example.com"),
            port: 443,
            name: Arc::from(name),
            geo_country_code: None,
            geo_city: None,
            test_status: TestStatus::Unknown,
            latency_ms: None,
            speed_down_mbps: None,
            speed_up_mbps: None,
            traffic_up_total: 0,
            traffic_down_total: 0,
            sort_order: 0,
            search_key: Arc::from("key"),
            update_rev: 1,
            measured_via_chain: false,
            unencrypted: false,
            test_degree: None,
            colo: None,
        }
    }

    /// A state whose catalogue holds `rows` and whose chain is `chain`.
    ///
    /// The chain snapshot is the whole fixture: M-4 reads who carries the chain from
    /// `ChainSnapshot::primary`, which is set exactly when the chain is applied, so there is no
    /// second fact to keep in step.
    fn state_with(
        rows: &[(ServerId, &str, ProtocolKind)],
        chain: ChainSnapshot,
    ) -> crate::state::UiState {
        let group = GroupId::new();
        let mut state = test_state();
        state.catalog.replace(
            1,
            rows.iter()
                .map(|(id, name, protocol)| row(*id, group, name, *protocol))
                .collect(),
            ServerSort::Original,
            None,
        );
        state.runtime.chain = chain;
        state
    }

    /// A plan whose connections are `(id, holds_the_primary_role)` pairs.
    ///
    /// The conditional QUIC line reads the **plan** rather than the chain's applied members, so a test
    /// for it has to hold one.
    fn plan(connections: &[(ServerId, bool)]) -> neko_domain::DesiredRuntime {
        neko_domain::DesiredRuntime {
            generation: 2,
            profile_id: neko_domain::ProfileId::new(),
            socks_enabled: true,
            tun_enabled: false,
            tun_aux_port: None,
            connections: connections
                .iter()
                .map(|(server_id, primary)| neko_domain::RuntimeConnection {
                    group_id: GroupId::new(),
                    server_id: *server_id,
                    profile_id: neko_domain::ProfileId::new(),
                    socks_port: None,
                    primary: *primary,
                    share_lan: false,
                    parent_port: None,
                })
                .collect(),
            chain: None,
        }
    }

    /// M-4 fires only while the chain is **applied**, names both ends, and does not fire for the row
    /// that already holds the role.
    #[test]
    fn the_switch_prompt_fires_only_on_a_real_switch() {
        let current = ServerId::new();
        let other = ServerId::new();
        let rows = vec![
            (current, "Tokyo", ProtocolKind::Vless),
            (other, "Oslo", ProtocolKind::Vless),
        ];
        let applied = ChainSnapshot {
            intent: true,
            applied: true,
            primary: Some(current),
            members: Vec::new(),
            mega: Vec::new(),
        };

        let state = state_with(&rows, applied.clone());
        assert!(
            primary_switch_intercept(&state, current).is_none(),
            "the row that already holds the role is not a switch"
        );
        match primary_switch_intercept(&state, other) {
            Some(ChainIntercept::SwitchPrimary { id, from, to, .. }) => {
                assert_eq!(id, other);
                assert_eq!(from, "Tokyo");
                assert_eq!(to, "Oslo");
            }
            other => panic!("expected a switch prompt, got {other:?}"),
        }

        // The intent alone is not enough: with nothing applied there is no chain to re-point.
        let planned = state_with(
            &rows,
            ChainSnapshot {
                intent: true,
                ..ChainSnapshot::default()
            },
        );
        assert!(primary_switch_intercept(&planned, other).is_none());
    }

    /// M-10 fires on a QUIC row, once per session, and only when the row is being **added** — the
    /// same key removes a member, and a warning about a removal is a warning about nothing.
    #[test]
    fn the_quic_warning_fires_once_and_only_when_adding() {
        let id = ServerId::new();
        let rows = vec![(id, "Hy2", ProtocolKind::Hysteria2)];
        let intent = ChainSnapshot {
            intent: true,
            ..ChainSnapshot::default()
        };

        let state = state_with(&rows, intent.clone());
        assert_eq!(
            aux_intercept(&state, id, None),
            Some(ChainIntercept::QuicInChain { id, port: None }),
            "the first QUIC connect of the session warns"
        );

        // Answered — either way — the question is not asked again this session.
        let mut answered = state.clone();
        answered.chain_quic_warned.insert(id);
        assert_eq!(aux_intercept(&answered, id, None), None);

        // A row that is already a member is being **removed** by this key, not added.
        let mut member = state;
        member.runtime.desired = Some(neko_domain::DesiredRuntime {
            generation: 2,
            profile_id: neko_domain::ProfileId::new(),
            socks_enabled: true,
            tun_enabled: false,
            tun_aux_port: None,
            connections: vec![neko_domain::RuntimeConnection {
                group_id: GroupId::new(),
                server_id: id,
                profile_id: neko_domain::ProfileId::new(),
                socks_port: Some(2081),
                primary: false,
                share_lan: false,
                parent_port: None,
            }],
            chain: None,
        });
        assert_eq!(aux_intercept(&member, id, None), None);
    }

    /// An ordinary node is not warned about: the modal is about QUIC, and a warning on every connect
    /// is a warning nobody reads.
    #[test]
    fn an_ordinary_node_is_not_intercepted() {
        let id = ServerId::new();
        let state = state_with(
            &[(id, "VLESS", ProtocolKind::Vless)],
            ChainSnapshot {
                intent: true,
                ..ChainSnapshot::default()
            },
        );
        assert_eq!(aux_intercept(&state, id, Some(2081)), None);
    }

    /// With no chain intent at all, nothing is intercepted: chain's rules are chain's.
    #[test]
    fn without_an_intent_no_intercept_fires() {
        let id = ServerId::new();
        let state = state_with(
            &[(id, "Hy2", ProtocolKind::Hysteria2)],
            ChainSnapshot::default(),
        );
        assert_eq!(aux_intercept(&state, id, None), None);
        assert!(primary_switch_intercept(&state, id).is_none());
    }

    /// A name the catalogue does not hold falls back to a phrase rather than to an empty string: the
    /// catalogue lists the **current group**, so a Primary in another group is a real state.
    #[test]
    fn an_unnamed_row_falls_back_to_a_phrase() {
        let state = state_with(&[], ChainSnapshot::default());
        assert_eq!(
            server_name_or(&state, ServerId::new(), "the primary"),
            "the primary"
        );
    }

    /// A row that holds the **Primary** role is not an add, so M-10 does not fire for it.
    ///
    /// The daemon refuses that connect with M-9, and warning about the QUIC pairing first would be two
    /// modals for one press. The predicate is the plan model's own (`aux_key_intent`), which is the
    /// one the daemon asks (`R12`) — a hand-written `plan.aux().any(…)` would answer `false` here for
    /// the wrong reason and go on answering `false` when the two disagreed.
    #[test]
    fn a_row_holding_the_primary_role_is_not_warned_about_as_an_add() {
        let id = ServerId::new();
        let mut state = state_with(
            &[(id, "Hy2", ProtocolKind::Hysteria2)],
            ChainSnapshot {
                intent: true,
                ..ChainSnapshot::default()
            },
        );
        state.runtime.desired = Some(plan(&[(id, true)]));
        assert_eq!(
            aux_intercept(&state, id, None),
            None,
            "the daemon refuses this connect, so there is nothing to warn about first"
        );
    }

    /// M-4's conditional line: the pairing is the **new** primary and the AUX members the chain will
    /// carry, so the verdict follows the row under the cursor rather than the row being replaced.
    #[test]
    fn the_switch_prompt_carries_the_quic_verdict_for_the_new_primary() {
        let current = ServerId::new();
        let other = ServerId::new();
        let aux = ServerId::new();
        let rows = vec![
            (current, "Tokyo", ProtocolKind::Vless),
            (other, "Oslo", ProtocolKind::Hysteria2),
            (aux, "Lima", ProtocolKind::Tuic),
        ];
        let applied = ChainSnapshot {
            intent: true,
            applied: true,
            primary: Some(current),
            members: vec![neko_domain::ChainMember {
                server: aux,
                port: 2081,
            }],
            mega: Vec::new(),
        };
        let mut state = state_with(&rows, applied);
        state.runtime.desired = Some(plan(&[(current, true), (aux, false)]));

        match primary_switch_intercept(&state, other) {
            Some(ChainIntercept::SwitchPrimary { quic_over_quic, .. }) => assert!(
                quic_over_quic,
                "a Hysteria2 primary over a TUIC AUX is the pairing"
            ),
            other => panic!("expected a switch prompt, got {other:?}"),
        }

        // A QUIC row with no AUX behind it is not the pairing, so the line stays away — the same
        // verdict M-2 would reach for the same plan.
        let mut state = state_with(&rows, applied_for(current, Vec::new()));
        state.runtime.desired = Some(plan(&[(current, true)]));
        match primary_switch_intercept(&state, other) {
            Some(ChainIntercept::SwitchPrimary { quic_over_quic, .. }) => assert!(
                !quic_over_quic,
                "a QUIC primary with no AUX is not QUIC over QUIC"
            ),
            other => panic!("expected a switch prompt, got {other:?}"),
        }
    }

    /// An applied chain snapshot carried by `primary`.
    fn applied_for(primary: ServerId, members: Vec<ServerId>) -> ChainSnapshot {
        ChainSnapshot {
            intent: true,
            applied: true,
            primary: Some(primary),
            members: members
                .into_iter()
                .enumerate()
                .map(|(index, server)| neko_domain::ChainMember {
                    server,
                    port: 2081 + u16::try_from(index).expect("a test has fewer than 16 members"),
                })
                .collect(),
            mega: Vec::new(),
        }
    }

    /// The daemon's two chain refusals become the two modals the handbook names, and every other
    /// error keeps the ordinary error modal (`R8`: the daemon decides, the interface presents).
    #[test]
    fn the_daemons_chain_refusals_become_their_modals() {
        let mut state = test_state();
        show_error(
            &mut state,
            PublicError::new(ErrorCode::ChainRequiresPrimary, "connect the primary first"),
        );
        assert!(
            matches!(
                state.modal,
                Some(crate::state::ModalState::ChainIntercept(
                    ChainIntercept::AuxNeedsPrimary
                ))
            ),
            "the fail-closed refusal becomes M-5: {:?}",
            state.modal
        );

        let mut state = test_state();
        show_error(
            &mut state,
            PublicError::new(
                ErrorCode::ChainUnsupportedProtocol,
                "VLESS cannot be used through a chain",
            )
            .detail("this node needs a backend the chain does not carry"),
        );
        match state.modal {
            Some(crate::state::ModalState::ChainIntercept(ChainIntercept::Unsupported {
                reason,
            })) => assert_eq!(
                reason, "this node needs a backend the chain does not carry",
                "the block's own sentence travels into the modal"
            ),
            other => panic!("expected M-7, got {other:?}"),
        }

        // `M-9`: the third refusal the daemon owns, and the same rule — its sentence is the body.
        let mut state = test_state();
        show_error(
            &mut state,
            PublicError::new(
                ErrorCode::AuxMatchesPrimary,
                "this server is the primary connection",
            )
            .detail("A chain of one server gives no benefit."),
        );
        match state.modal {
            Some(crate::state::ModalState::ChainIntercept(ChainIntercept::AuxIsPrimary {
                reason,
            })) => assert_eq!(
                reason, "A chain of one server gives no benefit.",
                "the daemon's own sentence travels into the modal"
            ),
            other => panic!("expected M-9, got {other:?}"),
        }

        // Anything else is still an ordinary error, with the detail appended.
        let mut state = test_state();
        show_error(
            &mut state,
            PublicError::new(ErrorCode::PortBusy, "port 2081 is busy")
                .detail("held by a container"),
        );
        match state.modal {
            Some(crate::state::ModalState::Error { message }) => {
                assert!(message.contains("port 2081 is busy"), "{message}");
                assert!(message.contains("held by a container"), "{message}");
            }
            other => panic!("expected an ordinary error modal, got {other:?}"),
        }
    }
}

/// The snapshot layer's key handling, guards and outcome rule (snapshot handbook §13.3, §13.7, §16.6).
#[cfg(test)]
mod layer_key_tests {
    use super::*;
    use crate::state::{ZapretControl, test_state};

    fn running_restore() -> neko_domain::OperationSnapshot {
        neko_domain::OperationSnapshot {
            id: neko_domain::OperationId::new(),
            kind: OperationKind::LayerRestore,
            state: OperationState::Running,
            scope: None,
            completed: 1,
            total: Some(6),
            message: None,
            error: None,
            test_progress: None,
        }
    }

    /// §13.7: `Finished` **with** an error is red; without one it is green. A partial restore is the
    /// first shape, and reading the state alone would paint it green.
    #[test]
    fn finished_with_error_is_error_severity() {
        let mut operation = running_restore();
        operation.state = OperationState::Finished;
        assert_eq!(operation_flash_severity(&operation), FlashSeverity::Success);
        operation.error = Some(neko_domain::PublicError::new(
            neko_domain::ErrorCode::LayerPartial,
            "restored in part",
        ));
        assert_eq!(operation_flash_severity(&operation), FlashSeverity::Error);

        let mut failed = running_restore();
        failed.state = OperationState::Failed;
        assert_eq!(operation_flash_severity(&failed), FlashSeverity::Error);
        let mut cancelled = running_restore();
        cancelled.state = OperationState::Cancelled;
        assert_eq!(operation_flash_severity(&cancelled), FlashSeverity::Neutral);
    }

    /// `UI-1`: while a restore runs the mutating keys are refused, and the refusal is announced.
    #[test]
    fn refuse_while_restore_running_for_all_mutating_keys() {
        let mut state = test_state();
        let pending = PendingWork::default();
        assert!(
            !refuse_while_switching(&mut state, &pending),
            "an idle machine refuses nothing"
        );
        state.status.operations.push(running_restore());
        assert!(state.layer_restore_running());
        assert!(refuse_while_switching(&mut state, &pending));
        assert!(
            state
                .flash
                .as_deref()
                .is_some_and(|notice| notice.contains("restore")),
            "the refusal is said out loud: {:?}",
            state.flash
        );
    }

    /// `UI-2`/`F-17`: quitting is refused in embedded mode while a restore runs, and allowed in
    /// daemon mode — where the daemon finishes the transaction without the interface.
    #[test]
    fn quit_refused_in_embedded_while_restore_running() {
        let mut state = test_state();
        state.status.operations.push(running_restore());
        state.mode = neko_domain::BackendMode::Embedded;
        assert!(quit_refused(&state));
        state.mode = neko_domain::BackendMode::Daemon;
        assert!(
            !quit_refused(&state),
            "a daemon carries the restore to its end without us"
        );
        state.mode = neko_domain::BackendMode::Embedded;
        state.status.operations.clear();
        assert!(!quit_refused(&state), "nothing is running");
    }

    /// `§13.1`/`F-16`: `Esc` finds the running restore and nothing else. Whether it may still be
    /// cancelled is the daemon's answer, which arrives as the refusal of the cancel call.
    #[test]
    fn esc_cancels_restore_only_before_applying() {
        let mut state = test_state();
        assert_eq!(running_layer_restore_operation(&state), None);
        let operation = running_restore();
        let id = operation.id;
        state.status.operations.push(operation);
        assert_eq!(running_layer_restore_operation(&state), Some(id));
        // A terminal operation is not a candidate: there is nothing left to cancel.
        state.status.operations[0].state = OperationState::Finished;
        assert_eq!(running_layer_restore_operation(&state), None);
        // And an operation of another kind is never a candidate.
        state.status.operations[0].state = OperationState::Running;
        state.status.operations[0].kind = OperationKind::LatencyTest;
        assert_eq!(running_layer_restore_operation(&state), None);
    }

    /// `UI-4`: the first confirmation closes the modal, so a second `Enter` has nothing to confirm.
    ///
    /// The remote client is pointed at a closed port on purpose: the call is **spawned**, not awaited,
    /// so the assertion is about the modal and the slot — which is exactly the state the double press
    /// has to find.
    #[tokio::test]
    async fn double_confirm_is_ignored() {
        let client = neko_api::Client::Remote(
            neko_api::RemoteClient::new("http://127.0.0.1:1".to_owned(), "t".to_owned())
                .expect("a client is buildable"),
        );
        let rt = tokio::runtime::Handle::current();
        let mut state = test_state();
        state.modal = Some(ModalState::LayerSaveConfirm {
            body: "replace?".to_owned(),
        });
        let mut pending = PendingWork::default();
        let key = crossterm::event::KeyEvent::new(
            crossterm::event::KeyCode::Enter,
            crossterm::event::KeyModifiers::NONE,
        );
        assert!(
            handle_modal_key(&client, &rt, &mut state, &mut pending, key).expect("handled"),
            "the modal took the key"
        );
        assert!(
            state.modal.is_none(),
            "the modal closed on the first confirm"
        );
        assert!(
            pending.layer.is_some(),
            "the capture was handed to the runtime"
        );
        assert!(
            !handle_modal_key(&client, &rt, &mut state, &mut pending, key).expect("declined"),
            "the second Enter finds no modal"
        );
    }

    /// `§16.5`/`§13.3 UI-5`: a daemon that does not declare the capability hides the feature, so the
    /// keys are not advertised and cannot appear to do nothing.
    ///
    /// An older daemon says nothing at all — it simply answers without the key — which is why the
    /// capability, rather than the minor version, is what the interface reads.
    #[test]
    fn old_daemon_without_capability_hides_layer_ui() {
        let mut state = test_state();
        state.status.info.capabilities.push("layer".to_owned());
        assert!(state.layer_capable(), "a current daemon declares it");
        state
            .status
            .info
            .capabilities
            .retain(|capability| capability != "layer");
        assert!(
            !state.layer_capable(),
            "an older daemon's silence must hide the button and the keys"
        );
    }

    /// `§16.6`/`§13.5`, `§13.6`: the four modal texts carry what their templates require.
    ///
    /// The handbook's templates are written in Russian; every other string this interface prints is
    /// English, so the texts are English too (`ADR-0141`, deviation 7). What is therefore asserted is
    /// the **content** each template demands:
    ///
    /// * "no snapshot" names the key that saves;
    /// * "replace?" prints *both* states, the saved one and the one that would replace it;
    /// * the restore confirmation asks `Continue?` when nothing is skipped, and — when something is —
    ///   names every skipped element **and its reason** before asking to restore the rest;
    /// * a refusal is one sentence that names what the user can do about it.
    #[test]
    fn layer_texts_match_templates() {
        let none = crate::layer_view::no_snapshot_body();
        assert!(
            none.contains("Shift+F"),
            "the template's one instruction: {none}"
        );
        assert!(none.to_lowercase().contains("no snapshot"), "{none}");

        let state = test_state();
        let saved = neko_domain::LayerSummary {
            saved_at_ms: 1_700_000_000_000,
            profile_name_hint: "Default".to_owned(),
            primary_name_hint: Some("edge".to_owned()),
            aux_count: 2,
            zapret_count: 1,
            chain: true,
            socks: true,
            tun: false,
            system_proxy: false,
            saved_running: 3,
            saved_planned: 3,
        };
        let confirm = crate::layer_view::save_confirm_body(&saved, &state.runtime);
        assert!(
            confirm.starts_with("SAVING: STATE > DB\n\n"),
            "the header says which way the write goes: {confirm}"
        );
        assert!(
            confirm.contains(&crate::layer_view::summary_line(&saved)),
            "the replace prompt prints what was saved: {confirm}"
        );
        assert!(
            confirm.contains(&crate::layer_view::current_line(&state.runtime)),
            "and what would replace it: {confirm}"
        );

        let skipped = neko_domain::Skipped::Aux {
            name_hint: "node".to_owned(),
            group_hint: "servers".to_owned(),
            reason: neko_domain::SkipReason::ServerGone,
        };
        let mut plan = neko_domain::RestorePlan {
            profile_id: neko_domain::ProfileId::new(),
            socks: true,
            tun: false,
            tun_slot: None,
            tun_mega_slot: None,
            system_proxy: false,
            chain: neko_domain::ChainOutcome::Off,
            primary: None,
            aux: Vec::new(),
            mega: Vec::new(),
            zapret: Vec::new(),
            tier_armed: false,
            skipped: vec![skipped.clone()],
            warnings: Vec::new(),
        };
        let preview = |plan: neko_domain::RestorePlan| neko_domain::LayerPreview {
            summary: saved.clone(),
            expected_generation: 0,
            verdict: neko_domain::RestoreVerdict::Ready(plan),
        };

        // The partial prompt is the one that matters: a restore that drops half the snapshot without
        // saying which half, and why, is the silent surprise §8 exists to prevent.
        let partial = crate::layer_view::restore_confirm_body(&preview(plan.clone()));
        assert!(
            partial.starts_with("RESTORING: DB > STATE\n\n"),
            "the header says which way the read goes: {partial}"
        );
        assert!(
            partial.contains(&crate::layer_view::skipped_name(&skipped)),
            "the element is named: {partial}"
        );
        assert!(
            partial.contains(&crate::layer_view::reason_text(&skipped)),
            "and so is its reason: {partial}"
        );
        assert!(partial.contains("Restore the rest"), "{partial}");

        plan.skipped.clear();
        let complete = crate::layer_view::restore_confirm_body(&preview(plan));
        assert!(complete.contains("Continue?"), "{complete}");
        assert!(!complete.contains('•'), "nothing is skipped: {complete}");

        // Every refusal names an action, and the profile mismatch names both profiles.
        for refusal in [
            neko_domain::RestoreRefusal::UnknownSchema { found: 21 },
            neko_domain::RestoreRefusal::CorruptLayer {
                reason: "bad json".to_owned(),
            },
            neko_domain::RestoreRefusal::PrimaryMissingForChain {
                name_hint: "edge".to_owned(),
            },
        ] {
            let sentence = crate::layer_view::refusal_sentence(&refusal);
            assert!(!sentence.is_empty(), "{refusal:?}");
            let body = crate::layer_view::refusal_body(&refusal);
            assert!(body.contains(&sentence), "{body}");
        }
    }

    /// **`ADR-0149`: a restore is one transaction, so the raw tier does not answer "off" from the
    /// transaction's own stop.**
    ///
    /// The restore's preparation stops every exit as its opening move and raises them again through
    /// the container placement, which writes the store row and emits nothing (`ADR-0041`). The single
    /// event the window therefore carries says `Idle`, and reading it as an answer is the reported
    /// flicker: the control goes white and the virtual group leaves the walk for the whole restore,
    /// then comes back.
    #[test]
    fn a_running_restore_holds_the_tier_it_is_rewriting() {
        let mut state = test_state();
        // The tier is steering when the transaction opens — the case the report describes.
        state.zapret.status = neko_domain::ZapretEngineStatus::Running;
        assert!(state.zapret_enabled(), "the premise");
        let mut operation = running_restore();
        upsert_operation(&mut state, operation.clone());
        assert!(
            state.restore_tier_hold,
            "the hold is taken from the tier's answer as the transaction opens, before it touches one"
        );

        // What the transaction's preparation reports, and all it ever reports.
        state.zapret.status = neko_domain::ZapretEngineStatus::Idle;
        assert!(
            state.zapret_enabled(),
            "the report: the control is white and the group is gone mid-restore"
        );
        assert!(
            state.zapret_entry_present(),
            "the virtual group does not leave the walk for the length of a transaction"
        );
        assert_eq!(
            state.zapret_control(),
            ZapretControl::Armed,
            "blue, because *on and waiting* is what a transaction in flight is; purple would claim \
             traffic is steering over exits that are down"
        );

        // The transaction ends: the hold is dropped and the read-back lands the truth.
        operation.state = OperationState::Finished;
        upsert_operation(&mut state, operation);
        assert!(
            !state.restore_tier_hold,
            "the hold is not carried past the end"
        );
        assert!(
            !state.zapret_enabled(),
            "with the tier genuinely off once it is over, it reads off again"
        );
        assert_eq!(state.zapret_control(), ZapretControl::Off);
    }

    /// ...and the hold is never taken for a tier that was **off**. Claiming "on and waiting" over a
    /// restore whose snapshot leaves the tier off would be the same falsehood in the other
    /// direction, which is why the tier's answer at the opening is what is remembered.
    #[test]
    fn the_hold_is_not_taken_for_a_tier_that_was_off() {
        let mut state = test_state();
        assert!(!state.zapret_enabled(), "the premise");
        upsert_operation(&mut state, running_restore());
        assert!(!state.restore_tier_hold);
        assert!(!state.zapret_enabled());
        assert_eq!(state.zapret_control(), ZapretControl::Off);
    }
}

#[cfg(test)]
mod group_manager_tests {
    use super::*;
    use crate::state::{GroupRef, GroupSort, test_state};
    use neko_domain::{GroupId, ZapretEngineSnapshot, ZapretEngineStatus};

    fn group(name: &str, server_count: u32, warp_label: bool) -> GroupSummary {
        GroupSummary {
            id: GroupId::new(),
            name: name.to_owned(),
            kind: GroupKind::Manual,
            revision: 0,
            server_count,
            zapret_strategy_count: 0,
            traffic_up_total: 0,
            traffic_down_total: 0,
            last_update_at_ms: None,
            last_error: None,
            warp_label,
            last_test_at_ms: None,
            last_test_kind: None,
            subscription_valid: None,
            last_opened_at_ms: None,
        }
    }

    /// Deliberately not alphabetical: `Zeta` before `alpha` before `Default`, so a read that goes
    /// through `groups` instead of the walk order cannot agree with one that does not.
    fn state() -> UiState {
        let mut state = test_state();
        state.groups = vec![
            group("Zeta", 3, false),
            group("alpha", 10, false),
            group("Default", 1, false),
            group("WARP", 2, true),
        ];
        state.status.current_group_id = Some(state.groups[2].id);
        state
    }

    fn armed(state: &mut UiState) {
        state.zapret = ZapretEngineSnapshot {
            status: ZapretEngineStatus::Armed,
            ..ZapretEngineSnapshot::default()
        };
    }

    /// The defect this module exists for: the cursor is a position in the walk order, and a
    /// `groups` index is not one. Sorted by name the list reads `WARP, Default, alpha, Zeta`
    /// (`WARP` partitioned to the front, `Default` pinned) while `groups` reads
    /// `Zeta, alpha, Default, WARP` — so every position names a different group, and position 0 is
    /// the row `D` used to get wrong.
    #[test]
    fn the_cursor_reads_the_walk_order_and_not_the_database_slot() {
        let mut state = state();
        state.group_sort = GroupSort::NameAsc;

        assert_eq!(
            manager_group(&state, 0).map(|group| group.name),
            Some("WARP".to_owned()),
            "position 0 is the row the modal draws: `groups[3]`, not `groups[0]`"
        );
        assert_eq!(
            manager_group(&state, 1).map(|group| group.name),
            Some("Default".to_owned()),
            "the pinned row, which is `groups[2]`"
        );
        assert_eq!(
            manager_group(&state, 3).map(|group| group.name),
            Some("Zeta".to_owned()),
            "the last position is `groups[0]` — the row the old read asked about deleting"
        );
        assert_eq!(
            state.groups[0].name, "Zeta",
            "so the database slot and the cursor position disagree at every row"
        );
    }

    /// Hiding the `WARP` group makes the walk **one shorter than `groups`**, and the cursor's wrap
    /// count used to be `groups.len() + offset` — so it could wrap onto a row no group is drawn
    /// for, leaving `D` and `e` with nothing to act on and no error to show.
    #[test]
    fn a_hidden_warp_group_shortens_the_walk_below_the_database_count() {
        let mut state = state();
        state.set_warp_hidden(true);

        assert_eq!(state.groups.len(), 4, "the group is still in `groups`");
        assert_eq!(
            state.group_count(),
            3,
            "but not in the walk, so the last position is 2"
        );
        assert_eq!(
            manager_group(&state, 2).map(|group| group.name),
            Some("Default".to_owned()),
            "the third row is the last one"
        );
        assert_eq!(
            manager_group(&state, 3).map(|group| group.name),
            None,
            "and the fourth position, which the old wrap count allowed, holds nothing"
        );
    }

    /// The virtual entry is a view with no row behind it, so it is not a `Real` and has nothing to
    /// delete — but `D` must still answer with something, and that answer names `z`.
    #[test]
    fn the_virtual_zapret_entry_is_refused_and_the_refusal_names_z() {
        let mut state = state();
        armed(&mut state);
        assert!(state.zapret_entry_present());
        assert_eq!(manager_group_ref(&state, 0), Some(GroupRef::Zapret));
        assert_eq!(
            manager_group(&state, 0).map(|group| group.name),
            None,
            "it holds no stored group"
        );

        let (title, body) = group_delete_refusal(&state, 0).expect("the refusal");
        assert!(title.contains("Zapret"), "{title}");
        assert!(body.contains("press z"), "the body names the key: {body}");
    }

    /// The `WARP` group is a real, deletable-looking row, and deleting it would drop the tunnels
    /// rather than switch WARP off. The refusal says what to press instead.
    #[test]
    fn the_warp_group_is_refused_and_the_refusal_names_w() {
        let state = state();
        let position = state
            .group_ref_position(GroupRef::Real(3))
            .expect("the WARP group is in the walk");

        let (title, body) = group_delete_refusal(&state, position).expect("the refusal");
        assert!(title.contains("WARP"), "{title}");
        assert!(body.contains("WARP"), "and names the group: {body}");
        assert!(body.contains("press w"), "the body names the key: {body}");
        assert!(
            !body.contains("press z"),
            "and not the raw tier's key: {body}"
        );
    }

    /// The safeguard must not fire on an ordinary group, or `D` would refuse everything.
    #[test]
    fn an_ordinary_group_is_not_refused() {
        let state = state();
        for stored in [0, 1, 2] {
            let position = state
                .group_ref_position(GroupRef::Real(stored))
                .expect("in the walk");
            assert_eq!(
                group_delete_refusal(&state, position),
                None,
                "{} is deletable",
                state.groups[stored].name
            );
        }
        assert_eq!(group_delete_refusal(&state, 99), None, "past the end");
    }
}

/// The Share modal's gestures (`nekotui-lan-share-implementation-handbook-v1.md` §5, §9.3, §9.4,
/// §10.2, `D-03`, `D-07`).
///
/// These are the assertions a value test cannot make: which surface a refusal lands on, whether `Esc`
/// can ever change sharing, and whether the stop key states an absolute intent. They drive the real
/// key handler and the real request path, against a `Client` whose remote end is a closed port — the
/// point being that nothing here depends on a backend answering. A request that is *started* is
/// observable in the pending slot, and that is what is asserted; what the backend would answer is the
/// control crate's business, tested there.
/// The live-group question `w`/`z` asks before anything is torn down (`ADR-0252`).
#[cfg(all(test, feature = "warp"))]
mod group_close_tests {
    use super::*;
    use crate::state::{ModalState, test_state};
    use crossterm::event::{KeyEvent, KeyModifiers};
    use neko_domain::{
        GroupId, GroupKind, GroupSummary, ProfileId, RuntimeConnection, RuntimeStatus,
        ZapretEngineSnapshot, ZapretEngineStatus,
    };

    /// A client whose remote end refuses everything: none of the paths below reaches a backend.
    fn closed_client() -> Client {
        Client::Remote(
            neko_api::RemoteClient::new("http://127.0.0.1:1".to_owned(), "t".to_owned())
                .expect("a remote client to a closed port"),
        )
    }

    fn key(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::NONE)
    }

    fn live_tier(state: &mut UiState) {
        state.zapret = ZapretEngineSnapshot {
            status: ZapretEngineStatus::Armed,
            ..ZapretEngineSnapshot::default()
        };
    }

    /// `z` on a live tier opens the three-answer question. Hiding keeps it armed and out of the
    /// walk; `z` reveals it; a third `z` asks again and `3` cancels. The reported defect was a
    /// hide that nobody could undo, so the reveal is asserted as part of the same gesture.
    #[test]
    fn z_asks_before_closing_a_live_tier_and_hides_only_when_chosen() {
        // A plain test with its own runtime: `z` refreshes the engine snapshot through
        // `Handle::block_on`, which a `#[tokio::test]` thread must not do.
        let runtime = tokio::runtime::Runtime::new().expect("a runtime");
        let rt = runtime.handle().clone();
        let client = closed_client();
        let mut state = test_state();
        live_tier(&mut state);
        let mut pending = PendingWork::default();

        perform_action(&client, &rt, &mut state, &mut pending, Action::Zapret)
            .expect("the question is a local decision");
        assert!(matches!(
            state.modal,
            Some(ModalState::GroupClose {
                group_id: None,
                cursor: 0,
                ..
            })
        ));

        handle_modal_key(&client, &rt, &mut state, &mut pending, key(KeyCode::Down))
            .expect("the cursor moves");
        assert!(matches!(
            state.modal,
            Some(ModalState::GroupClose { cursor: 1, .. })
        ));
        handle_modal_key(&client, &rt, &mut state, &mut pending, key(KeyCode::Enter))
            .expect("hide is local");

        assert!(state.modal.is_none());
        assert!(state.zapret_hidden);
        assert_eq!(
            state.zapret.status,
            ZapretEngineStatus::Armed,
            "hide only: the tier was not stopped"
        );
        assert!(!state.zapret_entry_present());

        // `z` is the way back to a hidden live entry.
        perform_action(&client, &rt, &mut state, &mut pending, Action::Zapret)
            .expect("revealing is local");
        assert!(!state.zapret_hidden);
        assert!(state.zapret_entry_present());
        assert!(state.modal.is_none(), "revealing is not a toggle");

        // A second `z` asks again; the cancel answer leaves everything as it was.
        perform_action(&client, &rt, &mut state, &mut pending, Action::Zapret)
            .expect("the question is local");
        handle_modal_key(
            &client,
            &rt,
            &mut state,
            &mut pending,
            key(KeyCode::Char('3')),
        )
        .expect("cancel is local");
        assert!(state.modal.is_none());
        assert!(!state.zapret_hidden);
        assert_eq!(state.zapret.status, ZapretEngineStatus::Armed);
    }

    /// `w` over a group that is **carrying a connection** asks instead of hiding (`ADR-0252`).
    ///
    /// The group's row count is deliberately irrelevant: two stored nodes that were never connected
    /// are a group with nothing to disconnect, and confirming there would be modal fatigue. Only the
    /// plan decides.
    #[tokio::test]
    async fn w_asks_only_when_the_group_carries_a_connection() {
        let rt = tokio::runtime::Handle::current();
        let client = closed_client();
        let mut state = test_state();
        let group_id = GroupId::new();
        state.groups = vec![GroupSummary {
            id: group_id,
            name: "WARP".to_owned(),
            kind: GroupKind::Manual,
            revision: 0,
            server_count: 2,
            zapret_strategy_count: 0,
            traffic_up_total: 0,
            traffic_down_total: 0,
            last_update_at_ms: None,
            last_error: None,
            warp_label: true,
            last_test_at_ms: None,
            last_test_kind: None,
            subscription_valid: None,
            last_opened_at_ms: None,
        }];
        state.status.current_group_id = Some(group_id);
        let mut pending = PendingWork::default();

        // No connection in the plan: this is the old hide path, which needs a catalogue read. The
        // assertion is that no question is raised, because there is nothing to tear down.
        assert!(
            super::group_has_plan_connection(&state, group_id) == false,
            "the premise: two rows, none connected"
        );

        state.runtime.desired = Some(neko_domain::DesiredRuntime {
            generation: 1,
            profile_id: ProfileId::new(),
            socks_enabled: true,
            tun_enabled: false,
            tun_aux_port: None,
            connections: vec![RuntimeConnection {
                group_id,
                server_id: neko_domain::ServerId::new(),
                profile_id: ProfileId::new(),
                socks_port: None,
                primary: true,
                share_lan: false,
                parent_port: None,
            }],
            chain: None,
        });
        state.runtime.applied.slots.primary = RuntimeStatus::Running;

        perform_action(&client, &rt, &mut state, &mut pending, Action::WarpGroup)
            .expect("the question is a local decision");
        assert!(matches!(
            state.modal,
            Some(ModalState::GroupClose {
                group_id: Some(id),
                cursor: 0,
                ..
            }) if id == group_id
        ));

        // Cancel leaves the group visible and untouched.
        handle_modal_key(
            &client,
            &rt,
            &mut state,
            &mut pending,
            key(KeyCode::Char('3')),
        )
        .expect("cancel is local");
        assert!(state.modal.is_none());
        assert!(!state.warp_hidden);
    }
}

#[cfg(test)]
mod share_gesture_tests {
    use super::*;
    use crate::state::{ModalState, ShareState, test_state};
    use crossterm::event::{KeyEvent, KeyModifiers};
    use neko_domain::{AppliedConnection, RuntimeStatus, ServerId};

    /// A client whose remote end refuses everything, so no test here waits on a backend.
    fn client() -> Client {
        Client::Remote(
            neko_api::RemoteClient::new("http://127.0.0.1:1".to_owned(), "t".to_owned())
                .expect("a remote client to a closed port"),
        )
    }

    /// A state that offers the feature, with one applied, ready, unshared connection.
    fn shareable() -> (UiState, ServerId) {
        let id = ServerId::new();
        let mut state = test_state();
        state
            .status
            .info
            .capabilities
            .push(neko_domain::CAP_LAN_SHARE.to_owned());
        state.runtime.applied.slots.primary = RuntimeStatus::Running;
        state
            .runtime
            .observed
            .slots
            .push(neko_domain::ObservedSlot {
                slot: neko_domain::RuntimeSlot::Primary,
                pid: Some(1),
                ready: true,
            });
        state.runtime.applied.connections = vec![AppliedConnection {
            server_id: id,
            socks_addr: "0.0.0.0:2080".parse().expect("a literal address"),
            primary: true,
            share_lan: false,
        }];
        state.modal = Some(ModalState::Share(ShareState {
            addresses: vec![neko_platform::net::LanInterface {
                name: "en0".to_owned(),
                address: "192.168.3.2".parse().expect("a literal address"),
                prefix_len: 24,
            }],
            ..ShareState::default()
        }));
        (state, id)
    }

    fn key(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::NONE)
    }

    /// `n` opens the modal on the main screen and from the `m` window, and is refused without the
    /// capability (`D-01`, `D-17`, `HB` §10.2).
    ///
    /// The three facts are one test because they are one gate: the key exists, it works on both
    /// surfaces, and a daemon that does not announce `lan_share` gets a sentence instead of a window
    /// whose keys would do nothing.
    #[tokio::test]
    async fn n_opens_share_from_both_screens_and_needs_the_capability() {
        let rt = tokio::runtime::Handle::current();
        let client = client();

        // No capability: a notice, and no modal.
        let mut state = test_state();
        let mut pending = PendingWork::default();
        perform_action(&client, &rt, &mut state, &mut pending, Action::Share).expect("handled");
        assert!(state.modal.is_none(), "the modal is not opened at all");
        assert_eq!(
            state.flash.as_deref(),
            Some("LAN sharing needs an updated daemon.")
        );

        // From the main screen.
        let (mut state, _id) = shareable();
        let mut pending = PendingWork::default();
        perform_action(&client, &rt, &mut state, &mut pending, Action::Share).expect("handled");
        assert!(matches!(state.modal, Some(ModalState::Share(_))));
        let ModalState::Share(share) = state.modal.as_ref().expect("opened") else {
            unreachable!()
        };
        assert!(
            share.return_scroll.is_none(),
            "the main screen has no `m` window to return to"
        );

        // From the `m` window: the key is handled *inside* that modal, which swallows everything.
        let (mut state, _id) = shareable();
        state.modal = Some(ModalState::Connections {
            error: None,
            scroll: 7,
        });
        let mut pending = PendingWork::default();
        let handled = handle_modal_key(
            &client,
            &rt,
            &mut state,
            &mut pending,
            key(KeyCode::Char('n')),
        )
        .expect("handled");
        assert!(handled, "the window consumes the key either way");
        let Some(ModalState::Share(share)) = state.modal.as_ref() else {
            panic!("`n` in the connections window opens Share");
        };
        assert_eq!(
            share.return_scroll,
            Some(7),
            "the window's scroll travels so Esc can come back to it"
        );
    }

    /// `Esc` never changes sharing, on any stage (`D-12`, `HB` §9.4).
    ///
    /// The three stages are checked together because the failure this prevents is a *branch*: one arm
    /// that treated `Esc` as "stop sharing" would be invisible in a test that only pressed it on Pick.
    /// The observable claim is that no runtime move was started and nothing was written to `desired`.
    #[tokio::test]
    async fn esc_never_changes_sharing() {
        let rt = tokio::runtime::Handle::current();
        let client = client();

        for selected in [None, Some(())] {
            let (mut state, id) = shareable();
            if let Some(ModalState::Share(share)) = state.modal.as_mut() {
                share.selected = selected.map(|()| id);
            }
            let mut pending = PendingWork::default();
            handle_modal_key(&client, &rt, &mut state, &mut pending, key(KeyCode::Esc))
                .expect("handled");
            assert!(
                !pending.connect_in_flight(),
                "Esc started no move, whatever the stage"
            );
            assert!(
                state.runtime.desired.is_none(),
                "Esc wrote nothing to the plan"
            );
        }

        // Ready → Pick, with the modal still open.
        let (mut state, id) = shareable();
        state.runtime.applied.connections[0].share_lan = true;
        if let Some(ModalState::Share(share)) = state.modal.as_mut() {
            share.selected = Some(id);
        }
        let mut pending = PendingWork::default();
        handle_modal_key(&client, &rt, &mut state, &mut pending, key(KeyCode::Esc))
            .expect("handled");
        let Some(ModalState::Share(share)) = state.modal.as_ref() else {
            panic!("Esc on Ready goes back to Pick, it does not close");
        };
        assert_eq!(share.selected, None);
        assert!(!pending.connect_in_flight());
    }

    /// A chain change in flight is one of the moves the plane keys refuse, and the refusal names it
    /// rather than saying "busy" without a subject.
    #[tokio::test]
    async fn a_chain_change_in_flight_refuses_another_move() {
        let rt = tokio::runtime::Handle::current();
        let mut state = crate::state::test_state();
        let pending = PendingWork {
            chain: Some(PendingChain {
                handle: rt.spawn(async { unreachable!("the refusal must not poll this") }),
                enable: false,
            }),
            ..PendingWork::default()
        };
        assert!(refuse_while_switching(&mut state, &pending));
        assert!(
            state
                .flash
                .as_deref()
                .is_some_and(|flash| flash.contains("chain change is already in progress")),
            "{:?}",
            state.flash
        );
    }

    /// The chain confirmation hands the transaction to the runtime and returns to the keys; it does
    /// not await the backend on the event thread. This is the reported freeze, as a test: the slot is
    /// filled before anything has answered.
    #[tokio::test]
    async fn the_chain_confirmation_returns_before_the_backend_answers() {
        let rt = tokio::runtime::Handle::current();
        let client = client();
        let mut state = crate::state::test_state();
        reduce_local(
            &mut state,
            Action::Chain,
            crate::layout::NavigationRows { servers: 5, log: 5 },
        );
        assert!(matches!(state.modal, Some(ModalState::Chain(_))));
        let mut pending = PendingWork::default();
        handle_modal_key(&client, &rt, &mut state, &mut pending, key(KeyCode::Enter))
            .expect("the confirmation is handled");
        assert!(
            pending.chain_in_flight(),
            "the confirmation spawned the move instead of awaiting it"
        );
        assert_eq!(
            state.flash.as_deref(),
            Some("enabling chain mode…"),
            "the notice names what is running before the answer arrives"
        );
    }

    /// A busy runtime refuses the modal's `Enter` with a sentence, and stays on Pick (`HB` §10.2, C3).
    ///
    /// The refusal is returned rather than set as a notice because the modal has to show it: a footer
    /// notice behind a modal is a message the user cannot read, which is the defect `D-07` closes.
    #[tokio::test]
    async fn a_busy_runtime_refuses_enter_and_the_modal_stays_on_pick() {
        let rt = tokio::runtime::Handle::current();
        let client = client();
        let (mut state, id) = shareable();
        // A move is already in flight — the slot the guard reads.
        let mut pending = PendingWork {
            connect: Some(PendingConnect {
                handle: rt.spawn(async { unreachable!("the refusal must not poll this") }),
                origin: ConnectOrigin::Key,
            }),
            ..PendingWork::default()
        };
        let refusal = try_request_lan(&client, &rt, &mut state, &mut pending, id, true)
            .expect_err("a move is already running");
        assert_eq!(
            refusal,
            "Wait for the current connection change to finish, then try again."
        );
        assert_eq!(
            pending.connect.as_ref().map(|pending| pending.origin),
            Some(ConnectOrigin::Key),
            "the refusal replaced nothing"
        );
    }

    /// A plane switch refuses the modal's `Enter` too, and says which kind of busy it is (`HB` §10.2).
    #[tokio::test]
    async fn a_plane_switch_refuses_enter_with_its_own_sentence() {
        let rt = tokio::runtime::Handle::current();
        let client = client();
        let (mut state, id) = shareable();
        let mut pending = PendingWork {
            plane: Some(PendingPlane {
                handle: rt.spawn(async { unreachable!("the refusal must not poll this") }),
            }),
            ..PendingWork::default()
        };
        let refusal = try_request_lan(&client, &rt, &mut state, &mut pending, id, true)
            .expect_err("a plane switch is running");
        assert_eq!(
            refusal,
            "A plane switch is in progress. Try again when it finishes."
        );
        assert!(!pending.connect_in_flight());
    }

    /// The stop key sends an **absolute** `false`, not a flip (`D-03`).
    ///
    /// The intent is what is asserted, because that is the whole of the decision: the same keypress
    /// after a refused enable must still mean "stop", and a toggling request would mean "start" —
    /// which is the defect the absolute intent exists to close.
    #[tokio::test]
    async fn the_stop_key_sends_an_absolute_intent() {
        let rt = tokio::runtime::Handle::current();
        let client = client();
        let (mut state, id) = shareable();
        state.runtime.applied.connections[0].share_lan = true;
        if let Some(ModalState::Share(share)) = state.modal.as_mut() {
            share.selected = Some(id);
        }
        let mut pending = PendingWork::default();
        handle_modal_key(
            &client,
            &rt,
            &mut state,
            &mut pending,
            key(KeyCode::Char('_')),
        )
        .expect("handled");
        assert_eq!(
            pending.connect.as_ref().map(|pending| pending.origin),
            Some(ConnectOrigin::Share { enabled: false }),
            "`_` in Ready states `false` rather than asking for a flip"
        );
    }

    /// A Share failure stays inside the modal; a key failure replaces the screen (`D-07`, C4).
    ///
    /// The two halves are asserted together because the defect was one behaviour leaking into the
    /// other: before `ConnectOrigin`, every failure went through `show_error`, which closes whatever is
    /// open — including the modal the user was working in.
    #[tokio::test]
    async fn a_share_failure_stays_in_the_modal_and_a_key_failure_does_not() {
        let error = || neko_domain::PublicError::new(ErrorCode::PortBusy, "port is busy");

        let (mut state, _id) = shareable();
        apply_pending_connect(
            &mut state,
            Ok(Err(error())),
            ConnectOrigin::Share { enabled: true },
        );
        let Some(ModalState::Share(share)) = state.modal.as_ref() else {
            panic!("the modal is still open");
        };
        assert!(
            share
                .error
                .as_deref()
                .is_some_and(|text| text.contains("port is busy")),
            "the reason is inside the modal: {:?}",
            share.error
        );

        let (mut state, _id) = shareable();
        apply_pending_connect(&mut state, Ok(Err(error())), ConnectOrigin::Key);
        assert!(
            matches!(state.modal, Some(ModalState::Error { .. })),
            "a key's failure is the error modal, as it always was"
        );
    }

    /// A Share failure with the modal already closed falls back to the error modal (`HB` §9.4).
    ///
    /// `Esc` during Enabling closes the modal while the operation keeps running, so a failure can
    /// arrive with nowhere to put it. Dropping it silently would be the one outcome the user cannot act
    /// on — the operation genuinely failed and they need to know.
    #[tokio::test]
    async fn a_share_failure_with_the_modal_closed_is_still_reported() {
        let (mut state, _id) = shareable();
        state.modal = None;
        apply_pending_connect(
            &mut state,
            Ok(Err(neko_domain::PublicError::new(
                ErrorCode::PortBusy,
                "port is busy",
            ))),
            ConnectOrigin::Share { enabled: true },
        );
        assert!(matches!(state.modal, Some(ModalState::Error { .. })));
    }
}

/// One physical press is one action, whichever half of it the terminal reports (`ADR-0155`).
///
/// crossterm 0.29 reports key-up as `KeyEventKind::Release` on Windows (its changelog, #745), while
/// a Unix terminal without the Kitty protocol reports only the press. The modal handler consumed
/// both, so on Windows a letter typed into a form arrived twice and a toggle flipped back.
#[cfg(test)]
mod key_kind_tests {
    use super::*;
    use crate::state::test_state;

    fn remote_client() -> Client {
        // The release must not reach the backend at all; port 1 is closed on purpose so a test that
        // accidentally submits fails loudly instead of hanging on a real service.
        Client::Remote(
            neko_api::RemoteClient::new("http://127.0.0.1:1".to_owned(), "t".to_owned())
                .expect("a client is buildable"),
        )
    }

    #[tokio::test]
    async fn a_release_does_not_edit_a_modal_field() {
        let rt = tokio::runtime::Handle::current();
        let client = remote_client();
        let mut state = test_state();
        state.modal = Some(ModalState::NewGroup {
            name: "ab".to_owned(),
            subscription: false,
            url: String::new(),
            field: 0,
            manager_index: None,
            error: None,
        });
        let mut pending = PendingWork::default();
        let release = crossterm::event::KeyEvent::new_with_kind(
            KeyCode::Char('c'),
            KeyModifiers::NONE,
            crossterm::event::KeyEventKind::Release,
        );

        let handled = handle_modal_key(&client, &rt, &mut state, &mut pending, release)
            .expect("a release is not an error");
        assert!(!handled, "a release is not an edit");
        let Some(ModalState::NewGroup { name, .. }) = state.modal.as_ref() else {
            panic!("the release must leave the modal open");
        };
        assert_eq!(
            name, "ab",
            "the release must not append the same character a second time"
        );
    }

    /// The other half of the same rule: the press the release belongs to still edits the field, and
    /// a held key's `Repeat` does too. Without this the test above would also pass if forms stopped
    /// accepting text entirely.
    #[tokio::test]
    async fn a_press_and_a_repeat_still_edit_the_field() {
        let rt = tokio::runtime::Handle::current();
        let client = remote_client();
        for kind in [
            crossterm::event::KeyEventKind::Press,
            crossterm::event::KeyEventKind::Repeat,
        ] {
            let mut state = test_state();
            state.modal = Some(ModalState::NewGroup {
                name: String::new(),
                subscription: false,
                url: String::new(),
                field: 0,
                manager_index: None,
                error: None,
            });
            let mut pending = PendingWork::default();
            let key = crossterm::event::KeyEvent::new_with_kind(
                KeyCode::Char('c'),
                KeyModifiers::NONE,
                kind,
            );
            assert!(
                handle_modal_key(&client, &rt, &mut state, &mut pending, key).expect("handled"),
                "{kind:?} is an edit"
            );
            let Some(ModalState::NewGroup { name, .. }) = state.modal.as_ref() else {
                panic!("the modal stays open");
            };
            assert_eq!(name, "c", "{kind:?} types exactly one character");
        }
    }
}

/// The raw tier's state, at every point the interface can be left wrong about it (`ADR-0148`).
///
/// # The defects these tests exist for
///
/// **The reopen.** zapret is enabled and steering through its container exit; the app is closed and
/// reopened; the interface says the tier is **off** — the virtual group is gone and the `z` control is
/// white. The next `z` then reads the row, sees `running`, and stops a tier the user was trying to
/// start: "the button lights blue for a second and then white, and my container is gone". The store
/// and the daemon were both right. The interface rebuilt itself from a source that cannot describe
/// the raw tier — `BootstrapSnapshot` is the **coordinator's** account of itself, and a container exit
/// is not a coordinator slot — and did not read the tier back. Every daemon client meets this on
/// **every** connect, because opening `/v1/events` with no cursor against a ring whose front is far
/// ahead is a replay gap, and the server answers a gap with `ResyncRequired`.
///
/// **The restore.** `f` runs, the footer says the zapret was raised, and the control goes dark. The
/// restore's whole zapret half is container-placement writes that emit nothing, while a stop in its
/// preparation *is* reported — so the one `ZapretEngineChanged` the restore produces says `Idle` over
/// a tier it has already raised again. Same hole, second entrance: the interface's raw-tier view is
/// only as fresh as its last read, and the one event that should carry the truth is fed by a channel
/// the main path never writes.
///
/// # Why the fixture is a real service and not a state assembled by hand
///
/// What is under test is a **read that has to happen**, and its absence is invisible in a state built
/// field by field: `UiState::from_bootstrap` is a complete-looking constructor, and the snapshot it
/// leaves behind is `ZapretEngineSnapshot::default()`, whose status is `Idle` — a claim, not an
/// absence. So the fixture is a real `AppService` over a private root, and the tier is written the
/// way the container placement writes it (`record_placement_running` writes the store row and nothing
/// else, which is also why no event can correct a wrong reading afterwards). `neko-control`'s
/// `tests/layer_slice.rs` states the rule this follows: a scenario written against a fake engine
/// asserts the fake.
#[cfg(test)]
mod raw_tier_tests {
    use super::{UiInvalidation, apply_backend_event};
    use crate::state::{UiState, test_state};
    use neko_api::Client;
    use neko_control::{AppService, AppServiceConfig};
    use neko_domain::{
        BackendMode, Event, EventEnvelope, InstanceId, RuntimeOwner, ZapretEngineSnapshot,
        ZapretEngineStatus,
    };
    use neko_platform::{AppConfig, AppPaths};
    use neko_runtime::singbox::capabilities::SingBoxCapabilities;
    use neko_runtime::{RuntimeManager, SingBoxInfo, ZapretEngineResolver, ZapretPlacement};
    use neko_store::DbHandle;
    use std::path::PathBuf;

    /// A private application root with a real database and a real coordinator, and **no engine
    /// installed** — the shape `neko-control`'s own slice tests use, for the same reason: a raw tier
    /// whose *report* is the thing under test does not need one.
    struct Fixture {
        root: PathBuf,
        paths: AppPaths,
        db: DbHandle,
    }

    impl Fixture {
        fn new(label: &str) -> Self {
            let root =
                std::env::temp_dir().join(format!("nekotui-resync-{label}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&root);
            let paths = AppPaths {
                config_dir: root.join("config"),
                data_dir: root.join("data"),
                state_dir: root.join("state"),
                runtime_dir: root.join("runtime"),
                log_dir: root.join("logs"),
            };
            paths.ensure().expect("create the temporary root");
            let db = DbHandle::open(paths.db_file()).expect("open the catalog database");
            Self { root, paths, db }
        }

        /// The service over the private root. Built inside the test's runtime, because
        /// `RuntimeManager` spawns its actor and that needs a reactor to spawn onto.
        #[allow(deprecated)]
        async fn service(&self) -> AppService {
            let cfg = AppConfig {
                socks_port: neko_domain::ports::DEFAULT_BASE_PORT,
                ..AppConfig::default()
            };
            let runtime = RuntimeManager::spawn(
                self.paths.clone(),
                SingBoxInfo {
                    path: self.root.join("install/bin/sing-box"),
                    version: "1.14.3".to_owned(),
                    capabilities: SingBoxCapabilities::default(),
                },
                None,
                None,
                None,
                ZapretEngineResolver::new(self.root.join("install"), false),
                ZapretPlacement::Embed,
                RuntimeOwner::EmbeddedTui,
                InstanceId::new(),
                cfg.socks_port,
                cfg.controller_port,
                false,
            );
            AppService::new(
                AppServiceConfig {
                    mode: BackendMode::Embedded,
                    app_version: "0.1.2".to_owned(),
                    sing_box_version: Some("1.14.3".to_owned()),
                    xray_version: None,
                    instance_id: InstanceId::new(),
                    paths: self.paths.clone(),
                    app_config: cfg,
                    #[cfg(feature = "warp")]
                    warp_xray_resolver: neko_runtime::XrayResolver {
                        install_root: self.root.join("install"),
                        release_mode: false,
                    },
                    recover_runtime: false,
                    // No container runtime: the fixture must not reach the developer's live daemon
                    // (`ADR-0150`). See `neko_runtime::zapret::NO_RUNTIME`.
                    zapret_runtime: Some(neko_runtime::zapret::NO_RUNTIME.to_owned()),
                },
                self.db.clone(),
                runtime,
            )
            .await
            .expect("the service starts over an empty root")
        }

        /// Leave the row behind exactly as a container exit that is **still up** would have:
        /// `status` `running`, a generation, and no engine process of this process's own.
        async fn record_a_running_exit(&self) {
            self.db
                .zapret_save_engine_state(ZapretEngineSnapshot {
                    status: ZapretEngineStatus::Running,
                    generation: 2,
                    ..ZapretEngineSnapshot::default()
                })
                .await
                .expect("persist the running tier");
        }
    }

    /// The envelope a fresh daemon client actually receives — `neko-api`'s `events` answers a replay
    /// gap with exactly this, and `cursor = 0` against a ring whose front is far ahead is a gap.
    fn resync() -> EventEnvelope {
        EventEnvelope {
            instance_id: InstanceId::new(),
            seq: 0,
            at_ms: 0,
            event: Event::ResyncRequired {
                reason: "event replay gap".to_owned(),
            },
        }
    }

    /// The trap itself: a bootstrap cannot describe the raw tier, and the snapshot it leaves behind
    /// says `Idle` — which the interface reports as "the tier is off" rather than as "not looked".
    ///
    /// Cheap, and it is what makes the read-back load-bearing: if this were `true`, the resync's
    /// rebuild would already be honest and no seeding would be needed.
    #[test]
    fn a_bootstrap_alone_reports_the_raw_tier_off() {
        assert!(
            !test_state().zapret_enabled(),
            "`from_bootstrap` must leave the tier unclaimed, so that a caller which forgets to read \
             it back is caught by the test below instead of passing silently"
        );
    }

    /// **The regression.** A tier the backend reports as steering must still be reported as steering
    /// after the rebuild a `ResyncRequired` performs.
    ///
    /// Before the fix the arm rebuilt the state and re-read only the bootstrap and the service
    /// status, so the tier went back to `Idle` — the reported symptom, exactly. After it, the arm
    /// goes through `seed_after_bootstrap` and the row is read back.
    #[test]
    fn a_resync_keeps_the_tier_the_backend_reports() {
        let fixture = Fixture::new("resync");
        let rt = tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()
            .expect("a test runtime");
        let client = Client::Embedded(rt.block_on(fixture.service()));
        rt.block_on(fixture.record_a_running_exit());

        let bootstrap = rt.block_on(client.bootstrap()).expect("a bootstrap");
        let mut state = UiState::from_bootstrap(bootstrap);
        assert!(
            !state.zapret_enabled(),
            "the premise: a bootstrap over a steering container exit still says the tier is off"
        );

        let invalidation = apply_backend_event(&mut state, resync(), &client, rt.handle());

        assert_eq!(
            invalidation,
            UiInvalidation::Full,
            "a resync repaints, whatever it finds"
        );
        assert_eq!(
            state.zapret.status,
            ZapretEngineStatus::Running,
            "the resync rebuilt the state from a source that cannot describe the raw tier and did \
             not read it back"
        );
        assert!(
            state.zapret_enabled(),
            "this is the report: the virtual group is absent and `z` is white over a container exit \
             that is steering, so the next `z` stops a tier the user meant to start"
        );
    }

    /// **The restore's half of the same rule.** A finished restore moved the raw tier through the
    /// container placement — which writes the store row and emits nothing — so the one
    /// `ZapretEngineChanged` the restore *does* produce (its preparation's `disable` reaches the
    /// coordinator) says `Idle` over a tier it has already raised again. The row is the record; read
    /// it back.
    ///
    /// The state here is assembled to the *post-stop* reading on purpose: that is the only thing the
    /// interface was told, and it is the lie the read-back exists to correct.
    #[test]
    fn a_finished_restore_reads_the_raw_tier_back() {
        let fixture = Fixture::new("restore");
        let rt = tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()
            .expect("a test runtime");
        let client = Client::Embedded(rt.block_on(fixture.service()));
        rt.block_on(fixture.record_a_running_exit());

        let bootstrap = rt.block_on(client.bootstrap()).expect("a bootstrap");
        let mut state = UiState::from_bootstrap(bootstrap);
        // What the restore's preparation reported: the stop, and nothing since.
        state.zapret = ZapretEngineSnapshot {
            status: ZapretEngineStatus::Idle,
            ..ZapretEngineSnapshot::default()
        };
        assert!(
            !state.zapret_enabled(),
            "the premise: the interface was told `Idle` and believes it"
        );

        let finished = EventEnvelope {
            instance_id: InstanceId::new(),
            seq: 1,
            at_ms: 0,
            event: Event::OperationFinished {
                snapshot: neko_domain::OperationSnapshot {
                    id: neko_domain::OperationId::new(),
                    kind: neko_domain::OperationKind::LayerRestore,
                    state: neko_domain::OperationState::Finished,
                    scope: None,
                    completed: 4,
                    total: Some(4),
                    // The message a whole restore carries once `ADR-0149` is in force: with the
                    // warning no longer deciding the outcome, this is a success (`error: None`
                    // above) that mentions what it has to say.
                    message: Some(
                        "snapshot restored with a warning: 3 of 3 connections, zapret 1 of 1; \
                         zapret multidisorder runs directly, not through the chain"
                            .to_owned(),
                    ),
                    error: None,
                    test_progress: None,
                },
            },
        };

        let invalidation = apply_backend_event(&mut state, finished, &client, rt.handle());

        assert_eq!(
            invalidation,
            UiInvalidation::Full,
            "a finished restore repaints, whatever it finds"
        );
        assert_eq!(
            state.zapret.status,
            ZapretEngineStatus::Running,
            "the restore raised the exit through the container placement, which writes the store \
             row and emits no event — so the interface kept the `Idle` its preparation reported"
        );
        assert!(
            state.zapret_enabled(),
            "this is the report: the control is dark and the footer says the zapret was raised"
        );
    }
}

#[cfg(test)]
mod exit_key_tests {
    use super::*;

    /// `+` on a connected row stops it; with nothing running it starts.
    ///
    /// The two halves of the same key, which is why they are one decision: a toggle that read its own
    /// state from the interface instead of from the runtime was how a second exit used to appear beside
    /// the first.
    #[test]
    fn the_unpinned_key_toggles_the_exit_it_finds() {
        assert_eq!(exit_plan(None, None), ExitPlan::Start);
        assert_eq!(exit_plan(None, Some(2081)), ExitPlan::Stop);
    }

    /// A pinned slot stops only when the exit already sits there; anywhere else it is a move.
    ///
    /// The move is the case that must not degrade into a start: publishing a second container for one
    /// strategy would answer on two ports and list the strategy twice.
    #[test]
    fn the_pinned_key_stops_its_own_slot_and_moves_any_other() {
        assert_eq!(exit_plan(Some(2081), Some(2081)), ExitPlan::Stop);
        assert_eq!(exit_plan(Some(2082), Some(2081)), ExitPlan::Move);
        assert_eq!(exit_plan(Some(2081), None), ExitPlan::Start);
    }

    /// The share notice names an address a phone can dial — and says nothing about the network when the
    /// address is loopback.
    #[test]
    fn the_share_notice_names_the_reachable_endpoint() {
        let shared = share_flash("alt9", true, 2081, Some("192.168.3.60:2081"), None);
        assert!(shared.contains("shared to the network"), "{shared}");
        assert!(shared.contains("192.168.3.60:2081"), "{shared}");
        assert!(!shared.contains("0.0.0.0"), "{shared}");

        let loopback = share_flash("alt9", false, 2081, None, None);
        assert!(loopback.contains("loopback-only"), "{loopback}");
        assert!(loopback.contains("127.0.0.1:2081"), "{loopback}");
        assert!(!loopback.contains("network"), "{loopback}");
    }

    /// The reported defect, as a sentence: a share that produced no host-side publication must not be
    /// announced as if it had. The old version printed the machine's LAN address whenever the container
    /// label said `lan=1`, which is exactly what the maintainer disproved from another device.
    #[test]
    fn a_share_without_a_publication_says_so_and_gives_the_reason() {
        let failed = share_flash(
            "alt9",
            true,
            2081,
            None,
            Some("could not publish 192.168.3.60:2081: access denied"),
        );
        assert!(!failed.contains("shared to the network"), "{failed}");
        assert!(failed.contains("not published to the network"), "{failed}");
        assert!(failed.contains("access denied"), "{failed}");
        assert!(failed.contains("127.0.0.1:2081"), "{failed}");
    }

    /// A machine with no LAN address is its own case, not a bind failure.
    #[test]
    fn a_machine_offline_has_nothing_to_publish_on() {
        let offline = share_flash("alt9", true, 2081, None, None);
        assert!(offline.contains("no network address"), "{offline}");
        assert!(!offline.contains("shared to the network"), "{offline}");
    }

    /// The two fields the marker reads are the reachability fact, so `=` cannot be drawn for a share
    /// that has no endpoint (`ADR-0037`: the interface must not claim a state the machine is not in).
    #[test]
    fn the_group_marker_follows_the_publication_and_not_the_container_label() {
        let mut state = crate::state::test_state();
        // Built by hand rather than from a fixture: the assertion is about the marker, and the default
        // test state has no exit list at all.
        let row = neko_control::ZapretExitRow {
            name: "nekotui-zapret-exit-2081".to_owned(),
            host_port: Some(2081),
            strategy: Some("alt9".to_owned()),
            engine: Some(neko_control::EngineFamily::Nfqws1),
            share_lan: true,
            running: true,
            probe: false,
            state: "Up 1 minute".to_owned(),
            lan_endpoint: None,
            lan_error: Some("no listener".to_owned()),
        };
        state.zapret_exits = Some(neko_control::ZapretExitStatus {
            runtime: Some("docker".to_owned()),
            daemon: true,
            image: "nekotui-zapret-exit:latest".to_owned(),
            image_present: true,
            exits: vec![row],
            guidance: None,
        });
        assert_eq!(
            state.zapret_exit_marker("alt9", neko_control::EngineFamily::Nfqws1),
            "-",
            "shared inside the runtime, not reachable from the network"
        );
        if let Some(status) = state.zapret_exits.as_mut()
            && let Some(row) = status.exits.first_mut()
        {
            row.lan_endpoint = Some("192.168.3.60:2081".to_owned());
            row.lan_error = None;
        }
        assert_eq!(
            state.zapret_exit_marker("alt9", neko_control::EngineFamily::Nfqws1),
            "=",
            "published, so a device can dial it"
        );
    }
}

#[cfg(test)]
mod restore_flash_tests {
    use super::{restore_note, visible_in_log_panel};
    use neko_domain::{LogLevel, PublicLogEntry, RestoreOnStart};

    /// The flash promises exactly what the stored policy will do, and nothing when it is `off`.
    ///
    /// The distinction between `containers` and `full` is the whole point of the three-valued
    /// variable: one brings back the zapret exits and the resolver, the other also brings back the
    /// tunnels and the chain session. A flash that said "connections" for `containers` would promise a
    /// tunnel that the policy deliberately does not raise.
    #[test]
    fn the_flash_names_the_half_that_will_be_restored() {
        assert_eq!(restore_note(RestoreOnStart::Off), "");
        let containers = restore_note(RestoreOnStart::Containers);
        assert!(containers.contains("containers"), "{containers}");
        assert!(!containers.contains("connections"), "{containers}");
        let full = restore_note(RestoreOnStart::Full);
        assert!(full.contains("connections"), "{full}");
        // Both read as a continuation of "service installed · autostart enabled".
        assert!(containers.starts_with(" · "), "{containers}");
        assert!(full.starts_with(" · "), "{full}");
    }

    /// `debug` stays out of the panel and everything else stays in it.
    #[test]
    fn only_debug_is_hidden_from_the_log_panel() {
        let entry = |level| PublicLogEntry {
            seq: 1,
            at_ms: 0,
            level,
            message: "dns: lookup succeed for example.com: 1.2.3.4".into(),
        };
        assert!(!visible_in_log_panel(&entry(LogLevel::Debug)));
        for level in [
            LogLevel::Info,
            LogLevel::Warn,
            LogLevel::Event,
            LogLevel::Error,
            LogLevel::Critical,
            LogLevel::Success,
        ] {
            assert!(
                visible_in_log_panel(&entry(level)),
                "{level:?} must be shown"
            );
        }
    }
}

/// The terminal-close decision, asserted on its own because the consequence is a backend that must
/// not be touched (`ADR-0204`).
#[cfg(test)]
mod termination_tests {
    use super::{TerminationExit, termination_exit};
    use neko_domain::BackendMode;

    /// The whole point of the fix: a daemon is another process's runtime, and the TUI's death is not
    /// an instruction to it. Sending `stop_runtime` here is the reported "shutting the TUI down broke
    /// the backend".
    #[test]
    fn a_daemon_backend_is_never_told_anything_on_the_way_out() {
        assert_eq!(termination_exit(BackendMode::Daemon), TerminationExit::Quit);
    }

    /// An embedded backend is this process's own runtime. Leaving without stopping it is what left
    /// engines holding the AUX ports and the next start reporting `PortBusy`.
    #[test]
    fn an_embedded_backend_is_stopped_before_the_process_leaves() {
        assert_eq!(
            termination_exit(BackendMode::Embedded),
            TerminationExit::StopThenQuit
        );
    }
}

/// The `a` panel's navigation: one ring over the device rows and the three bottom buttons, and a
/// separate mode for the measured list (`ADR-0217` decisions 9a and 10).
#[cfg(all(test, feature = "warp"))]
mod warp_panel_key_tests {
    use super::{PendingWork, handle_modal_key};
    use crate::state::{ModalState, test_state};
    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

    fn endpoint(address: &str, colo: &str, latency: u32) -> neko_domain::WarpEndpointSummary {
        neko_domain::WarpEndpointSummary {
            address: address.to_owned(),
            port: 2408,
            colo: Some(colo.to_owned()),
            latency_ms: Some(latency),
            measured_at_ms: 0,
        }
    }

    /// A stored device with two measured rows, the cursor on `Scan` and the star on the first row.
    fn panel() -> ModalState {
        ModalState::WarpAdd {
            transport: neko_domain::WarpTunnelKind::WireGuard,
            via: None,
            field: 0,
            error: None,
            section: 1,
            devices: vec![neko_domain::WarpDeviceSummary {
                id: "row-1".to_owned(),
                name: "2de4 (WireGuard)".to_owned(),
                kind: neko_domain::WarpTunnelKind::WireGuard,
                device_id: "dev-2de4".to_owned(),
                created_at_ms: 0,
                last_used_at_ms: None,
            }],
            device_index: 0,
            devices_loaded: true,
            endpoints: vec![
                endpoint("188.114.96.96", "ARN", 41),
                endpoint("8.6.112.1", "WAW", 20),
            ],
            endpoints_for: Some("row-1".to_owned()),
            endpoint_index: 0,
            bottom_row: 0,
            picking: false,
            busy: crate::state::WarpBusy::Idle,
            seed: 1,
            round: 0,
        }
    }

    fn press(
        client: &neko_api::Client,
        rt: &tokio::runtime::Handle,
        state: &mut crate::state::UiState,
        pending: &mut PendingWork,
        code: KeyCode,
    ) {
        handle_modal_key(
            client,
            rt,
            state,
            pending,
            KeyEvent::new(code, KeyModifiers::NONE),
        )
        .expect("the panel takes the key");
    }

    fn fields(state: &crate::state::UiState) -> (u8, usize, usize, bool) {
        let Some(ModalState::WarpAdd {
            section,
            bottom_row,
            endpoint_index,
            picking,
            ..
        }) = state.modal.as_ref()
        else {
            panic!("the panel stays open");
        };
        (*section, *bottom_row, *endpoint_index, *picking)
    }

    /// The client is pointed at a closed port: these keys read and write the panel only, and a test
    /// that reached the network would be testing something else.
    fn client() -> neko_api::Client {
        neko_api::Client::Remote(
            neko_api::RemoteClient::new("http://127.0.0.1:1".to_owned(), "t".to_owned())
                .expect("a client is buildable"),
        )
    }

    /// Without the selection mode the measured rows are not on the ring: `↓` walks
    /// `Scan → Select node → Create` and then leaves the half, so no arrow can star a row.
    #[tokio::test]
    async fn arrows_walk_the_three_buttons_and_never_the_list() {
        let rt = tokio::runtime::Handle::current();
        let client = client();
        let mut state = test_state();
        state.modal = Some(panel());
        let mut pending = PendingWork::default();

        press(&client, &rt, &mut state, &mut pending, KeyCode::Down);
        assert_eq!(fields(&state), (1, 1, 0, false), "Scan → Select node");
        press(&client, &rt, &mut state, &mut pending, KeyCode::Down);
        assert_eq!(fields(&state), (1, 2, 0, false), "Select node → Create");
        assert_eq!(
            fields(&state).2,
            0,
            "passing the list did not star its second row"
        );
        press(&client, &rt, &mut state, &mut pending, KeyCode::Down);
        assert_eq!(fields(&state).0, 0, "Create → the device half");
        press(&client, &rt, &mut state, &mut pending, KeyCode::Up);
        assert_eq!(fields(&state).1, 2, "Up from the first device row → Create");
        press(&client, &rt, &mut state, &mut pending, KeyCode::Up);
        press(&client, &rt, &mut state, &mut pending, KeyCode::Up);
        assert_eq!(fields(&state), (1, 0, 0, false), "Select node → Scan");
        press(&client, &rt, &mut state, &mut pending, KeyCode::Up);
        assert_eq!(fields(&state).0, 0, "Scan → the device action row");
    }

    /// Inside the list only `Enter` stars a row; walking, `y` and `Esc` leave the star alone, and
    /// `Esc` leaves the mode instead of closing the panel.
    #[tokio::test]
    async fn the_star_moves_only_when_enter_lands_on_a_row() {
        let rt = tokio::runtime::Handle::current();
        let client = client();
        let mut state = test_state();
        state.modal = Some(panel());
        let mut pending = PendingWork::default();

        press(&client, &rt, &mut state, &mut pending, KeyCode::Down);
        press(&client, &rt, &mut state, &mut pending, KeyCode::Enter);
        assert_eq!(
            fields(&state),
            (1, 0, 0, true),
            "Select node opens the list on the starred row"
        );

        press(&client, &rt, &mut state, &mut pending, KeyCode::Down);
        assert_eq!(fields(&state), (1, 1, 0, true), "the cursor moved");
        assert_eq!(fields(&state).2, 0, "but the star did not");
        press(&client, &rt, &mut state, &mut pending, KeyCode::Char('y'));
        assert_eq!(
            fields(&state),
            (1, 1, 0, true),
            "the mode refuses every key but navigation and Enter"
        );

        press(&client, &rt, &mut state, &mut pending, KeyCode::Enter);
        assert_eq!(
            fields(&state),
            (1, 1, 1, false),
            "Enter stars the row it is on and leaves the list"
        );

        // Re-enter, walk to the other row and leave with `Esc`: no star change, panel still open.
        press(&client, &rt, &mut state, &mut pending, KeyCode::Enter);
        press(&client, &rt, &mut state, &mut pending, KeyCode::Up);
        assert_eq!(fields(&state), (1, 0, 1, true));
        press(&client, &rt, &mut state, &mut pending, KeyCode::Esc);
        assert_eq!(
            fields(&state),
            (1, 1, 1, false),
            "Esc leaves the list, keeps the star and keeps the panel"
        );
    }

    /// `s` is the button's own hotkey: it opens the list from either half, like `n` and `y` work
    /// without walking the ring first.
    #[tokio::test]
    async fn the_select_hotkey_opens_the_list_from_the_device_half() {
        let rt = tokio::runtime::Handle::current();
        let client = client();
        let mut state = test_state();
        state.modal = Some(panel());
        if let Some(ModalState::WarpAdd {
            section,
            endpoint_index,
            ..
        }) = state.modal.as_mut()
        {
            *section = 0;
            *endpoint_index = 1;
        }
        let mut pending = PendingWork::default();

        press(&client, &rt, &mut state, &mut pending, KeyCode::Char('s'));
        assert_eq!(
            fields(&state),
            (1, 1, 1, true),
            "the list opens on the starred row, from the top half"
        );
    }

    /// The device selector answers to `[`/`]` as well as `←`/`→`, because that is the gesture the
    /// group bar uses.
    #[tokio::test]
    async fn the_device_selector_also_walks_with_brackets() {
        let rt = tokio::runtime::Handle::current();
        let client = client();
        let mut state = test_state();
        state.modal = Some(panel());
        let mut pending = PendingWork::default();

        let index = |state: &crate::state::UiState| {
            let Some(ModalState::WarpAdd { device_index, .. }) = state.modal.as_ref() else {
                panic!("the panel stays open");
            };
            *device_index
        };
        if let Some(ModalState::WarpAdd { section, field, .. }) = state.modal.as_mut() {
            *section = 0;
            *field = 0;
        }

        press(&client, &rt, &mut state, &mut pending, KeyCode::Char(']'));
        assert_eq!(index(&state), 1, "] walks forward to `New`");
        press(&client, &rt, &mut state, &mut pending, KeyCode::Char(']'));
        assert_eq!(index(&state), 0, "and wraps");
        press(&client, &rt, &mut state, &mut pending, KeyCode::Char('['));
        assert_eq!(index(&state), 1, "[ walks back");
        press(&client, &rt, &mut state, &mut pending, KeyCode::Right);
        assert_eq!(index(&state), 0, "the arrows still do the same");
    }
}

/// The mega-chain management mode's dispatch (`ADR-0243`).
///
/// The mode itself is local state and is tested in `reducer`; what is tested here is the part that
/// cannot be: which branch a number takes — an immediate gesture, a confirmation, or a refusal said
/// as a notice — and the rule that **every** number leaves the mode.
#[cfg(test)]
mod mega_mode_tests {
    use super::*;
    use crate::state::{MegaControl, test_state};
    use neko_domain::{
        ChainSession, ChainSnapshot, DesiredRuntime, ProfileId, SecretString, ServerId,
    };

    /// A client that would answer if anything called it. Every path these tests reach returns before
    /// the backend, and `127.0.0.1:1` is a port nothing listens on, so a call would fail loudly rather
    /// than silently pass.
    fn unreachable_client() -> Client {
        Client::Remote(
            neko_api::RemoteClient::new("http://127.0.0.1:1".to_owned(), "token".to_owned())
                .expect("a remote client builds without dialling"),
        )
    }

    fn connection(
        server_id: ServerId,
        primary: bool,
        port: Option<u16>,
        parent: Option<u16>,
    ) -> neko_domain::RuntimeConnection {
        neko_domain::RuntimeConnection {
            group_id: neko_domain::GroupId::new(),
            server_id,
            profile_id: ProfileId::new(),
            socks_port: port,
            primary,
            share_lan: false,
            parent_port: parent,
        }
    }

    fn plan(connections: Vec<neko_domain::RuntimeConnection>) -> DesiredRuntime {
        DesiredRuntime {
            generation: 2,
            profile_id: ProfileId::new(),
            socks_enabled: true,
            tun_enabled: false,
            tun_aux_port: None,
            connections,
            chain: Some(ChainSession {
                port: 20_417,
                password: SecretString::new("session-secret"),
                generation: 2,
            }),
        }
    }

    fn applied(primary: ServerId) -> ChainSnapshot {
        ChainSnapshot {
            intent: true,
            applied: true,
            primary: Some(primary),
            members: Vec::new(),
            mega: Vec::new(),
        }
    }

    /// Replacing the node on a channel that carries a chain warns, with the count; replacing one
    /// that carries nothing does not, and replacing a channel with its own row is not a replacement.
    #[test]
    fn replacing_a_channel_warns_only_when_a_chain_hangs_off_it() {
        let primary = ServerId::new();
        let parent = ServerId::new();
        let child = ServerId::new();
        let other = ServerId::new();
        let mut state = test_state();
        state.base_port = 2080;
        state.runtime.chain = applied(primary);
        state.runtime.desired = Some(plan(vec![
            connection(primary, true, None, None),
            connection(parent, false, Some(2082), None),
            connection(child, false, Some(3081), Some(2082)),
        ]));

        let Some(ChainIntercept::AuxRebuilds { children, port, .. }) =
            aux_replace_intercept(&state, other, 2082)
        else {
            panic!("a channel with a chain must warn");
        };
        assert_eq!(port, 2082);
        assert_eq!(children, 1);

        assert!(
            aux_replace_intercept(&state, parent, 2082).is_none(),
            "the row already on the channel replaces nothing"
        );
        let mut unoccupied = state.clone();
        if let Some(plan) = unoccupied.runtime.desired.as_mut() {
            plan.connections.retain(|conn| conn.server_id != child);
        }
        assert!(
            aux_replace_intercept(&unoccupied, other, 2082).is_none(),
            "a channel with no chain needs no warning"
        );
        let mut no_intent = state.clone();
        no_intent.runtime.chain.intent = false;
        assert!(aux_replace_intercept(&no_intent, other, 2082).is_none());
    }

    /// A number that cannot act — no row under the cursor — leaves the mode **armed** and says so
    /// (`ADR-0246`). A refusal about one row must not cost the user the arming of the channel.
    #[tokio::test]
    async fn a_refused_number_keeps_the_mode_armed() {
        let mut state = test_state();
        state.base_port = 2080;
        state.mega_control = Some(MegaControl { parent_port: 2082 });
        state.cursor_id = None;
        let mut pending = PendingWork::default();
        mega_gesture(
            &unreachable_client(),
            &tokio::runtime::Handle::current(),
            &mut state,
            &mut pending,
            2082,
            3,
        );
        assert_eq!(state.mega_control, Some(MegaControl { parent_port: 2082 }));
        assert!(pending.mega.is_none(), "nothing was sent");
        assert!(
            state
                .flash
                .as_deref()
                .is_some_and(|text| text.contains("no server under the cursor")
                    && text.contains("still armed on :2082")),
            "{:?}",
            state.flash
        );
    }

    /// Move + rebuild is one confirmation. The row is a child of another channel, the target is held
    /// by a second row, and the modal names both facts before anything moves.
    #[tokio::test]
    async fn a_move_onto_an_occupied_port_asks_once_and_names_both_chains() {
        let primary = ServerId::new();
        let old_parent = ServerId::new();
        let new_parent = ServerId::new();
        let row = ServerId::new();
        let occupant = ServerId::new();
        let mut state = test_state();
        state.base_port = 2080;
        state.runtime.chain = applied(primary);
        state.runtime.desired = Some(plan(vec![
            connection(primary, true, None, None),
            connection(old_parent, false, Some(2081), None),
            connection(new_parent, false, Some(2082), None),
            connection(row, false, Some(3085), Some(2081)),
            connection(occupant, false, Some(3081), Some(2082)),
        ]));
        state.cursor_id = Some(row);
        state.mega_control = Some(MegaControl { parent_port: 2082 });
        let mut pending = PendingWork::default();

        mega_gesture(
            &unreachable_client(),
            &tokio::runtime::Handle::current(),
            &mut state,
            &mut pending,
            2082,
            1,
        );

        assert_eq!(
            state.mega_control,
            Some(MegaControl { parent_port: 2082 }),
            "the confirmation does not disarm the channel it acts on"
        );
        assert!(pending.mega.is_none(), "nothing is sent before the confirm");
        match &state.modal {
            Some(ModalState::MegaConfirm {
                server_id,
                parent_port,
                target_port,
                body,
                ..
            }) => {
                assert_eq!(*server_id, row);
                assert_eq!(*parent_port, 2082);
                assert_eq!(*target_port, 3081);
                assert!(body.contains("replaced and rebuilt"), "{body}");
                assert!(
                    body.contains("already a third-level exit elsewhere"),
                    "{body}"
                );
            }
            other => panic!("expected the mega confirmation, got {other:?}"),
        }
    }

    /// `Esc` leaves the mode before it can mean anything else, and says so.
    #[tokio::test]
    async fn esc_leaves_the_mode() {
        let mut state = test_state();
        state.mega_control = Some(MegaControl { parent_port: 2082 });
        let mut pending = PendingWork::default();
        perform_action(
            &unreachable_client(),
            &tokio::runtime::Handle::current(),
            &mut state,
            &mut pending,
            Action::Cancel,
        )
        .expect("leaving a mode is not a backend call");
        assert_eq!(state.mega_control, None);
        assert!(
            state
                .flash
                .as_deref()
                .is_some_and(|text| text.contains("shift+m to arm it again")),
            "{:?}",
            state.flash
        );
    }

    /// `Enter` on a third-level row is refused, because promoting it to the Primary would dismantle
    /// the chain it belongs to — and the confirmation it would raise describes an AUX switch.
    #[tokio::test]
    async fn enter_on_a_third_level_row_names_the_mode_instead_of_promoting_it() {
        let primary = ServerId::new();
        let parent = ServerId::new();
        let exit = ServerId::new();
        let mut state = test_state();
        state.base_port = 2080;
        state.runtime.chain = applied(primary);
        state.runtime.desired = Some(plan(vec![
            connection(primary, true, None, None),
            connection(parent, false, Some(2081), None),
            connection(exit, false, Some(3081), Some(2081)),
        ]));
        state.cursor_id = Some(exit);
        let mut pending = PendingWork::default();

        perform_action(
            &unreachable_client(),
            &tokio::runtime::Handle::current(),
            &mut state,
            &mut pending,
            Action::SelectConnect,
        )
        .expect("a notice is not an error");

        assert!(state.modal.is_none(), "no confirmation is raised");
        assert!(pending.connect.is_none(), "nothing is sent");
        let notice = state.flash.clone().expect("a notice");
        assert!(notice.contains("third-level exit"), "{notice}");
        assert!(notice.contains("shift+m"), "{notice}");
    }

    /// Attaching a fresh row on a free port needs no confirmation: the gesture is the confirmation,
    /// as it is for an AUX channel.
    #[tokio::test]
    async fn an_attach_on_a_free_port_goes_straight_to_the_backend() {
        let primary = ServerId::new();
        let parent = ServerId::new();
        let row = ServerId::new();
        let mut state = test_state();
        state.base_port = 2080;
        state.runtime.chain = applied(primary);
        state.runtime.desired = Some(plan(vec![
            connection(primary, true, None, None),
            connection(parent, false, Some(2082), None),
        ]));
        state.cursor_id = Some(row);
        state.mega_control = Some(MegaControl { parent_port: 2082 });
        let mut pending = PendingWork::default();

        mega_gesture(
            &unreachable_client(),
            &tokio::runtime::Handle::current(),
            &mut state,
            &mut pending,
            2082,
            3,
        );

        assert!(state.modal.is_none(), "no confirmation for a free port");
        assert_eq!(
            state.mega_control,
            Some(MegaControl { parent_port: 2082 }),
            "the mode stays armed for the next number"
        );
        assert!(
            pending.mega.is_some(),
            "the call was issued; the flash lands when it answers"
        );
    }
}
#[cfg(test)]
mod router_gesture_tests {
    use super::*;
    use crate::state::test_state;
    use crossterm::event::{KeyEvent, KeyModifiers};

    fn key(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::NONE)
    }

    fn client() -> Client {
        Client::Remote(
            neko_api::RemoteClient::new("http://127.0.0.1:1".to_owned(), "t".to_owned())
                .expect("a remote client to a closed port"),
        )
    }

    fn router(name: &str) -> neko_domain::Profile {
        neko_domain::Profile {
            id: neko_domain::ProfileId::new(),
            name: name.into(),
            selected_group_id: None,
            selected_server_id: None,
            ports: vec![2080],
            active: false,
        }
    }

    fn rule(profile_id: neko_domain::ProfileId, target_port: u16) -> neko_domain::SplitRule {
        neko_domain::SplitRule {
            id: neko_domain::RuleId::new(),
            profile_id,
            value: "yandex.ru".into(),
            negate: false,
            enabled: true,
            sort_order: 0,
            target_port,
        }
    }

    /// `ADR-0247`: a refused router switch is a sentence in the window, not the end of the process.
    /// The client points at a closed port, so the backend call fails for a real reason.
    #[test]
    fn a_refused_router_switch_stays_in_the_window() {
        let runtime = tokio::runtime::Runtime::new().expect("a runtime");
        let rt = runtime.handle().clone();
        let client = client();
        let mut state = test_state();
        state.profiles = vec![router("office")];
        state.modal = Some(ModalState::ProfileManager {
            index: 1,
            scroll: 0,
            error: None,
        });
        let mut pending = PendingWork::default();
        let handled = handle_modal_key(&client, &rt, &mut state, &mut pending, key(KeyCode::Enter))
            .expect("a backend refusal is not an event-loop error");
        assert!(handled);
        let Some(ModalState::ProfileManager { error, .. }) = state.modal.as_ref() else {
            panic!("the window stays open");
        };
        assert!(
            error.as_deref().is_some_and(|text| !text.is_empty()),
            "the refusal is said beside the list"
        );
    }

    /// A refused rule write rebuilds the screen from the store's copy (`ADR-0247`): a toggle the
    /// backend rejected must not stay drawn as applied.
    #[test]
    fn a_refused_rule_toggle_reopens_the_stored_copy() {
        let runtime = tokio::runtime::Runtime::new().expect("a runtime");
        let rt = runtime.handle().clone();
        let client = client();
        let mut state = test_state();
        let profile = router("office");
        let profile_id = profile.id;
        state.profiles = vec![profile];
        state
            .profile_rules
            .insert(profile_id, vec![rule(profile_id, 2081)]);
        state.modal = Some(ModalState::ProfileEdit {
            profile_id: Some(profile_id),
            name: "office".into(),
            candidates: vec![2080, 2081],
            served: vec![2080],
            ports_index: 0,
            rules: state
                .profile_rules
                .get(&profile_id)
                .cloned()
                .unwrap_or_default(),
            rules_index: 0,
            section: 2,
            field: 2,
            scroll: 0,
            error: None,
        });
        let mut pending = PendingWork::default();
        let handled = handle_modal_key(
            &client,
            &rt,
            &mut state,
            &mut pending,
            key(KeyCode::Char(' ')),
        )
        .expect("a backend refusal is not an event-loop error");
        assert!(handled);
        let Some(ModalState::ProfileEdit { rules, error, .. }) = state.modal.as_ref() else {
            panic!("the settings screen is rebuilt, not closed");
        };
        assert!(
            error.as_deref().is_some_and(|text| !text.is_empty()),
            "the refusal is said in the screen it refused in"
        );
        assert_eq!(
            rules.len(),
            1,
            "the rule list is the store's copy, not the refused toggle"
        );
        assert!(
            rules[0].enabled,
            "the refused toggle is not drawn as applied"
        );
    }

    /// `Enter` saves the rule dialog from the pattern field, not only from the target row.
    #[test]
    fn enter_saves_the_rule_dialog_from_the_pattern_field() {
        let runtime = tokio::runtime::Runtime::new().expect("a runtime");
        let rt = runtime.handle().clone();
        let client = client();
        let mut state = test_state();
        let profile = router("office");
        let profile_id = profile.id;
        state.profiles = vec![profile];
        state.modal = Some(ModalState::SplitRuleEdit {
            profile_id,
            rule_id: None,
            value: "yandex.ru".into(),
            negate: false,
            target_port: 2081,
            enabled: true,
            allowed: vec![2081],
            field: 0,
        });
        let mut pending = PendingWork::default();
        handle_modal_key(&client, &rt, &mut state, &mut pending, key(KeyCode::Enter))
            .expect("a backend refusal is not an event-loop error");
        let Some(ModalState::ProfileEdit { error, field, .. }) = state.modal.as_ref() else {
            panic!("the save was attempted and the settings screen came back");
        };
        assert_eq!(*field, 2, "the rules row is where the refusal is said");
        assert!(
            error.as_deref().is_some_and(|text| !text.is_empty()),
            "the refusal is carried back to the settings screen"
        );
    }

    /// A dialog with no valid target does not reach the backend at all: it says what is missing and
    /// keeps the typed pattern. This is the local half of the loop guard (`ADR-0247`).
    #[test]
    fn a_rule_without_a_target_does_not_leave_the_dialog() {
        let runtime = tokio::runtime::Runtime::new().expect("a runtime");
        let rt = runtime.handle().clone();
        let client = client();
        let mut state = test_state();
        let profile = router("office");
        let profile_id = profile.id;
        state.profiles = vec![profile];
        state.modal = Some(ModalState::SplitRuleEdit {
            profile_id,
            rule_id: None,
            value: "yandex.ru".into(),
            negate: false,
            target_port: 0,
            enabled: true,
            allowed: Vec::new(),
            field: 1,
        });
        let mut pending = PendingWork::default();
        handle_modal_key(&client, &rt, &mut state, &mut pending, key(KeyCode::Enter))
            .expect("a local refusal");
        let Some(ModalState::SplitRuleEdit {
            value, target_port, ..
        }) = state.modal.as_ref()
        else {
            panic!("the dialog stays open with the pattern");
        };
        assert_eq!(value, "yandex.ru");
        assert_eq!(*target_port, 0);
    }

    /// `Esc` walks up one window at a time, never the whole stack (`ADR-0247`).
    #[test]
    fn esc_walks_up_one_window_at_a_time() {
        let runtime = tokio::runtime::Runtime::new().expect("a runtime");
        let rt = runtime.handle().clone();
        let client = client();
        let mut state = test_state();
        let profile = router("office");
        let profile_id = profile.id;
        state.profiles = vec![profile];
        let rule = rule(profile_id, 2081);
        let rule_id = rule.id;
        state.profile_rules.insert(profile_id, vec![rule]);
        state.modal = Some(ModalState::SplitRuleEdit {
            profile_id,
            rule_id: Some(rule_id),
            value: "yandex.ru".into(),
            negate: false,
            target_port: 2081,
            enabled: true,
            allowed: vec![2081],
            field: 0,
        });
        let mut pending = PendingWork::default();
        // Four levels, four presses: the dialog, the table half of the settings screen, the settings
        // form, the list. A child window never closes the list (`ADR-0247`).
        for expected in ["rules", "form", "list", "closed"] {
            handle_modal_key(&client, &rt, &mut state, &mut pending, key(KeyCode::Esc))
                .expect("a local key");
            match (expected, state.modal.as_ref()) {
                (
                    "rules",
                    Some(ModalState::ProfileEdit {
                        section,
                        field,
                        rules_index,
                        ..
                    }),
                ) => {
                    assert_eq!(*section, 2, "the rules table stays focused");
                    assert_eq!(
                        *field, 2,
                        "the `Shuffle rules` row is the one `Esc` returns to"
                    );
                    assert_eq!(*rules_index, 0, "the cursor is on the edited rule");
                }
                ("form", Some(ModalState::ProfileEdit { section, field, .. })) => {
                    assert_eq!(*section, 0, "the form is the settings screen's own level");
                    assert_eq!(*field, 2, "the cursor is still on the `Shuffle rules` row");
                }
                ("list", Some(ModalState::ProfileManager { index, .. })) => {
                    assert_eq!(*index, 1, "the cursor is on the edited router, past `Off`");
                }
                ("closed", None) => {}
                (_, other) => panic!("expected {expected}, got {other:?}"),
            }
        }
    }

    /// The inbound list is **entered** from the `Inbound ports` row, toggled there, and left with
    /// `Esc` back to the same row (`ADR-0247`).
    #[test]
    fn the_ports_row_opens_the_port_list_and_esc_returns_to_it() {
        let runtime = tokio::runtime::Runtime::new().expect("a runtime");
        let rt = runtime.handle().clone();
        let client = client();
        let mut state = test_state();
        let profile = router("office");
        let profile_id = profile.id;
        state.profiles = vec![profile];
        state.modal = Some(ModalState::ProfileEdit {
            profile_id: Some(profile_id),
            name: "office".into(),
            candidates: vec![2080, 2081],
            served: vec![2080],
            ports_index: 0,
            rules: Vec::new(),
            rules_index: 0,
            section: 0,
            field: 1,
            scroll: 0,
            error: None,
        });
        let mut pending = PendingWork::default();
        handle_modal_key(&client, &rt, &mut state, &mut pending, key(KeyCode::Enter))
            .expect("a local key");
        let Some(ModalState::ProfileEdit { section, field, .. }) = state.modal.as_ref() else {
            panic!("the settings screen stays open");
        };
        assert_eq!(*section, 1, "Enter on the row enters the list");
        assert_eq!(*field, 1, "the form remembers the row it left");

        handle_modal_key(&client, &rt, &mut state, &mut pending, key(KeyCode::Down))
            .expect("a local key");
        handle_modal_key(
            &client,
            &rt,
            &mut state,
            &mut pending,
            key(KeyCode::Char(' ')),
        )
        .expect("a local key");
        let Some(ModalState::ProfileEdit {
            served,
            ports_index,
            ..
        }) = state.modal.as_ref()
        else {
            panic!("the settings screen stays open");
        };
        assert_eq!(*ports_index, 1);
        assert_eq!(*served, vec![2080, 2081], "Space toggles the row under it");

        handle_modal_key(&client, &rt, &mut state, &mut pending, key(KeyCode::Esc))
            .expect("a local key");
        let Some(ModalState::ProfileEdit {
            section,
            field,
            served,
            ..
        }) = state.modal.as_ref()
        else {
            panic!("Esc leaves the list, not the screen");
        };
        assert_eq!(*section, 0);
        assert_eq!(*field, 1);
        assert_eq!(*served, vec![2080, 2081]);
    }

    /// The dialog's three choices are local: `has`/`not`, the target channel and enabled. Nothing
    /// here calls the backend, so the gestures are cheap to verify.
    #[test]
    fn the_rule_dialog_toggles_the_condition_and_cycles_the_target() {
        let runtime = tokio::runtime::Runtime::new().expect("a runtime");
        let rt = runtime.handle().clone();
        let client = client();
        let mut state = test_state();
        let profile = router("office");
        let profile_id = profile.id;
        state.profiles = vec![profile];
        state.modal = Some(ModalState::SplitRuleEdit {
            profile_id,
            rule_id: None,
            value: "yandex.ru".into(),
            negate: false,
            target_port: 2081,
            enabled: true,
            allowed: vec![2081, 2082],
            field: 0,
        });
        let mut pending = PendingWork::default();
        handle_modal_key(&client, &rt, &mut state, &mut pending, key(KeyCode::Right))
            .expect("a local key");
        handle_modal_key(&client, &rt, &mut state, &mut pending, key(KeyCode::Down))
            .expect("a local key");
        handle_modal_key(&client, &rt, &mut state, &mut pending, key(KeyCode::Down))
            .expect("a local key");
        handle_modal_key(&client, &rt, &mut state, &mut pending, key(KeyCode::Left))
            .expect("a local key");
        let Some(ModalState::SplitRuleEdit {
            negate,
            target_port,
            ..
        }) = state.modal.as_ref()
        else {
            panic!("the dialog stays open");
        };
        assert!(*negate, "Left/Right on the condition flips has/not");
        assert_eq!(*target_port, 2082, "the target wraps to the last channel");
    }

    /// The cursor wraps at both ends, the way the `G` window's does (`ADR-0247`).
    #[test]
    fn the_router_list_cursor_wraps_at_both_ends() {
        let runtime = tokio::runtime::Runtime::new().expect("a runtime");
        let rt = runtime.handle().clone();
        let client = client();
        let mut state = test_state();
        state.profiles = vec![router("one"), router("two"), router("three")];
        state.modal = Some(ModalState::ProfileManager {
            index: 0,
            scroll: 0,
            error: None,
        });
        let mut pending = PendingWork::default();
        handle_modal_key(&client, &rt, &mut state, &mut pending, key(KeyCode::Up))
            .expect("a local key");
        let Some(ModalState::ProfileManager { index, .. }) = state.modal.as_ref() else {
            panic!("the window stays open");
        };
        assert_eq!(*index, 3, "up from the first row is the last row");

        for expected in [0, 1, 2, 3] {
            handle_modal_key(&client, &rt, &mut state, &mut pending, key(KeyCode::Down))
                .expect("a local key");
            let Some(ModalState::ProfileManager { index, .. }) = state.modal.as_ref() else {
                panic!("the window stays open");
            };
            assert_eq!(*index, expected, "down from the last row is the first");
        }
    }
}
