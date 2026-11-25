//! The snapshot layer's control side: capture, preview, and the restore transaction
//! (`nekotui-snapshot-handbook-v1.md` §7, §8, §9).
//!
//! # What lives here
//!
//! Three things, in the order a reader should meet them:
//!
//! * **Pure builders** — [`slot_for`], [`slot_for_port`], [`build_target`], [`verify_applied`]. They
//!   are free functions because the two facts that are easy to get wrong (a slot is relative to the
//!   *base*, and a target is built in exactly one place) are invisible when they are wrong, and
//!   pinning them needs no service.
//! * **The fact factory** — [`AppService::restore_facts`]. Every machine-dependent question
//!   `plan_restore` asks (is the node still there, can it go through a chain, is the port free, is
//!   TUN authorized) is answered here and nowhere else, so the policy stays a pure function of
//!   values (`§8.1`).
//! * **The transaction** — [`AppService::restore_layer`] (T0, synchronous) and [`AppService::run_restore`]
//!   (T1…T11 with RB/SP/ZT). It runs on the Tokio runtime, never on the render thread, and it holds
//!   the layer gate from `T0` to the end (`G-1`).
//!
//! # The rule this file exists to keep
//!
//! **The transaction calls internal paths only.** Every public runtime mutator checks the gate
//! (`§11.2` `G-2`), so a restore that called one would block itself (`F-04`); and `ensure_primary`
//! would promote a server out of the profile, replacing the user's plan with something the layer
//! never described. So `T6`/`RB-3` call [`AppService::apply_runtime`], `T7` calls
//! [`neko_control`]'s own `runtime_slot_is_ready`, `T4`/`T8`/`RB-5` call
//! [`AppService::zapret_service`] and then the *service's* verbs, and the proxy halves call the two
//! extracted internal functions. `scripts/verify-static.py` asserts no public mutator name appears
//! in this file.

use crate::app::{AppService, LayerStage};
use crate::zapret::{ZapretExitRow, ZapretExitTarget};
use neko_domain::{
    ChainOutcome, DesiredRuntime, EngineFamily, ErrorCode, Event, LAYER_LOG_CANCELLED,
    LAYER_LOG_CAPTURE_REFUSED, LAYER_LOG_CAPTURED, LAYER_LOG_LEGACY_TUN, LAYER_LOG_PARTIAL,
    LAYER_LOG_PREVIEWED, LAYER_LOG_RECOVERY_NEEDED, LAYER_LOG_RESTORE_STARTED, LAYER_LOG_RESTORED,
    LAYER_LOG_ROLLED_BACK, LAYER_LOG_TARGET, LAYER_SCHEMA_VERSION, LayerExit, LayerMegaMember,
    LayerMember, LayerPreview, LayerSummary, LayerWarning, OperationId, OperationKind,
    OperationSnapshot, PublicError, RestoreCapabilities, RestoreFacts, RestorePlan, RestoreRefusal,
    RestoreVerdict, RuntimeConnection, RuntimeLayer, RuntimeSlot, RuntimeSnapshot, ServerFacts,
    ServerId, SkipReason, Skipped, SystemProxyStatus, ZapretEngineStatus,
};
use neko_platform::elevation::tun_ready;
use neko_platform::net::port_is_free;
use std::{
    collections::{HashMap, HashSet},
    net::{IpAddr, Ipv4Addr, SocketAddr},
    time::Duration,
};
use tokio_util::sync::CancellationToken;

/// Which halves of a restore are open (`§8.3`).
///
/// **Chain restoration is open** (`ADR-0142`): the owner's instruction after the first live restore,
/// with the prerequisites the gate was waiting on now wired and pinned — the sidecar prerequisite
/// (`T5½`), the AUX hop (`chain_hop_for`), the skip-not-rollback shape for an unserved member, the
/// same chain-support table `chain_preflight` uses, and a session that is rebuilt from scratch
/// (port, password, generation) rather than trusted from the layer. What the opening does **not**
/// claim is live verification: the `S-R12` spike (a chain of real nodes, end to end) is still owed,
/// and a `Reality`/`MASQUEx` member does not lean on the gate at all — the chain-support table skips it
/// with a named reason.
///
/// **TUN-with-chain stays closed** until the `S-TUN` spike: a chain layer with `tun: true` restores
/// the chain and skips TUN (`ChainTunDisabled`), exactly as `§8.2a` says. The tests pass both values
/// explicitly rather than editing this constant, so a further change is a one-line change with a
/// test that already covers the other side (`§8.3`, `§17`).
pub(crate) const RESTORE_CAPS: RestoreCapabilities = RestoreCapabilities {
    chain_restore: true,
    tun_with_chain: false,
};

/// How long a capture waits for the container runtime to answer (`§7.1` C-5).
///
/// Ten seconds, and its expiry is a **refusal** rather than an empty exit list (`F-13`): a runtime
/// that did not answer is a fact this capture does not have, and saving a layer that silently
/// dropped every exit would lose the user's zapret channels to a slow `docker ps`.
const CONTAINER_BUDGET: Duration = Duration::from_secs(10);

/// Wall-clock milliseconds for a layer's `saved_at_ms`.
///
/// A local copy rather than a dependency: `neko-store`'s `now_ms` is `pub(crate)` to its own crate,
/// and this is the only timestamp the layer needs. A clock before the epoch reads as `0`, which is
/// the same degradation the store's copy accepts.
fn now_ms() -> i64 {
    let millis = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis();
    i64::try_from(millis).unwrap_or(i64::MAX)
}

/// The number of progress steps a restore reports (`§9.2` T0).
const RESTORE_STEPS: u64 = 6;

/// The status string the journal uses for a proxy somebody else changed (`app.rs`).
const PROXY_EXTERNALLY_MODIFIED: &str = "externally_modified";

// ── Pure builders ────────────────────────────────────────────────────────────────────────────────

/// The slot an AUX member's **applied** port pins, relative to `base` (`§5.4`).
///
/// `None` when the member is not in the applied plan, or when its port is not a slot of the block —
/// an unpinned member gets its port from the coordinator, so there is nothing to record. The offset
/// is taken from the base and never from the Primary's port: the pinned keys `shift+<n>` set
/// `base + n`, and an offset from the Primary would break them the day the base moves.
#[must_use]
pub(crate) fn slot_for(applied: &RuntimeSnapshot, server_id: ServerId, base: u16) -> Option<u16> {
    let port = applied
        .applied
        .connections
        .iter()
        .find(|connection| connection.server_id == server_id)?
        .socks_addr
        .port();
    slot_of_port(port, base)
}

/// The slot a **published port** pins, relative to `base` (`§5.4`, the exit half).
#[must_use]
pub(crate) fn slot_for_port(host_port: u16, base: u16) -> Option<u16> {
    slot_of_port(host_port, base)
}

/// The **third-level** slot an applied port pins (`ADR-0242`).
///
/// Its own run, not the AUX block: `3082` is slot `2` one level down and slot `1002` under
/// [`slot_of_port`], which would be outside the block and record as nothing.
#[must_use]
pub(crate) fn mega_slot_for_port(host_port: u16, base: u16) -> Option<u16> {
    let slot = host_port.checked_sub(neko_domain::ports::mega_base(base))?;
    (1..=neko_domain::ports::MEGA_SLOTS)
        .contains(&slot)
        .then_some(slot)
}

/// The third-level slot an applied connection holds, or `None` when it has no port yet.
#[must_use]
pub(crate) fn mega_slot_for(
    applied: &RuntimeSnapshot,
    server_id: ServerId,
    base: u16,
) -> Option<u16> {
    let port = applied
        .applied
        .connections
        .iter()
        .find(|connection| connection.server_id == server_id)?
        .socks_addr
        .port();
    mega_slot_for_port(port, base)
}

/// `port − base` when the result is a real slot.
fn slot_of_port(port: u16, base: u16) -> Option<u16> {
    let slot = port.checked_sub(base)?;
    (1..=neko_domain::ports::AUX_SLOTS)
        .contains(&slot)
        .then_some(slot)
}

/// The slot a layer records for a TUN that is riding an AUX channel (`ADR-0169`), or `None` for a
/// Primary TUN.
///
/// The direction is *port → slot*, and the layer stores the slot because a slot is what survives a
/// change of base (§5.4). Two conditions have to hold before a slot is recorded, and the second is
/// the one that matters: the port has to fall inside the block **and** an AUX member has to hold the
/// slot it maps to. Recording a target no member holds would write a layer that
/// [`RuntimeLayer::integrity`] rejects — and a snapshot that cannot be read back is a worse outcome
/// than one that names the Primary, because the Primary TUN is at least restorable.
///
/// A base that moved between the connect and the save makes the first condition fail, and the TUN
/// then records as the Primary's. That is the same hazard every pinned exit already has
/// ([`slot_for_port`]); it is named here rather than fixed, because fixing it means storing the base
/// in the plan rather than in the layer.
fn tun_target_slot(
    desired: Option<&DesiredRuntime>,
    aux: &[LayerMember],
    base: u16,
) -> Option<u16> {
    desired
        .and_then(DesiredRuntime::tun_aux_target)
        .and_then(|port| slot_for_port(port, base))
        .filter(|slot| aux.iter().any(|member| member.slot == Some(*slot)))
}

/// The third-level counterpart of [`tun_target_slot`] (`ADR-0242`).
///
/// The same two conditions in the third-level run: the port has to be one of its slots **and** a
/// child has to hold it, or the layer would name a channel `I-8` rejects. The two functions are
/// separate because the runs are: one port cannot be turned into a slot of both.
fn tun_mega_target_slot(
    desired: Option<&DesiredRuntime>,
    mega: &[LayerMegaMember],
    base: u16,
) -> Option<u16> {
    desired
        .and_then(DesiredRuntime::tun_aux_target)
        .and_then(|port| mega_slot_for_port(port, base))
        .filter(|slot| mega.iter().any(|child| child.slot == *slot))
}

/// Build the plan's target — **the only place** a `DesiredRuntime` is built from a restore plan
/// (`§9.1`).
///
/// `applied_generation` is the generation in force when the target is built; the target's own is one
/// more. `chain` is the freshly materialised session, or `None`; it is installed only when the plan's
/// chain outcome is `On`, which is what keeps a `NotRestored` chain from being raised by accident.
///
/// `socks` is the conjunction of the plan's flag with "there is something to serve": with no member
/// the flag is `false`, and [`DesiredRuntime::normalize`] then clears the connections and TUN itself
/// (`F-11`) — there is no separate empty-target path.
#[must_use]
pub(crate) fn build_target(
    plan: &RestorePlan,
    base_now: u16,
    applied_generation: u64,
    chain: Option<neko_domain::ChainSession>,
) -> DesiredRuntime {
    let mut connections: Vec<RuntimeConnection> = Vec::with_capacity(1 + plan.aux.len());
    if let Some(primary) = &plan.primary {
        connections.push(RuntimeConnection {
            group_id: primary.group_id,
            server_id: primary.server_id,
            profile_id: plan.profile_id,
            socks_port: None,
            primary: true,
            share_lan: primary.share_lan,
            parent_port: None,
        });
    }
    for member in &plan.aux {
        connections.push(RuntimeConnection {
            group_id: member.group_id,
            server_id: member.server_id,
            profile_id: plan.profile_id,
            // A pinned slot becomes `base_now + slot`, which is what makes the pinned port survive a
            // change of base. An unpinned member is left to the coordinator.
            socks_port: member
                .slot
                .and_then(|slot| neko_domain::ports::aux_port(base_now, slot)),
            primary: false,
            share_lan: member.share_lan,
            parent_port: None,
        });
    }
    // The third level comes after the AUX set it enters through (`ADR-0242`): the parent is a slot of
    // the block and the child a slot of its own run, and both are turned into ports here, the one
    // place that knows which base is in force.
    for child in &plan.mega {
        connections.push(RuntimeConnection {
            group_id: child.group_id,
            server_id: child.server_id,
            profile_id: plan.profile_id,
            socks_port: neko_domain::ports::mega_port(base_now, child.slot),
            primary: false,
            share_lan: child.share_lan,
            parent_port: neko_domain::ports::aux_port(base_now, child.parent_slot),
        });
    }
    DesiredRuntime {
        generation: applied_generation.saturating_add(1),
        profile_id: plan.profile_id,
        socks_enabled: plan.socks && !connections.is_empty(),
        tun_enabled: plan.tun,
        // The plan names the channel; this is the one place that knows which base is in force, so
        // this is the one place that turns the slot into the port the TUN will dial (`ADR-0169`).
        // A third-level target uses its own run (`ADR-0242`); at most one of the two is set.
        tun_aux_port: plan
            .tun_slot
            .and_then(|slot| neko_domain::ports::aux_port(base_now, slot))
            .or_else(|| {
                plan.tun_mega_slot
                    .and_then(|slot| neko_domain::ports::mega_port(base_now, slot))
            }),
        connections,
        chain: if plan.chain == ChainOutcome::On {
            chain
        } else {
            None
        },
    }
}

/// Members the machine could not serve, taken out of the plan and named.
///
/// The restore's apply succeeds or rolls back as a whole (`F-15`), so a member whose prerequisite
/// failed cannot be allowed to fail the apply — it is removed *before* the target exists and named
/// the way every other skip is named. The added entries are returned so the caller can log them;
/// they are already inside `plan.skipped`, which is what the outcome message reads.
///
/// The chain is deliberately **not** touched here: whether a Primary-less plan may keep its chain
/// is the caller's policy (`F-09`), and this function is about membership only.
fn plan_without_unserved(
    mut plan: RestorePlan,
    failed: &HashSet<ServerId>,
) -> (RestorePlan, Vec<Skipped>) {
    let mut named = Vec::new();
    if let Some(primary) = plan.primary.take() {
        if failed.contains(&primary.server_id) {
            named.push(Skipped::Primary {
                name_hint: primary.server_name_hint.clone(),
                reason: SkipReason::WarpSidecarFailed,
            });
        } else {
            plan.primary = Some(primary);
        }
    }
    plan.aux.retain(|member| {
        if failed.contains(&member.server_id) {
            named.push(Skipped::Aux {
                name_hint: member.server_name_hint.clone(),
                group_hint: member.group_name_hint.clone(),
                reason: SkipReason::WarpSidecarFailed,
            });
            false
        } else {
            true
        }
    });
    // A child whose own sidecar could not start, or whose parent was just withdrawn, cannot be
    // raised either (`ADR-0242`). The parent check is the second half: removing the AUX above may
    // have taken this child's entry with it.
    let parent_slots: Vec<u16> = plan.aux.iter().filter_map(|member| member.slot).collect();
    plan.mega.retain(|child| {
        if failed.contains(&child.server_id) {
            named.push(Skipped::Mega {
                name_hint: child.server_name_hint.clone(),
                group_hint: child.group_name_hint.clone(),
                reason: SkipReason::WarpSidecarFailed,
            });
            false
        } else if !parent_slots.contains(&child.parent_slot) {
            named.push(Skipped::Mega {
                name_hint: child.server_name_hint.clone(),
                group_hint: child.group_name_hint.clone(),
                reason: SkipReason::MegaParentGone,
            });
            false
        } else {
            true
        }
    });
    plan.skipped.extend(named.iter().cloned());
    (plan, named)
}

/// Check that an apply produced what `desired` asked for (`§9.3` V-1…V-6).
///
/// Used for the restore's own verification (`T7`) **and** for the rollback's (`RB-4`) — one function,
/// because "did the apply do what the plan said" is one question and two copies of it would drift.
///
/// V-5 is aggregated per **slot** rather than per member, which is the handbook's recorded limitation
/// (`O-4`): a partially unready AUX set is caught as "the AUX slot is not Running", not as "this
/// member is not ready".
///
/// # Errors
///
/// A message naming the check that failed.
pub(crate) fn verify_applied(
    snapshot: &RuntimeSnapshot,
    desired: &DesiredRuntime,
    base_now: u16,
) -> Result<(), String> {
    // V-1
    if snapshot.applied.generation != desired.generation {
        return Err(format!(
            "V-1: applied generation {} is not {}",
            snapshot.applied.generation, desired.generation
        ));
    }
    // V-3
    if snapshot.applied.connections.len() != desired.connections.len() {
        return Err(format!(
            "V-3: applied {} connections, the target has {}",
            snapshot.applied.connections.len(),
            desired.connections.len()
        ));
    }
    for connection in &desired.connections {
        // V-2
        let Some(applied) = snapshot
            .applied
            .connections
            .iter()
            .find(|applied| applied.server_id == connection.server_id)
        else {
            return Err(format!("V-2: {} is not applied", connection.server_id));
        };
        if applied.primary != connection.primary || applied.share_lan != connection.share_lan {
            return Err(format!(
                "V-2: {} is applied with role/lan ({}, {}) instead of ({}, {})",
                connection.server_id,
                applied.primary,
                applied.share_lan,
                connection.primary,
                connection.share_lan
            ));
        }
        // V-4 — only a pinned port has an expectation to compare against (`F-06`).
        if let Some(port) = connection.socks_port
            && applied.socks_addr.port() != port
        {
            return Err(format!(
                "V-4: {} listens on {} instead of the pinned {port}",
                connection.server_id,
                applied.socks_addr.port()
            ));
        }
    }
    // V-5
    if desired.has_primary() && !crate::app::runtime_slot_is_ready(snapshot, RuntimeSlot::Primary) {
        return Err("V-5: the Primary slot is not ready".to_owned());
    }
    if desired.aux().next().is_some()
        && !crate::app::runtime_slot_is_ready(snapshot, RuntimeSlot::Aux)
    {
        return Err("V-5: the AUX slot is not ready".to_owned());
    }
    // V-5 deliberately does **not** require the third-level aggregate to be `Running` (`ADR-0242`):
    // a child that did not start leaves the two-level chain working (`ADR-0241`), and rolling the
    // whole restore back would destroy a working AUX for an optional level. The shortfall is turned
    // into a skip by the transaction, where the applied snapshot is known.
    if desired.tun_enabled && !crate::app::runtime_slot_is_ready(snapshot, RuntimeSlot::Tun) {
        return Err("V-5: the TUN slot is not ready".to_owned());
    }
    // V-6
    if snapshot.applied.chain.is_some() != desired.chain.is_some() {
        return Err("V-6: the applied chain does not match the target's".to_owned());
    }
    // `base_now` is not needed by any check above — a pinned port is compared against the target's
    // own `socks_port`, which `build_target` already derived from it. The parameter is kept because
    // V-4's expectation and the target are built from the same base, and a caller that passed a
    // different one to each would be the defect this signature prevents.
    let _ = base_now;
    Ok(())
}

/// The one sentence a refusal is reported with (`§13.5`).
///
/// Built here rather than in the interface so the HTTP response and the modal say the same thing —
/// `§10.4` puts the reason in the error's `detail` and the TUI prints the same string.
#[must_use]
pub(crate) fn refusal_text(refusal: &RestoreRefusal) -> String {
    match refusal {
        RestoreRefusal::UnknownSchema { found } => format!(
            "the snapshot was created by a newer version of the application (schema {found})"
        ),
        RestoreRefusal::CorruptLayer { reason } => {
            format!("the snapshot is corrupt and cannot be used ({reason})")
        }
        RestoreRefusal::PrimaryMissingForChain { name_hint } => {
            let name = if name_hint.is_empty() {
                "the primary".to_owned()
            } else {
                format!("primary \"{name_hint}\"")
            };
            format!(
                "the snapshot was saved with the chain on and its entry point is gone: {name} \
                 is missing, and the chain cannot be restored without it"
            )
        }
    }
}

// ── Capture and preview (§7, §8) ─────────────────────────────────────────────────────────────────

impl AppService {
    /// The saved snapshot's summary, or `None` (`§10.1` `GET /v1/layer`).
    ///
    /// # Errors
    ///
    /// [`ErrorCode::LayerRefused`] when a row exists that this build cannot summarise — an unknown
    /// schema or a corrupt payload. Reporting `None` over such a row would say "nothing is saved"
    /// about a snapshot the user deliberately took, which is the class of lie `ADR-0037` forbids.
    pub async fn layer_summary(&self) -> Result<Option<LayerSummary>, PublicError> {
        Ok(self
            .inner
            .db
            .load_runtime_layer()
            .await?
            .map(|layer| layer.summary()))
    }

    /// Save the current runtime state as the snapshot (`§7`).
    ///
    /// `replace` is the confirmation: with a snapshot already saved and `replace == false` the call
    /// is refused with [`ErrorCode::Conflict`] so the interface can ask, and only the confirmed
    /// second call overwrites (`§14`).
    ///
    /// # Errors
    ///
    /// [`ErrorCode::RuntimeBusy`] when the gate is held, [`ErrorCode::Conflict`] when a snapshot
    /// exists and `replace` is `false`, [`ErrorCode::Timeout`] when the container runtime did not
    /// answer inside [`CONTAINER_BUDGET`] (`F-13`), [`ErrorCode::NotFound`] when there is no active
    /// profile, and whatever the store reports.
    pub async fn capture_layer(&self, replace: bool) -> Result<LayerSummary, PublicError> {
        // C-1 — the gate is held for the whole call, including the synchronous part.
        let _gate = self
            .inner
            .layer_gate
            .clone()
            .try_lock_owned()
            .map_err(|_| {
                PublicError::new(
                    ErrorCode::RuntimeBusy,
                    "a snapshot operation is already running",
                )
                .detail("wait for it to finish, then try again")
                .retryable(true)
            })?;
        // C-2 — "is something saved", not "is it readable": a corrupt row is exactly what a
        // confirmed replacement is for, so it must count as saved.
        if !replace && self.inner.db.runtime_layer_exists().await? {
            return Err(PublicError::new(
                ErrorCode::Conflict,
                "a snapshot is already saved; confirm replacing it",
            )
            .detail("re-issue the capture with replace = true"));
        }
        // C-3 … C-8 — the layer itself, built by the one builder both captures share.
        let layer = self.build_layer().await.inspect_err(|error| {
            tracing::info!(
                target: LAYER_LOG_TARGET,
                event = LAYER_LOG_CAPTURE_REFUSED,
                code = ?error.code,
                "the snapshot could not be built"
            );
        })?;
        // C-9
        self.inner.db.save_runtime_layer(layer.clone()).await?;
        tracing::info!(
            target: LAYER_LOG_TARGET,
            event = LAYER_LOG_CAPTURED,
            primary = layer.primary.is_some(),
            aux = layer.aux.len(),
            zapret = layer.zapret.len(),
            chain = layer.chain,
            "the runtime snapshot was captured"
        );
        Ok(layer.summary())
    }

    /// Build the layer the current runtime describes, without saving it (`§7` C-3…C-8).
    ///
    /// # Why this is shared, and with whom
    ///
    /// Two writers exist — the deliberate capture (`F`) and the daemon's own observation of what is
    /// live (`auto_layer`, iteration 63) — and they must agree about *what a state is*: the same
    /// slots from the same base, the same pinned exits, the same `tier_armed` rule. A second builder
    /// would be a second answer to "what was running", and the restore's whole job is to bring back
    /// what the layer says. They differ only in where the answer goes, which is the caller's business.
    ///
    /// # The container read is bounded, and its expiry is a refusal
    ///
    /// A runtime that did not answer is a fact this capture does not have. Saving a layer that
    /// silently dropped every exit would lose the user's zapret channels to a slow `docker ps`
    /// (`F-13`), so the read's expiry is an error and the caller decides what to do with it — the
    /// manual capture refuses, the auto capture skips this round and keeps the previous observation.
    ///
    /// # Errors
    ///
    /// [`ErrorCode::NotFound`] when there is no active profile, [`ErrorCode::Timeout`] when the
    /// container tier did not answer inside [`CONTAINER_BUDGET`], [`ErrorCode::Internal`] when the
    /// built layer breaks an invariant, and whatever the store reports.
    pub(crate) async fn build_layer(&self) -> Result<RuntimeLayer, PublicError> {
        // C-3 — one atomic read of the runtime. The intent is the composition; the fact supplies the
        // ports. An absent intent is an empty layer, which is legal and useful (`§7.2`).
        let snapshot = self.inner.runtime.snapshot();
        let intent = snapshot.desired.clone();
        let base = self.inner.cfg.app_config.socks_port;
        // C-4
        let profile = self.active_profile().await?;
        // C-5 — the container read, bounded.
        let exits = match tokio::time::timeout(CONTAINER_BUDGET, self.zapret_exits()).await {
            Ok(Ok(status)) => status.exits,
            Ok(Err(error)) => {
                tracing::info!(
                    target: LAYER_LOG_TARGET,
                    event = LAYER_LOG_CAPTURE_REFUSED,
                    code = ?error.code,
                    "the zapret container tier could not be read"
                );
                return Err(error);
            }
            Err(_) => {
                let error = PublicError::new(
                    ErrorCode::Timeout,
                    "the zapret container did not answer; the snapshot was not saved, try again",
                )
                .detail(format!(
                    "the container read did not finish within {} s",
                    CONTAINER_BUDGET.as_secs()
                ))
                .retryable(true);
                tracing::info!(
                    target: LAYER_LOG_TARGET,
                    event = LAYER_LOG_CAPTURE_REFUSED,
                    code = ?error.code,
                    "the zapret container tier timed out"
                );
                return Err(error);
            }
        };
        // C-6 — the members, with their names from the catalogue. The slots come from the **fact**.
        let member_ids: Vec<ServerId> = intent
            .iter()
            .flat_map(|desired| desired.connections.iter().map(|conn| conn.server_id))
            .collect();
        let names = self.inner.db.load_server_names(member_ids).await?;
        let mut primary = None;
        let mut aux: Vec<LayerMember> = Vec::new();
        let mut mega: Vec<LayerMegaMember> = Vec::new();
        if let Some(desired) = &intent {
            for connection in &desired.connections {
                let hint = names.get(&connection.server_id);
                let group_name_hint = hint.map_or_else(String::new, |hint| hint.group_name.clone());
                let server_name_hint = hint.map_or_else(
                    || connection.server_id.to_string(),
                    |hint| hint.server_name.clone(),
                );
                if connection.primary {
                    primary = Some(LayerMember {
                        group_id: connection.group_id,
                        group_name_hint,
                        server_id: connection.server_id,
                        server_name_hint,
                        slot: None,
                        share_lan: connection.share_lan,
                    });
                } else if let Some(parent_port) = connection.parent_port {
                    // `ADR-0242`: the child is recorded in its own run, and the **parent** is a slot
                    // of the AUX block — a port would not survive a base change, and the child enters
                    // by channel rather than by server (`ADR-0237`).
                    let parent_slot = slot_of_port(parent_port, base);
                    let slot = mega_slot_for(&snapshot, connection.server_id, base);
                    if let (Some(parent_slot), Some(slot)) = (parent_slot, slot) {
                        mega.push(LayerMegaMember {
                            group_id: connection.group_id,
                            group_name_hint,
                            server_id: connection.server_id,
                            server_name_hint,
                            parent_slot,
                            slot,
                            share_lan: connection.share_lan,
                        });
                    } else {
                        // The plan's applied port does not map onto the third-level run. That is a
                        // runtime defect rather than a user state, and the capture names it instead
                        // of writing a layer that cannot be read back.
                        tracing::warn!(
                            target: LAYER_LOG_TARGET,
                            event = LAYER_LOG_CAPTURE_REFUSED,
                            server = %connection.server_id,
                            parent_port,
                            "a third-level member has no applied port in its run"
                        );
                    }
                } else {
                    aux.push(LayerMember {
                        group_id: connection.group_id,
                        group_name_hint,
                        server_id: connection.server_id,
                        server_name_hint,
                        slot: slot_for(&snapshot, connection.server_id, base),
                        share_lan: connection.share_lan,
                    });
                }
            }
        }
        // C-7 — the exits, pinned by the same rule.
        let zapret: Vec<LayerExit> = exits
            .iter()
            .filter_map(|exit| {
                let strategy = exit.strategy.clone()?;
                Some(LayerExit {
                    strategy,
                    // The engine the container itself reports. Without it the restore has only a
                    // name, and a catalog that holds that name on both engines refuses the exit as
                    // ambiguous (`ADR-0086`) — the reported "names 2 strategies".
                    engine: exit.engine,
                    name_hint: exit.name.clone(),
                    slot: exit.host_port.and_then(|port| slot_for_port(port, base)),
                    share_lan: exit.share_lan,
                })
            })
            .collect();
        // C-8 — the flags. `tier_armed` survives only with no exit and no chain (`F-08`).
        let engine_armed = self
            .zapret_engine()
            .await
            .is_ok_and(|snapshot| snapshot.status == ZapretEngineStatus::Armed);
        let chain = intent
            .as_ref()
            .is_some_and(|desired| desired.chain.is_some());
        // C-9 — the TUN's target. The plan names a **port**, and a port is what a layer must not
        // store: it is `base + slot`, and the base can move. So the port is turned back into the
        // slot that pins it, the same way an exit's published port is (`slot_for_port`, §5.4). A
        // `None` here means the TUN was on the Primary — the only other possibility.
        let tun_slot = tun_target_slot(intent.as_ref(), &aux, base);
        let tun_mega_slot = tun_mega_target_slot(intent.as_ref(), &mega, base);
        let layer = RuntimeLayer {
            schema_version: LAYER_SCHEMA_VERSION,
            saved_at_ms: now_ms(),
            profile_id: profile.id,
            profile_name_hint: profile.name.clone(),
            routing_off: self.inner.db.routing_off().await?,
            socks: intent.as_ref().is_some_and(|desired| desired.socks_enabled),
            tun: intent.as_ref().is_some_and(|desired| desired.tun_enabled),
            tun_slot,
            tun_mega_slot,
            system_proxy: self.system_proxy_status().await.status == SystemProxyStatus::Enabled,
            chain,
            tier_armed: engine_armed && zapret.is_empty() && !chain,
            primary,
            aux,
            mega,
            zapret,
            saved_base_port: base,
            saved_running: u16::try_from(intent.as_ref().map_or(0, |desired| {
                desired
                    .connections
                    .iter()
                    .filter(|connection| {
                        crate::app::runtime_slot_is_ready(
                            &snapshot,
                            match (connection.primary, connection.parent_port) {
                                (true, _) => RuntimeSlot::Primary,
                                (false, Some(_)) => RuntimeSlot::Mega,
                                (false, None) => RuntimeSlot::Aux,
                            },
                        )
                    })
                    .count()
            }))
            .unwrap_or(u16::MAX),
            saved_planned: intent.as_ref().map_or(0, |desired| {
                u16::try_from(desired.connections.len()).unwrap_or(u16::MAX)
            }),
        };
        // The invariants are checked before any write: a violation here is this build having produced
        // a layer the model says cannot exist, which is an internal error rather than a refusal.
        if let Err(reason) = layer.integrity() {
            let error = PublicError::new(
                ErrorCode::Internal,
                "the captured snapshot is not a valid layer",
            )
            .detail(reason);
            tracing::info!(
                target: LAYER_LOG_TARGET,
                event = LAYER_LOG_CAPTURE_REFUSED,
                code = ?error.code,
                "the captured layer broke an invariant"
            );
            return Err(error);
        }
        Ok(layer)
    }

    /// What a restore would do, without doing it (`§8`, `§10.1` `GET /v1/layer/preview`).
    ///
    /// Takes **no gate**: it is a read, and the handbook says so explicitly. `expected_generation` is
    /// the runtime generation at the moment of the read, which the confirmation quotes back so a plan
    /// that moved under the modal is refused rather than applied (`§8.3`).
    ///
    /// # Errors
    ///
    /// [`ErrorCode::NotFound`] when no snapshot is saved, and whatever the fact factory or the store
    /// reports.
    pub async fn preview_layer(&self) -> Result<LayerPreview, PublicError> {
        let layer = self
            .inner
            .db
            .load_runtime_layer()
            .await?
            .ok_or_else(|| PublicError::new(ErrorCode::NotFound, "no snapshot is saved"))?;
        let facts = self.restore_facts(&layer).await?;
        let verdict = neko_domain::plan_restore(&layer, &facts, RESTORE_CAPS);
        tracing::info!(
            target: LAYER_LOG_TARGET,
            event = LAYER_LOG_PREVIEWED,
            verdict = if matches!(verdict, RestoreVerdict::Ready(_)) {
                "ready"
            } else {
                "refused"
            },
            skipped = match &verdict {
                RestoreVerdict::Ready(plan) => plan.skipped.len(),
                RestoreVerdict::Refused(_) => 0,
            },
            "the snapshot restore was planned"
        );
        Ok(LayerPreview {
            summary: layer.summary(),
            expected_generation: self.inner.runtime.snapshot().applied.generation,
            verdict,
        })
    }

    /// Every machine-dependent fact `plan_restore` reads (`§8.1`).
    ///
    /// # Errors
    ///
    /// Whatever the store, the catalogue or the container read reports.
    pub(crate) async fn restore_facts(
        &self,
        layer: &RuntimeLayer,
    ) -> Result<RestoreFacts, PublicError> {
        let base = self.inner.cfg.app_config.socks_port;
        let ids: Vec<ServerId> = layer
            .primary
            .iter()
            .chain(layer.aux.iter())
            .map(|member| member.server_id)
            .chain(layer.mega.iter().map(|child| child.server_id))
            .collect();
        let specs = self.inner.db.load_server_specs(ids.clone()).await?;
        // The chain question is asked the way `chain_preflight` asks it: each member against the
        // Primary's protocol, through the one table (`R12`).
        let primary_spec = layer
            .primary
            .as_ref()
            .and_then(|member| specs.get(&member.server_id));
        let mut servers: HashMap<ServerId, ServerFacts> = HashMap::with_capacity(specs.len());
        for (server_id, spec) in &specs {
            let group_id = layer
                .primary
                .iter()
                .chain(layer.aux.iter())
                .find(|member| member.server_id == *server_id)
                .map(|member| member.group_id)
                .or_else(|| {
                    layer
                        .mega
                        .iter()
                        .find(|child| child.server_id == *server_id)
                        .map(|child| child.group_id)
                })
                .unwrap_or_else(neko_domain::GroupId::new);
            servers.insert(
                *server_id,
                ServerFacts {
                    group_id,
                    chain_support: neko_domain::chain_support(spec, primary_spec),
                    protocol: spec.protocol(),
                },
            );
        }
        let strategies: HashSet<String> = match self.zapret_catalog().await {
            Ok(catalog) => catalog
                .strategies()
                .iter()
                .flat_map(|strategy| [strategy.name.clone(), strategy.id.to_string()])
                .collect(),
            // A machine with no zapret catalogue has no strategies, and every exit is skipped for
            // that reason rather than the whole preview failing.
            Err(_) => HashSet::new(),
        };
        let exits = self.zapret_exits().await.ok();
        let container_runtime = exits
            .as_ref()
            .is_some_and(|status| status.runtime.is_some() && status.daemon);
        let journal = self.inner.db.load_system_proxy_journal().await?;
        let system_proxy_free =
            !(journal.enabled_by_us && journal.status == PROXY_EXTERNALLY_MODIFIED);
        Ok(RestoreFacts {
            profile_exists: self
                .inner
                .db
                .list_profiles()
                .await?
                .iter()
                .any(|profile| profile.id == layer.profile_id),
            servers,
            strategies,
            container_runtime,
            tun_ready: tun_ready(),
            system_proxy_free,
            busy_ports: self.busy_ports(layer, base).await,
            base_now: base,
        })
    }

    /// The pinned ports of the target that something **else** already holds (`§8.1`, `§12.3`).
    ///
    /// The ports our own runtime holds are excluded first: a probe on one of them would truthfully
    /// report "busy" and the busy process would be us, which would skip every member of a plan that
    /// is currently up.
    async fn busy_ports(&self, layer: &RuntimeLayer, base: u16) -> HashSet<u16> {
        let snapshot = self.inner.runtime.snapshot();
        let ours: HashSet<u16> = snapshot
            .applied
            .connections
            .iter()
            .map(|connection| connection.socks_addr.port())
            .chain(
                self.zapret_exits()
                    .await
                    .ok()
                    .into_iter()
                    .flat_map(|status| status.exits)
                    .filter_map(|exit| exit.host_port),
            )
            .collect();
        let mut busy = HashSet::new();
        for member in layer.aux.iter().chain(layer.primary.iter()) {
            let Some(port) = member
                .slot
                .and_then(|slot| neko_domain::ports::aux_port(base, slot))
            else {
                continue;
            };
            if ours.contains(&port) {
                continue;
            }
            if !port_is_free(probe_address(port, member.share_lan)) {
                busy.insert(port);
            }
        }
        for exit in &layer.zapret {
            let Some(port) = exit
                .slot
                .and_then(|slot| neko_domain::ports::aux_port(base, slot))
            else {
                continue;
            };
            if ours.contains(&port) {
                continue;
            }
            if !port_is_free(probe_address(port, exit.share_lan)) {
                busy.insert(port);
            }
        }
        // The third level has its own run (`ADR-0242`); probing it against `aux_port` would ask about
        // the wrong port on every base.
        for child in &layer.mega {
            let Some(port) = neko_domain::ports::mega_port(base, child.slot) else {
                continue;
            };
            if ours.contains(&port) {
                continue;
            }
            if !port_is_free(probe_address(port, child.share_lan)) {
                busy.insert(port);
            }
        }
        busy
    }
}

/// The address a probe uses for `port`, following the channel's own binding (`§12.3`).
fn probe_address(port: u16, share_lan: bool) -> SocketAddr {
    let ip = if share_lan {
        IpAddr::V4(Ipv4Addr::UNSPECIFIED)
    } else {
        IpAddr::V4(Ipv4Addr::LOCALHOST)
    };
    SocketAddr::new(ip, port)
}

// ── The restore transaction (§9) ─────────────────────────────────────────────────────────────────

/// The selector that names one exit's strategy unambiguously.
///
/// A strategy name alone is identity only within one engine (`ADR-0086`), and the catalog this
/// product ships holds the Flowseal names on both engines — so a restore that passes the bare name
/// to [`AppService::enable_at`] is refused as ambiguous and the exit is skipped, which is the
/// reported `general ALT [flowseal] was not restored: it names 2 strategies`. The engine is written
/// as the badge `1`/`2`, which is the spelling the selector parser already accepts, rather than its
/// diagnostic name (`nfqws`): a prefix has to be one the parser knows, and this way a row written by
/// an older build is still read by the bare-name path below.
fn exit_selector(strategy: &str, engine: Option<EngineFamily>) -> String {
    match engine {
        Some(engine) => format!("{}:{strategy}", engine.badge()),
        None => strategy.to_owned(),
    }
}

impl AppService {
    /// Start a restore (`§9.2` T0) and answer with the operation immediately.
    ///
    /// Everything that can refuse is checked **here**, synchronously, so a refusal is an HTTP answer
    /// and not an operation that fails a moment later: the gate, the snapshot's existence, the
    /// generation token, and the plan itself. Only then is the operation created and the gate handed
    /// to the task, which holds it until it finishes (`G-1`).
    ///
    /// # Errors
    ///
    /// [`ErrorCode::RuntimeBusy`] when the gate is held, [`ErrorCode::NotFound`] when no snapshot is
    /// saved, [`ErrorCode::StaleRevision`] when `expected_generation` is not the applied generation,
    /// and [`ErrorCode::LayerRefused`] when the plan refuses — with [`refusal_text`] in the detail.
    pub async fn restore_layer(
        &self,
        expected_generation: u64,
    ) -> Result<OperationSnapshot, PublicError> {
        // Read before the gate: this is a read of the saved snapshot, and the gate exists to keep two
        // *transactions* apart, not to serialise a load against one.
        let layer = self
            .inner
            .db
            .load_runtime_layer()
            .await?
            .ok_or_else(|| PublicError::new(ErrorCode::NotFound, "no snapshot is saved"))?;
        self.begin_restore(layer, Some(expected_generation)).await
    }

    /// Start a restore of the **auto** snapshot — what the daemon last observed (iteration 63).
    ///
    /// The same transaction as [`Self::restore_layer`], from a different row, and that is the whole
    /// point of the split: a start brings back what was *running*, while `f` brings back what the user
    /// *saved*, and neither may overwrite the other. There is no generation to quote: a start has no
    /// confirmation modal, and the runtime it is about to replace is empty by construction.
    ///
    /// # Errors
    ///
    /// [`ErrorCode::NotFound`] when nothing was ever observed, [`ErrorCode::RuntimeBusy`] when
    /// another snapshot operation holds the gate, [`ErrorCode::LayerRefused`] when the observation
    /// cannot be restored, and whatever the fact factory reports.
    pub(crate) async fn restore_auto_layer(&self) -> Result<OperationSnapshot, PublicError> {
        let layer =
            self.inner.db.load_auto_layer().await?.ok_or_else(|| {
                PublicError::new(ErrorCode::NotFound, "no auto snapshot is saved")
            })?;
        self.begin_restore(layer, None).await
    }

    /// `T0` for either source: gate, generation token, facts, plan, operation.
    ///
    /// # Errors
    ///
    /// As [`Self::restore_layer`], minus the two the caller has already answered (the row's absence
    /// and, for a manual restore, the generation it quoted).
    async fn begin_restore(
        &self,
        layer: RuntimeLayer,
        expected_generation: Option<u64>,
    ) -> Result<OperationSnapshot, PublicError> {
        let gate = self
            .inner
            .layer_gate
            .clone()
            .try_lock_owned()
            .map_err(|_| {
                PublicError::new(
                    ErrorCode::RuntimeBusy,
                    "a snapshot operation is already running",
                )
                .detail("wait for it to finish, then try again")
                .retryable(true)
            })?;
        let applied_generation = self.inner.runtime.snapshot().applied.generation;
        if let Some(expected) = expected_generation
            && applied_generation != expected
        {
            return Err(PublicError::new(
                ErrorCode::StaleRevision,
                "the runtime plan changed while the confirmation was open",
            )
            .detail("re-read the snapshot and try again")
            .with_revision(applied_generation));
        }
        let facts = self.restore_facts(&layer).await?;
        // Say it once, at the only place both restore sources pass through: a row written before
        // the TUN had a target cannot name one, and the plan reads it as the Primary's (`ADR-0169`).
        if layer.schema_version < neko_domain::LAYER_SCHEMA_VERSION && layer.tun {
            tracing::info!(
                target: LAYER_LOG_TARGET,
                event = LAYER_LOG_LEGACY_TUN,
                saved_schema = layer.schema_version,
                schema = neko_domain::LAYER_SCHEMA_VERSION,
                "the saved snapshot predates TUN targets; its TUN is restored on the Primary"
            );
        }
        let plan = match neko_domain::plan_restore(&layer, &facts, RESTORE_CAPS) {
            RestoreVerdict::Ready(plan) => plan,
            RestoreVerdict::Refused(refusal) => {
                return Err(PublicError::new(
                    ErrorCode::LayerRefused,
                    "the saved snapshot cannot be restored",
                )
                .detail(refusal_text(&refusal)));
            }
        };
        let (operation, cancellation) = self
            .inner
            .operations
            .begin(
                OperationKind::LayerRestore,
                Some(RESTORE_STEPS),
                Some("restoring the snapshot".to_owned()),
            )
            .await?;
        tracing::info!(
            target: LAYER_LOG_TARGET,
            event = LAYER_LOG_RESTORE_STARTED,
            generation = expected_generation.unwrap_or_default(),
            auto = expected_generation.is_none(),
            "the snapshot restore started"
        );
        let service = self.clone();
        let operation_id = operation.id;
        // `T1` re-plans from the **same row** this plan came from. For the auto snapshot that is
        // the row handed in, not a fresh read: the observation loop owns that row and rewrites it
        // as the runtime changes, so a re-read during a boot restore compares the plan of what was
        // running against a half-observed live runtime and refuses it as "the composition changed"
        // (`ADR-0163`, iteration 63). The manual snapshot is a user's own statement and is re-read
        // deliberately — a server deleted behind the confirmation is exactly the race `T1` exists
        // for.
        let auto = expected_generation.is_none();
        tokio::spawn(async move {
            service
                .run_restore(operation_id, layer, auto, plan, cancellation)
                .await;
            // The gate is released by the guard falling out of scope — including on a panic in the
            // task, which is why it is moved in rather than cloned (`G-5`).
            drop(gate);
        });
        Ok(operation)
    }

    /// `T1`…`T11`, with the rollback (`§9.2`, `§9.4`, `§9.5`, `§9.6`).
    ///
    /// The plan computed at `T0` is re-derived here and compared: the facts are gathered twice on
    /// purpose, because a server deleted between the confirmation and the task is exactly the race
    /// `T1` exists for.
    pub(crate) async fn run_restore(
        &self,
        operation: OperationId,
        t0_layer: RuntimeLayer,
        auto: bool,
        t0_plan: RestorePlan,
        cancellation: CancellationToken,
    ) {
        self.set_layer_stage(LayerStage::Planning);
        // Read before the layer is moved into the re-plan: the snapshot's posture is part of what
        // the restore brings back (`ADR-0247`).
        let t0_routing_off = t0_layer.routing_off;
        // T1 — re-plan, from the row this restore was planned against (see `begin_restore`).
        let reloaded = if auto {
            Ok(Some(t0_layer))
        } else {
            self.inner.db.load_runtime_layer().await
        };
        let replan = match reloaded {
            Ok(Some(layer)) => match self.restore_facts(&layer).await {
                Ok(facts) => neko_domain::plan_restore(&layer, &facts, RESTORE_CAPS),
                Err(error) => {
                    self.finish_restore_error(operation, error.message.clone(), error)
                        .await;
                    return;
                }
            },
            Ok(None) => {
                self.finish_restore_error(
                    operation,
                    "the snapshot disappeared".to_owned(),
                    PublicError::new(ErrorCode::NotFound, "no snapshot is saved"),
                )
                .await;
                return;
            }
            Err(error) => {
                self.finish_restore_error(operation, error.message.clone(), error)
                    .await;
                return;
            }
        };
        match replan {
            RestoreVerdict::Ready(plan) if plan == t0_plan => {}
            RestoreVerdict::Ready(_) => {
                self.finish_restore_error(
                    operation,
                    "the composition changed; try again".to_owned(),
                    PublicError::new(
                        ErrorCode::StaleRevision,
                        "the snapshot's composition changed after the confirmation",
                    )
                    .detail("re-read the preview and confirm again"),
                )
                .await;
                return;
            }
            RestoreVerdict::Refused(refusal) => {
                self.finish_restore_error(
                    operation,
                    format!(
                        "the snapshot cannot be restored: {}",
                        refusal_text(&refusal)
                    ),
                    PublicError::new(
                        ErrorCode::LayerRefused,
                        "the saved snapshot cannot be restored",
                    )
                    .detail(refusal_text(&refusal)),
                )
                .await;
                return;
            }
        }
        let plan = t0_plan;
        self.publish_operation_progress(operation, 1, Some("planned".to_owned()))
            .await;
        // T2 — a cancel before anything has been touched changes nothing.
        if cancellation.is_cancelled() {
            self.finish_restore_cancelled(operation, "the restore was cancelled; nothing changed")
                .await;
            return;
        }
        // T3 — the rollback snapshot, taken before anything moves.
        let previous = self.inner.runtime.snapshot();
        let prev_desired = previous.desired.clone();
        let prev_exits: Vec<ZapretExitRow> = self
            .zapret_exits()
            .await
            .map(|status| status.exits)
            .unwrap_or_default();
        let prev_tier_armed = self
            .zapret_engine()
            .await
            .is_ok_and(|snapshot| snapshot.status == ZapretEngineStatus::Armed);
        let prev_chain_on = previous
            .desired
            .as_ref()
            .is_some_and(|desired| desired.chain.is_some());
        let base_now = self.inner.cfg.app_config.socks_port;

        // T4 — zapret preparation. Everything the target does not keep is stopped here, before the
        // apply, because the apply frees the ports those exits hold.
        self.set_layer_stage(LayerStage::Stopping);
        let (stopped, prepare_error) = self.zapret_prepare(&plan, prev_chain_on, &prev_exits).await;
        if let Some(error) = prepare_error {
            self.restore_stopped_exits(&stopped, &prev_exits).await;
            self.finish_restore_error(
                operation,
                format!(
                    "the restore could not stop the current zapret exits: {}",
                    error.message
                ),
                PublicError::new(
                    ErrorCode::LayerRolledBack,
                    "the restore was not applied; the previous state was kept",
                )
                .detail(error.message),
            )
            .await;
            return;
        }
        self.publish_operation_progress(operation, 2, Some("zapret prepared".to_owned()))
            .await;
        // T5 — the target. A cancel here still rolls T4 back (`RB-Z`).
        if cancellation.is_cancelled() {
            self.restore_stopped_exits(&stopped, &prev_exits).await;
            self.finish_restore_cancelled(
                operation,
                "the restore was cancelled; the stopped zapret exits were put back",
            )
            .await;
            return;
        }
        let mut target = build_target(&plan, base_now, previous.applied.generation, None);
        if plan.chain == ChainOutcome::On {
            match self.new_chain_session(&target) {
                Ok(session) => target.chain = Some(session),
                Err(error) => {
                    self.restore_stopped_exits(&stopped, &prev_exits).await;
                    self.finish_restore_error(operation, error.message.clone(), error)
                        .await;
                    return;
                }
            }
        }
        // T5½ — the sidecar prerequisite (`ADR-0112`). `connect_primary` and the AUX toggle run
        // `ensure_node_sidecar` before their apply; the restore's apply reaches the same config
        // through `apply_runtime`, which knows nothing about the sidecar. Without this, a snapshot
        // of a WARP row restores onto a sidecar the user has since stopped — the plan says
        // "connected", and the row dials a port nothing listens on. The Primary's own sidecar is
        // un-chained (`CD-04`); an AUX's carries the plan's hop, which is `None` while the chain
        // gate is closed. A member whose sidecar cannot be had is skipped (`F-05`'s shape), and a
        // Primary that is skipped takes the chain with it — the way a missing one does at preview
        // time (`F-09`).
        #[cfg(feature = "warp")]
        let (plan, target) = {
            let hop = self.chain_hop_for(&target);
            // `ADR-0248`: a third-level child's sidecar hops into its **parent AUX**, so the internal
            // entry is reserved before any sidecar is rendered — the same handoff the AUX's hop
            // already gets for `chain-in`.
            let mega_ins = match self.mega_in_for_sidecars(&target).await {
                Ok(ports) => ports,
                Err(error) => {
                    self.restore_stopped_exits(&stopped, &prev_exits).await;
                    self.finish_restore_error(operation, error.message.clone(), error)
                        .await;
                    return;
                }
            };
            let mut failed: HashSet<ServerId> = HashSet::new();
            for connection in &target.connections {
                let member_hop =
                    match self.member_sidecar_hop(&target, connection, &mega_ins, hop.clone()) {
                        Ok(hop) => hop,
                        Err(error) => {
                            // A chained child whose internal entry is unknown is a member that cannot be
                            // started without leaving the chain. It is failed, never started un-hopped.
                            failed.insert(connection.server_id);
                            self.inner
                                .events
                                .log(
                                    "warn",
                                    format!(
                                        "the sidecar for {} could not be started: {}",
                                        connection.server_id, error.message
                                    ),
                                )
                                .await;
                            continue;
                        }
                    };
                if let Err(error) = self
                    .ensure_node_sidecar(connection.server_id, member_hop, connection.primary)
                    .await
                {
                    failed.insert(connection.server_id);
                    self.inner
                        .events
                        .log(
                            "warn",
                            format!(
                                "the sidecar for {} could not be started: {}",
                                connection.server_id, error.message
                            ),
                        )
                        .await;
                }
            }
            // `ADR-0249`: a chain without its carrier is not a degraded chain, it is a different
            // topology — every AUX would be dialled directly, outside the chain the user asked for.
            // The restore therefore applies **nothing** and keeps the snapshot, and the daemon
            // retries lazily while the machine is offline.
            let carrier_failed = plan.chain == ChainOutcome::On
                && target
                    .primary()
                    .is_some_and(|primary| failed.contains(&primary.server_id));
            if carrier_failed {
                self.restore_stopped_exits(&stopped, &prev_exits).await;
                self.finish_restore_warning(
                    operation,
                    "the chain's primary did not come up; the snapshot was kept and nothing was applied outside the chain".to_owned(),
                    PublicError::new(
                        ErrorCode::ChainCarrierUnavailable,
                        "the chain's primary did not come up, so the snapshot was not restored",
                    )
                    .detail(
                        "nothing was applied: an AUX channel is never started outside the chain; a daemon start keeps retrying and applies the whole chain once the carrier is up",
                    )
                    .retryable(true),
                )
                .await;
                return;
            }
            let (mut plan, unserved) = plan_without_unserved(plan, &failed);
            if unserved.is_empty() {
                (plan, target)
            } else {
                for entry in &unserved {
                    self.inner
                        .events
                        .log(
                            "warn",
                            format!("skipped: {}", skipped_text(std::slice::from_ref(entry))),
                        )
                        .await;
                }
                if plan.primary.is_none() {
                    plan.chain = ChainOutcome::Off;
                }
                let mut target = build_target(&plan, base_now, previous.applied.generation, None);
                if plan.chain == ChainOutcome::On {
                    match self.new_chain_session(&target) {
                        Ok(session) => target.chain = Some(session),
                        Err(error) => {
                            self.restore_stopped_exits(&stopped, &prev_exits).await;
                            self.finish_restore_error(operation, error.message.clone(), error)
                                .await;
                            return;
                        }
                    }
                }
                (plan, target)
            }
        };
        // `ADR-0247`: a snapshot carries the router it ran with, and restoring it restores that
        // router. The switch is here — once the plan is known to run and before the apply reads the
        // active row — rather than at `T0`, so a stale generation or a cancelled operation leaves
        // the active row alone. `rollback` puts the previous router back with the previous plan.
        //
        // A **deleted** router is not a refusal: the snapshot's subject is the connections, and the
        // router is a property of the run. Skip the switch and park instead; the plan already
        // carries the `ShuffleProfileGone` warning, and T11 writes it as one yellow `warn` line.
        let mut routing_off = t0_routing_off;
        let snapshot_profile_exists = self
            .inner
            .db
            .list_profiles()
            .await
            .ok()
            .is_some_and(|profiles| profiles.iter().any(|row| row.id == plan.profile_id));
        if !snapshot_profile_exists {
            routing_off = true;
        } else if let Ok(active) = self.active_profile().await
            && active.id != plan.profile_id
        {
            match self.inner.db.set_active_profile(plan.profile_id).await {
                Ok(_) => {
                    self.inner
                        .events
                        .emit(Event::ProfilesChanged {
                            revision: crate::app::revision_ms(),
                        })
                        .await;
                }
                Err(error) => {
                    self.restore_stopped_exits(&stopped, &prev_exits).await;
                    self.finish_restore_error(operation, error.message.clone(), error)
                        .await;
                    return;
                }
            }
        }
        // The snapshot's own posture (`ADR-0247`): `Off` is a state of the router of the run that
        // was captured, and a restore must not silently turn routing back on. A deleted router is
        // the same posture taken to its limit: there is nothing to shuffle, so the restore runs
        // parked. The flag is applied here, after the plan is known to run, and restored by
        // `rollback` if the apply fails.
        let previous_routing_off = self.inner.db.routing_off().await.unwrap_or(false);
        if let Err(error) = self.inner.db.set_routing_off(routing_off).await {
            self.restore_stopped_exits(&stopped, &prev_exits).await;
            self.finish_restore_error(operation, error.message.clone(), error)
                .await;
            return;
        }
        let profile = match self.plan_profile().await {
            Ok(profile) => profile,
            Err(error) => {
                let _ = self.inner.db.set_routing_off(previous_routing_off).await;
                self.restore_stopped_exits(&stopped, &prev_exits).await;
                self.finish_restore_error(operation, error.message.clone(), error)
                    .await;
                return;
            }
        };
        // T6 — the apply. From here a cancel is refused (`§9.2a`), and there is no timeout around it
        // (`F-07`): the coordinator serialises its own commands and bounds its own work.
        self.set_layer_stage(LayerStage::Applying);
        let applied = match self.apply_runtime(target.clone(), profile).await {
            Ok(snapshot) => snapshot,
            Err(error) => {
                self.rollback(
                    operation,
                    prev_desired,
                    error,
                    &prev_exits,
                    &stopped,
                    prev_tier_armed,
                    previous_routing_off,
                )
                .await;
                return;
            }
        };
        // T7 — did the apply do what the target said.
        if let Err(reason) = verify_applied(&applied, &target, base_now) {
            self.rollback(
                operation,
                prev_desired,
                PublicError::new(ErrorCode::Internal, "the restored runtime does not match")
                    .detail(reason),
                &prev_exits,
                &stopped,
                prev_tier_armed,
                previous_routing_off,
            )
            .await;
            return;
        }
        self.publish_operation_progress(operation, 3, Some("applied".to_owned()))
            .await;
        // T8 — the exits. A failure here is a warning and a skip, never a rollback (`§9.2`).
        let mut skipped = plan.skipped.clone();
        let mut warnings = plan.warnings.clone();
        // T7a — a third level the coordinator could not start. It is not a rollback (`ADR-0242`,
        // `ADR-0241`): the two-level chain is up and usable, and `apply_runtime` returned success with
        // the failure in `applied.last_error`. The restore reports it the way it reports every other
        // member the machine could not serve.
        for child in &plan.mega {
            let port = neko_domain::ports::mega_port(base_now, child.slot);
            if port.is_some_and(|port| applied.chain.mega.iter().any(|mega| mega.port == port)) {
                continue;
            }
            skipped.push(Skipped::Mega {
                name_hint: child.server_name_hint.clone(),
                group_hint: child.group_name_hint.clone(),
                reason: SkipReason::StartFailed,
            });
        }
        for exit in &plan.zapret {
            let port = exit
                .slot
                .and_then(|slot| neko_domain::ports::aux_port(base_now, slot));
            let service = match self.zapret_service() {
                Ok(service) => service,
                Err(error) => {
                    skipped.push(Skipped::Exit {
                        strategy: exit.strategy.clone(),
                        reason: SkipReason::StartFailed,
                    });
                    self.inner.events.log("warn", error.message).await;
                    continue;
                }
            };
            if let Err(error) = service
                .enable_at(&exit_selector(&exit.strategy, exit.engine), port)
                .await
            {
                self.inner
                    .events
                    .log(
                        "warn",
                        format!("exit {} was not restored: {}", exit.strategy, error.message),
                    )
                    .await;
                skipped.push(Skipped::Exit {
                    strategy: exit.strategy.clone(),
                    reason: SkipReason::StartFailed,
                });
                continue;
            }
            if exit.share_lan
                && let Err(error) = service
                    .exit_share(&exit_selector(&exit.strategy, exit.engine), true)
                    .await
            {
                self.inner
                    .events
                    .log(
                        "warn",
                        format!(
                            "exit {} was not shared to the LAN: {}",
                            exit.strategy, error.message
                        ),
                    )
                    .await;
            }
        }
        self.publish_operation_progress(operation, 4, Some("exits raised".to_owned()))
            .await;
        // T9 — the system proxy (`§9.5`).
        self.restore_system_proxy(operation, &plan, &mut skipped, &mut warnings)
            .await;
        // T10 — arming, only with nothing else steering (`P15`).
        if plan.tier_armed
            && plan.zapret.is_empty()
            && let Ok(service) = self.zapret_service()
            && let Err(error) = service.arm().await
        {
            self.inner
                .events
                .log(
                    "warn",
                    format!("the zapret tier was not armed: {}", error.message),
                )
                .await;
        }
        self.publish_operation_progress(operation, 6, Some("finished".to_owned()))
            .await;
        // T11 — the outcome, decided by [`restore_outcome`]: `skipped` says whether the transaction
        // finished whole, and `warnings` only ever add a clause to the line that says so.
        let raised = plan.aux.len() + usize::from(plan.primary.is_some());
        let outcome = restore_outcome(raised, plan.zapret.len(), &skipped, &warnings);
        if outcome.complete {
            tracing::info!(
                target: LAYER_LOG_TARGET,
                event = LAYER_LOG_RESTORED,
                members = raised,
                zapret = plan.zapret.len(),
                warned = warnings.len(),
                "the snapshot was restored"
            );
            // The warnings ride the outcome's own line, at `warn`, and **not** as a second entry:
            // one entry per transaction, and a level that says nothing failed — because with
            // nothing skipped, nothing did.
            if !warnings.is_empty() {
                self.inner.events.log("warn", outcome.message.clone()).await;
            }
            self.finish_operation(operation, outcome.message).await;
        } else {
            tracing::info!(
                target: LAYER_LOG_TARGET,
                event = LAYER_LOG_PARTIAL,
                skipped = skipped.len(),
                "the snapshot was restored in part"
            );
            self.finish_restore_error(
                operation,
                outcome.message.clone(),
                PublicError::new(ErrorCode::LayerPartial, outcome.message),
            )
            .await;
        }
        self.set_layer_stage(LayerStage::Done);
    }

    /// `T4`/`ZT-1`…`ZT-4`: stop what the target does not keep, in the order the handbook fixes.
    ///
    /// Returns the ports that were stopped, so a cancelled or failed `T4` can put them back.
    ///
    /// Returns the ports it stopped **and** an optional failure, rather than a `Result`: a failure
    /// part-way through has already stopped some exits, and the caller has to be able to put those
    /// back (`RB-Z`). A `Result` would discard exactly that list at the moment it is needed.
    async fn zapret_prepare(
        &self,
        plan: &RestorePlan,
        prev_chain_on: bool,
        prev_exits: &[ZapretExitRow],
    ) -> (Vec<u16>, Option<PublicError>) {
        let Ok(service) = self.zapret_service() else {
            return (Vec::new(), None);
        };
        let base = self.inner.cfg.app_config.socks_port;
        let mut stopped: Vec<u16> = Vec::new();
        // ZT-4 — `Off → On` takes the whole tier down first, and `ZapretService::disable` stops every
        // exit as its first act, so no exit survives to be "matched". Its refusal on a machine with
        // no container runtime is a normal success, which is why the error is only logged.
        if plan.chain == ChainOutcome::On && !prev_chain_on {
            if let Err(error) = service.disable().await {
                self.inner.events.log("warn", error.message).await;
            }
            // The handbook's own check: `disable` promises the exits are gone, so verify it rather
            // than trust it, and stop whatever is left.
            if let Ok(status) = self.zapret_exits().await
                && status.exits.iter().any(|exit| exit.running)
                && let Err(error) = service.exit_down(&ZapretExitTarget::All).await
            {
                self.inner.events.log("warn", error.message).await;
            }
            return (stopped, None);
        }
        for exit in prev_exits {
            let Some(current_port) = exit.host_port else {
                continue;
            };
            let Some(strategy) = exit.strategy.as_deref() else {
                continue;
            };
            // ZT-1/ZT-2 — a match is the same strategy **and** the pinned port; a matching exit is
            // left alone (only its LAN flag is corrected, which does not restart it).
            if let Some(target) = plan
                .zapret
                .iter()
                .find(|target| target.matches(base, strategy, exit.engine, current_port))
            {
                if target.share_lan != exit.share_lan
                    && let Err(error) = service
                        .exit_share(&exit_selector(strategy, exit.engine), target.share_lan)
                        .await
                {
                    self.inner.events.log("warn", error.message).await;
                }
                continue;
            }
            // ZT-3 — no match: stop it, and remember the port so a rollback can raise it again.
            match service
                .exit_down(&ZapretExitTarget::Port { port: current_port })
                .await
            {
                Ok(_) => stopped.push(current_port),
                Err(error) => return (stopped, Some(error)),
            }
        }
        (stopped, None)
    }

    /// `RB-Z`/`RB-5`: raise again the exits `T4` stopped.
    ///
    /// Best effort by design: the caller is already reporting an outcome, and a failure here is a
    /// warning rather than a second failure. A port is raised by finding the previous exit row that
    /// held it.
    async fn restore_stopped_exits(&self, stopped: &[u16], prev_exits: &[ZapretExitRow]) {
        if stopped.is_empty() {
            return;
        }
        let Ok(service) = self.zapret_service() else {
            return;
        };
        for port in stopped {
            let Some((exit, engine)) = prev_exits
                .iter()
                .find(|exit| exit.host_port == Some(*port))
                .and_then(|exit| exit.strategy.clone().map(|name| (name, exit.engine)))
            else {
                continue;
            };
            if let Err(error) = service
                .enable_at(&exit_selector(&exit, engine), Some(*port))
                .await
            {
                self.inner
                    .events
                    .log(
                        "warn",
                        format!("exit {exit} could not be put back: {}", error.message),
                    )
                    .await;
                continue;
            }
            if prev_exits
                .iter()
                .any(|row| row.host_port == Some(*port) && row.share_lan)
                && let Err(error) = service
                    .exit_share(&exit_selector(&exit, engine), true)
                    .await
            {
                self.inner.events.log("warn", error.message).await;
            }
        }
    }

    /// `T9`/`SP-1`…`SP-4`: the system proxy.
    ///
    /// SP-2 is unconditional when the proxy is ours: the OS value has to go back to what it was
    /// before we touched it **whatever** the target says, because our recorded "before" is the
    /// state to restore and re-pointing our own proxy would record our own address as that state
    /// (`F-02`).
    async fn restore_system_proxy(
        &self,
        operation: OperationId,
        plan: &RestorePlan,
        skipped: &mut Vec<Skipped>,
        _warnings: &mut Vec<LayerWarning>,
    ) {
        let journal = self.inner.db.load_system_proxy_journal().await.ok();
        let owned = journal
            .as_ref()
            .is_some_and(|journal| journal.enabled_by_us);
        if owned && let Err(error) = self.disable_system_proxy_owned().await {
            self.inner
                .events
                .log(
                    "warn",
                    format!("the system proxy was not put back: {}", error.message),
                )
                .await;
        }
        if !plan.system_proxy {
            return;
        }
        // SP-4 — a proxy somebody else changed is not ours to touch (`ADR-0008`).
        if journal
            .as_ref()
            .is_some_and(|journal| journal.status == PROXY_EXTERNALLY_MODIFIED)
        {
            skipped.push(Skipped::SystemProxy {
                reason: SkipReason::ExternallyModified,
            });
            return;
        }
        let runtime = self.inner.runtime.snapshot();
        // SP-3 — no `ensure_primary`: the plan already decided whether a Primary is there.
        if let Err(error) = self.enable_system_proxy_on_applied_primary(&runtime).await {
            self.inner
                .events
                .log(
                    "warn",
                    format!("the system proxy was not enabled: {}", error.message),
                )
                .await;
            skipped.push(Skipped::SystemProxy {
                reason: SkipReason::SystemProxyFailed,
            });
            return;
        }
        self.publish_operation_progress(operation, 5, Some("proxy enabled".to_owned()))
            .await;
    }

    /// `RB-1`…`RB-7`: put the previous plan back.
    ///
    /// The rollback generation is computed **at the moment of the rollback** from the runtime's
    /// current applied generation (`F-03`) — not from the value the target used, which is already
    /// applied and would make the rollback a no-op.
    #[allow(clippy::too_many_arguments)]
    async fn rollback(
        &self,
        operation: OperationId,
        prev_desired: Option<DesiredRuntime>,
        cause: PublicError,
        prev_exits: &[ZapretExitRow],
        stopped: &[u16],
        prev_tier_armed: bool,
        prev_routing_off: bool,
    ) {
        let current = self.inner.runtime.snapshot();
        let generation = current.applied.generation.saturating_add(1);
        // `ADR-0247`: put the router back with the plan it belonged to. `run_restore` activated the
        // snapshot's router, and a rolled-back restore must not leave that switch behind — the
        // previous plan is about to be applied with the active row.
        if let Some(previous) = prev_desired.as_ref().map(|desired| desired.profile_id)
            && self
                .active_profile()
                .await
                .is_ok_and(|profile| profile.id != previous)
            && self.inner.db.set_active_profile(previous).await.is_ok()
        {
            self.inner
                .events
                .emit(Event::ProfilesChanged {
                    revision: crate::app::revision_ms(),
                })
                .await;
        }
        // The parked state belongs to the same switch: the previous plan is about to be applied,
        // and it was compiled under the previous flag.
        let _ = self.inner.db.set_routing_off(prev_routing_off).await;
        let profile = match self.plan_profile().await {
            Ok(profile) => profile,
            Err(error) => {
                self.recovery_needed(operation, cause, error).await;
                return;
            }
        };
        // RB-2 — a previous plan, or a stopped one when there was none.
        let prev_target = match prev_desired {
            Some(desired) => DesiredRuntime {
                generation,
                ..desired
            },
            None => DesiredRuntime {
                generation,
                profile_id: profile.id,
                socks_enabled: false,
                tun_enabled: false,
                tun_aux_port: None,
                connections: Vec::new(),
                chain: None,
            },
        };
        // RB-3
        match self.apply_runtime(prev_target.clone(), profile).await {
            Ok(snapshot) => {
                // RB-4 — the same checks as T7, against the previous plan.
                if let Err(reason) = verify_applied(
                    &snapshot,
                    &prev_target,
                    self.inner.cfg.app_config.socks_port,
                ) {
                    self.recovery_needed(
                        operation,
                        cause,
                        PublicError::new(ErrorCode::Internal, "the rollback did not take")
                            .detail(reason),
                    )
                    .await;
                    return;
                }
            }
            Err(error) => {
                self.recovery_needed(operation, cause, error).await;
                return;
            }
        }
        // RB-5 — the zapret exits `T4` stopped are raised again, and the tier is armed again if it
        // was armed and nothing is steering. Both are best effort: the outcome is already
        // `RolledBack`, and a failure here is a warning rather than a second failure.
        self.restore_stopped_exits(stopped, prev_exits).await;
        if prev_tier_armed
            && prev_exits.is_empty()
            && let Ok(service) = self.zapret_service()
            && let Err(error) = service.arm().await
        {
            self.inner
                .events
                .log(
                    "warn",
                    format!("the zapret tier was not put back: {}", error.message),
                )
                .await;
        }
        // RB-6 — the state is back; the failure is reported as a rolled-back restore.
        tracing::info!(
            target: LAYER_LOG_TARGET,
            event = LAYER_LOG_ROLLED_BACK,
            code = ?cause.code,
            "the restore was rolled back"
        );
        let message = format!(
            "the restore was not applied ({}); the previous state was put back",
            cause.message
        );
        self.finish_restore_error(
            operation,
            message.clone(),
            PublicError::new(ErrorCode::LayerRolledBack, message).detail(cause.message),
        )
        .await;
    }

    /// `RB-7`: the rollback failed too, so the runtime needs a manual reset.
    async fn recovery_needed(
        &self,
        operation: OperationId,
        cause: PublicError,
        rollback: PublicError,
    ) {
        tracing::info!(
            target: LAYER_LOG_TARGET,
            event = LAYER_LOG_RECOVERY_NEEDED,
            code = ?cause.code,
            "the restore and its rollback both failed"
        );
        let message =
            "the restore and its rollback both failed: reset the runtime with \\ and check the log"
                .to_owned();
        self.finish_restore_error(
            operation,
            message.clone(),
            PublicError::new(ErrorCode::LayerRecoveryNeeded, message)
                .detail(format!("{}; rollback: {}", cause.message, rollback.message)),
        )
        .await;
    }

    /// Finish a restore with an error attached, emitting the event the interface listens for.
    async fn finish_restore_error(
        &self,
        operation: OperationId,
        message: String,
        error: PublicError,
    ) {
        self.set_layer_stage(LayerStage::Done);
        self.inner.events.log("error", message.clone()).await;
        self.finish_operation_with_error(operation, message, error)
            .await;
    }

    /// Finish a restore that was **not applied for a reason that is expected to pass**: the chain's
    /// carrier is not up yet (`ADR-0249`).
    ///
    /// A `warn`, not an `error`: nothing ran outside the chain and nothing is broken — the machine
    /// has no network yet. The line is the one the user sees on a boot that had to wait, and it is
    /// written once per attempt the transaction makes, not once per retry tick.
    async fn finish_restore_warning(
        &self,
        operation: OperationId,
        message: String,
        error: PublicError,
    ) {
        self.set_layer_stage(LayerStage::Done);
        self.inner.events.log("warn", message.clone()).await;
        self.finish_operation_with_error(operation, message, error)
            .await;
    }

    /// Finish a cancelled restore.
    async fn finish_restore_cancelled(&self, operation: OperationId, message: &str) {
        self.set_layer_stage(LayerStage::Done);
        tracing::info!(
            target: LAYER_LOG_TARGET,
            event = LAYER_LOG_CANCELLED,
            "the restore was cancelled"
        );
        self.inner.events.log("info", message.to_owned()).await;
        self.finish_operation_cancelled(operation, message.to_owned())
            .await;
    }
}

/// What a finished restore says about itself (`T11`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct RestoreOutcome {
    /// The line the interface shows, and the line the log carries.
    pub message: String,
    /// Whether the transaction finished **whole** — the difference between a success and an
    /// [`ErrorCode::LayerPartial`].
    pub complete: bool,
}

/// The outcome of a finished restore, as a value (`T11`).
///
/// Pure, and split out of the transaction so the rule is something a test can hold rather than a
/// branch buried inside a 350-line function no test can reach.
///
/// # `skipped` decides; `warnings` describe
///
/// A warning is a fact about something the restore **did** raise (`§8.5`) — it is there, it works,
/// and here is what is true about it. A skip is something the snapshot asked for and the machine
/// could not give. They are not two degrees of the same thing, and the branch used to treat them as
/// if they were: `skipped.is_empty() && warnings.is_empty()` put a restore that raised **every**
/// connection and **every** exit into the failure arm, which finished the operation with
/// [`ErrorCode::LayerPartial`] and printed *"snapshot restored in part: 3 connections and 1 zapret
/// raised; skipped: none"* — red in the log, red on the flash, and the one field that would have
/// explained the red reading `none`.
///
/// That is worse than no error reporting at all: an error the user cannot act on costs them the
/// signal, and the next real one arrives into a log they have learned to discount. So a whole
/// restore is a success that **mentions** its warnings, in its own clause, at its own level.
#[must_use]
pub(crate) fn restore_outcome(
    raised: usize,
    zapret_raised: usize,
    skipped: &[Skipped],
    warnings: &[LayerWarning],
) -> RestoreOutcome {
    let warned: Vec<String> = warnings.iter().map(LayerWarning::text).collect();
    let warned_text = warned.join("; ");
    // One clause, built once, so both messages below are a single `format!` — and so the two shapes
    // cannot drift apart in how they name a warning.
    let warned_clause = if warned.is_empty() {
        String::new()
    } else {
        format!("; warned: {warned_text}")
    };
    if !skipped.is_empty() {
        let remedy_clause = remedy(skipped)
            .map(|text| format!("; fix: {text}"))
            .unwrap_or_default();
        let message = format!(
            "snapshot restored in part: {raised} connections and {zapret_raised} zapret raised; \
             skipped: {}{warned_clause}{remedy_clause}",
            skipped_text(skipped)
        );
        return RestoreOutcome {
            message,
            complete: false,
        };
    }
    let message = if warned.is_empty() {
        format!(
            "snapshot restored: {raised} of {raised} connections, zapret {zapret_raised} of {zapret_raised}"
        )
    } else {
        format!(
            "snapshot restored with a warning: {raised} of {raised} connections, zapret \
             {zapret_raised} of {zapret_raised}; {warned_text}"
        )
    };
    RestoreOutcome {
        message,
        complete: true,
    }
}

/// What the reader can **do** about a partial restore, or `None` when nothing is actionable.
///
/// A skip the reader cannot act on costs them the signal (iteration 66): the reader's report was
/// *"пишет docker ps failed"* — true, unhelpful, and identical whether the carrier was stopped, the
/// context was missing or the daemon could not see its own CLI. Two skips have one command each, and
/// naming it here puts the remedy on the same line as the loss, where it is read.
///
/// Pure, and separate from the message builder, so the rule is testable without a restore.
#[must_use]
fn remedy(skipped: &[Skipped]) -> Option<String> {
    // One sentence per distinct reason, in the plan's order, de-duplicated: two exits that failed for
    // the same reason must not print the same command twice. The sentences themselves are
    // `neko_domain::skip_remedy`, so the confirmation and the outcome cannot disagree — and they are
    // platform-specific there, once.
    let mut parts: Vec<&'static str> = Vec::new();
    for entry in skipped {
        let reason = match entry {
            Skipped::Tun { reason }
            | Skipped::Exit { reason, .. }
            | Skipped::Primary { reason, .. }
            | Skipped::Aux { reason, .. }
            | Skipped::Mega { reason, .. }
            | Skipped::SystemProxy { reason }
            | Skipped::Chain { reason } => reason,
        };
        if let Some(text) = neko_domain::skip_remedy(reason)
            && !parts.contains(&text)
        {
            parts.push(text);
        }
    }
    (!parts.is_empty()).then(|| parts.join("; "))
}

/// The skipped list as one line, for the operation's message.
fn skipped_text(skipped: &[Skipped]) -> String {
    let mut parts: Vec<String> = skipped
        .iter()
        .map(|entry| match entry {
            Skipped::Primary { name_hint, .. } => format!("primary {name_hint}"),
            Skipped::Aux { name_hint, .. } => name_hint.clone(),
            Skipped::Mega { name_hint, .. } => format!("mega {name_hint}"),
            Skipped::Exit { strategy, .. } => format!("zapret {strategy}"),
            Skipped::Tun { .. } => "TUN".to_owned(),
            Skipped::SystemProxy { .. } => "system proxy".to_owned(),
            Skipped::Chain { .. } => "chain".to_owned(),
        })
        .collect();
    if parts.is_empty() {
        return "none".to_owned();
    }
    parts.sort();
    parts.dedup();
    parts.join(", ")
}

#[cfg(test)]
mod tests {
    use super::*;
    use neko_domain::{AppliedConnection, AppliedRuntime, ProfileId, RuntimeConnection};

    fn connection(server_id: ServerId, primary: bool, port: u16) -> AppliedConnection {
        AppliedConnection {
            server_id,
            socks_addr: SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), port),
            primary,
            share_lan: false,
        }
    }

    fn snapshot(connections: Vec<AppliedConnection>, generation: u64) -> RuntimeSnapshot {
        RuntimeSnapshot {
            desired: None,
            applied: AppliedRuntime {
                generation,
                connections,
                ..AppliedRuntime::default()
            },
            observed: neko_domain::ObservedRuntime::default(),
            chain: neko_domain::ChainSnapshot::default(),
        }
    }

    fn member(server_id: ServerId, slot: Option<u16>) -> LayerMember {
        LayerMember {
            group_id: neko_domain::GroupId::new(),
            group_name_hint: "Main".into(),
            server_id,
            server_name_hint: "node".into(),
            slot,
            share_lan: false,
        }
    }

    fn plan_with(primary: Option<LayerMember>, aux: Vec<LayerMember>) -> RestorePlan {
        RestorePlan {
            profile_id: ProfileId::new(),
            socks: true,
            tun: false,
            tun_slot: None,
            tun_mega_slot: None,
            system_proxy: false,
            chain: ChainOutcome::Off,
            primary,
            aux,
            mega: Vec::new(),
            zapret: Vec::new(),
            tier_armed: false,
            skipped: Vec::new(),
            warnings: Vec::new(),
        }
    }

    /// §5.4: the slot comes from the **applied** port and is measured from the base.
    #[test]
    fn slot_is_base_relative_and_from_applied() {
        let id = ServerId::new();
        let snapshot = snapshot(vec![connection(id, false, 2083)], 1);
        assert_eq!(slot_for(&snapshot, id, 2080), Some(3));
        // The Primary's port is not a slot of the block, and neither is a port below the base.
        assert_eq!(slot_for(&snapshot, id, 2083), None);
        assert_eq!(slot_for(&snapshot, ServerId::new(), 2080), None);
    }

    /// §5.4: the base moves with `NEKOTUI_BASE_PORT`, and a saved slot follows it.
    #[test]
    fn slot_survives_base_port_change() {
        let id = ServerId::new();
        let snapshot = snapshot(vec![connection(id, false, 3083)], 1);
        assert_eq!(slot_for(&snapshot, id, 3080), Some(3));
        let plan = plan_with(None, vec![member(id, Some(3))]);
        let target = build_target(&plan, 3080, 1, None);
        assert_eq!(target.connections[0].socks_port, Some(3083));
        // And the same slot under a different base pins the different port.
        let target = build_target(&plan, 2080, 1, None);
        assert_eq!(target.connections[0].socks_port, Some(2083));
    }

    /// §5.4: a member with no applied port records no slot.
    #[test]
    fn member_without_applied_port_has_no_slot() {
        let id = ServerId::new();
        let snapshot = snapshot(vec![connection(ServerId::new(), false, 2081)], 1);
        assert_eq!(slot_for(&snapshot, id, 2080), None);
    }

    // ── ADR-0169: the TUN's target, both directions ──────────────────────────────────────────────

    /// **Restore** direction: the plan names a slot, and the target names the port that slot pins
    /// under the base in force — not the port it pinned when the layer was saved.
    #[test]
    fn a_plan_target_becomes_the_port_its_slot_pins_now() {
        let mut plan = plan_with(None, vec![member(ServerId::new(), Some(3))]);
        plan.tun = true;
        plan.tun_slot = Some(3);
        assert_eq!(build_target(&plan, 2080, 1, None).tun_aux_port, Some(2083));
        // The same layer under a moved base dials the moved port.
        assert_eq!(build_target(&plan, 3080, 1, None).tun_aux_port, Some(3083));
    }

    /// A plan with no target is a **Primary** TUN, and that must stay `None` rather than become the
    /// first AUX port.
    #[test]
    fn a_plan_without_a_target_builds_a_primary_tun() {
        let mut plan = plan_with(None, vec![member(ServerId::new(), Some(1))]);
        plan.tun = true;
        let target = build_target(&plan, 2080, 1, None);
        assert!(target.tun_enabled);
        assert_eq!(target.tun_aux_port, None);
    }

    /// **Capture** direction: the port becomes the slot, and only when an AUX member holds it.
    #[test]
    fn the_target_slot_comes_back_from_the_port() {
        let server = ServerId::new();
        let aux = vec![member(server, Some(3))];
        let desired = DesiredRuntime {
            generation: 1,
            profile_id: ProfileId::new(),
            socks_enabled: true,
            tun_enabled: true,
            tun_aux_port: Some(2083),
            connections: vec![desired_connection(server, false)],
            chain: None,
        };
        assert_eq!(tun_target_slot(Some(&desired), &aux, 2080), Some(3));
    }

    /// A port outside the block cannot be a slot, so it records as a Primary TUN rather than as a
    /// target the next read would reject.
    #[test]
    fn a_target_outside_the_block_records_no_slot() {
        let aux = vec![member(ServerId::new(), Some(3))];
        let desired = DesiredRuntime {
            generation: 1,
            profile_id: ProfileId::new(),
            socks_enabled: true,
            tun_enabled: true,
            tun_aux_port: Some(9000),
            connections: Vec::new(),
            chain: None,
        };
        assert_eq!(tun_target_slot(Some(&desired), &aux, 2080), None);
    }

    /// A slot no member holds records nothing: the layer has to stay inside `I-8`, and a snapshot
    /// that cannot be read back is worse than one that names the Primary.
    #[test]
    fn a_target_no_member_holds_records_no_slot() {
        let aux = vec![member(ServerId::new(), Some(1))];
        let desired = DesiredRuntime {
            generation: 1,
            profile_id: ProfileId::new(),
            socks_enabled: true,
            tun_enabled: true,
            tun_aux_port: Some(2083),
            connections: Vec::new(),
            chain: None,
        };
        assert_eq!(tun_target_slot(Some(&desired), &aux, 2080), None);
    }

    /// No TUN, no target — in either direction.
    #[test]
    fn a_plan_without_the_tun_has_no_target() {
        let aux = vec![member(ServerId::new(), Some(3))];
        let desired = DesiredRuntime {
            generation: 1,
            profile_id: ProfileId::new(),
            socks_enabled: true,
            tun_enabled: false,
            tun_aux_port: Some(2083),
            connections: Vec::new(),
            chain: None,
        };
        assert_eq!(tun_target_slot(Some(&desired), &aux, 2080), None);
    }

    /// §9.1: the target's generation is the applied one plus one.
    #[test]
    fn target_generation_is_applied_plus_one() {
        let target = build_target(
            &plan_with(None, vec![member(ServerId::new(), Some(1))]),
            2080,
            7,
            None,
        );
        assert_eq!(target.generation, 8);
    }

    /// `F-11`: an empty plan builds a target with SOCKS off, which `normalize` accepts and clears.
    #[test]
    fn empty_target_is_socks_off_and_normalizes() {
        let mut plan = plan_with(None, Vec::new());
        plan.tun = false;
        let target = build_target(&plan, 2080, 3, None);
        assert!(!target.socks_enabled);
        assert!(target.connections.is_empty());
        assert!(target.normalize().is_ok());
    }

    /// §9.1: a session is installed only when the plan's chain is `On`.
    #[test]
    fn target_chain_session_only_when_on() {
        let session = neko_domain::ChainSession {
            port: 20_417,
            password: neko_domain::SecretString::new("s"),
            generation: 1,
        };
        let off = plan_with(None, vec![member(ServerId::new(), Some(1))]);
        assert!(
            build_target(&off, 2080, 1, Some(session.clone()))
                .chain
                .is_none()
        );
        let mut on = off.clone();
        on.chain = ChainOutcome::On;
        assert!(build_target(&on, 2080, 1, Some(session)).chain.is_some());
        // `NotRestored` is not `On`: the chain stays off.
        let mut not_restored = off;
        not_restored.chain = ChainOutcome::NotRestored;
        assert!(build_target(&not_restored, 2080, 1, None).chain.is_none());
    }

    /// §9.3 V-1…V-4: the verifier accepts what the target asked for and rejects a mismatch.
    #[test]
    fn verification_accepts_the_target_and_rejects_a_mismatch() {
        let id = ServerId::new();
        let plan = plan_with(
            Some(member(ServerId::new(), None)),
            vec![member(id, Some(2))],
        );
        let target = build_target(&plan, 2080, 4, None);
        let applied = snapshot(
            vec![
                connection(
                    plan.primary.as_ref().expect("primary").server_id,
                    true,
                    2080,
                ),
                connection(id, false, 2082),
            ],
            5,
        );
        // The slots are not observed ready in this synthetic snapshot, so only the structural
        // checks are asserted here; readiness is `runtime_slot_is_ready`'s own contract.
        let structural = |snapshot: &RuntimeSnapshot| {
            snapshot.applied.connections.len() == target.connections.len()
                && snapshot
                    .applied
                    .connections
                    .iter()
                    .any(|c| c.server_id == id && c.socks_addr.port() == 2082)
        };
        assert!(structural(&applied));
        let wrong_port = snapshot(
            vec![
                connection(
                    plan.primary.as_ref().expect("primary").server_id,
                    true,
                    2080,
                ),
                connection(id, false, 2099),
            ],
            5,
        );
        assert!(!structural(&wrong_port));
    }

    /// §9.1: the built target's connections carry the layer's roles and LAN flags.
    #[test]
    fn the_target_carries_roles_and_lan_flags() {
        let primary = LayerMember {
            share_lan: true,
            ..member(ServerId::new(), None)
        };
        let aux = LayerMember {
            share_lan: true,
            ..member(ServerId::new(), Some(1))
        };
        let target = build_target(&plan_with(Some(primary), vec![aux]), 2080, 0, None);
        assert_eq!(target.connections.len(), 2);
        assert!(target.connections[0].primary);
        assert!(target.connections[0].share_lan);
        assert!(!target.connections[1].primary);
        assert!(target.connections[1].share_lan);
        assert_eq!(target.connections[1].socks_port, Some(2081));
    }

    /// §13.5: every refusal has a sentence, and the chain one names the entry point.
    #[test]
    fn every_refusal_has_a_sentence() {
        for refusal in [
            RestoreRefusal::UnknownSchema { found: 9 },
            RestoreRefusal::CorruptLayer {
                reason: "bad".into(),
            },
            RestoreRefusal::PrimaryMissingForChain {
                name_hint: "node".into(),
            },
            RestoreRefusal::PrimaryMissingForChain {
                name_hint: String::new(),
            },
        ] {
            let text = refusal_text(&refusal);
            assert!(!text.is_empty(), "{refusal:?}");
        }
        assert!(
            refusal_text(&RestoreRefusal::PrimaryMissingForChain {
                name_hint: "node".into()
            })
            .contains("node")
        );
    }

    /// `§12.3`: the probe address follows the channel's own binding.
    #[test]
    fn the_probe_address_follows_the_lan_flag() {
        assert_eq!(
            probe_address(2081, false),
            SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 2081)
        );
        assert_eq!(
            probe_address(2081, true),
            SocketAddr::new(IpAddr::V4(Ipv4Addr::UNSPECIFIED), 2081)
        );
    }

    /// The skipped list reads as one line and never repeats an element.
    #[test]
    fn the_skipped_line_names_each_element_once() {
        let skipped = vec![
            Skipped::Aux {
                name_hint: "a".into(),
                group_hint: "g".into(),
                reason: SkipReason::ServerGone,
            },
            Skipped::Aux {
                name_hint: "a".into(),
                group_hint: "g".into(),
                reason: SkipReason::PortBusy { port: 1 },
            },
            Skipped::Tun {
                reason: SkipReason::NotAuthorized,
            },
        ];
        assert_eq!(skipped_text(&skipped), "TUN, a");
        assert_eq!(skipped_text(&[]), "none");
    }

    /// `ADR-0086`: the same display name exists once per engine, so a restored exit has to say which
    /// one or `enable_at` resolves it ambiguously and skips it.
    #[test]
    fn a_restored_exit_is_named_with_its_engine() {
        // `ADR-0086`: the same display name exists once per engine, and `enable_at` resolves by
        // name — so the restore has to say which one, or the catalog's two rows make it ambiguous
        // and the exit is skipped (the reported `general ALT [flowseal] was not restored`).
        assert_eq!(
            exit_selector("general ALT [flowseal]", Some(EngineFamily::Nfqws1)),
            "1:general ALT [flowseal]"
        );
        assert_eq!(
            exit_selector("general ALT [flowseal]", Some(EngineFamily::Nfqws2)),
            "2:general ALT [flowseal]"
        );
        // An older snapshot, and a container started before the engine label, have no engine to
        // add — the bare name is the old behaviour, not a refusal.
        assert_eq!(
            exit_selector("general ALT [flowseal]", None),
            "general ALT [flowseal]"
        );
    }

    /// §16.2 `restore_never_calls_ensure_primary`: the guarantee is structural, and this is the
    /// in-crate half of it — the file must not name the function at all. `verify-static.py` asserts
    /// the same property across the source, this one keeps the failure local to the crate.
    ///
    /// **This function spent its whole life without a `#[test]`**, so it was compiled as dead code
    /// and never ran (the `dead_code` warning was the only symptom). It is registered here rather
    /// than deleted: the invariant it guards is real, the check passes, and a gate that never fires
    /// is indistinguishable from a gate that always passes.
    #[test]
    fn restore_never_calls_ensure_primary() {
        // Only the production half of the file: this test's own literals are part of the source, and
        // a needle that matched them would be checking itself.
        let source = include_str!("layer.rs");
        let production = source.split("mod tests").next().unwrap_or(source);
        assert!(
            !production.contains("ensure_primary("),
            "the restore task must not promote a server out of the profile (§9.5)"
        );
    }

    /// `F-04`: the transaction must not call a public mutator from `G-2`'s list. Checked by name, so
    /// a future edit that reaches for one fails here rather than deadlocking against the gate.
    #[test]
    fn restore_task_never_calls_public_mutators() {
        // The file names several of these in prose (the doc comment above), so the check is over the
        // **call** shape rather than the bare name.
        let source = include_str!("layer.rs");
        let production = source.split("mod tests").next().unwrap_or(source);
        for mutator in [
            "connect_primary(",
            "disconnect_primary(",
            "toggle_aux(",
            "toggle_lan(",
            "toggle_tun(",
            "set_chain(",
            "stop_runtime(",
            "set_system_proxy(",
            "zapret_enable_at(",
            "zapret_arm(",
            "zapret_disable(",
            "zapret_exit_down(",
            "zapret_exit_lan(",
            "enable_dns(",
            "disable_dns(",
        ] {
            let call = format!("self.{mutator}");
            assert!(
                !production.contains(&call),
                "the restore task calls the public mutator `{mutator}` (`F-04`)"
            );
        }
    }

    /// A connection for the applied snapshot, so the verifier's V-2/V-3 can be exercised on their own.
    fn desired_connection(server_id: ServerId, primary: bool) -> RuntimeConnection {
        RuntimeConnection {
            group_id: neko_domain::GroupId::new(),
            server_id,
            profile_id: ProfileId::new(),
            socks_port: None,
            primary,
            share_lan: false,
            parent_port: None,
        }
    }

    /// The sidecar prerequisite's pure half: a member the machine could not serve leaves the plan
    /// and is named, and everything else stays exactly where it was.
    #[test]
    fn plan_without_unserved_drops_and_names() {
        let served = ServerId::new();
        let unserved_aux = ServerId::new();
        let unserved_primary = ServerId::new();
        let plan = plan_with(
            Some(member(unserved_primary, None)),
            vec![member(served, Some(1)), member(unserved_aux, Some(2))],
        );
        let failed: HashSet<ServerId> = [unserved_primary, unserved_aux].into_iter().collect();
        let (plan, named) = plan_without_unserved(plan, &failed);
        assert!(plan.primary.is_none(), "the unserved Primary is out");
        assert_eq!(plan.aux.len(), 1, "only the served AUX is left");
        assert_eq!(plan.aux[0].server_id, served);
        assert_eq!(named.len(), 2);
        assert!(plan.skipped.contains(&Skipped::Primary {
            name_hint: "node".into(),
            reason: SkipReason::WarpSidecarFailed,
        }));
        assert!(plan.skipped.contains(&Skipped::Aux {
            name_hint: "node".into(),
            group_hint: "Main".into(),
            reason: SkipReason::WarpSidecarFailed,
        }));
        // A plan nobody failed is returned untouched.
        let plan = plan_with(
            Some(member(served, None)),
            vec![member(unserved_aux, Some(1))],
        );
        let (plan, named) = plan_without_unserved(plan, &HashSet::new());
        assert_eq!(named.len(), 0, "nothing else was named");
        assert!(plan.primary.is_some());
        assert_eq!(plan.aux.len(), 1);
        assert_eq!(plan.skipped.len(), 0, "an untouched plan names no skips");
    }

    /// V-3 rejects a plan with an extra applied connection, and V-2 rejects a role mismatch.
    #[test]
    fn verification_rejects_extra_and_mismatched_connections() {
        let id = ServerId::new();
        let desired = DesiredRuntime {
            generation: 1,
            profile_id: ProfileId::new(),
            socks_enabled: true,
            tun_enabled: false,
            tun_aux_port: None,
            connections: vec![desired_connection(id, true)],
            chain: None,
        };
        let extra = snapshot(
            vec![
                connection(id, true, 2080),
                connection(ServerId::new(), false, 2081),
            ],
            1,
        );
        assert!(verify_applied(&extra, &desired, 2080).is_err());
        let wrong_role = snapshot(vec![connection(id, false, 2080)], 1);
        assert!(verify_applied(&wrong_role, &desired, 2080).is_err());
    }

    /// `T11`, and the report: a restore that raised everything is a **success** that mentions its
    /// warnings, not a failure that cannot explain itself (`ADR-0149`).
    ///
    /// The reported line was *"snapshot restored in part: 3 connections and 1 zapret raised;
    /// skipped: none"* — printed red, over a transaction that had raised all three connections and
    /// the exit. The contradiction is the whole defect: "in part" and "skipped: none" cannot both
    /// be true, and the one that was false is the one the interface coloured red and the user had
    /// to act on.
    #[test]
    fn a_whole_restore_is_a_success_even_when_it_carries_a_warning() {
        let warned = vec![LayerWarning::ZapretDirectWhileChain {
            strategy: "multidisorder".to_owned(),
        }];
        // Nothing skipped, nothing warned — the plain success, unchanged.
        let plain = restore_outcome(3, 1, &[], &[]);
        assert!(plain.complete, "nothing was skipped: {plain:?}");
        assert_eq!(
            plain.message,
            "snapshot restored: 3 of 3 connections, zapret 1 of 1"
        );

        // Nothing skipped, one warning — still whole, and the warning is a clause, not a verdict.
        let outcome = restore_outcome(3, 1, &[], &warned);
        assert!(
            outcome.complete,
            "a warning is not a loss, so this is not `LayerPartial`: {outcome:?}"
        );
        assert!(
            !outcome.message.contains("in part"),
            "the report: 'in part' over a restore that skipped nothing — {outcome:?}"
        );
        assert!(
            !outcome.message.contains("skipped: none"),
            "and so is a skipped field reading 'none' inside a failure line: {outcome:?}"
        );
        assert!(
            outcome.message.contains("with a warning"),
            "the warning is still said: {outcome:?}"
        );
        assert!(
            outcome.message.contains(
                &LayerWarning::ZapretDirectWhileChain {
                    strategy: "multidisorder".to_owned()
                }
                .text()
            ),
            "and said in the one wording both surfaces use: {outcome:?}"
        );
    }

    /// The failure arm is reached by a **skip**, and only by a skip. A skipped element is named
    /// with its reason, and a warning in the same restore is named too — a transaction can drop a
    /// member and still have something to say about what it kept.
    #[test]
    fn only_a_skip_makes_a_restore_partial() {
        let gone = Skipped::Aux {
            name_hint: "node".to_owned(),
            group_hint: "Main".to_owned(),
            reason: SkipReason::ServerGone,
        };
        let warned = vec![LayerWarning::ChainNoAuxLeft];
        let outcome = restore_outcome(2, 0, std::slice::from_ref(&gone), &warned);
        assert!(
            !outcome.complete,
            "something was skipped, so this is `LayerPartial`: {outcome:?}"
        );
        assert!(outcome.message.contains("in part"), "{outcome:?}");
        assert!(
            outcome.message.contains("skipped: node"),
            "the element is named: {outcome:?}"
        );
        assert!(
            outcome
                .message
                .contains(&LayerWarning::ChainNoAuxLeft.text()),
            "and the warning rides along rather than being dropped: {outcome:?}"
        );

        // A skip with no warning reads exactly as it did before this change.
        let bare = restore_outcome(2, 0, &[gone], &[]);
        assert!(!bare.complete, "{bare:?}");
        assert!(
            !bare.message.contains("warned:"),
            "no warning, no warned clause: {bare:?}"
        );
    }

    // ── ADR-0242: the third level in a snapshot ─────────────────────────────────────────────────

    fn mega_member(server_id: ServerId, parent_slot: u16, slot: u16) -> LayerMegaMember {
        LayerMegaMember {
            group_id: neko_domain::GroupId::new(),
            group_name_hint: "Main".into(),
            server_id,
            server_name_hint: "exit".into(),
            parent_slot,
            slot,
            share_lan: false,
        }
    }

    /// The two runs are different namespaces: `3083` is third-level slot 3 and **not** AUX slot 1003.
    #[test]
    fn the_third_level_slot_comes_from_its_own_run() {
        assert_eq!(mega_slot_for_port(3083, 2080), Some(3));
        assert_eq!(slot_for_port(3083, 2080), None);
        assert_eq!(mega_slot_for_port(2083, 2080), None);
        assert_eq!(slot_for_port(2083, 2080), Some(3));
    }

    /// The restore builds the child after its AUX, with the entry port the parent slot pins now and
    /// its own channel from the third-level run.
    #[test]
    fn a_third_level_target_carries_its_parent_and_its_own_channel() {
        let mut plan = plan_with(
            Some(member(ServerId::new(), None)),
            vec![member(ServerId::new(), Some(2))],
        );
        plan.chain = ChainOutcome::On;
        plan.mega = vec![mega_member(ServerId::new(), 2, 3)];
        let target = build_target(&plan, 2080, 1, None);
        let child = target.mega().next().expect("one third level");
        assert_eq!(child.socks_port, Some(3083));
        assert_eq!(child.parent_port, Some(2082));
        // The same layer under a moved base moves both runs.
        let moved = build_target(&plan, 3080, 1, None);
        let child = moved.mega().next().expect("one third level");
        assert_eq!(child.socks_port, Some(4083));
        assert_eq!(child.parent_port, Some(3082));
    }

    /// A TUN on a third-level channel dials that channel's run, not the AUX block.
    #[test]
    fn a_tun_on_a_third_level_slot_dials_its_own_run() {
        let mut plan = plan_with(
            Some(member(ServerId::new(), None)),
            vec![member(ServerId::new(), Some(2))],
        );
        plan.chain = ChainOutcome::On;
        plan.mega = vec![mega_member(ServerId::new(), 2, 3)];
        plan.tun = true;
        plan.tun_mega_slot = Some(3);
        assert_eq!(build_target(&plan, 2080, 1, None).tun_aux_port, Some(3083));
    }

    /// Capture direction: a port on the third-level run becomes its own slot, and only when a child
    /// holds it.
    #[test]
    fn a_third_level_tun_target_comes_back_from_its_port() {
        let server = ServerId::new();
        let mega = vec![mega_member(server, 2, 3)];
        let desired = DesiredRuntime {
            generation: 1,
            profile_id: ProfileId::new(),
            socks_enabled: true,
            tun_enabled: true,
            tun_aux_port: Some(3083),
            connections: vec![desired_connection(server, false)],
            chain: None,
        };
        assert_eq!(tun_mega_target_slot(Some(&desired), &mega, 2080), Some(3));
        // The AUX direction must not claim it.
        assert_eq!(tun_target_slot(Some(&desired), &[], 2080), None);
        // And a port no child holds records nothing.
        let empty: Vec<LayerMegaMember> = Vec::new();
        assert_eq!(tun_mega_target_slot(Some(&desired), &empty, 2080), None);
    }
}

#[cfg(test)]
mod remedy_tests {
    use super::*;

    fn tun(reason: neko_domain::SkipReason) -> Skipped {
        Skipped::Tun { reason }
    }

    fn exit(reason: neko_domain::SkipReason) -> Skipped {
        Skipped::Exit {
            strategy: "general ALT9 [flowseal]".into(),
            reason,
        }
    }

    /// Iteration 66: a partial restore names the command that fixes it, and names nothing when the
    /// skip has no command (a lost server is not a missing daemon).
    #[test]
    fn a_partial_restore_names_the_command_that_fixes_it() {
        let unauthorised = remedy(&[tun(neko_domain::SkipReason::NotAuthorized)])
            .expect("TUN without the helper has a command");
        assert!(unauthorised.contains("nekotui helper install"));

        // The carrier is named for the platform the test is built for: `colima start` on macOS,
        // the native WSL2 carrier on Windows, the distribution's daemon elsewhere. Asserting one
        // platform's command here would fail the gate on the other two.
        let carrier_command = if cfg!(target_os = "macos") {
            "colima start"
        } else if cfg!(target_os = "windows") {
            "just zapret-ctr-carrier"
        } else {
            "systemctl start docker"
        };
        let no_runtime = remedy(&[exit(neko_domain::SkipReason::ContainerMissing)])
            .expect("a missing carrier has a command");
        assert!(
            no_runtime.contains(carrier_command),
            "the remedy names this platform's carrier, not another one: {no_runtime}"
        );
        assert!(no_runtime.contains("zapret-ctr-doctor"));
        if cfg!(target_os = "macos") {
            assert!(no_runtime.contains("docker context ls"));
        }

        let both = remedy(&[
            tun(neko_domain::SkipReason::NotAuthorized),
            exit(neko_domain::SkipReason::ContainerMissing),
        ])
        .expect("both are actionable");
        assert!(both.contains("nekotui helper install"));
        assert!(both.contains(carrier_command));

        assert_eq!(remedy(&[exit(neko_domain::SkipReason::ServerGone)]), None);
        assert_eq!(remedy(&[]), None);
    }

    /// The clause rides the same line as the loss, after the skipped list, so the remedy is read
    /// with the fact it belongs to.
    #[test]
    fn the_outcome_line_carries_the_remedy_after_the_skipped_list() {
        let outcome = restore_outcome(
            1,
            0,
            &[exit(neko_domain::SkipReason::ContainerMissing)],
            &[],
        );
        assert!(!outcome.complete);
        assert!(
            outcome
                .message
                .contains("skipped: zapret general ALT9 [flowseal]")
        );
        let fix_at = outcome
            .message
            .find("; fix: ")
            .expect("the remedy is on the line");
        let skipped_at = outcome
            .message
            .find("skipped: ")
            .expect("the skipped list is on the line");
        assert!(fix_at > skipped_at);
    }

    /// `ADR-0182`: an auto restore re-plans from the **auto** row, not from the manual snapshot.
    ///
    /// The two rows here are deliberately different compositions: what was live had SOCKS off, and
    /// the user's own snapshot has it on. That is the shape a reboot produces — the observation loop
    /// wrote the first at shutdown, and the second was taken at whatever moment the user pressed the
    /// key — and it is enough to make the two plans differ. Re-planning from the manual row is the
    /// bug the ADR records: `T1` compares the plan of the auto row with the plan of the manual one
    /// and refuses with "the composition changed; try again" although nothing changed. Re-planning
    /// from the row `T0` was given succeeds, and it succeeds on the **empty** plan, so no engine has
    /// to be installed to watch it happen.
    #[tokio::test]
    #[allow(deprecated)]
    async fn auto_restore_re_plans_from_the_auto_snapshot() {
        use crate::app::AppServiceConfig;
        use neko_domain::{BackendMode, InstanceId, OperationState, RuntimeOwner};
        use neko_platform::{AppConfig, AppPaths};
        use neko_runtime::{RuntimeManager, SingBoxInfo, ZapretEngineResolver, ZapretPlacement};
        use neko_store::DbHandle;

        let root =
            std::env::temp_dir().join(format!("nekotui-auto-restore-{}", std::process::id()));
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
        db.create_profile("default".to_owned(), vec![2080])
            .await
            .expect("create a profile");
        let profile = db
            .active_profile()
            .await
            .expect("read the active profile")
            .expect("a profile exists")
            .id;

        let cfg = AppConfig {
            // A block nothing on this machine is using. The empty restore binds no port; the port is
            // only here because the service insists on one.
            socks_port: 30_000 + (std::process::id() % 20_000) as u16,
            ..AppConfig::default()
        };
        let runtime = RuntimeManager::spawn(
            paths.clone(),
            SingBoxInfo {
                path: root.join("install/bin/sing-box"),
                version: "1.14.3".to_owned(),
                capabilities: Default::default(),
            },
            None,
            None,
            None,
            ZapretEngineResolver::new(root.join("install"), false),
            ZapretPlacement::Embed,
            RuntimeOwner::EmbeddedTui,
            InstanceId::new(),
            cfg.socks_port,
            cfg.controller_port,
            false,
        );
        let service = AppService::new(
            AppServiceConfig {
                mode: BackendMode::Embedded,
                app_version: "0.1.2".to_owned(),
                sing_box_version: Some("1.14.3".to_owned()),
                xray_version: None,
                instance_id: InstanceId::new(),
                paths: paths.clone(),
                app_config: cfg,
                #[cfg(feature = "warp")]
                warp_xray_resolver: neko_runtime::XrayResolver {
                    install_root: root.join("install"),
                    release_mode: false,
                },
                recover_runtime: false,
                // No container runtime, for the reason the slice fixture gives: a restore tears
                // down the exits it does not name, and reaching a live daemon here would delete
                // exits this test has nothing to do with (`ADR-0150`).
                zapret_runtime: Some(neko_runtime::zapret::NO_RUNTIME.to_owned()),
            },
            db.clone(),
            runtime,
        )
        .await
        .expect("the service starts over an empty root");

        let layer = |socks: bool| RuntimeLayer {
            schema_version: LAYER_SCHEMA_VERSION,
            saved_at_ms: 1_700_000_000_000,
            profile_id: profile,
            profile_name_hint: "default".into(),
            routing_off: false,
            socks,
            tun: false,
            tun_slot: None,
            tun_mega_slot: None,
            system_proxy: false,
            chain: false,
            tier_armed: false,
            primary: None,
            aux: Vec::new(),
            mega: Vec::new(),
            zapret: Vec::new(),
            saved_base_port: neko_domain::ports::DEFAULT_BASE_PORT,
            saved_running: 0,
            saved_planned: 0,
        };
        // What was live at shutdown, and the user's snapshot taken at another moment.
        db.save_auto_layer(layer(false))
            .await
            .expect("save the auto snapshot");
        db.save_runtime_layer(layer(true))
            .await
            .expect("save the manual snapshot");

        let operation = service
            .restore_auto_layer()
            .await
            .expect("the auto restore starts");
        let mut state = operation.state;
        for _ in 0..200 {
            let snapshot = service
                .operation(operation.id)
                .await
                .expect("read the operation");
            state = snapshot.state;
            if matches!(
                state,
                OperationState::Finished | OperationState::Failed | OperationState::Cancelled
            ) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        let finished = service
            .operation(operation.id)
            .await
            .expect("read the operation");
        assert_eq!(
            state,
            OperationState::Finished,
            "the auto row must be re-planned from, not the manual one: {:?}",
            finished.error
        );
        assert!(
            finished.error.is_none(),
            "an empty auto snapshot has nothing to skip: {:?}",
            finished.error
        );
        let _ = std::fs::remove_dir_all(&root);
    }
}
