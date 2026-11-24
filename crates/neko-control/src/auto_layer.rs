//! The daemon's own observation of what is live, and the start that brings it back (iteration 63).
//!
//! # Two snapshots, two questions
//!
//! `F`/`f` save and restore **a decision**: "this is the state I want to come back to". This module
//! writes and reads **an observation**: "this is what was running a moment ago". They are stored in
//! different rows, written by different code, and a capture of one can never overwrite the other —
//! which is the first thing the maintainer asked for, and the reason `runtime_layer_auto` is a table
//! of its own rather than a second row in `runtime_layer`.
//!
//! # Why the daemon, and only the daemon
//!
//! The daemon is the process that outlives the interface (`ADR-0163`), so it is the only one that can
//! answer "what was running when the machine went down". An embedded TUI writes nothing here: its
//! runtime dies with it, and an observation made by a process that is about to disappear would claim a
//! continuity the product does not have.
//!
//! # Why the capture is suspended for a teardown
//!
//! A graceful stop ends with an empty runtime, and a capture that ran there would rewrite the
//! observation to "nothing was connected" — on macOS and Linux, whose shutdown is a SIGTERM into
//! `stop_runtime`, but not on Windows, whose windowless daemon skips the teardown (`ADR-0163`). The
//! flag is what makes one product behave the same way on three platforms. A *user's* disconnect is not
//! a teardown: it is a state the next start must respect, so it is captured like any other.
//!
//! # Why the start waits
//!
//! A machine that has just booted is *expected* to be slow: `colima start` is tens of seconds, and the
//! container runtime answers long after the login item does. So the container half is polled with a
//! backoff rather than attempted once — and the whole restore runs **after** `BackendReady`, so the
//! interface is usable while it happens instead of staring at a frozen start.

use crate::app::AppService;
use neko_domain::{
    BackendMode, ErrorCode, OperationId, OperationSnapshot, OperationState, RestoreOnStart,
    RuntimeLayer,
};
use std::sync::atomic::Ordering;
use std::time::Duration;

/// How long the capture waits for the runtime to stop moving before it reads it.
///
/// A connect, a disconnect and a strategy start each produce several intermediate snapshots; a capture
/// that read the first of them would record a half-applied plan. Short enough that a person who
/// connects and immediately reboots still gets the state recorded.
const CAPTURE_DEBOUNCE: Duration = Duration::from_millis(1500);

/// How often the capture re-reads the **container** tier when the last observation had exits.
///
/// A `docker ps` is not free, so this is a heartbeat and not a poll: it exists for the one case the
/// runtime and the engine watch cannot report — a second exit starting beside a first one, where the
/// engine's own `active_strategy_id` does not necessarily change. When the last observation had no
/// exits, the heartbeat is off and an exit that starts later is caught by the engine watch instead.
const CAPTURE_HEARTBEAT: Duration = Duration::from_secs(60);

/// The wait schedule for the container runtime at startup, in seconds.
///
/// Bounded and front-loaded: a runtime that is merely slow is up in a few seconds, and one that is
/// starting from cold (`colima start` on a fresh boot) can take a minute. After this the restore does
/// not wait any more — it proceeds and reports what it could not raise, which is a state the user can
/// act on, rather than a start that never finishes.
///
/// The last two passes are for a **Windows** boot, and they are later than the rest on purpose. The
/// login item runs seconds after Explorer, while the WSL service is still cold: the first `wsl` call
/// of the boot can spend most of a minute in service start-up before it even lists a distribution, so
/// the early passes answer "nothing yet" for reasons that say nothing about the machine. Measured on
/// a reboot: the old schedule ran out about a minute and a half after the login, the restore fell
/// back to Docker Desktop and started the exit on the carrier that cannot forward. A restore that
/// waits is cheap; one that lands the exit on the wrong runtime is not.
const CARRIER_WAIT: [u64; 7] = [0, 5, 15, 30, 45, 60, 90];

/// The wait schedule for the resolver's re-arm, in seconds.
///
/// Longer than [`CARRIER_WAIT`] on purpose: the re-arm asks the resolver to *answer a query*, and the
/// container that answers may have been started a moment ago. Every pass is cheap (the guard returns
/// immediately when nothing is intended), and the last one is five minutes after the boot.
const DNS_REARM_WAIT: [u64; 6] = [0, 15, 30, 45, 60, 90];

/// The lazy retry ladder after a boot restore whose **chain carrier** did not come up
/// (`ADR-0249`).
///
/// A boot is exactly when the network may not exist yet: a router that is still booting, a provider
/// outage, or a Windows box whose adapter gets an address a minute after the login item. The first
/// entry is the pause after the failed attempt (the transaction already spent its own start-up
/// budget), and the rest grow to a steady five minutes — a machine that stays offline for hours costs
/// one attempt per five minutes and nothing else. The ladder is deliberately **not** capped in total:
/// a restore that is still "wanted" must not be abandoned because the outage outlasted a constant.
const CARRIER_RETRY: [u64; 7] = [10, 20, 30, 60, 120, 180, 300];

/// How long a start waits for the restore transaction it began before it stops watching it.
///
/// The transaction is bounded by its own steps; this is only the point after which the *re-arm* stops
/// waiting for it, and it is generous because a cold container runtime can spend a minute inside the
/// exits step.
const RESTORE_WATCH: Duration = Duration::from_secs(300);

impl AppService {
    /// Start the daemon's observation loop, or do nothing outside daemon mode.
    ///
    /// One task per process, spawned by [`AppService::new`] after the bridges are up so the first
    /// observation already sees whatever the startup restore left behind.
    pub(crate) fn spawn_auto_capture(&self) {
        if self.inner.cfg.mode != BackendMode::Daemon {
            return;
        }
        let this = self.clone();
        tokio::spawn(async move {
            let mut runtime_changes = this.inner.runtime.subscribe();
            let mut zapret_changes = this.inner.runtime.subscribe_zapret();
            let mut last: Option<RuntimeLayer> = None;
            // The first observation is taken shortly after the bridges are up — a daemon that
            // started, restored and then sat idle must have a row to restore on the *next* start, and
            // waiting for a change that may never come is how the row would be missing. The pause
            // matters: the startup restore is spawned around the same moment, and a capture taken
            // before it takes the gate would record the empty runtime it is about to fill.
            tokio::time::sleep(CAPTURE_DEBOUNCE).await;
            this.capture_auto_layer(&mut last).await;
            loop {
                let heartbeat_due = last.as_ref().is_some_and(|layer| !layer.zapret.is_empty());
                let triggered = tokio::select! {
                    changed = runtime_changes.changed() => changed.is_ok(),
                    changed = zapret_changes.changed() => changed.is_ok(),
                    () = tokio::time::sleep(CAPTURE_HEARTBEAT), if heartbeat_due => true,
                };
                if !triggered {
                    break;
                }
                // Let the state settle before reading it: the events above fire per intermediate
                // snapshot, and the row is supposed to describe a state, not a transition.
                tokio::time::sleep(CAPTURE_DEBOUNCE).await;
                this.capture_auto_layer(&mut last).await;
            }
        });
    }

    /// Read the live state and record it, unless it is the state already recorded.
    ///
    /// Every reason not to capture is a silent, cheap exit: a suspended teardown, a snapshot operation
    /// holding the gate, a container tier that did not answer, and a state that has not changed. None
    /// of them is an error the user should see — the observation is a convenience for the *next*
    /// start, and a start with no observation simply restores nothing.
    async fn capture_auto_layer(&self, last: &mut Option<RuntimeLayer>) {
        if self.inner.auto_capture_suspended.load(Ordering::SeqCst) {
            return;
        }
        // A restore in progress is not a state to remember. `is_ok()` drops the guard on this line,
        // so nothing is held across the awaits below (`G-4`: never await a gate).
        if self.inner.layer_gate.try_lock().is_err() {
            return;
        }
        let layer = match self.build_layer().await {
            Ok(layer) => layer,
            Err(error) => {
                tracing::info!(
                    target: neko_domain::LAYER_LOG_TARGET,
                    code = ?error.code,
                    message = %error.message,
                    "the auto snapshot was not captured this round"
                );
                return;
            }
        };
        if last
            .as_ref()
            .is_some_and(|previous| same_state(previous, &layer))
        {
            return;
        }
        // **"Nothing is running" is not an observation to keep.** The row's absence says it, and an
        // empty row would make the next start open a restore transaction to bring back nothing. So an
        // empty reading *removes* the row — but only once this run has observed something, because
        // before that an empty runtime is ambiguous: it is what a cold `colima start` looks like for
        // tens of seconds, and what a restore that has not run yet looks like. Deleting on the first
        // reading would erase the very state the start is about to read, and a restore that failed
        // would lose the user's intent for every boot that follows.
        if is_empty_observation(&layer) {
            if last.is_some() {
                if let Err(error) = self.inner.db.clear_auto_layer().await {
                    tracing::warn!(
                        target: neko_domain::LAYER_LOG_TARGET,
                        code = ?error.code,
                        message = %error.message,
                        "the auto snapshot could not be cleared"
                    );
                    return;
                }
                // Remembered so the next empty reading is a `same_state` no-op rather than another
                // delete: a stopped runtime emits no further changes, but a heartbeat may still fire.
                *last = Some(layer);
            }
            return;
        }
        if let Err(error) = self.inner.db.save_auto_layer(layer.clone()).await {
            tracing::warn!(
                target: neko_domain::LAYER_LOG_TARGET,
                code = ?error.code,
                message = %error.message,
                "the auto snapshot could not be written"
            );
            return;
        }
        *last = Some(layer);
    }

    /// Bring the previous runtime back, as far as the policy allows (called once, from `new`).
    ///
    /// The work is spawned rather than awaited: `AppService::new` runs before the API listener is
    /// bound, and a `colima start` inside it would hold the whole interface behind a virtual machine.
    ///
    /// # Why the daemon, and only the daemon's own observation
    ///
    /// The same rule as [`Self::spawn_auto_capture`], seen from the other side: this start brings back
    /// the row *that* loop wrote, and only a process that outlives the interface can honour it. An
    /// embedded runtime dies with its process (`ADR-0163`), so a restore there would claim a
    /// continuity the product does not have — and the state it would read is a **daemon's** last
    /// observation, which an embedded start is not the continuation of. `AppService::new` already
    /// clears the persisted desired plan for the same reason a screen above this call.
    ///
    /// An embedded start is not left with a machine it did not look at: the two passes in `new` —
    /// `recover_system_proxy_journal` and the resolver guard's boot pass — still run. Both are
    /// **cleanup** (a setting we own that cannot serve is rolled back), which is not the same act as
    /// bringing a tunnel back.
    ///
    /// So `NEKOTUI_RESTORE` is read by both binaries and acted on by one. The interface is the remote
    /// control that carries the value to the **install** step (`d`), and the daemon — the process the
    /// registration starts at the next login — is what restores. That is why the recipe which sets the
    /// variable is named for the daemon rather than for the run (`just run-package-dar`), and why a
    /// packaged run with it set restores nothing until a daemon owns the runtime.
    pub(crate) fn spawn_startup_restore(&self) {
        if self.inner.cfg.mode != BackendMode::Daemon {
            return;
        }
        let this = self.clone();
        tokio::spawn(async move { this.run_startup_restore().await });
    }

    /// The one ordered start: containers, then tunnels, then the resolver.
    async fn run_startup_restore(&self) {
        let policy = self.inner.cfg.app_config.restore_on_start;
        if policy == RestoreOnStart::Off {
            // At `debug`: a machine that asked for nothing gets no line about it.
            self.inner
                .events
                .log(
                    "debug",
                    "restore on start is off (NEKOTUI_RESTORE); nothing was brought back",
                )
                .await;
            return;
        }
        let layer = match self.inner.db.load_auto_layer().await {
            Ok(layer) => layer,
            Err(error) => {
                // A row this build cannot read is reported and skipped, never repaired: the same rule
                // the manual snapshot's read follows, for the same reason.
                self.inner
                    .events
                    .log(
                        "warn",
                        format!(
                            "the auto snapshot could not be read; nothing was restored: {}",
                            error.message
                        ),
                    )
                    .await;
                return;
            }
        };
        let Some(layer) = layer else {
            // No observation yet — a fresh installation, or an upgrade from a build that did not
            // write one. The tunnels are still brought back from the persisted plan, which is what
            // every build before this one did; containers have nothing to be brought back from.
            if policy.restores_tunnels() {
                self.restore_persisted_desired().await;
            }
            return;
        };
        // Step 1 — the carrier. Only asked for when something needs it: on a machine with no exits and
        // no resolver there is nothing a `docker info` would decide.
        if policy.restores_containers() && self.start_needs_carrier(&layer).await {
            let up = self.wait_for_carrier().await;
            tracing::info!(
                target: neko_domain::LAYER_LOG_TARGET,
                up,
                "the container runtime was waited for before the restore"
            );
        }
        // Step 2 — the runtime. One transaction, the same one `f` runs (`layer.rs` `T0`…`T11`), so the
        // order inside it — chain session, sidecar, apply, exits, proxy, arming — is the order the
        // manual restore already proved.
        if policy.restores_tunnels() {
            match self.restore_auto_layer().await {
                Ok(operation) => {
                    let id = operation.id;
                    let outcome = self.watch_restore(id).await;
                    // `ADR-0249`: the one failure worth waiting on. The transaction applied
                    // nothing and kept the snapshot, so the same row is still a valid intent.
                    if carrier_restore_failed(outcome.as_ref(), layer.chain) {
                        // The transaction already wrote the one line the user reads (`warn`, with
                        // "nothing was applied outside the chain"); this is only the bookkeeping
                        // that the start keeps trying.
                        tracing::info!(
                            target: neko_domain::LAYER_LOG_TARGET,
                            "the chain's carrier is not up yet; the boot restore will keep retrying"
                        );
                        let this = self.clone();
                        let wanted = layer.clone();
                        tokio::spawn(async move { this.retry_restore_until_up(wanted).await });
                    }
                }
                Err(error) => {
                    // `NotFound`/`LayerRefused`/`RuntimeBusy` are all "this start cannot bring it
                    // back", and each is a sentence the user can act on. One line, not a storm.
                    self.inner
                        .events
                        .log(
                            "warn",
                            format!("the previous runtime was not restored: {}", error.message),
                        )
                        .await;
                }
            }
        } else {
            self.restore_containers_only(&layer).await;
        }
        // Step 3 — the resolver. The boot pass of the guard can only roll back (the container is not
        // up yet at that instant); this is the pass that puts the machine back on our resolver once it
        // can answer, which is what the guard's own comment has been promising since `ADR-0068`.
        if policy.restores_containers() {
            self.rearm_resolver().await;
        }
    }

    /// Whether this start has anything to wait for the container runtime about.
    async fn start_needs_carrier(&self, layer: &RuntimeLayer) -> bool {
        if !layer.zapret.is_empty() || layer.tier_armed {
            return true;
        }
        // The resolver lives in a container too, and its journal — not the layer — is what says the
        // user asked for it. A read failure answers "no": a start must not stall over a journal it
        // could not read.
        self.inner
            .db
            .load_dns_journal()
            .await
            .is_ok_and(|journal| journal.intent)
    }

    /// Poll the container runtime with the documented backoff, and say whether it came up.
    async fn wait_for_carrier(&self) -> bool {
        let Ok(service) = self.zapret_service() else {
            return false;
        };
        for (index, delay) in CARRIER_WAIT.iter().enumerate() {
            if *delay > 0 {
                tokio::time::sleep(Duration::from_secs(*delay)).await;
            }
            if service.ensure_carrier().await {
                return true;
            }
            tracing::info!(
                target: neko_domain::LAYER_LOG_TARGET,
                attempt = index + 1,
                "the container runtime is not answering yet"
            );
        }
        false
    }

    /// Wait — bounded — for the transaction a start began, so the resolver step follows it.
    ///
    /// The terminal snapshot is returned because the boot path asks one question of it: did the
    /// restore fail on the **carrier** (`ADR-0249`)? `None` means the watch gave up or the operation
    /// is gone, and neither is a reason to retry.
    async fn watch_restore(&self, id: OperationId) -> Option<OperationSnapshot> {
        let deadline = tokio::time::Instant::now() + RESTORE_WATCH;
        loop {
            match self.inner.operations.get(id).await {
                Ok(snapshot) => {
                    if !matches!(
                        snapshot.state,
                        OperationState::Pending | OperationState::Running
                    ) {
                        return Some(snapshot);
                    }
                }
                Err(_) => return None,
            }
            if tokio::time::Instant::now() >= deadline {
                return None;
            }
            tokio::time::sleep(Duration::from_millis(500)).await;
        }
    }

    /// Keep trying the boot restore while the carrier is down and the snapshot is still the intent
    /// (`ADR-0249`).
    ///
    /// One attempt is one restore transaction: it re-plans from the same row, re-asks every
    /// member's sidecar (the carrier included) and applies only if the carrier came up. Nothing is
    /// applied on a failed attempt, so the row this loop compares against is never overwritten by
    /// our own work.
    ///
    /// The loop ends on the three facts that make it somebody else's question:
    ///
    /// * a plan is applied (`desired.is_some()`) — the user, or a later operation, owns the runtime;
    /// * the auto row is gone or no longer the one the failed boot read — the intent changed;
    /// * the retry failed for any reason other than the carrier — a refusal is not going to become a
    ///   success by waiting.
    async fn retry_restore_until_up(&self, wanted: RuntimeLayer) {
        let mut ladder = CARRIER_RETRY.iter().copied();
        let mut delay = ladder.next().unwrap_or(300);
        loop {
            tokio::time::sleep(Duration::from_secs(delay)).await;
            delay = ladder.next().unwrap_or(delay);
            if !self.boot_restore_still_wanted(&wanted).await {
                return;
            }
            tracing::debug!(
                target: neko_domain::LAYER_LOG_TARGET,
                delay_secs = delay,
                "retrying the boot restore while the chain's carrier is down"
            );
            match self.restore_auto_layer().await {
                Ok(operation) => {
                    let outcome = self.watch_restore(operation.id).await;
                    if outcome.as_ref().is_some_and(restore_succeeded) {
                        tracing::info!(
                            target: neko_domain::LAYER_LOG_TARGET,
                            "the chain's primary came up; the snapshot was restored"
                        );
                        return;
                    }
                    if !carrier_restore_failed(outcome.as_ref(), wanted.chain) {
                        return;
                    }
                }
                Err(_) => return,
            }
        }
    }

    /// Whether the boot restore is still this loop's question (`ADR-0249`).
    ///
    /// A missing auto row, a row that is no longer the one the boot read, or any applied plan means
    /// the runtime now belongs to something else. The check is a read, never a write: the retry has
    /// nothing to remember.
    async fn boot_restore_still_wanted(&self, wanted: &RuntimeLayer) -> bool {
        if self.inner.runtime.snapshot().desired.is_some() {
            return false;
        }
        matches!(
            self.inner.db.load_auto_layer().await,
            Ok(Some(row)) if same_state(&row, wanted)
        )
    }

    /// The container half on its own: the exits, the tier's armed flag, nothing else.
    ///
    /// Deliberately **not** the transaction: `containers` must not touch the runtime at all — no apply,
    /// no `clear_runtime_desired`, no system proxy. A person who chose this policy asked for the cheap,
    /// self-contained half (`ADR-0048`: an exit steers its own namespace), and a start that quietly
    /// also re-applied a tunnel plan would be doing the thing they said not to do.
    async fn restore_containers_only(&self, layer: &RuntimeLayer) {
        let mut raised = 0usize;
        let mut failed = 0usize;
        if let Ok(service) = self.zapret_service() {
            let base = self.inner.cfg.app_config.socks_port;
            for exit in &layer.zapret {
                let port = exit
                    .slot
                    .and_then(|slot| neko_domain::ports::aux_port(base, slot));
                match service.enable_at(&exit.strategy, port).await {
                    Ok(_) => raised = raised.saturating_add(1),
                    Err(error) => {
                        failed = failed.saturating_add(1);
                        tracing::info!(
                            target: neko_domain::LAYER_LOG_TARGET,
                            strategy = %exit.strategy,
                            message = %error.message,
                            "an exit was not restored"
                        );
                        continue;
                    }
                }
                if exit.share_lan
                    && let Err(error) = service.exit_share(&exit.strategy, true).await
                {
                    tracing::info!(
                        target: neko_domain::LAYER_LOG_TARGET,
                        strategy = %exit.strategy,
                        message = %error.message,
                        "an exit was not shared to the LAN"
                    );
                }
            }
            // Arming starts nothing (`ADR-0044`) and is what makes the strategies reachable, so it is
            // part of "the tier was on" — and it is why the virtual group is visible again.
            if layer.tier_armed
                && layer.zapret.is_empty()
                && let Err(error) = service.arm().await
            {
                tracing::info!(
                    target: neko_domain::LAYER_LOG_TARGET,
                    message = %error.message,
                    "the zapret tier was not armed"
                );
            }
        }
        if raised == 0 && failed == 0 {
            return;
        }
        let line = if failed == 0 {
            format!("restored {raised} container exit(s) from the previous session")
        } else {
            format!(
                "restored {raised} container exit(s); {failed} could not be started — open the zapret \
                 view to see why"
            )
        };
        self.inner
            .events
            .log(if failed == 0 { "event" } else { "warn" }, line)
            .await;
    }

    /// Put the machine back on the resolver this product started, once it can answer.
    ///
    /// Two passes per attempt, in the order the guard itself uses:
    ///
    /// 1. [`Self::dns_guard_once`] — cheap, and enough for the two states a reboot actually leaves:
    ///    a container the runtime restarted by itself (re-point the machine) and one that exists but
    ///    stopped (`§D8` restarts it in place).
    /// 2. [`Self::dns_enable_quiet`] — the transaction, and the **only** thing that can create a
    ///    container that is *absent*, which is what a machine whose runtime did not come back with the
    ///    container has. The guard cannot do it: `docker start` does not create anything, and
    ///    recreating a container is a transaction rather than a timer's job (`dns.rs::guard`).
    ///
    /// The intent is read from the journal, not from the layer: the resolver is the user's decision
    /// (`ADR-0068`), and a machine that never enabled it must not be pointed at a container this
    /// product does not run. Every failure is "not yet" — at boot the runtime and the network come up
    /// in their own time — and the schedule is bounded, so a machine with no resolver stops asking
    /// five minutes after it booted.
    async fn rearm_resolver(&self) {
        if !self
            .inner
            .db
            .load_dns_journal()
            .await
            .is_ok_and(|journal| journal.intent)
        {
            return;
        }
        for delay in DNS_REARM_WAIT {
            if delay > 0 {
                tokio::time::sleep(Duration::from_secs(delay)).await;
            }
            match self.dns_guard_once().await {
                Ok(outcome) => {
                    if outcome.action != crate::DnsGuardAction::Idle {
                        self.report_resolver(outcome.snapshot.message.as_deref(), "state changed")
                            .await;
                        return;
                    }
                    if outcome.snapshot.state == neko_domain::DnsState::On {
                        return;
                    }
                }
                Err(error) => {
                    tracing::info!(
                        target: neko_domain::LAYER_LOG_TARGET,
                        code = ?error.code,
                        message = %error.message,
                        "the resolver re-arm pass did not complete"
                    );
                }
            }
            match self.dns_enable_quiet().await {
                Ok(snapshot) => {
                    self.report_resolver(
                        snapshot.message.as_deref(),
                        "the resolver was re-enabled",
                    )
                    .await;
                    return;
                }
                Err(error) => {
                    // Expected on a cold boot: the upstream sweep needs a network and the container
                    // needs a runtime. The next attempt is the point of the schedule.
                    tracing::info!(
                        target: neko_domain::LAYER_LOG_TARGET,
                        code = ?error.code,
                        message = %error.message,
                        "the resolver could not be re-enabled yet"
                    );
                }
            }
        }
    }

    /// One line about the resolver, and never a stream of them.
    async fn report_resolver(&self, message: Option<&str>, fallback: &str) {
        self.inner
            .events
            .log(
                "event",
                format!("resolver: {}", message.unwrap_or(fallback)),
            )
            .await;
    }

    /// The pre-iteration-63 tunnel recovery: re-apply the persisted plan.
    ///
    /// Kept as the **fallback** for a machine with no auto snapshot — an upgrade, or a daemon whose
    /// first observation has not been written yet. It restores the tunnels and nothing else, which is
    /// exactly what this product did before, so a machine that upgrades behaves as it did.
    ///
    /// No mode check here: its one caller is [`Self::spawn_startup_restore`], which is where "the
    /// daemon owns the restore" is decided. A second check of the same fact is a second answer waiting
    /// to disagree with the first.
    async fn restore_persisted_desired(&self) {
        let Ok(persisted) = self.inner.db.load_runtime_state().await else {
            return;
        };
        let Some(desired) = persisted
            .desired
            .filter(|desired| desired.socks_enabled && !desired.connections.is_empty())
        else {
            return;
        };
        let Ok(profiles) = self.inner.db.list_profiles().await else {
            return;
        };
        let Some(profile) = profiles.into_iter().find(|p| p.id == desired.profile_id) else {
            return;
        };
        match self.apply_runtime(desired, profile).await {
            Ok(_) => {
                self.inner
                    .events
                    .log(
                        "event",
                        "persisted desired runtime recovered by daemon (no auto snapshot yet)",
                    )
                    .await;
            }
            Err(err) => {
                self.inner
                    .events
                    .log(
                        "warn",
                        format!("runtime recovery skipped/failed safely: {}", err.message),
                    )
                    .await;
            }
        }
    }
}

/// Whether this observation says "nothing is running".
///
/// Deliberately about the *members and the tier*, not about the flags: `socks: true` with no member
/// is an empty runtime too (the listener outlives the plan it was started for), and a chain session
/// with no member is not a state worth coming back to.
fn is_empty_observation(layer: &RuntimeLayer) -> bool {
    layer.primary.is_none() && layer.aux.is_empty() && layer.zapret.is_empty() && !layer.tier_armed
}

/// Whether two observations describe the same state, ignoring when they were taken.
///
/// `saved_at_ms` is the observation's clock, not a fact about the runtime: comparing it would make
/// every capture look like a change and turn a debounce into a write per event. Everything else —
/// including `saved_running`, which is what the footer counts — is compared.
fn same_state(left: &RuntimeLayer, right: &RuntimeLayer) -> bool {
    let mut probe = right.clone();
    probe.saved_at_ms = left.saved_at_ms;
    *left == probe
}

/// Whether the boot restore failed **because the chain's carrier is not up** (`ADR-0249`).
///
/// The one failure a start waits out. A restore that failed for another reason is the user's answer,
/// not a symptom of a network that may still arrive.
fn carrier_restore_failed(outcome: Option<&OperationSnapshot>, chain: bool) -> bool {
    chain
        && outcome.is_some_and(|snapshot| {
            snapshot
                .error
                .as_ref()
                .is_some_and(|error| error.code == ErrorCode::ChainCarrierUnavailable)
        })
}

/// Whether a finished restore left the whole runtime up.
///
/// A partial restore is `Finished` **with** an error (`LayerPartial`), so the state alone would read
/// a degraded run as a success; the absence of the error is the half that matters here.
fn restore_succeeded(outcome: &OperationSnapshot) -> bool {
    outcome.state == OperationState::Finished && outcome.error.is_none()
}

#[cfg(test)]
mod tests {
    use super::*;
    use neko_domain::{
        GroupId, LAYER_SCHEMA_VERSION, LayerMember, OperationKind, ProfileId, PublicError,
        ServerId, ports,
    };

    fn outcome(state: OperationState, error: Option<ErrorCode>) -> OperationSnapshot {
        OperationSnapshot {
            id: OperationId::new(),
            kind: OperationKind::LayerRestore,
            state,
            scope: None,
            completed: 6,
            total: Some(6),
            message: None,
            error: error.map(|code| PublicError::new(code, "x")),
            test_progress: None,
        }
    }

    /// `ADR-0249`: only a **carrier** failure on a chain snapshot is worth waiting for.
    ///
    /// Everything else — a refusal, a rolled-back apply, or a snapshot with no chain — is an answer,
    /// and retrying it would only repeat the same answer every five minutes.
    #[test]
    fn only_a_carrier_failure_on_a_chain_snapshot_is_retried() {
        let carrier = outcome(
            OperationState::Failed,
            Some(ErrorCode::ChainCarrierUnavailable),
        );
        assert!(carrier_restore_failed(Some(&carrier), true));
        assert!(
            !carrier_restore_failed(Some(&carrier), false),
            "a snapshot with no chain has no carrier to wait for"
        );
        let partial = outcome(OperationState::Finished, Some(ErrorCode::LayerPartial));
        assert!(!carrier_restore_failed(Some(&partial), true));
        let whole = outcome(OperationState::Finished, None);
        assert!(!carrier_restore_failed(Some(&whole), true));
        assert!(!carrier_restore_failed(None, true));
        assert!(restore_succeeded(&whole));
        assert!(
            !restore_succeeded(&partial),
            "a partial restore is Finished with an error, not a success"
        );
        assert!(!restore_succeeded(&carrier));
    }

    fn layer() -> RuntimeLayer {
        RuntimeLayer {
            schema_version: LAYER_SCHEMA_VERSION,
            saved_at_ms: 1_700_000_000_000,
            profile_id: ProfileId::new(),
            profile_name_hint: "Default".into(),
            routing_off: false,
            socks: true,
            tun: false,
            tun_slot: None,
            tun_mega_slot: None,
            system_proxy: false,
            chain: false,
            tier_armed: false,
            primary: Some(LayerMember {
                group_id: GroupId::new(),
                group_name_hint: "Main".into(),
                server_id: ServerId::new(),
                server_name_hint: "node".into(),
                slot: None,
                share_lan: false,
            }),
            aux: Vec::new(),
            mega: Vec::new(),
            zapret: Vec::new(),
            saved_base_port: ports::DEFAULT_BASE_PORT,
            saved_running: 1,
            saved_planned: 1,
        }
    }

    /// The clock is not part of the state: a second observation of an unchanged runtime must not be
    /// written, or the debounce would be a write per event.
    #[test]
    fn the_capture_clock_is_not_part_of_the_state() {
        let first = layer();
        let mut later = first.clone();
        later.saved_at_ms = first.saved_at_ms + 60_000;
        assert!(same_state(&first, &later));
    }

    /// Everything else is: a member, a flag, an exit or a count that moved is a new observation.
    #[test]
    fn every_other_field_is_part_of_the_state() {
        let first = layer();
        let mut other = first.clone();
        other.saved_running = 0;
        assert!(!same_state(&first, &other));

        let mut other = first.clone();
        other.chain = true;
        assert!(!same_state(&first, &other));

        let mut other = first.clone();
        other.aux.push(LayerMember {
            group_id: GroupId::new(),
            group_name_hint: "Main".into(),
            server_id: ServerId::new(),
            server_name_hint: "second".into(),
            slot: Some(1),
            share_lan: false,
        });
        assert!(!same_state(&first, &other));

        let mut other = first.clone();
        other.zapret.push(neko_domain::LayerExit {
            strategy: "general".into(),
            engine: None,
            name_hint: "General".into(),
            slot: Some(2),
            share_lan: false,
        });
        assert!(!same_state(&first, &other));
    }

    /// "Nothing is running" is decided by the members and the tier, not by the flags: the listener
    /// outlives the plan it was started for, so `socks: true` with no member is still empty.
    #[test]
    fn an_empty_observation_is_about_members_and_the_tier() {
        let mut empty = layer();
        empty.primary = None;
        assert!(is_empty_observation(&empty));

        // A listener with nothing behind it is not a state to come back to.
        empty.socks = true;
        assert!(is_empty_observation(&empty));

        // An armed tier is a state: arming starts nothing (`ADR-0044`), which is exactly why it has
        // to be recorded — it is what makes the strategies reachable and the virtual group visible.
        empty.tier_armed = true;
        assert!(!is_empty_observation(&empty));

        // And so is any member, on either slot, with or without an armed tier.
        let mut with_primary = layer();
        assert!(!is_empty_observation(&with_primary));
        with_primary.primary = None;
        assert!(is_empty_observation(&with_primary));
        with_primary.aux.push(LayerMember {
            group_id: GroupId::new(),
            group_name_hint: "Main".into(),
            server_id: ServerId::new(),
            server_name_hint: "aux".into(),
            slot: Some(3),
            share_lan: false,
        });
        assert!(!is_empty_observation(&with_primary));
    }
}
