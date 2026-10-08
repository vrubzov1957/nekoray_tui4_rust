use crate::{
    action::Action,
    input::map_key,
    reducer::reduce_local,
    render, server_details,
    state::{BackendTransitionRequest, FlashSeverity, ModalState, UiState},
};
use crossterm::{
    event::{self, Event as CEvent, KeyCode, KeyModifiers},
    execute,
    terminal::{EnterAlternateScreen, LeaveAlternateScreen, disable_raw_mode, enable_raw_mode},
};
use neko_api::Client;
use neko_domain::{
    BackendMode, ErrorCode, Event, GroupKind, OperationKind, OperationState, RuntimeStatus,
    ServiceAction, SourceKind, SystemProxyStatus, TestOrder,
};
use ratatui::{Terminal, backend::CrosstermBackend};
use std::{
    io,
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

/// A WARP transition — connecting to a profile, or sweeping its variants — running on the Tokio
/// runtime instead of the render thread.
///
/// This is the fix for the reported freeze, and the freeze was not a slow engine: `toggle` reaches
/// `WarpControl::up`, which **sweeps the attempt table** under `UP_BUDGET` (40 s) with a per-attempt
/// `PROBE_TIMEOUT` (8 s). Awaiting that inline means no input and no repaint for as long as the sweep
/// runs — and on a profile whose table is one address × fifty ports it runs the whole budget, which
/// is the "hung for a minute, dead" the maintainer reported. Nothing here is a *decision*: the caller
/// has already made it, including which profile is under the cursor, and [`apply_pending_warp`] is
/// the only place the result lands.
///
/// The refusal that guards the second press lives in [`PendingWork::warp_in_flight`], and it is a
/// correctness requirement rather than a courtesy for the same reason the plane controls refuse:
/// `toggle` reads the phase rather than counting presses (§7.3), so a second press issued before the
/// first landed would be applied against the pre-transition phase and cancel it out.
#[cfg(feature = "warp")]
struct PendingWarp {
    handle: tokio::task::JoinHandle<WarpOutcome>,
}

/// What a WARP transition is for.
///
/// The connect arm carries `active` and `up` rather than reading them inside the task, because they
/// are the two facts the *sequence* branches on and both are read off the interface's own snapshot —
/// asking the backend again inside the task would be a second source of truth for the same question,
/// one round trip later.
#[cfg(feature = "warp")]
enum WarpIntent {
    /// `Enter` on a profile: choose it when it is not the chosen one, come down off a different
    /// profile when the tunnel is up on one, then toggle.
    Connect {
        /// The profile the cursor named.
        id: String,
        /// Its name, to say the result back with.
        name: String,
        /// Whether that profile is already the chosen one.
        active: bool,
        /// Whether the tunnel is up **now**, read before the task starts.
        up: bool,
    },
    /// `t` on a profile: sweep the variants the engine would start.
    Test { id: String, name: String },
    /// The `a` modal's create row: register a new device, or import a profile from a file.
    ///
    /// Both arms are deferred even though the import one only reads a local file, and the reason is
    /// the one `request_import` already gives for the same shape: one code path, one place the result
    /// lands, and one notice while it runs. The generate arm is the one that needs it — it posts to
    /// Cloudflare's registration endpoint, which on a network that blocks it runs to the client's
    /// timeout — and a modal whose two arms behaved differently under the same key would be a second
    /// thing for the user to learn for no gain.
    ///
    /// `path` arrives **trimmed**, because the trim is part of the decision ("did the user name a
    /// file?") rather than part of the work.
    Add {
        /// 0 generates a profile here, 1 imports a file.
        source: u8,
        /// The transport a generated profile registers as; ignored by the import arm.
        transport: neko_domain::warp::WarpTunnelKind,
        /// The path the import arm reads.
        path: String,
    },
}

/// What a finished WARP transition hands back to the render thread.
///
/// Not a `Result`, unlike [`PlaneOutcome`], and the difference is the point: every way a WARP
/// transition can end has its own designed words, and two of those endings need a **snapshot as well
/// as a message**. A refusal that came *after* `profile_use` succeeded leaves the chosen profile
/// changed, and a snapshot dropped there would have the table name the profile the user moved away
/// from; a refusal from `up` leaves the sidecar running and the Primary moved (§22.16). So the two
/// travel together and [`apply_pending_warp`] reads both.
#[cfg(feature = "warp")]
struct WarpOutcome {
    /// The WARP snapshot the transition produced, when it produced one.
    warp: Option<neko_domain::warp::WarpSnapshot>,
    message: WarpMessage,
}

/// What to say once a WARP transition lands.
#[cfg(feature = "warp")]
enum WarpMessage {
    /// The connect sequence ran to the end. The direction is read off the snapshot that landed
    /// rather than carried here, because "connected" versus "disconnected" is a question about the
    /// phase the sweep reached, not about which key was pressed.
    Connect { name: String },
    /// The connect sequence stopped at a step. The refusal goes through [`warp_notice`], which is the
    /// one place the four `ErrorCode::Warp*` states are given their four different next steps.
    ConnectRefused { error: neko_domain::PublicError },
    /// The variant sweep ran.
    Sweep {
        name: String,
        reports: Vec<neko_domain::warp::WarpProbeReport>,
    },
    /// The variant sweep was refused.
    SweepRefused { error: neko_domain::PublicError },
    /// The create ran. The new row's id travels with the name because the cursor is placed on it:
    /// obtaining a tunnel and connecting to one are two actions, and the second is `Enter` on the row
    /// the user has just been shown.
    Added { id: String, name: String },
    /// The create was refused, and the modal comes back with the refusal inside it.
    ///
    /// The three ordinary refusals — a blocked registration endpoint (`Timeout`), a file that is not
    /// a WARP profile, and the terms — are all fixed by changing something *in the modal*, so the
    /// modal has to be there. The synchronous version got that by never closing; this version closes
    /// (so the footer can carry the request notice) and rebuilds, which is why the fields travel back
    /// with the refusal rather than being re-read from a modal that no longer exists.
    AddRefused {
        error: neko_domain::PublicError,
        /// What the user had typed, so the reopened modal is the one they left.
        source: u8,
        transport: neko_domain::warp::WarpTunnelKind,
        path: String,
    },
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
    router: Option<PendingRouter>,
    zapret: Option<PendingZapret>,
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

    /// Whether a WARP transition is in flight.
    ///
    /// Cfg-free while the slot it reads is not, and that is the shape the `warp_group_shown` flag
    /// already established: a predicate that every caller goes through must not force a `cfg` on
    /// those callers. In a build without the feature the slot does not exist, so no transition can
    /// ever be in flight — which is exactly what this answers.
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

pub async fn run(client: Client) -> Result<RunOutcome, neko_domain::PublicError> {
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
    let result =
        tokio::task::spawn_blocking(move || run_blocking(client, bootstrap, service, rx, handle))
            .await
            .map_err(|e| {
                neko_domain::PublicError::new(ErrorCode::Internal, "TUI task failed")
                    .detail(e.to_string())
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
) -> Result<RunOutcome, neko_domain::PublicError> {
    let mut guard = TerminalGuard::enter()?;
    let mut state = UiState::from_bootstrap(bootstrap);
    state.service = service;
    ensure_traffic_connection_meta(&mut state, &client, &rt);
    // Once, before the first frame: the bootstrap carries the runtime the *coordinator* knows about,
    // which on a fresh process is nothing, while the raw tier can be live from a previous session
    // (a service daemon, or an embed child that outlived a killed TUI). The engine's own report is
    // what decides the `z` control's colour and whether the virtual group exists at all, so reading
    // it here is what makes the first frame honest instead of "off until the user touches something".
    // After this the `ZapretEngineChanged` event keeps it current.
    refresh_zapret_state(&client, &rt, &mut state);
    // The same once-before-the-first-frame read, for the same reason and one more. The `WARP` group's
    // presence is **derived from the catalogue** (`ADR-0106`), so the catalogue has to be here before
    // the first frame or the group is missing until the user presses a key — which is precisely the
    // "it was on, we restarted, it was off" that was reported. After this the backend's own
    // `WarpStateChanged` events and the keypress reads keep it current; nothing polls.
    #[cfg(feature = "warp")]
    if let Ok(snapshot) = rt.block_on(client.warp_status()) {
        state.set_warp(snapshot);
    }
    #[cfg(feature = "warp")]
    state.reconcile_warp_presence();
    let mut pending = PendingWork::default();
    let mut dirty = true;
    let mut traffic_dirty = false;
    let mut last_graph_draw = Instant::now();
    let mut last_resort = Instant::now();
    let effects_started = Instant::now();
    let mut last_effect = Instant::now();
    let mut last_flow_refresh = Instant::now();
    // How often the container router is re-checked while the raw tier is on. Slow on purpose: the
    // check shells out to the runtime's CLI, and the fact it watches (does Docker still answer) changes
    // on human timescales, not on frame timescales. It is what turns the `zapret` control red after a
    // user quits Docker, without them having to reopen the view.
    let mut last_router_check = Instant::now();
    loop {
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
        let router_finished = pending
            .router
            .as_ref()
            .is_some_and(|router| router.handle.is_finished());
        if router_finished {
            let finished = pending.router.take().expect("checked finished above");
            apply_pending_router(&mut state, rt.block_on(finished.handle), finished.notify);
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
            apply_pending_warp(&mut state, rt.block_on(finished.handle));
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
        // The virtual `Zapret` entry is present exactly while the plane is live, so a plane that
        // stopped — from the `z` control, a TUN switch, or a health tick that saw the engine exit —
        // takes the entry out of the order. Reconcile here rather than at each transition: this is
        // the one place every source of the change converges (ADR-0037 decision 2).
        if state.reconcile_zapret_view() {
            dirty = true;
        }
        // The same convergence point for the `WARP` group (`ADR-0104`), and it is the same shape for a
        // different reason: the group's presence is a local flag, but its *rows* come from a snapshot,
        // and a snapshot that arrived with an empty catalogue — or with the profile the cursor named
        // removed by another process — has to close the view rather than draw a table of nothing.
        if state.reconcile_warp_view() {
            dirty = true;
        }
        // And the presence half, which the view reconcile above reads but does not compute (`ADR-0106`).
        // The catalogue arrives from three directions — the startup read, the backend's events, and the
        // keypress reads — and this is the one place all three converge, which is the same argument
        // `reconcile_zapret_view` makes one screen up.
        #[cfg(feature = "warp")]
        if state.reconcile_warp_presence() {
            dirty = true;
        }
        // And the stale-cursor half, which the presence flag cannot see: the cursor names an id, so a
        // profile removed elsewhere leaves it pointing at a row that is gone. Gated with the catalogue
        // it reads — in a default build `warp_cursor` is never set, so there is nothing to reconcile.
        #[cfg(feature = "warp")]
        if state.reconcile_warp_cursor() {
            dirty = true;
        }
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
        if matches!(state.modal.as_ref(), Some(ModalState::Connections { .. }))
            && last_flow_refresh.elapsed() >= Duration::from_secs(1)
        {
            match rt.block_on(client.runtime_flows()) {
                Ok(flows) => {
                    if let Some(ModalState::Connections {
                        flows: current,
                        error,
                    }) = state.modal.as_mut()
                    {
                        *current = flows;
                        *error = None;
                    }
                }
                Err(err) => {
                    if let Some(ModalState::Connections { error, .. }) = state.modal.as_mut() {
                        *error = Some(err.message);
                    }
                }
            }
            last_flow_refresh = Instant::now();
            dirty = true;
        }
        if state.exit_requested {
            break;
        }
        if dirty {
            guard
                .terminal
                .draw(|f| render::draw(f, &mut state))
                .map_err(ioe)?;
            dirty = false;
            traffic_dirty = false;
            last_graph_draw = Instant::now();
        }
        if event::poll(Duration::from_millis(25)).map_err(ioe)? {
            match event::read().map_err(ioe)? {
                CEvent::Resize(_, _) => dirty = true,
                CEvent::Key(key) => {
                    let mapped = map_key(key, state.modal.is_some());
                    if mapped == Some(Action::Quit) {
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
                    if state.modal.is_some()
                        && handle_modal_key(&client, &rt, &mut state, &mut pending, key)?
                    {
                        dirty = true;
                        if state.exit_requested {
                            break;
                        }
                        continue;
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
    // The two WARP keys are the only members of this list that are `cfg`-gated, and an attribute
    // cannot sit on one alternative of an or-pattern — so they are matched in their own statement
    // ahead of the list, which keeps the list itself unconditional (`ADR-0084`).
    //
    // `w` is here even though revealing the group is a local decision: it also re-reads the snapshot,
    // and a group that opened on a catalogue the backend has since changed would show rows that are
    // gone (`ADR-0104`). The local half runs in `reduce_local`, which the caller always runs first.
    #[cfg(feature = "warp")]
    if matches!(action, Action::WarpGroup | Action::WarpWindow) {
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
            | Action::Tun
            | Action::Zapret
            | Action::Dns
            | Action::Service
            | Action::Engine
            | Action::Autostart
            | Action::Info
            | Action::Connections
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
/// `NEKOTUI_USQUE`; unreachable is the network or `--via`. A single "WARP failed" would send every
/// one of those users to the same place, which is the wrong place for three of them.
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
            "WARP требует согласия с условиями Cloudflare: откройте `W` и подтвердите".to_owned()
        }
        ErrorCode::WarpEngineUnavailable => {
            "движок WARP (usque) не найден: установите релизный архив или задайте NEKOTUI_USQUE"
                .to_owned()
        }
        ErrorCode::WarpUnreachable => {
            "WARP недостижим: ни один вариант не дал `warp=on` (таблица проб — в окне `W`)"
                .to_owned()
        }
        _ => format!("WARP: {}", error.message),
    }
}

/// The `W` window's body: the doctor's one line, then the account, the transport table and the
/// phase (§14.4 items 1–3).
///
/// Rendered to a string here rather than through a bespoke widget so the window's content is
/// testable without a frame, which is the contract `ServerDetails` and `Info` also keep.
///
/// Gated with the window it renders and the modal variant that carries it (`ADR-0084`).
#[cfg(feature = "warp")]
fn warp_window_body(
    doctor: Option<&neko_control::WarpDoctor>,
    snapshot: &neko_domain::warp::WarpSnapshot,
) -> String {
    let mut body = String::new();
    match doctor {
        Some(doctor) => body.push_str(&format!("{}\n\n", doctor.summary)),
        None => body.push_str("статус недоступен: сервис не ответил на doctor\n\n"),
    }
    body.push_str(&format!("Фаза: {:?}", snapshot.phase));
    if snapshot.primary_held {
        body.push_str(" · Primary = WARP");
    }
    body.push_str(&format!("\nПорт: {}", snapshot.port));
    if let Some(variant) = &snapshot.variant {
        body.push_str(&format!(" · вариант {variant}"));
    }
    body.push('\n');
    if let Some(probe) = &snapshot.last_probe {
        body.push_str(&format!(
            "Последняя проба: {} {:?}{}\n",
            probe.variant,
            probe.verdict,
            probe
                .latency_ms
                .map_or_else(String::new, |ms| format!(" ({ms} ms)"))
        ));
    }
    if let Some(doctor) = doctor {
        body.push_str(&format!(
            "\nАккаунт: {}\n",
            if doctor.registered {
                "зарегистрирован"
            } else {
                "не зарегистрирован — `s` выполнит setup"
            }
        ));
        body.push_str(&format!(
            "Движок: {}\n",
            doctor.engine_path.as_deref().unwrap_or("не найден")
        ));
        body.push_str(&format!("Файл секрета: {}\n", doctor.secret_file_mode));
        body.push_str(&format!("Известных вариантов: {}\n", doctor.variants_known));
        if !doctor.probes.is_empty() {
            body.push_str("Пробы:\n");
            for probe in &doctor.probes {
                body.push_str(&format!("  {} {:?}\n", probe.variant, probe.verdict));
            }
        }
    }
    body.push_str("\nаварийный канал, не для нагрузки. Esc — закрыть.");
    body
}

/// Load the zapret catalog and engine snapshot, best-effort.
///
/// Both reads are non-fatal: a machine with no engine, or a transient API failure, must not stop the
/// `z` control from at least reporting what it can. The catalog is what supplies a strategy for the
/// toggle (`z` has no selection of its own until the virtual group exists); the snapshot decides
/// which way the toggle goes and what the flash says.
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
        state.zapret_catalog = catalog;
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
        state.zapret_catalog = catalog;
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
        state.zapret_catalog = catalog;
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
async fn check_router(client: Client) -> RouterCheck {
    const ROUTER_CHECK_BUDGET: Duration = Duration::from_secs(5);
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

    if let Ok(exits) = rt.block_on(client.zapret_exits()) {
        state.record_router_probe(crate::state::RouterProbe::Answered(exits));
    }
    let existing = state.zapret_exit_port(&name, engine);

    // Pressing the key that put it up takes it down. `+` with an exit anywhere on the row is that
    // key; `shift+<n>` only is when the exit is already on that very slot.
    let stop = match (target, existing) {
        (None, Some(_)) => true,
        (Some(port), Some(current)) => port == current,
        (_, None) => false,
    };
    if stop {
        match rt.block_on(
            client.zapret_exit_down(&neko_control::ZapretExitTarget::Strategy {
                name: name.clone(),
                engine,
            }),
        ) {
            Ok(removed) => {
                state.set_flash(format!("{name} stopped · {} container(s)", removed.len()));
                if let Ok(exits) = rt.block_on(client.zapret_exits()) {
                    state.record_router_probe(crate::state::RouterProbe::Answered(exits));
                }
            }
            Err(error) => show_error(state, error),
        }
        return;
    }

    // A *different* slot is a move, not a second exit: the old container has to go before the new one
    // is published, or the strategy would answer on two ports and the `m` window would show it twice.
    if existing.is_some()
        && let Err(error) = rt.block_on(client.zapret_exit_down(
            &neko_control::ZapretExitTarget::Strategy {
                name: name.clone(),
                engine,
            },
        ))
    {
        show_error(state, error);
        return;
    }

    // No TUN question here any more. An exit's packets enter through its own published SOCKS port
    // and leave through the container's network namespace, so a TUN route on the host does not touch
    // them — the two planes never contend, and asking would be a prompt about a conflict that cannot
    // happen (ADR-0048). The slot travels straight into the transition.
    request_plane(
        client,
        rt,
        state,
        pending,
        PlaneIntent::ZapretOn {
            selector,
            port: target,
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
    // Re-read before deciding, for the same reason the AUX toggle does: "is it shared" is about the
    // machine, and a stale answer would invert the wrong way.
    if let Ok(exits) = rt.block_on(client.zapret_exits()) {
        state.record_router_probe(crate::state::RouterProbe::Answered(exits));
    }
    if !state.zapret_exit_connected(&name, engine) {
        state.set_notice(format!(
            "{name} is not connected · press `+` (or shift+<n>) to start its exit first"
        ));
        return;
    }
    let share = !state.zapret_exit_shared(&name, engine);
    match rt.block_on(client.zapret_exit_lan(&selector, share)) {
        Ok(exit) => {
            if let Ok(exits) = rt.block_on(client.zapret_exits()) {
                state.record_router_probe(crate::state::RouterProbe::Answered(exits));
            }
            // The flash is the one place the reachable address is written down, so it is the real
            // LAN address when there is one: `0.0.0.0:<port>` is a bind address, not a string
            // anyone can paste into a client on another machine.
            let endpoint = if share {
                neko_platform::net::local_ipv4().map_or_else(
                    || format!("127.0.0.1:{}", exit.host_port),
                    |ip| format!("{}:{}", ip, exit.host_port),
                )
            } else {
                format!("127.0.0.1:{}", exit.host_port)
            };
            state.set_flash(format!(
                "{name} {} · {endpoint}",
                if share {
                    "shared to the network"
                } else {
                    "is loopback-only again"
                }
            ));
        }
        Err(error) => show_error(state, error),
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
    if pending.plane_in_flight() {
        state.set_notice("a plane switch is already in progress…".to_owned());
        return true;
    }
    if pending.warp_in_flight() {
        state.set_notice("a WARP transition is already in progress…".to_owned());
        return true;
    }
    false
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
    let aux = state.effective_connection_count() - usize::from(primary.is_some());
    if aux > 0 {
        stops.push(format!("AUX      × {aux}"));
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
    // Inside the `WARP` group the row under the cursor is a **profile**, and the profile catalogue is
    // not the server catalogue — so the keys that act on a server row are re-pointed at the profile
    // here rather than left to act on `cursor_id`, which names a row the user cannot see
    // (`ADR-0104`, the same rule the `Zapret` view above is built on).
    //
    // `Enter` is the case that carries over *unchanged* rather than being re-pointed, and that is the
    // point of the group: a WARP profile **can** be the Primary, so the key that means "connect this"
    // means exactly that here too. The zapret view had to refuse it because a strategy never can
    // (ADR-0042 decision 1); the difference between the two views is that one fact.
    //
    // `a`/`i`/`d` are not here: they open or decide a modal and touch no backend, so they are routed
    // in `reduce_local`, which the caller runs before this.
    if state.warp_view {
        // The re-pointing is a `cfg`-gated *match* rather than a `cfg`-paired function per arm: a
        // `#[cfg]` is legal on a match arm (the arms below `Action::WarpToggle` in this function are
        // the precedent), and it disappears cleanly from a default build, where `warp_view` is a
        // field that can never be set and the whole block reduces to the refusal.
        #[cfg(feature = "warp")]
        match action {
            Action::SelectConnect => {
                warp_profile_connect(client, rt, state, pending);
                return Ok(());
            }
            Action::ToggleAux => {
                warp_aux_toggle(client, rt, state, pending, None);
                return Ok(());
            }
            Action::ToggleAuxPinned(digit) => {
                warp_aux_toggle(client, rt, state, pending, Some(digit));
                return Ok(());
            }
            Action::Tun => {
                warp_profile_test(client, rt, state, pending);
                return Ok(());
            }
            // `i` opens the same modal `a` does, on its **import** arm. A shortcut rather than a
            // second modal: the two answers share everything after the first question, and the only
            // difference the key makes is which one is preselected (`ADR-0104`).
            Action::Info => {
                crate::reducer::open_warp_add(state, 1);
                return Ok(());
            }
            _ => {}
        }
        if is_server_row_action(action) {
            state.set_notice(
                "that acts on a server row · ] to go back to a server group first".to_owned(),
            );
            return Ok(());
        }
    }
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
            if state.selected_id == Some(id) {
                // Enter changes the Primary role and nothing else. It used to fall through to
                // `stop_runtime` when the cursor server was the sole active Primary — which made the
                // most-pressed key in the interface the one that tore down TUN, the zapret plane and
                // every AUX connection. Resetting is now its own confirmed key (`shift+enter` / `\`,
                // see `Action::ResetRuntime`), and pressing Enter on a server that is already Primary
                // is a no-op with a notice rather than a silent rebuild of the same plan.
                if state
                    .primary_connection()
                    .is_some_and(|connection| connection.server_id == id)
                {
                    state.set_notice(
                        "already the Primary connection · shift+enter resets everything".to_owned(),
                    );
                    return Ok(());
                }
                let runtime = rt.block_on(client.connect_primary(id))?;
                state.replace_runtime(runtime);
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
                let runtime = rt.block_on(client.toggle_aux(id, None))?;
                state.replace_runtime(runtime);
            }
        }
        Action::ToggleAuxPinned(digit) => {
            if state.zapret_view {
                zapret_aux_toggle(client, rt, state, pending, Some(digit));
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
                let runtime = rt.block_on(client.toggle_aux(id, Some(port)))?;
                state.replace_runtime(runtime);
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
                let runtime = rt.block_on(client.toggle_lan(id))?;
                state.replace_runtime(runtime);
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
                let body = server_details::format(&details);
                state.modal = Some(ModalState::ServerDetails {
                    server_id: id,
                    title,
                    body,
                    canonical_uri: details.canonical_uri,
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
            if zapret_toggle_stops(state) {
                request_plane(client, rt, state, pending, PlaneIntent::ZapretOff);
            } else {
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
                request_plane(client, rt, state, pending, PlaneIntent::DnsEnable);
            }
        }
        // Gated with the `Action` variants they handle and the client methods they call
        // (`ADR-0084`). An arm for an `Action` that no key can produce would be unreachable, and the
        // compiler says so — which is why the `cfg` belongs on the arm rather than on the body.
        #[cfg(feature = "warp")]
        Action::WarpGroup => {
            // `w` reveals the group (`ADR-0104`), and the reveal is a **read** first: the catalogue is
            // the backend's, and a group that opened on rows the backend has since dropped would be a
            // table of profiles none of which can be selected. Best-effort, like `W`: an unreachable
            // daemon opens the group and says so rather than swallowing the key.
            if let Ok(snapshot) = rt.block_on(client.warp_status()) {
                state.set_warp(snapshot);
            }
            // Pressed on the group it revealed, it puts the group away — the same toggle it always
            // had, moved from "the channel" to "the view". The channel is `Enter` now (`ADR-0104`),
            // and it is the key that means "connect this row" in every other view, which is why it is
            // the one that carries the meaning rather than a new key being invented for it.
            //
            // The flag toggled is the **presence**, not the view, and that is a fix: the two come
            // apart whenever the user leaves the view with `]` while the group stays in the bar
            // (`switch_group_index` clears `warp_view` and deliberately leaves the presence alone), and
            // toggling the view from there meant `w` *opened* the table instead of putting the group
            // away — so the group could not be hidden at all from that state, and no notice about a
            // state change appeared because no state changed (measured — M6).
            let target = !state.warp_group_shown;
            set_warp_view(state, target);
        }
        #[cfg(feature = "warp")]
        Action::WarpWindow => {
            // A read, then a modal: the window must be able to explain an unavailable channel, which
            // is exactly the state a user opens it in. Both reads are best-effort — the window still
            // opens and says what it could not read rather than failing the key press.
            if let Ok(snapshot) = rt.block_on(client.warp_status()) {
                state.set_warp(snapshot);
            }
            let doctor = rt.block_on(client.warp_doctor()).ok();
            state.modal = Some(ModalState::Warp {
                body: warp_window_body(doctor.as_ref(), &state.warp),
            });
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
                state.service = updated;
                state.set_flash("service installed · autostart enabled".into());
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
            state.service = updated;
            state.set_flash(if autostart {
                "service autostart enabled".into()
            } else {
                "service autostart disabled".into()
            });
        }
        Action::Connections => {
            // The exits are read here as well as the flows, because the window's AUX list is made of
            // both and they come from two different places: the flows are sing-box's view of the
            // runtime, the exits are containers this product started. A failure to read the exits is
            // not a failure to open the window — the flows are still worth showing — and it is now
            // also not a claim about the machine: the read is recorded as a probe, so an unanswered
            // one leaves the last corroborated list in place instead of blanking it.
            if let Ok(exits) = rt.block_on(client.zapret_exits()) {
                state.record_router_probe(crate::state::RouterProbe::Answered(exits));
            }
            match rt.block_on(client.runtime_flows()) {
                Ok(flows) => state.modal = Some(ModalState::Connections { flows, error: None }),
                Err(err) => {
                    state.modal = Some(ModalState::Connections {
                        flows: Vec::new(),
                        error: Some(err.message),
                    });
                }
            }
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
            });
            state.set_flash(format!(
                "imported successfully · {valid} valid · {duplicates} duplicates · {invalid} invalid"
            ));
        }
        Err(err) => show_error(state, err),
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
/// Move to a position in the [`crate::state::GroupRef`] order: the virtual `Zapret` and `WARP` views
/// (no API call — they are views, not selections), or the real group the entry names.
///
/// The two virtual entries are the first two positions, in that order, each present only when its own
/// predicate says so — which is why the arm is on the [`crate::state::GroupRef`] the position resolves
/// to and never on the position itself (`ADR-0104`).
fn switch_group_position(
    client: &Client,
    rt: &tokio::runtime::Handle,
    state: &mut UiState,
    pending: &mut PendingWork,
    position: usize,
) -> Result<(), neko_domain::PublicError> {
    // The `GroupRef` carries the real group's *index*, so the caller must not re-derive it from the
    // position: the virtual entries shift every real one while they are present, and subtracting a
    // constant here would select the wrong group the moment one of them stops (ADR-0037 decision 2).
    match state.group_ref_at(position) {
        Some(crate::state::GroupRef::Zapret) => {
            enter_zapret_view(client, rt, state, pending);
            Ok(())
        }
        Some(crate::state::GroupRef::Warp) => {
            // Only the *body* is gated, not the arm: `GroupRef::Warp` exists in every build, so
            // removing the arm would leave the match non-exhaustive. In a default build
            // `warp_group_shown` is never set, `group_ref_at` never yields this arm, and the empty
            // body is exactly the right amount of work.
            #[cfg(feature = "warp")]
            set_warp_view(state, true);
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
        // The two virtual views are one table each and there is one cursor: being in both at once
        // would mean the server panel has two claimants for the same area, and the order would place
        // the `Zapret` group above a `WARP` table (`ADR-0104`).
        state.warp_view = false;
        state.focus = crate::state::FocusPanel::Servers;
        place_zapret_cursor(state);
        state.set_notice(
            "Zapret strategies · Enter activates · l tests this row and below · ] leaves the group"
                .to_owned(),
        );
    }
}

/// Reveal or put away the virtual `WARP` group, and open or close its view (`ADR-0104`, `ADR-0106`).
///
/// Two facts move here and they are separable on purpose. The group's **presence** in the walk order
/// is what `w` toggles, and since `ADR-0106` it is *derived* — the session's own hide plus the
/// catalogue — so this function records the hide and re-derives; `warp_view` is which table the
/// cursor is on. They move together in both directions, so the user never sees a group row they
/// cannot open nor an open group that the bar does not list.
///
/// Deliberately *not* a `set_current_group` call, for the reason [`enter_zapret_view`] gives: the
/// virtual group has no `GroupId`, must not be written to `groups`, and must not disturb
/// `status.current_group_id`, so closing it restores the server catalog with no round trip.
///
/// The notice is set **first**, in both directions, and that is a fix rather than a tidy-up: the
/// early return below used to sit above it, so the one call where the group was already shown and the
/// view already open left no message at all (measured — M6). Every call now announces the presence it
/// produced.
///
/// Infallible: the snapshot read is the caller's, because that is the part that can fail and its
/// failure has a notice of its own. This function moves the interface and nothing else.
#[cfg(feature = "warp")]
fn set_warp_view(state: &mut UiState, open: bool) {
    state.set_warp_group_hidden(!open);
    state.reconcile_warp_presence();
    state.set_notice(warp_view_notice(state, open));
    if !open {
        state.warp_view = false;
        return;
    }
    state.zapret_view = false;
    state.focus = crate::state::FocusPanel::Servers;
    if state.warp_view {
        return;
    }
    state.warp_view = true;
    state.place_warp_cursor();
}

/// What to say after the group's presence was moved.
///
/// Three answers rather than two, because "the user asked for it" and "it is there" are different
/// facts and the catalogue can separate them: asking to show a group that has no profiles would
/// otherwise say "shown" over an empty bar. That case is the one a fresh install is in, and the user
/// who pressed `w` and saw nothing happen would conclude the key is broken.
#[cfg(feature = "warp")]
fn warp_view_notice(state: &UiState, open: bool) -> String {
    if !open {
        return "WARP group hidden · w shows it again".to_owned();
    }
    if state.warp_entry_present() {
        "WARP group shown · Enter connects · a adds a profile · t tests · ] leaves the group"
            .to_owned()
    } else {
        "no WARP profiles yet · a adds one — the group appears with its first profile".to_owned()
    }
}

/// `Enter` on a WARP profile: ask for the connection, and return to the frame at once.
///
/// # Why connecting is two calls and not one
///
/// `profile_use` chooses what `up` will start; `toggle` is §7.3's one transition, and it reads the
/// phase rather than counting presses. Connecting to a profile that is not the chosen one is
/// therefore genuinely two operations, and the second is a **re-connection** rather than a start:
/// there is one sidecar on one port, so switching profiles while it is up has to come down first.
/// Folding that into a single `toggle` would either refuse or leave the old profile running under the
/// new profile's name — the exact class of lie this interface exists not to tell.
///
/// The down/up pair is only taken when the tunnel really is up on a *different* profile. In every
/// other case the single `toggle` is the whole gesture, and its direction is the service's.
///
/// # Why the sequence is not run here
///
/// It used to be, and that was the reported freeze: the second `toggle` reaches `WarpControl::up`,
/// whose attempt sweep runs under a 40-second budget. The whole sequence therefore moves into
/// [`run_warp_intent`] and this function becomes the *decision* — which profile, from which state —
/// plus the notice that explains the wait. The two facts the sequence branches on (`active`, `up`)
/// are read here, off the snapshot the interface already holds, so the task needs no read of its own
/// before it starts working.
#[cfg(feature = "warp")]
fn warp_profile_connect(
    client: &Client,
    rt: &tokio::runtime::Handle,
    state: &mut UiState,
    pending: &mut PendingWork,
) {
    if refuse_while_switching(state, pending) {
        return;
    }
    let Some(profile) = state
        .warp_selected()
        .map(|profile| (profile.id.clone(), profile.name.clone()))
    else {
        state.set_notice("no WARP profile under the cursor · a adds one".to_owned());
        return;
    };
    let (id, name) = profile;
    let intent = WarpIntent::Connect {
        active: state.warp_profile_is_active(&id),
        up: state.warp.phase == neko_domain::warp::WarpPhase::Up,
        id,
        name,
    };
    request_warp(client, rt, state, pending, intent);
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
        WarpIntent::Connect { name, .. } => format!("connecting to WARP {name}…"),
        WarpIntent::Test { name, .. } => format!("probing WARP variants of {name}…"),
        // The request notice item 2 asks for, and it is only possible because the work moved off the
        // render thread: a notice drawn while the thread is blocked in the request would appear *after*
        // it, which is not a notice but a report.
        WarpIntent::Add { source, .. } => {
            if *source == 0 {
                "obtaining a WARP profile from Cloudflare…".to_owned()
            } else {
                "importing a WARP profile…".to_owned()
            }
        }
    };
    let client = client.clone();
    let handle = rt.spawn(async move { run_warp_intent(&client, intent).await });
    pending.warp = Some(PendingWarp { handle });
    state.set_notice(notice);
}

/// Run one WARP transition to completion, on the runtime rather than the render thread.
///
/// The two steps are the two calls the inline version made, in the same order and with the same
/// guards; what changed is *where* they run. The snapshot each step answers with is carried out
/// rather than applied, because the render thread owns the state and this task must not be a second
/// writer of it.
///
/// Every refusal carries the snapshot it left behind, and that is the one place this differs from a
/// plain `Result`: `profile_use` succeeding and the following `toggle` failing leaves the chosen
/// profile **changed**, and the up-leg failing leaves the sidecar running with the Primary moved
/// (§22.16). A caller that reported the failure without the snapshot would draw the profile the user
/// moved away from.
#[cfg(feature = "warp")]
async fn run_warp_intent(client: &Client, intent: WarpIntent) -> WarpOutcome {
    match intent {
        WarpIntent::Connect {
            id,
            name,
            active,
            up,
        } => {
            // Step one: choose the profile, when the cursor is not already on the chosen one.
            if !active && let Err(error) = client.warp_profile_use(&id).await {
                // Nothing changed yet, so there is no snapshot to hand back.
                return WarpOutcome {
                    warp: None,
                    message: WarpMessage::ConnectRefused { error },
                };
            }
            // Step two, and only on the one path where `toggle` would read the phase backwards: the
            // sidecar is running a profile we just stopped choosing, so the honest sequence is down
            // — which restores the Primary per §22.16 — and then up on the new one.
            if up
                && !active
                && let Err(error) = client.warp_toggle().await
            {
                // §22.16: a failed down leaves the sidecar **running**, and the user is still pointed
                // at a working emergency channel. Reported as "still on", never as a stop that worked
                // — which is why the snapshot is re-read and handed back with the refusal.
                return WarpOutcome {
                    warp: client.warp_status().await.ok(),
                    message: WarpMessage::ConnectRefused { error },
                };
            }
            match client.warp_toggle().await {
                Ok(snapshot) => WarpOutcome {
                    warp: Some(snapshot),
                    message: WarpMessage::Connect { name },
                },
                Err(error) => WarpOutcome {
                    warp: client.warp_status().await.ok(),
                    message: WarpMessage::ConnectRefused { error },
                },
            }
        }
        WarpIntent::Test { id, name } => match client.warp_profile_test(&id).await {
            Ok(reports) => WarpOutcome {
                // The verdicts are written by the probe, so the table is re-read rather than patched
                // from the reports: one source for what a row says, and it is the backend's. Read
                // *here* so the render thread still does no I/O on this path.
                warp: client.warp_status().await.ok(),
                message: WarpMessage::Sweep { name, reports },
            },
            Err(error) => WarpOutcome {
                warp: None,
                message: WarpMessage::SweepRefused { error },
            },
        },
        WarpIntent::Add {
            source,
            transport,
            path,
        } => {
            // The terms are accepted **by the action**, not by a tick: pressing create on the
            // generate row is the user saying yes, and the modal says in one line what that means.
            // The backend's gate is unchanged and still refuses a caller that has not accepted —
            // this passes `true` because the user just did (handbook §11.4 is about defaults).
            let added = if source == 0 {
                client
                    .warp_profile_add_generated(transport, None, true)
                    .await
            } else if path.is_empty() {
                return WarpOutcome {
                    warp: None,
                    message: WarpMessage::AddRefused {
                        error: neko_domain::PublicError::new(
                            ErrorCode::InvalidArgument,
                            "a path is required to import a profile",
                        ),
                        source,
                        transport,
                        path,
                    },
                };
            } else {
                client.warp_profile_add_import(&path).await
            };
            match added {
                Ok(added) => WarpOutcome {
                    warp: client.warp_status().await.ok(),
                    message: WarpMessage::Added {
                        id: added.id.clone(),
                        name: added.name,
                    },
                },
                Err(error) => WarpOutcome {
                    warp: None,
                    message: WarpMessage::AddRefused {
                        error,
                        source,
                        transport,
                        path,
                    },
                },
            }
        }
    }
}

/// Apply the result of a finished [`PendingWarp`], polled from `run_blocking`.
///
/// The one place a WARP transition's result reaches the interface, for the same reason
/// [`apply_pending_plane`] is the one place a plane transition's does: the snapshot behind the header
/// marker, the rows the table draws and the footer's flash are three readers of one event, and
/// updating them at three moments is the disagreement this track exists to remove.
///
/// The join error is a panic in the task rather than a refusal from the backend, and it is reported
/// as such: it has no `ErrorCode` of the subsystem's and it must not be dressed as one.
#[cfg(feature = "warp")]
fn apply_pending_warp(state: &mut UiState, joined: Result<WarpOutcome, tokio::task::JoinError>) {
    let outcome = match joined {
        Ok(outcome) => outcome,
        Err(join_error) => {
            state.set_error_flash(format!("WARP task failed: {join_error}"));
            return;
        }
    };
    if let Some(warp) = outcome.warp {
        state.set_warp(warp);
    }
    match outcome.message {
        // "Connected" versus "disconnected" is a question about the phase that landed, not about the
        // key that was pressed, so it is answered from the snapshot `set_warp` just wrote.
        WarpMessage::Connect { name } => {
            state.set_flash(if state.warp_on() {
                format!("WARP {name} — аварийный канал, не для нагрузки")
            } else {
                format!("WARP {name} отключён — Primary возвращён")
            });
        }
        // A refusal is red rather than a grey hint, and the two refusals that read the same are one
        // arm: the message is the refusal's own text, so a connect and a sweep that both failed say
        // the same thing in the same way.
        WarpMessage::ConnectRefused { error } | WarpMessage::SweepRefused { error } => {
            state.set_error_flash(warp_notice(&error));
        }
        WarpMessage::Sweep { name, reports } => {
            state.set_flash(format!("{name} · {}", warp_sweep_summary(&reports)));
        }
        WarpMessage::Added { id, name } => {
            // The cursor lands on the new row, and the profile is **not** made active: obtaining a
            // tunnel and connecting to one are two actions, and the second is `Enter` on the row.
            // Switching the active profile here would connect the user to a tunnel they have not
            // chosen yet — and would silently replace whichever profile was already chosen.
            state.warp_cursor = Some(id);
            state.place_warp_cursor();
            state.set_flash(format!("WARP profile added: {name}"));
        }
        WarpMessage::AddRefused {
            error,
            source,
            transport,
            path,
        } => {
            // The modal comes back with the refusal inside it, because every ordinary refusal here is
            // fixed by changing something in it — the blocked endpoint, a file that is not a WARP
            // profile, a path that was not given. The cursor is put back on the row that failed, which
            // is the difference between a form that reopens and a form that reopens *helpfully*: an
            // import refusal lands on the path row, a generate refusal on the action row.
            state.modal = Some(ModalState::WarpAdd {
                source,
                transport,
                path,
                field: if source == 0 { 3 } else { 2 },
                error: Some(warp_notice(&error)),
            });
        }
    }
}

/// `+` / `shift+<n>` on a WARP profile: put the profile's SOCKS row on an AUX slot, or take it off.
///
/// The row is the one `up` created — [`neko_domain::warp::WarpSnapshot::server_id`] — and it is the
/// only WARP address the runtime can dial: one sidecar, one port, so a profile that is not up has no
/// row and no AUX slot to give it. Both refusals below are named rather than worked around, because
/// the user pressed an AUX key and starting or switching a tunnel is not what an AUX key does.
///
/// The call itself stays on the render thread, unlike `Enter` and `t`: it is **one** call with no
/// sweep behind it — the same `toggle_aux` the server list's `+` makes — and moving it into the
/// pending machinery while the server list's `+` stayed inline would make the two AUX keys behave
/// differently for no reason a user could observe. What it *does* take from that machinery is the
/// refusal: an AUX slot cannot be handed to a row that a WARP transition is about to re-point or
/// remove.
#[cfg(feature = "warp")]
fn warp_aux_toggle(
    client: &Client,
    rt: &tokio::runtime::Handle,
    state: &mut UiState,
    pending: &PendingWork,
    pinned_slot: Option<u8>,
) {
    if refuse_while_switching(state, pending) {
        return;
    }
    let Some(row) = state.warp.server_id else {
        state.set_notice("WARP is not up · Enter connects this profile first".to_owned());
        return;
    };
    // The row belongs to the profile that is up, and that is not necessarily the one under the
    // cursor. Silently AUX-ing it would hand the user a local port for a tunnel they did not point at.
    let is_running_profile = state
        .warp_selected()
        .is_some_and(|profile| state.warp_profile_is_active(&profile.id));
    if !is_running_profile {
        state.set_notice(
            "this AUX slot belongs to the running profile · Enter switches to this one".to_owned(),
        );
        return;
    }
    let port = match pinned_slot {
        Some(digit) => match neko_domain::ports::aux_port(state.base_port, u16::from(digit)) {
            Some(port) => Some(port),
            None => {
                state.set_notice(format!("shift+{digit} is not an AUX slot"));
                return;
            }
        },
        None => None,
    };
    match rt.block_on(client.toggle_aux(row, port)) {
        Ok(runtime) => {
            state.replace_runtime(runtime);
            // §4 R1: every WARP transition ends with a severity — and the *direction* is read off the
            // runtime that just landed rather than assumed, because this key is a toggle. Saying
            // "on AUX slot 3" after a press that took the row **off** slot 3 would be the same class
            // of lie as a stop reported as a start.
            let on_aux = state
                .runtime
                .applied
                .connections
                .iter()
                .any(|connection| !connection.primary && connection.server_id == row);
            state.set_flash(if on_aux {
                match pinned_slot {
                    Some(slot) => format!("WARP row on AUX slot {slot}"),
                    None => "WARP row on an AUX slot".to_owned(),
                }
            } else {
                "WARP row removed from AUX".to_owned()
            });
        }
        Err(error) => state.set_error_flash(error.message.clone()),
    }
}

/// `t` on a WARP profile: sweep the variants of the profile the engine would start.
///
/// The sweep runs the **active** profile — the engine has one model of "what `up` would start", and
/// iter-35 fixed that as the contract. Testing a profile the cursor is on but the engine is not would
/// report one profile's verdicts under another profile's name, so the backend refuses it by name and
/// this key passes the cursor's id through so that the refusal is about the row the user chose.
///
/// The wait moves off the render thread with the connect sequence, and for the same reason: a sweep
/// walks every variant in turn — a probe each, `PROBE_TIMEOUT` each — so it is seconds of blocked
/// frames, which is the shape the maintainer reported. The notice that used to be set here survives
/// the move, in [`request_warp`], where it is now drawn *before* the sweep rather than instead of it.
#[cfg(feature = "warp")]
fn warp_profile_test(
    client: &Client,
    rt: &tokio::runtime::Handle,
    state: &mut UiState,
    pending: &mut PendingWork,
) {
    if refuse_while_switching(state, pending) {
        return;
    }
    let Some((id, name)) = state
        .warp_selected()
        .map(|profile| (profile.id.clone(), profile.name.clone()))
    else {
        state.set_notice("no WARP profile under the cursor · a adds one".to_owned());
        return;
    };
    request_warp(client, rt, state, pending, WarpIntent::Test { id, name });
}

/// One line for a variant sweep: `3/4 variants on WARP · best 42 ms`.
///
/// Counted from the reports rather than from a stored verdict, because this is the flash for *this*
/// sweep: a profile whose last stored verdict is a week old must not be what the user reads as the
/// answer to the key they just pressed.
#[cfg(feature = "warp")]
fn warp_sweep_summary(reports: &[neko_domain::warp::WarpProbeReport]) -> String {
    use neko_domain::warp::WarpVerdict;
    if reports.is_empty() {
        return "no variants were probed".to_owned();
    }
    let on = reports
        .iter()
        .filter(|report| matches!(report.verdict, WarpVerdict::On | WarpVerdict::Plus))
        .count();
    let best = reports
        .iter()
        .filter_map(|report| report.latency_ms)
        .min()
        .map_or(String::new(), |ms| format!(" · best {ms} ms"));
    format!("{on}/{} variants on WARP{best}", reports.len())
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
    // Any real-group selection ends both virtual views — they are different tables, and leaving one
    // set would render servers under a `Zapret` or `WARP` header. The group *presence* flag is not
    // cleared: `w` put the WARP group in the bar and selecting a real group is not a request to take
    // it out again (`ADR-0104`).
    state.zapret_view = false;
    state.warp_view = false;
    state.status.current_group_id = Some(id);
    state.status.current_group_revision = Some(c.revision);
    state.status.current_group_server_count = u32::try_from(c.total).unwrap_or(u32::MAX);
    state.cursor_id = state
        .catalog
        .replace(c.revision, c.rows, state.sort, state.cursor_id);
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
        state.cursor_id = state
            .catalog
            .replace(c.revision, c.rows, state.sort, state.cursor_id);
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
        state.cursor_id = state
            .catalog
            .replace(c.revision, c.rows, state.sort, state.cursor_id);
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
const fn flip_transport(
    current: neko_domain::warp::WarpTunnelKind,
) -> neko_domain::warp::WarpTunnelKind {
    use neko_domain::warp::WarpTunnelKind;
    match current {
        WarpTunnelKind::WireGuard => WarpTunnelKind::Masque,
        WarpTunnelKind::Masque => WarpTunnelKind::WireGuard,
    }
}

/// The `a` modal's rows, driven by a key — the whole of the cursor list (`ADR-0109`).
///
/// Extracted from the modal's arm so the new navigation is testable without a backend: the arm needs
/// a `Client` and a runtime to reach the create, and a test that had to build both in order to press
/// `Down` is a test nobody writes. This function touches no backend, no state and no terminal — it is
/// the four fields the modal owns and one keystroke.
///
/// The shape is two axes, which is the change: `Up`/`Down` (and `Tab`/`Shift+Tab`) move the cursor
/// between rows, `Left`/`Right`/`Space` change the value **on the row the cursor is on**, and `Enter`
/// activates that row. The create is *not* here — the caller owns it, because submitting leaves the
/// modal and enters the pending machinery.
///
/// `error` is cleared by every movement and every change, because the refusal it held was about the
/// value that has just stopped being the value.
#[cfg(feature = "warp")]
fn warp_add_row_key(
    source: &mut u8,
    transport: &mut neko_domain::warp::WarpTunnelKind,
    path: &mut String,
    field: &mut u8,
    error: &mut Option<String>,
    key: crossterm::event::KeyEvent,
) {
    match key.code {
        KeyCode::Tab | KeyCode::Down => {
            *field = (*field + 1) % 4;
            *error = None;
        }
        KeyCode::BackTab | KeyCode::Up => {
            *field = (*field + 3) % 4;
            *error = None;
        }
        // `Enter` on a setting row flips it, so the cursor list has one "do the thing" key rather
        // than `Enter` on one row and `Space` on the rest. On the action row the caller has already
        // taken it, and on the path row there is nothing to activate — the text is edited live.
        KeyCode::Enter | KeyCode::Left | KeyCode::Right | KeyCode::Char(' ') if *field == 0 => {
            *source = 1 - *source;
            *error = None;
        }
        KeyCode::Enter | KeyCode::Left | KeyCode::Right | KeyCode::Char(' ') if *field == 1 => {
            *transport = flip_transport(*transport);
            *error = None;
        }
        KeyCode::Enter => {}
        // The path row is a text field, so every remaining key goes to the editor. It is the last
        // arm for exactly that reason: nothing may fall through it.
        _ if *field == 2 => {
            edit_text(path, key, false);
            *error = None;
        }
        _ => {}
    }
}

fn handle_modal_key(
    client: &Client,
    rt: &tokio::runtime::Handle,
    state: &mut UiState,
    pending: &mut PendingWork,
    key: crossterm::event::KeyEvent,
) -> Result<bool, neko_domain::PublicError> {
    let mapped = map_key(key, true);
    let Some(mut modal) = state.modal.take() else {
        return Ok(false);
    };
    if key.code == KeyCode::Esc {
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
                    error: None,
                });
            }
            ModalState::GroupDeleteConfirm { manager_index, .. } => {
                state.modal = Some(ModalState::GroupManager {
                    index: clamp_group_position(state, *manager_index),
                    error: None,
                });
            }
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
            ));
    // A second binding rather than a fourth alternative in the pattern above: an attribute cannot sit
    // on one alternative of an or-pattern, so a `cfg`-gated variant cannot join that list
    // (`ADR-0084`).
    //
    // The `WARP` add modal is **not** here, and it is now the modal's own rule rather than an
    // exclusion: plain `Enter` activates the row under the cursor, which is what the cursor list is
    // for, and the row that creates is a row the user has to be *on* — it is drawn with its own
    // marker and its own line. So `Enter` on it is an explicit act with a visible subject, and the
    // mis-key the old design was guarding against ("a stray Enter that registered a device") cannot
    // happen while the cursor is on a setting. `Ctrl+Enter`/`F2` still creates from any row, which is
    // the escape hatch for a user who has learned the old binding.
    #[cfg(feature = "warp")]
    let submit = submit
        || (key.code == KeyCode::Enter && matches!(&modal, ModalState::WarpRemoveConfirm { .. }));
    match &mut modal {
        ModalState::ServerDetails {
            server_id,
            canonical_uri,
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
        // The `a` modal of the `WARP` group (`ADR-0104`). Four fields, moved with `Tab`; `Ctrl+Enter`
        // creates. `Enter` deliberately does **not** submit: registering a device accepts Cloudflare's
        // terms and writes a secrets file, and a modal with four fields is one where Enter is the key
        // that moves on, not the key that commits.
        #[cfg(feature = "warp")]
        ModalState::WarpAdd {
            source,
            transport,
            path,
            field,
            error,
        } => {
            // The create is **deferred**, and that is the second half of the reported freeze: the
            // generate arm posts to Cloudflare's registration endpoint, which on a network that blocks
            // it runs until the client's timeout. Awaiting it here froze the interface *and* made the
            // "requesting a config" notice impossible — there was no frame in between to draw it in.
            // The decision is made here; `run_warp_intent` does the work; `apply_pending_warp` lands
            // the result, reopening this modal with the refusal inside it when the create failed.
            if submit || (key.code == KeyCode::Enter && *field == 3) {
                let create = WarpIntent::Add {
                    source: *source,
                    transport: *transport,
                    path: path.trim().to_owned(),
                };
                // The modal closes and the notice explains the wait. A refusal reopens it, so the
                // typed path is not lost — which is the property the synchronous version got by
                // simply not closing, and the only thing that had to be rebuilt here.
                request_warp(client, rt, state, pending, create);
                return Ok(true);
            }
            // Two axes, and this is the whole of the change (`ADR-0109`): `Up`/`Down` move the cursor
            // between rows and `Left`/`Right` change the value **on the row it is on**. `Tab`/`Shift+Tab`
            // keep working as the second way to move, because they are what a user of the old modal
            // already has in their fingers and nothing about a cursor list makes them wrong.
            warp_add_row_key(source, transport, path, field, error, key);
            state.modal = Some(modal);
        }
        // `d` on a profile (`ADR-0104`). The confirmation is the last chance before a secrets file is
        // deleted, and the backend's two refusals — the active profile and the one that came from
        // `account.json` — arrive as a notice, because by then there is nothing left to fix here.
        #[cfg(feature = "warp")]
        ModalState::WarpRemoveConfirm { id, .. } => {
            if submit {
                match rt.block_on(client.warp_profile_remove(id)) {
                    Ok(snapshot) => {
                        state.set_warp(snapshot);
                        // The cursor named the row that just went away, so it is re-placed from what is
                        // left. Left alone it would point at a profile that no longer exists, and the
                        // next `Enter` would act on nothing while the table showed a highlighted row.
                        state.warp_cursor = None;
                        state.place_warp_cursor();
                        state.set_flash("WARP profile removed".to_owned());
                    }
                    Err(err) => state.set_error_flash(warp_notice(&err)),
                }
                return Ok(true);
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
        ModalState::ImportPreview { token, .. } if key.code == KeyCode::Enter => {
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
            rt.block_on(client.delete_server(group, server, state.catalog.revision))?;
            reload_current(client, rt, state)?;
            state.set_flash("server deleted".into());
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
            let runtime = rt.block_on(client.stop_runtime())?;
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
        ModalState::GroupManager { index, error } => {
            // The row order is `group_manager_rows`'s — the virtual `Zapret` entry first while the
            // raw tier is enabled, then the stored groups in `state.group_order()`'s order — so
            // `index` is a POSITION in that order, exactly what it is for `[`/`]`
            // (`group_ref_position`). Everything below that acts on a stored group maps the position
            // through the walk order first; position 0 below the offset has no stored group to act
            // on, and says so rather than acting on the wrong one.
            let offset = usize::from(state.zapret_entry_present());
            let positions = state.groups.len() + offset;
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
                } else if let Some(mut stored) = state.group_order().get(*index - offset).copied() {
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
                    let followed = (*index >= offset)
                        .then(|| state.group_order().get(*index - offset).copied())
                        .flatten();
                    state.group_sort = state.group_sort.cycle();
                    if let Some(row) = followed {
                        *index = state
                            .group_ref_position(crate::state::GroupRef::Real(row))
                            .unwrap_or(*index);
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
                    } else if let Some(group) = state.groups.get(*index - offset).cloned() {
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
                    if *index < offset {
                        *error =
                            Some("the Zapret entry is virtual; it has nothing to delete".into());
                    } else if let Some(group) = state.groups.get(*index - offset).cloned() {
                        state.modal = Some(ModalState::GroupDeleteConfirm {
                            group_id: group.id,
                            revision: group.revision,
                            name: group.name,
                            manager_index: *index,
                            error: None,
                        });
                        return Ok(true);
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
        ModalState::ProfileManager { index } => {
            match key.code {
                KeyCode::Up | KeyCode::Char('k') => *index = index.saturating_sub(1),
                KeyCode::Down | KeyCode::Char('j') => {
                    if !state.profiles.is_empty() {
                        *index = (*index + 1).min(state.profiles.len() - 1);
                    }
                }
                KeyCode::Enter => {
                    if let Some(profile) = state.profiles.get(*index) {
                        let active = rt.block_on(client.set_active_profile(profile.id))?;
                        state.profiles = rt.block_on(client.profiles())?;
                        state.status.active_profile_id = Some(active.id);
                        state.selected_id = active.selected_server_id;
                        state.set_flash(format!("active profile: {}", active.name));
                        return Ok(true);
                    }
                }
                KeyCode::Char('N') => {
                    state.modal = Some(ModalState::ProfileEdit {
                        profile_id: None,
                        name: String::new(),
                        mode: neko_domain::ProfileMode::GlobalProxy,
                        final_outbound: neko_domain::RuleAction::Proxy,
                        field: 0,
                    });
                    return Ok(true);
                }
                KeyCode::Char('e' | 'v') => {
                    if let Some(profile) = state.profiles.get(*index).cloned() {
                        state.modal = Some(ModalState::ProfileEdit {
                            profile_id: Some(profile.id),
                            name: profile.name,
                            mode: profile.mode,
                            final_outbound: profile.final_outbound,
                            field: 0,
                        });
                        return Ok(true);
                    }
                }
                KeyCode::Char('r') => {
                    if let Some(profile) = state.profiles.get(*index).cloned() {
                        let rules = rt.block_on(client.split_rules(profile.id))?;
                        state.modal = Some(ModalState::SplitRules {
                            profile_id: profile.id,
                            profile_name: profile.name,
                            rules,
                            index: 0,
                        });
                        return Ok(true);
                    }
                }
                KeyCode::Char('D') | KeyCode::Delete => {
                    if let Some(profile) = state.profiles.get(*index).cloned() {
                        rt.block_on(client.delete_profile(profile.id))?;
                        state.profiles = rt.block_on(client.profiles())?;
                        if !state.profiles.is_empty() {
                            *index = (*index).min(state.profiles.len() - 1);
                        }
                        state.set_flash(format!("profile deleted: {}", profile.name));
                    }
                }
                _ => {}
            }
            state.modal = Some(modal);
        }
        ModalState::ProfileEdit {
            profile_id,
            name,
            mode,
            final_outbound,
            field,
        } => {
            if submit {
                let saved = if let Some(id) = *profile_id {
                    rt.block_on(client.update_profile(
                        id,
                        name.trim().to_owned(),
                        *mode,
                        *final_outbound,
                    ))?
                } else {
                    rt.block_on(client.create_profile(
                        name.trim().to_owned(),
                        *mode,
                        *final_outbound,
                    ))?
                };
                state.profiles = rt.block_on(client.profiles())?;
                state.set_flash(format!("profile saved: {}", saved.name));
                return Ok(true);
            }
            match key.code {
                KeyCode::Tab => *field = (*field + 1) % 3,
                KeyCode::Left if *field == 1 => *mode = cycle_profile_mode(*mode, -1),
                KeyCode::Right if *field == 1 => *mode = cycle_profile_mode(*mode, 1),
                KeyCode::Left if *field == 2 => {
                    *final_outbound = cycle_rule_action(*final_outbound, -1);
                }
                KeyCode::Right if *field == 2 => {
                    *final_outbound = cycle_rule_action(*final_outbound, 1);
                }
                _ if *field == 0 => edit_text(name, key, false),
                _ => {}
            }
            state.modal = Some(modal);
        }
        ModalState::Connections { flows, error } => {
            if key.code == KeyCode::Char('r') {
                // `r` refreshes both halves of what the window shows, for the same reason opening it
                // reads both: a refresh that updated the flows and left the exit list alone would be
                // a stale half inside a screen the user just asked to be made current.
                if let Ok(exits) = rt.block_on(client.zapret_exits()) {
                    state.record_router_probe(crate::state::RouterProbe::Answered(exits));
                }
                match rt.block_on(client.runtime_flows()) {
                    Ok(updated) => {
                        *flows = updated;
                        *error = None;
                    }
                    Err(err) => *error = Some(err.message),
                }
            }
            state.modal = Some(modal);
        }
        ModalState::SplitRules {
            profile_id,
            profile_name,
            rules,
            index,
        } => {
            match key.code {
                KeyCode::Up | KeyCode::Char('k') => *index = index.saturating_sub(1),
                KeyCode::Down | KeyCode::Char('j') => {
                    if !rules.is_empty() {
                        *index = (*index + 1).min(rules.len() - 1);
                    }
                }
                KeyCode::Char('a' | 'N') => {
                    state.modal = Some(ModalState::SplitRuleEdit {
                        profile_id: *profile_id,
                        rule_id: None,
                        action: neko_domain::RuleAction::Proxy,
                        kind: neko_domain::RuleKind::Domain,
                        value: String::new(),
                        enabled: true,
                        field: 2,
                    });
                    return Ok(true);
                }
                KeyCode::Char('e' | 'v') => {
                    if let Some(rule) = rules.get(*index).cloned() {
                        state.modal = Some(ModalState::SplitRuleEdit {
                            profile_id: *profile_id,
                            rule_id: Some(rule.id),
                            action: rule.action,
                            kind: rule.kind,
                            value: rule.value,
                            enabled: rule.enabled,
                            field: 2,
                        });
                        return Ok(true);
                    }
                }
                KeyCode::Char(' ') if *index < rules.len() => {
                    rules[*index].enabled = !rules[*index].enabled;
                    let updated =
                        rt.block_on(client.replace_split_rules(*profile_id, rules.clone()))?;
                    *rules = updated;
                    state.set_flash("split rule toggled".into());
                }
                KeyCode::Char('D') | KeyCode::Delete if *index < rules.len() => {
                    rules.remove(*index);
                    *rules = rt.block_on(client.replace_split_rules(*profile_id, rules.clone()))?;
                    if !rules.is_empty() {
                        *index = (*index).min(rules.len() - 1);
                    }
                    state.set_flash("split rule deleted".into());
                }
                _ => {}
            }
            let _ = profile_name;
            state.modal = Some(modal);
        }
        ModalState::SplitRuleEdit {
            profile_id,
            rule_id,
            action,
            kind,
            value,
            enabled,
            field,
        } => {
            if submit {
                let mut rules = rt.block_on(client.split_rules(*profile_id))?;
                let id = (*rule_id).unwrap_or_else(neko_domain::RuleId::new);
                let sort_order = rules.iter().find(|r| r.id == id).map_or_else(
                    || {
                        i64::try_from(rules.len())
                            .unwrap_or(i64::MAX)
                            .saturating_mul(10)
                    },
                    |r| r.sort_order,
                );
                let edited = neko_domain::SplitRule {
                    id,
                    profile_id: *profile_id,
                    action: *action,
                    kind: *kind,
                    value: value.trim().to_owned(),
                    enabled: *enabled,
                    sort_order,
                };
                if let Some(pos) = rules.iter().position(|r| r.id == id) {
                    rules[pos] = edited;
                } else {
                    rules.push(edited);
                }
                let _ = rt.block_on(client.replace_split_rules(*profile_id, rules))?;
                state.profiles = rt.block_on(client.profiles())?;
                state.set_flash("split rule saved".into());
                return Ok(true);
            }
            match key.code {
                KeyCode::Tab => *field = (*field + 1) % 4,
                KeyCode::Left if *field == 0 => *action = cycle_rule_action(*action, -1),
                KeyCode::Right if *field == 0 => *action = cycle_rule_action(*action, 1),
                KeyCode::Left if *field == 1 => *kind = cycle_rule_kind(*kind, -1),
                KeyCode::Right if *field == 1 => *kind = cycle_rule_kind(*kind, 1),
                KeyCode::Char(' ') if *field == 3 => *enabled = !*enabled,
                _ if *field == 2 => edit_text(value, key, false),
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

fn cycle_profile_mode(mode: neko_domain::ProfileMode, delta: i8) -> neko_domain::ProfileMode {
    use neko_domain::ProfileMode::{Block, Direct, GlobalProxy, RuleBased};
    let values = [GlobalProxy, Direct, Block, RuleBased];
    cycle_enum(&values, mode, delta)
}
fn cycle_rule_action(action: neko_domain::RuleAction, delta: i8) -> neko_domain::RuleAction {
    use neko_domain::RuleAction::{Block, Direct, Proxy};
    let values = [Proxy, Direct, Block];
    cycle_enum(&values, action, delta)
}
fn cycle_rule_kind(kind: neko_domain::RuleKind, delta: i8) -> neko_domain::RuleKind {
    use neko_domain::RuleKind::{
        Domain, GeoIp, Geosite, IpCidr, Keyword, PackageName, ProcessName, Regex, Suffix,
    };
    let values = [
        Domain,
        Suffix,
        Keyword,
        Regex,
        IpCidr,
        ProcessName,
        PackageName,
        Geosite,
        GeoIp,
    ];
    cycle_enum(&values, kind, delta)
}
fn cycle_enum<T: Copy + PartialEq>(values: &[T], current: T, delta: i8) -> T {
    let pos = values
        .iter()
        .position(|value| *value == current)
        .unwrap_or(0);
    let len = values.len();
    if len == 0 {
        return current;
    }
    let next = if delta < 0 {
        (pos + len - 1) % len
    } else {
        (pos + 1) % len
    };
    values[next]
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
        let before = state.traffic_connection.clone();
        state.set_traffic_connection_summary(&details.summary);
        changed |= state.traffic_connection != before;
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
            ensure_traffic_connection_meta(state, client, rt);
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
            // caused would keep painting a lilac `DoT/DoH` button over a machine whose names had already
            // gone back to the provider. Every value the button paints comes from here.
            state.set_dns(snapshot);
            UiInvalidation::Full
        }
        // Gated with the `Event` variant it matches and the field it fills (`ADR-0084`). The
        // `Event` enum's variant is `cfg`-gated in `neko-domain`, so this arm cannot be written
        // without the feature — and this is the one place the header's indicator is fed.
        #[cfg(feature = "warp")]
        Event::WarpStateChanged { snapshot } => {
            // The sidecar's own report, pushed rather than polled, exactly like the resolver's and the
            // engine's above: a sidecar that died, or a probe that started succeeding, is a change the
            // header and the `W` window must paint without the user pressing a key. Every value the
            // indicator draws comes from here (handbook §14.2).
            state.set_warp(snapshot);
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
            let severity = match snapshot.state {
                OperationState::Finished => FlashSeverity::Success,
                OperationState::Failed => FlashSeverity::Error,
                OperationState::Cancelled | OperationState::Pending | OperationState::Running => {
                    FlashSeverity::Neutral
                }
            };
            // A finished sweep has rewritten the catalog's `active` rows — one per strategy it
            // activated, plus the restore — and it is the row `active_zapret_selector` falls back to
            // outside the view. The per-strategy observations arrive on their own event, so this is
            // only about the flag the sweep moved as a side effect of measuring.
            if snapshot.kind == OperationKind::ZapretTest {
                refresh_zapret_catalog(client, rt, state);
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
            let mut changed = false;
            if let Some(row) = state.catalog.row_mut(id)
                && update_rev >= row.update_rev
            {
                if let Some(v) = patch.test_status {
                    row.test_status = v;
                }
                if let Some(v) = patch.latency_ms {
                    row.latency_ms = v;
                }
                if let Some(v) = patch.speed_down_mbps {
                    row.speed_down_mbps = v;
                }
                if let Some(v) = patch.speed_up_mbps {
                    row.speed_up_mbps = v;
                }
                if let Some(v) = patch.geo_country_code {
                    row.geo_country_code = v.map(Into::into);
                }
                if let Some(v) = patch.geo_city {
                    row.geo_city = v.map(Into::into);
                }
                if let Some(v) = patch.traffic_up_total {
                    row.traffic_up_total = v;
                }
                if let Some(v) = patch.traffic_down_total {
                    row.traffic_down_total = v;
                }
                row.update_rev = update_rev;
                changed = true;
                if matches!(
                    state.sort,
                    crate::state::ServerSort::Latency
                        | crate::state::ServerSort::Speed
                        | crate::state::ServerSort::Traffic
                ) {
                    state.projection_dirty = true;
                }
            }
            if changed {
                state.sync_traffic_connection_from_catalog();
                UiInvalidation::Full
            } else {
                UiInvalidation::None
            }
        }
        Event::CatalogInvalidated { group_id, .. } => {
            if state.status.current_group_id == Some(group_id)
                && let Ok(c) = rt.block_on(client.catalog(group_id))
            {
                state.cursor_id =
                    state
                        .catalog
                        .replace(c.revision, c.rows, state.sort, state.cursor_id);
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
                ensure_traffic_connection_meta(state, client, rt);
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

struct TerminalGuard {
    terminal: Terminal<CrosstermBackend<io::Stdout>>,
}
impl TerminalGuard {
    fn enter() -> Result<Self, neko_domain::PublicError> {
        enable_raw_mode().map_err(ioe)?;
        let mut stdout = io::stdout();
        execute!(stdout, EnterAlternateScreen).map_err(ioe)?;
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
                connections: desired,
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
            },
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

/// The footer notice for the virtual `WARP` group, and the presence rule behind it (`ADR-0104`,
/// `ADR-0106`), pinned rather than eyeballed.
///
/// This module exists because of a maintainer report — "no notice when the group is enabled or
/// disabled" — and the code already set one. A report and the code disagreeing is a question only a
/// test can settle, and settling it is what found the real defect: the notice was there, but `w`
/// toggled the *view* rather than the *presence*, so from the state `]` leaves behind it could not put
/// the group away at all and no state change happened for a notice to be about (M6).
#[cfg(all(test, feature = "warp"))]
mod warp_group_notice_tests {
    use super::set_warp_view;
    use crate::state::{FlashSeverity, UiState, test_state, test_warp_snapshot};

    /// A state with a catalogue, which is what a machine that has ever added a profile is in — and the
    /// only state in which the group can be present at all since `ADR-0106`.
    fn with_catalogue() -> UiState {
        let mut state = test_state();
        state.set_warp(test_warp_snapshot(&[("a", "one")]));
        state
    }

    /// Revealing the group says so, and says what the keys inside it do.
    #[test]
    fn showing_the_group_leaves_a_notice() {
        let mut state = with_catalogue();
        set_warp_view(&mut state, true);
        assert!(
            state.warp_group_shown,
            "the group is present in the walk order"
        );
        assert!(state.warp_view, "and the cursor is on its table");
        let flash = state
            .flash
            .as_deref()
            .expect("revealing the group must leave a notice");
        assert!(flash.contains("WARP"), "{flash}");
        assert_eq!(
            state.flash_severity,
            FlashSeverity::Neutral,
            "a view change is information, not success and not an error"
        );
    }

    /// Putting it away says so too — the direction the maintainer would have seen second.
    #[test]
    fn hiding_the_group_leaves_a_notice() {
        let mut state = with_catalogue();
        set_warp_view(&mut state, true);
        set_warp_view(&mut state, false);
        assert!(!state.warp_group_shown, "the group left the walk order");
        assert!(!state.warp_view, "and the view is closed");
        let flash = state
            .flash
            .as_deref()
            .expect("hiding the group must leave a notice");
        assert!(flash.contains("hidden"), "{flash}");
        assert_eq!(state.flash_severity, FlashSeverity::Neutral);
    }

    /// **The M6 regression test.** The state that used to make the group unhideable: it is in the bar,
    /// the cursor is somewhere else, and `w` is pressed to put it away.
    ///
    /// `switch_group_index` produces exactly this state — leaving the view with `]` clears `warp_view`
    /// and deliberately leaves the presence alone (`ADR-0104`) — and the old caller toggled on
    /// `!state.warp_view`, so `w` from here *re-opened the table* and the group stayed in the bar. The
    /// assertion below is what that fix is worth: with the old line, `warp_group_shown` stays `true`
    /// and the notice is the key legend rather than "hidden".
    #[test]
    fn the_toggle_moves_the_presence_even_when_the_view_is_already_closed() {
        let mut state = with_catalogue();
        set_warp_view(&mut state, true);
        // `]` left the view; the presence was not touched, by design.
        state.warp_view = false;
        assert!(state.warp_group_shown);

        let target = !state.warp_group_shown;
        set_warp_view(&mut state, target);

        assert!(
            !state.warp_group_shown,
            "w must put the group away from here, not reopen its table"
        );
        assert!(!state.warp_view);
        let flash = state
            .flash
            .as_deref()
            .expect("a presence change must say so");
        assert!(flash.contains("hidden"), "{flash}");
    }

    /// Item 6, as a test: the presence follows the **catalogue**, so a machine that has profiles sees
    /// the group again after a restart — nothing about the group is persisted, and nothing needs to be.
    #[test]
    fn the_presence_comes_back_with_the_catalogue() {
        let mut state = test_state();
        assert!(!state.warp_group_shown, "nothing to show yet");

        // What the startup read and the backend's events both do, one field at a time.
        state.set_warp(test_warp_snapshot(&[("a", "one")]));
        assert!(
            state.reconcile_warp_presence(),
            "a catalogue arriving is a change"
        );
        assert!(
            state.warp_group_shown,
            "the group is back because it has profiles, not because a bit was saved"
        );
        assert!(!state.reconcile_warp_presence(), "and it is idempotent");
    }

    /// The other half of the derivation: a hide is the session's own, so re-reading the catalogue must
    /// not undo it. Without this the group would come back on every `warp_status` read, which is the
    /// "cannot hide it" defect with the sign flipped.
    #[test]
    fn a_hide_survives_a_catalogue_refresh() {
        let mut state = with_catalogue();
        state.reconcile_warp_presence();
        set_warp_view(&mut state, false);

        // The catalogue is re-read — same rows, new snapshot, as every mutation does.
        state.set_warp(test_warp_snapshot(&[("a", "one"), ("b", "two")]));
        assert!(
            !state.reconcile_warp_presence(),
            "a refresh is not a reason to reappear"
        );
        assert!(!state.warp_group_shown);

        // And the user's own `w` brings it back.
        set_warp_view(&mut state, true);
        assert!(state.warp_group_shown);
    }

    /// An empty catalogue is the one case where the group is asked for and cannot be shown, and the
    /// notice has to say that rather than "shown" — a fresh install pressing `w` and reading "shown"
    /// over an empty bar is the report this would otherwise repeat.
    #[test]
    fn asking_for_an_empty_group_says_there_is_nothing_to_show() {
        let mut state = test_state();
        set_warp_view(&mut state, true);
        assert!(
            !state.warp_group_shown,
            "there is no group without profiles"
        );
        assert!(
            state.warp_view,
            "but the view is open, so `a` is one key away"
        );
        let flash = state.flash.as_deref().expect("the key must answer");
        assert!(flash.contains("no WARP profiles"), "{flash}");
        assert_eq!(state.flash_severity, FlashSeverity::Neutral);
    }
}

/// The WARP transition's landing, which is the half of the non-blocking rework that can be tested
/// without a runtime.
///
/// `run_warp_intent` is the half that needs a live `Client`; what is pinned here is
/// [`apply_pending_warp`], and that is the half where a mistake is invisible: the task runs off the
/// render thread, so a result applied at the wrong moment, with the wrong severity, or without the
/// snapshot that came with it, produces an interface that disagrees with the backend and no error
/// anywhere. The four arms are the four endings `WarpMessage` can have.
#[cfg(all(test, feature = "warp"))]
mod warp_transition_tests {
    use super::{WarpMessage, WarpOutcome, apply_pending_warp};
    use crate::state::{FlashSeverity, test_state, test_warp_snapshot};
    use neko_domain::warp::{WarpPhase, WarpProbeReport, WarpVerdict};

    /// The snapshot with the tunnel up, which is what a landed connect answers with.
    fn up_snapshot() -> neko_domain::warp::WarpSnapshot {
        let mut snapshot = test_warp_snapshot(&[("a", "one")]);
        snapshot.phase = WarpPhase::Up;
        snapshot
    }

    /// A landed connect writes the snapshot **and** says which way it went, and the direction is
    /// read off the phase rather than off the intent — which is the property that makes a failed
    /// connect unable to flash "connected".
    #[test]
    fn a_landed_connect_says_which_way_it_went() {
        let mut state = test_state();
        apply_pending_warp(
            &mut state,
            Ok(WarpOutcome {
                warp: Some(up_snapshot()),
                message: WarpMessage::Connect {
                    name: "one".to_owned(),
                },
            }),
        );
        assert!(
            state.warp_on(),
            "the snapshot landed before the flash was read"
        );
        let flash = state
            .flash
            .as_deref()
            .expect("a connect must say something");
        assert!(flash.contains("one"), "{flash}");
        assert_eq!(
            state.flash_severity,
            FlashSeverity::Success,
            "a tunnel that came up is the one thing here that is a success"
        );

        // And the same message with a snapshot that is *not* up must say the other thing.
        let mut state = test_state();
        apply_pending_warp(
            &mut state,
            Ok(WarpOutcome {
                warp: Some(test_warp_snapshot(&[("a", "one")])),
                message: WarpMessage::Connect {
                    name: "one".to_owned(),
                },
            }),
        );
        assert!(!state.warp_on());
        let flash = state
            .flash
            .as_deref()
            .expect("a disconnect must say something");
        assert!(
            flash.contains("Primary"),
            "a stop has to name what came back: {flash}"
        );
        assert_eq!(state.flash_severity, FlashSeverity::Success);
    }

    /// A refusal is an **error**, not a notice — the change §4 R1 makes — and it still carries the
    /// snapshot, because a refusal that came after `profile_use` succeeded leaves the chosen profile
    /// moved and a table drawn from the old snapshot would name the profile the user left.
    #[test]
    fn a_refusal_is_an_error_and_still_lands_its_snapshot() {
        let mut state = test_state();
        let error = neko_domain::PublicError::new(
            neko_domain::ErrorCode::WarpTosRequired,
            "the terms were not accepted",
        );
        apply_pending_warp(
            &mut state,
            Ok(WarpOutcome {
                warp: Some(test_warp_snapshot(&[("a", "one")])),
                message: WarpMessage::ConnectRefused { error },
            }),
        );
        assert_eq!(state.warp.active_profile_id.as_deref(), Some("a"));
        assert_eq!(
            state.flash_severity,
            FlashSeverity::Error,
            "a refusal must be red, or it reads as an ordinary hint"
        );
        let flash = state
            .flash
            .as_deref()
            .expect("a refusal must say something");
        assert!(
            flash.contains("Cloudflare"),
            "the TOS refusal names its own next step: {flash}"
        );
    }

    /// A sweep reports **this** sweep's tally, not the stored verdict: the flash answers the key the
    /// user just pressed, and a week-old verdict would be a different answer to a different question.
    #[test]
    fn a_landed_sweep_counts_this_sweep() {
        let mut state = test_state();
        let reports = vec![
            WarpProbeReport {
                variant: "wg-xray".to_owned(),
                verdict: WarpVerdict::On,
                latency_ms: Some(41),
                at_ms: 0,
                detail: None,
            },
            WarpProbeReport {
                variant: "masque".to_owned(),
                verdict: WarpVerdict::Unreachable,
                latency_ms: None,
                at_ms: 0,
                detail: None,
            },
        ];
        apply_pending_warp(
            &mut state,
            Ok(WarpOutcome {
                warp: Some(test_warp_snapshot(&[("a", "one")])),
                message: WarpMessage::Sweep {
                    name: "one".to_owned(),
                    reports,
                },
            }),
        );
        let flash = state.flash.as_deref().expect("a sweep must say something");
        assert!(flash.starts_with("one · "), "{flash}");
        assert!(flash.contains("1/2"), "the tally is this sweep's: {flash}");
        assert_eq!(state.flash_severity, FlashSeverity::Success);
    }

    /// A refused sweep is red too, and it does not touch the snapshot: nothing ran, so there is
    /// nothing to land.
    #[test]
    fn a_refused_sweep_is_red_and_lands_nothing() {
        let mut state = test_state();
        state.set_warp(test_warp_snapshot(&[("a", "one")]));
        let error =
            neko_domain::PublicError::new(neko_domain::ErrorCode::WarpNotRegistered, "no account");
        apply_pending_warp(
            &mut state,
            Ok(WarpOutcome {
                warp: None,
                message: WarpMessage::SweepRefused { error },
            }),
        );
        assert_eq!(state.warp.active_profile_id.as_deref(), Some("a"));
        assert_eq!(state.flash_severity, FlashSeverity::Error);
    }
}

/// The `a` modal's cursor list (`ADR-0109`), pinned row by row.
///
/// The question these answer is H4: *does the new navigation lose any action the old one had?* The old
/// modal moved with `Tab`/`Shift+Tab`, flipped with `Left`/`Right`/`Space`, and edited the path with
/// whatever fell through — so every one of those has a test here, beside the new `Up`/`Down`/`Enter`.
#[cfg(all(test, feature = "warp"))]
mod warp_add_row_tests {
    use super::warp_add_row_key;
    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
    use neko_domain::warp::WarpTunnelKind;

    /// The modal's four fields, as a fixture: source 0 (generate), `WireGuard`, an empty path, the
    /// cursor on the first row.
    fn a_form() -> (u8, WarpTunnelKind, String, u8, Option<String>) {
        (0, WarpTunnelKind::WireGuard, String::new(), 0, None)
    }

    fn press(form: &mut (u8, WarpTunnelKind, String, u8, Option<String>), code: KeyCode) {
        let (source, transport, path, field, error) = form;
        warp_add_row_key(
            source,
            transport,
            path,
            field,
            error,
            KeyEvent::new(code, KeyModifiers::NONE),
        );
    }

    /// The cursor walks the four rows in both directions and wraps, which is what every other list in
    /// this interface does — the same property the server table's cursor has.
    #[test]
    fn the_cursor_walks_the_rows_in_both_directions() {
        let mut form = a_form();
        press(&mut form, KeyCode::Down);
        assert_eq!(form.3, 1, "Down moves to the next row");
        press(&mut form, KeyCode::Down);
        assert_eq!(form.3, 2);
        press(&mut form, KeyCode::Down);
        assert_eq!(form.3, 3, "the action row is a row");
        press(&mut form, KeyCode::Down);
        assert_eq!(form.3, 0, "and it wraps, like the three tables");
        press(&mut form, KeyCode::Up);
        assert_eq!(form.3, 3, "Up is the other direction");
    }

    /// The old binding survives: `Tab` still advances and `Shift+Tab` still goes back, because a user
    /// who learned the modal as it was must not find their key doing something else.
    #[test]
    fn tab_still_moves_the_cursor() {
        let mut form = a_form();
        press(&mut form, KeyCode::Tab);
        assert_eq!(form.3, 1);
        press(&mut form, KeyCode::BackTab);
        assert_eq!(form.3, 0);
    }

    /// `Enter` activates the row under the cursor, and on a setting that is the setting. This is what
    /// makes the create on the action row unambiguous: `Enter` never reaches the backend from a row
    /// that is not the action row.
    #[test]
    fn enter_activates_the_row_it_is_on() {
        let mut form = a_form();
        press(&mut form, KeyCode::Enter);
        assert_eq!(form.0, 1, "Enter on the source row flips the source");
        assert_eq!(form.1, WarpTunnelKind::WireGuard, "and nothing else");

        let mut form = a_form();
        form.3 = 1;
        press(&mut form, KeyCode::Enter);
        assert_eq!(form.1, WarpTunnelKind::Masque, "Enter on the transport row");
        assert_eq!(form.0, 0, "and not the source");

        // On the action row the caller has already taken the key, so this function must leave the
        // form alone rather than half-activating something on its way out.
        let mut form = a_form();
        form.3 = 3;
        press(&mut form, KeyCode::Enter);
        assert_eq!((form.0, form.1, form.3), (0, WarpTunnelKind::WireGuard, 3));
    }

    /// The old `Left`/`Right`/`Space` bindings still change the row they are on, and only that row.
    #[test]
    fn the_old_value_keys_still_work() {
        let mut form = a_form();
        form.3 = 1;
        press(&mut form, KeyCode::Right);
        assert_eq!(form.1, WarpTunnelKind::Masque);
        press(&mut form, KeyCode::Char(' '));
        assert_eq!(form.1, WarpTunnelKind::WireGuard, "Space is a second way");
        press(&mut form, KeyCode::Left);
        assert_eq!(form.1, WarpTunnelKind::Masque);

        let mut form = a_form();
        press(&mut form, KeyCode::Right);
        assert_eq!(form.0, 1, "on the source row the same keys flip the source");
        assert_eq!(form.1, WarpTunnelKind::WireGuard);
    }

    /// The path row is a text field: printable keys go into it and nothing else happens. This is the
    /// arm that must not fall through, so it is tested with a key that would otherwise be a command.
    #[test]
    fn the_path_row_edits_text() {
        let mut form = a_form();
        form.3 = 2;
        for ch in "/tmp/wg0.conf".chars() {
            press(&mut form, KeyCode::Char(ch));
        }
        assert_eq!(form.2, "/tmp/wg0.conf");
        assert_eq!(form.3, 2, "and the cursor did not move");
        press(&mut form, KeyCode::Backspace);
        assert_eq!(form.2, "/tmp/wg0.con");
    }

    /// A refusal is cleared by the movement or the change that answers it, and by nothing else: a
    /// modal that kept showing "a path is required" after the path was typed would be the same defect
    /// one layer down.
    #[test]
    fn a_refusal_is_cleared_by_the_change_that_answers_it() {
        let mut form = a_form();
        form.4 = Some("a path is required to import a profile".to_owned());
        form.3 = 2;
        press(&mut form, KeyCode::Char('x'));
        assert_eq!(form.4, None, "typing in the path answers a path refusal");

        let mut form = a_form();
        form.4 = Some("something was refused".to_owned());
        press(&mut form, KeyCode::Down);
        assert_eq!(form.4, None, "and moving on clears it too");

        // An unrelated key on a row that has nothing to do with it leaves the refusal where it is.
        let mut form = a_form();
        form.3 = 3;
        form.4 = Some("something was refused".to_owned());
        press(&mut form, KeyCode::Char('q'));
        assert_eq!(form.4.as_deref(), Some("something was refused"));
    }
}
