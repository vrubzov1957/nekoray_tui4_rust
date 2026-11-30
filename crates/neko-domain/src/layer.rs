//! The snapshot layer — one saved runtime state, and the pure policy that decides whether it can be
//! restored (`nekotui-snapshot-handbook-v1.md` §5, §8).
//!
//! # What this module is
//!
//! A **layer** is one row: the profile, the SOCKS/TUN switches, the system-proxy flag, the Primary
//! and its AUX channels with their ports and LAN flags, the zapret exits, and the chain flag. It is
//! captured by `neko-control` (§7) and restored by a transaction there (§9); this module owns the
//! **shape** and the **decision**, and nothing else.
//!
//! # Why it is pure
//!
//! Rule `B-1` of the handbook: no I/O, no `tokio`, no `cfg(target_os)`, no dependency on
//! `neko-platform`. The facts a decision needs — is the profile still there, does the node still
//! exist, can it go through a chain, is the port free, is TUN authorized — arrive as
//! [`RestoreFacts`], and [`plan_restore`] is a pure function of a layer, those facts and two
//! capability flags. That is what makes the whole of §8's policy testable without a runtime, a
//! database, a container engine or a machine: every row of the check table is an assertion over
//! values.
//!
//! # What is deliberately absent
//!
//! No field can hold a secret. There is no chain port, no chain password, no WARP key, no sidecar
//! port — the snapshot is a description of *what was connected*, not of *how to authenticate to it*
//! (`ADR-0124`, `R11`). `a_secret_never_serialises` is the guard, and it is a guard over the
//! serialised form rather than over the fields, because the fields are the thing that would grow.
//!
//! # The one place a slot lives
//!
//! A slot is an AUX number 1…[`AUX_SLOTS`], and a pinned port is `base + slot` (§5.4). The offset is
//! taken from the **base**, never from the Primary's port: the pinned keys `shift+<n>` set
//! `base + n`, so an offset from the Primary would break them the day the base moves — and the base
//! *does* move (`NEKOTUI_BASE_PORT`). The saved base travels with the layer so a slot can be turned
//! back into a port against whatever base is in force at restore time.

use crate::chain::{ChainBlock, ChainSupport, mega_support_for};
use crate::ids::{GroupId, ProfileId, ServerId};
use crate::ports::{self, AUX_SLOTS};
use crate::server::ProtocolKind;
use crate::zapret::EngineFamily;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};

/// The layer's own schema version. A layer written by a newer build is refused, not guessed at.
///
/// # Version 2 — the TUN's target (`ADR-0169`)
///
/// Version 1 could only describe one TUN: the one on the Primary. Version 2 adds
/// [`RuntimeLayer::tun_slot`], which says *which* AUX channel the TUN was riding, and `None` keeps
/// its old meaning — a Primary TUN. That is deliberate: the old meaning is still a meaning, so a
/// version 1 row deserialises into a valid version 2 layer with no migration step, no data loss and
/// no guessing. [`RuntimeLayer::integrity`] accepts a 1 and [`plan_restore`] reports it as
/// [`LayerWarning::LegacyPrimaryTun`], so the fallback is visible rather than silent.
///
/// # Version 3 — the third chain level (`ADR-0242`)
///
/// Version 2 could describe one chain level: a Primary and its AUX channels. Version 3 adds
/// [`RuntimeLayer::mega`] — the third-level members, each naming the AUX **slot** it enters through
/// and its own third-level slot — and [`RuntimeLayer::tun_mega_slot`], so a TUN riding a third-level
/// channel is recorded as that and not as a Primary TUN. Both fields carry `#[serde(default)]`, so a
/// version 2 row still reads: it has no third level, which is the only thing it could have meant.
///
/// The version is *not* rewritten on read: a layer keeps the version it was written with until it
/// is captured again, because "this row is old" is a fact the next reader may want too.
pub const LAYER_SCHEMA_VERSION: u32 = 3;

/// The oldest schema this build still understands. A row between the two is read as-is.
pub const LAYER_SCHEMA_MIN: u32 = 1;

// ── Diagnostics (handbook §15) ───────────────────────────────────────────────────────────────────
//
// The names live here for the reason chain's do (`crate::chain`): `neko-domain` is the pure crate
// and has no `tracing` — it must not gain one, because logging is I/O and this crate is the one
// thing in the workspace that does none. The two crates that emit (`neko-control` and `neko-tui`)
// do not depend on each other, so neither can own a list the other reads; string constants are the
// one thing all three can share. Each name is emitted with `target: LAYER_LOG_TARGET`, and
// `scripts/verify-static.py` asserts every one of them is used outside this module.

/// The `tracing` target every layer diagnostic uses.
pub const LAYER_LOG_TARGET: &str = "nekotui_layer";

/// A layer was captured. Fields: `primary`, `aux`, `zapret`, `chain`.
pub const LAYER_LOG_CAPTURED: &str = "layer.captured";
/// A capture was refused. Fields: `code`.
pub const LAYER_LOG_CAPTURE_REFUSED: &str = "layer.capture_refused";
/// A restore was planned. Fields: `verdict`, `skipped`.
pub const LAYER_LOG_PREVIEWED: &str = "layer.previewed";
/// A restore transaction started. Fields: `generation`.
pub const LAYER_LOG_RESTORE_STARTED: &str = "layer.restore_started";
/// A restore finished fully. Fields: `members`, `zapret`.
pub const LAYER_LOG_RESTORED: &str = "layer.restored";
/// A restore finished with skips. Fields: `skipped`.
pub const LAYER_LOG_PARTIAL: &str = "layer.partial";
/// A restore was rolled back. Fields: `code`.
pub const LAYER_LOG_ROLLED_BACK: &str = "layer.rolled_back";
/// A restore and its rollback both failed. Fields: `code`.
pub const LAYER_LOG_RECOVERY_NEEDED: &str = "layer.recovery_needed";
/// A restore was cancelled. Fields: `stage`.
pub const LAYER_LOG_CANCELLED: &str = "layer.cancelled";
/// A layer saved by an older build was read, and its TUN was taken to be the Primary's. Fields:
/// `saved_schema`, `schema`.
///
/// Its own event rather than a field on `LAYER_LOG_RESTORE_STARTED`, because it is a fact about the
/// **payload** and not about the transaction: the same row says the same thing on every restore, and
/// a reader looking for "did this build interpret an old snapshot" should not have to read a restore
/// log to find out (`ADR-0169`).
pub const LAYER_LOG_LEGACY_TUN: &str = "layer.legacy_tun";

/// Every layer event name, for the static verifier and for a reader who wants the list in one place.
pub const LAYER_LOG_EVENTS: &[&str] = &[
    LAYER_LOG_CAPTURED,
    LAYER_LOG_CAPTURE_REFUSED,
    LAYER_LOG_PREVIEWED,
    LAYER_LOG_RESTORE_STARTED,
    LAYER_LOG_RESTORED,
    LAYER_LOG_PARTIAL,
    LAYER_LOG_ROLLED_BACK,
    LAYER_LOG_RECOVERY_NEEDED,
    LAYER_LOG_CANCELLED,
    LAYER_LOG_LEGACY_TUN,
];

// ── The layer itself (handbook §5.1) ─────────────────────────────────────────────────────────────

/// One saved runtime state.
///
/// `saved_base_port` travels with the layer because a [`LayerMember::slot`] is an offset from the
/// base in force when the layer was taken, and the base can move between the save and the restore
/// (`NEKOTUI_BASE_PORT`). `saved_running` and `saved_planned` are informational: they are what the
/// footer's "n of n" is measured against, and nothing decides on them.
///
/// The five booleans are independent facts about a state, not a state machine: a runtime can have
/// SOCKS on with TUN off, the system proxy on with nothing connected, and the chain intent on with
/// no Primary. Folding them into an enum would make the combinations the product can legitimately
/// be in unrepresentable — the same argument `ServiceSnapshot` makes.
#[allow(clippy::struct_excessive_bools)]
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RuntimeLayer {
    pub schema_version: u32,
    pub saved_at_ms: i64,
    pub profile_id: ProfileId,
    pub profile_name_hint: String,
    /// Whether the router was **parked** when the snapshot was taken (`ADR-0247`).
    ///
    /// A snapshot carries the router, and "off" is a state of the router rather than the absence of
    /// one: the row is still the one the selection memory belongs to, it simply applies no rule.
    /// Without this field a restore would quietly turn the router back on, which is the opposite of
    /// what the user left behind. `#[serde(default)]` reads an older payload as "routing was on",
    /// which is what every payload written before the switch existed meant.
    #[serde(default)]
    pub routing_off: bool,
    pub socks: bool,
    pub tun: bool,
    /// The AUX channel the TUN was riding, as a slot — `None` means the TUN was on the Primary, or
    /// there was no TUN (`ADR-0169`).
    ///
    /// A slot, not a port, for the reason every slot in this module is a slot: the port is
    /// `base + slot`, and the base can move between the save and the restore. A `ServerId` would
    /// have been the obvious field and is the wrong one: `shift+<n>` onto another server keeps the
    /// TUN up on the same port, so the port — not the server — is what the TUN is attached to.
    ///
    /// Absent from a version 1 payload, which is why it carries `#[serde(default)]`: a missing key
    /// deserialises to `None`, which is exactly the old layer's only possibility.
    #[serde(default)]
    pub tun_slot: Option<u16>,
    /// The third-level channel the TUN was riding, as a third-level slot (`ADR-0242`).
    ///
    /// A separate field rather than a wider [`Self::tun_slot`], because the two runs are different
    /// namespaces: `2` is `2082` on the AUX block and `3082` on the third-level run, and one number
    /// that means both is a layer that cannot say which channel it meant. At most one of the two is
    /// set, and [`Self::integrity`] enforces it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tun_mega_slot: Option<u16>,
    pub system_proxy: bool,
    /// The chain flag. The session's port and password are **not** stored (`ADR-0124`, `R11`).
    pub chain: bool,
    /// The zapret tier was armed with no exit started. Only ever `true` when `chain` is `false`
    /// (invariant I-7, `F-08`).
    pub tier_armed: bool,
    pub primary: Option<LayerMember>,
    pub aux: Vec<LayerMember>,
    /// The third-level chains (`Primary → AUX → AUXM`), in plan order (`ADR-0242`).
    ///
    /// Empty for a version 1 or 2 layer, and for a version 3 layer with no third level. The field is
    /// skipped on the wire when empty so an ordinary snapshot keeps the shape it had before the third
    /// level existed.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub mega: Vec<LayerMegaMember>,
    pub zapret: Vec<LayerExit>,
    /// The base port of the distribution block when the layer was taken. Needed to turn a slot back
    /// into a port (§5.4).
    pub saved_base_port: u16,
    /// How many members were up when the layer was taken. Informational.
    pub saved_running: u16,
    /// How many members were planned when the layer was taken. Informational.
    pub saved_planned: u16,
}

/// One connection of a layer: the Primary, or one AUX channel.
///
/// The two `*_hint` fields are what the restore report prints when the row is gone (§8.4) — the
/// layer is never cleaned up when a server is deleted, so the name a user recognised is the only
/// thing left to name it by.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LayerMember {
    pub group_id: GroupId,
    pub group_name_hint: String,
    pub server_id: ServerId,
    pub server_name_hint: String,
    /// `Some(1..=AUX_SLOTS)` for an AUX channel whose port was up when the layer was taken; `None`
    /// otherwise. Always `None` for the Primary (§5.4).
    pub slot: Option<u16>,
    pub share_lan: bool,
}

/// One **third-level** chain in a layer (`ADR-0242`).
///
/// Two slots, not two ports: the chain enters through an AUX channel and listens on its own
/// third-level channel, and both runs follow the base (`NEKOTUI_BASE_PORT`). The chain's
/// **identity** in the plan is the parent channel's port (`ADR-0237`), and a slot is what turns into
/// that port at restore time — which is exactly why the layer stores slots.
///
/// The internal `mega-in` port and the session credential are deliberately absent: the first is the
/// coordinator's to allocate and the second never leaves memory (`R11`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LayerMegaMember {
    pub group_id: GroupId,
    pub group_name_hint: String,
    pub server_id: ServerId,
    pub server_name_hint: String,
    /// The AUX channel it enters through, as a slot of the AUX block.
    pub parent_slot: u16,
    /// Its own listener, as a slot of the third-level run (`1..=MEGA_SLOTS`).
    pub slot: u16,
    pub share_lan: bool,
}

/// One zapret exit of a layer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LayerExit {
    /// The strategy slug (`ADR-0085`). A strategy's identity.
    pub strategy: String,
    /// The engine the exit ran, when the container said so (`ADR-0086`).
    ///
    /// A strategy name is identity only within one engine, so a snapshot that stores the name alone
    /// cannot name an exit on a catalog that holds the same name on both engines: the restore's
    /// selector resolves by name, finds two rows and refuses the exit as ambiguous — the reported
    /// `general ALT [flowseal] was not restored: it names 2 strategies`, on a snapshot that was
    /// captured from a running exit and could have known which one it was. `None` is an older
    /// snapshot, or a container started before the engine label existed; the restore then falls back
    /// to the bare name, which is the old behaviour.
    #[serde(default)]
    pub engine: Option<EngineFamily>,
    pub name_hint: String,
    /// `Some(1..=AUX_SLOTS)` when the exit was published on a port of the block; `None` otherwise.
    pub slot: Option<u16>,
    pub share_lan: bool,
}

impl LayerExit {
    /// Whether a **currently running** exit is the one this layer entry names (`ZT-1`).
    ///
    /// The rule has two halves and the second is the one that is easy to get wrong: the strategy
    /// must match **and** the current port must be this entry's pinned port. An entry with no slot
    /// — an exit the user started without naming a slot — matches nothing, ever: it is created
    /// again rather than reused, because there is no port to recognise it by and reusing "an exit
    /// running this strategy" would silently adopt a container that may be on a different port.
    #[must_use]
    pub fn matches(
        &self,
        base: u16,
        current_strategy: &str,
        current_engine: Option<EngineFamily>,
        current_host_port: u16,
    ) -> bool {
        self.strategy == current_strategy
            // The engine is compared only when both sides know it: a snapshot written before the
            // field, and a container started before the label, both mean "unknown" rather than "the
            // other engine", and treating unknown as a mismatch would re-create an exit that is
            // already running exactly as asked.
            && match (self.engine, current_engine) {
                (Some(saved), Some(running)) => saved == running,
                _ => true,
            }
            && self
                .slot
                .and_then(|slot| ports::aux_port(base, slot))
                .is_some_and(|port| port == current_host_port)
    }
}

impl RuntimeLayer {
    /// Check invariants I-1…I-10 (§5.2, `ADR-0242`).
    ///
    /// The error is a reason string, not an enum: it is written into a `CorruptLayer` refusal and
    /// into the log, and nothing branches on it. What is deliberately **not** checked is as
    /// important as what is: `chain` without a Primary is legal (`F-09` — the user turned the mode
    /// on and the Primary later failed, which is exactly the state they asked to be able to save),
    /// `tun` without a Primary is legal (the restore skips it), and `system_proxy` without a Primary
    /// is legal for the same reason.
    ///
    /// # Errors
    ///
    /// A message naming the invariant that was broken.
    pub fn integrity(&self) -> Result<(), String> {
        // I-1 — the version is one this build understands. A *newer* one is refused, never guessed
        // at; an older one is read as-is, because every older meaning is still a meaning (`ADR-0169`
        // added `tun_slot` as an optional field, so a version 1 payload is a valid version 2 layer).
        if !(LAYER_SCHEMA_MIN..=LAYER_SCHEMA_VERSION).contains(&self.schema_version) {
            return Err(format!(
                "I-1: schema version {} is outside {LAYER_SCHEMA_MIN}..={LAYER_SCHEMA_VERSION}",
                self.schema_version
            ));
        }
        if let Some(primary) = &self.primary {
            if primary.slot.is_some() {
                return Err("I-2: the Primary cannot carry a slot".to_owned());
            }
            if !self.socks {
                return Err("I-2: a Primary requires socks".to_owned());
            }
        }
        // I-3: a server holds one role. The plan model keys by `ServerId` in four places, so a
        // server appearing twice would be a plan the compiler cannot build (`ADR-0138`).
        let mut seen: HashSet<ServerId> = HashSet::new();
        if let Some(primary) = &self.primary
            && !seen.insert(primary.server_id)
        {
            return Err("I-3: the Primary appears twice".to_owned());
        }
        for member in &self.aux {
            if !seen.insert(member.server_id) {
                return Err(format!(
                    "I-3: server {} appears in more than one role",
                    member.server_id
                ));
            }
        }
        for child in &self.mega {
            if !seen.insert(child.server_id) {
                return Err(format!(
                    "I-3: server {} appears in more than one role",
                    child.server_id
                ));
            }
        }
        // I-4: every slot is a real slot, and no two members or exits share one. A shared slot is
        // two things claiming one port.
        let mut slots: HashSet<u16> = HashSet::new();
        for member in self.primary.iter().chain(self.aux.iter()) {
            let Some(slot) = member.slot else {
                continue;
            };
            if slot == 0 || slot > AUX_SLOTS {
                return Err(format!("I-4: slot {slot} is outside 1..={AUX_SLOTS}"));
            }
            if !slots.insert(slot) {
                return Err(format!("I-4: slot {slot} is held twice"));
            }
        }
        for exit in &self.zapret {
            let Some(slot) = exit.slot else {
                continue;
            };
            if slot == 0 || slot > AUX_SLOTS {
                return Err(format!("I-4: exit slot {slot} is outside 1..={AUX_SLOTS}"));
            }
            if !slots.insert(slot) {
                return Err(format!("I-4: slot {slot} is held twice"));
            }
        }
        // I-9 — the third level is its own run, so its slots are checked against that run and not
        // against the AUX block: `2` is `2082` one level up and `3082` here.
        let mut mega_slots: HashSet<u16> = HashSet::new();
        for child in &self.mega {
            if child.slot == 0 || child.slot > ports::MEGA_SLOTS {
                return Err(format!(
                    "I-9: third-level slot {} is outside 1..={}",
                    child.slot,
                    ports::MEGA_SLOTS
                ));
            }
            if !mega_slots.insert(child.slot) {
                return Err(format!(
                    "I-9: third-level slot {} is held twice",
                    child.slot
                ));
            }
            if child.parent_slot == 0 || child.parent_slot > AUX_SLOTS {
                return Err(format!(
                    "I-9: third-level parent slot {} is outside 1..={AUX_SLOTS}",
                    child.parent_slot
                ));
            }
            if !self
                .aux
                .iter()
                .any(|member| member.slot == Some(child.parent_slot))
            {
                return Err(format!(
                    "I-9: the third level enters through slot {}, which no AUX channel holds",
                    child.parent_slot
                ));
            }
        }
        // I-10 — a third level without the chain is a direct listener. The plan model drops such a
        // member (`DesiredRuntime::normalize`); a layer that carried one would restore exactly the
        // state that rule exists to prevent.
        if !self.mega.is_empty() && !self.chain {
            return Err("I-10: a third level requires the chain".to_owned());
        }
        // I-6 — SOCKS off means nothing is connected. Exits are not constrained by this — a container
        // exit steers its own namespace and does not depend on the local SOCKS plane (`ADR-0048`).
        if !self.socks
            && (!self.aux.is_empty() || !self.mega.is_empty() || self.primary.is_some() || self.tun)
        {
            return Err("I-6: socks is off but members or TUN are present".to_owned());
        }
        // I-7: the two modes are exclusive — `set_chain` stops the raw tier when the chain is turned
        // on, so an armed tier beside a chain is a state the product cannot reach (`F-08`).
        if self.chain && self.tier_armed {
            return Err("I-7: tier_armed cannot be set while chain is on".to_owned());
        }
        // I-8: a TUN target names a channel of *this* layer, and a layer with no TUN has no target.
        // The second half matters as much as the first: a target left behind by a TUN that was
        // switched off would be read by the next restore as "the TUN was on this channel".
        if self.tun_slot.is_some() && self.tun_mega_slot.is_some() {
            return Err(
                "I-8: the TUN cannot ride an AUX and a third-level channel at once".to_owned(),
            );
        }
        if let Some(slot) = self.tun_slot {
            if !self.tun {
                return Err("I-8: a TUN target requires the TUN".to_owned());
            }
            if slot == 0 || slot > AUX_SLOTS {
                return Err(format!("I-8: TUN slot {slot} is outside 1..={AUX_SLOTS}"));
            }
            if !self.aux.iter().any(|member| member.slot == Some(slot)) {
                return Err(format!(
                    "I-8: the TUN rides slot {slot}, which no AUX channel holds"
                ));
            }
        }
        if let Some(slot) = self.tun_mega_slot {
            if !self.tun {
                return Err("I-8: a TUN target requires the TUN".to_owned());
            }
            if !self.chain {
                return Err("I-8: a TUN on a third-level channel requires the chain".to_owned());
            }
            if slot == 0 || slot > ports::MEGA_SLOTS {
                return Err(format!(
                    "I-8: third-level TUN slot {slot} is outside 1..={}",
                    ports::MEGA_SLOTS
                ));
            }
            if !self.mega.iter().any(|child| child.slot == slot) {
                return Err(format!(
                    "I-8: the TUN rides third-level slot {slot}, which no chain holds"
                ));
            }
        }
        Ok(())
    }

    /// The layer as the UI's one-line summary (`LayerSummary`, §10.2).
    #[must_use]
    pub fn summary(&self) -> crate::dto::LayerSummary {
        crate::dto::LayerSummary {
            saved_at_ms: self.saved_at_ms,
            profile_name_hint: self.profile_name_hint.clone(),
            primary_name_hint: self
                .primary
                .as_ref()
                .map(|member| member.server_name_hint.clone()),
            aux_count: u16::try_from(self.aux.len()).unwrap_or(u16::MAX),
            zapret_count: u16::try_from(self.zapret.len()).unwrap_or(u16::MAX),
            chain: self.chain,
            socks: self.socks,
            tun: self.tun,
            system_proxy: self.system_proxy,
            saved_running: self.saved_running,
            saved_planned: self.saved_planned,
        }
    }
}

// ── The facts and the capabilities (handbook §8.1, §8.3) ─────────────────────────────────────────

/// What the control layer knows about one server of the layer.
///
/// `chain_support` is computed the way `chain_preflight` computes it (the same one table,
/// `neko_domain::chain_support`), and `protocol` is carried beside it only so a skip can name the
/// protocol in words rather than as a block enum.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServerFacts {
    pub group_id: GroupId,
    pub chain_support: ChainSupport,
    pub protocol: ProtocolKind,
}

/// Everything [`plan_restore`] reads, gathered by the control layer (§8.1).
///
/// `busy_ports` holds **target** ports — `base_now + slot` for each pinned member and exit — with
/// the ports our own runtime already holds removed, because probing one of those would report "busy"
/// because of us (`§12.3`). `base_now` is carried so the pure function can turn a slot back into the
/// port the check is about.
// Four independent facts about the machine, not a state machine: the profile may exist while the
// container runtime does not, and TUN may be authorized while the proxy is not ours. The same
// argument the layer's own flags make.
#[allow(clippy::struct_excessive_bools)]
#[derive(Debug, Clone)]
pub struct RestoreFacts {
    /// Whether the layer's own router still exists. It decides a warning, never a refusal.
    pub profile_exists: bool,
    pub servers: HashMap<ServerId, ServerFacts>,
    pub strategies: HashSet<String>,
    pub container_runtime: bool,
    pub tun_ready: bool,
    pub system_proxy_free: bool,
    pub busy_ports: HashSet<u16>,
    pub base_now: u16,
}

/// Which halves of a restore are open (§8.3).
///
/// Both default to `false` and stay there until the gates the handbook names are closed: chain
/// restoration waits on `F2` and the `S-R12` spike, TUN-with-chain on `S-TUN`. Tests must pass both
/// values **explicitly** rather than edit the constant, so a regression when the gate opens is
/// caught without touching production code.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RestoreCapabilities {
    pub chain_restore: bool,
    pub tun_with_chain: bool,
}

/// The result of planning a restore (§8.5).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
/// The answer to "may this layer be restored".
///
/// `Ready` is larger than `Refused` because it carries a plan. The verdict is created once per
/// restore attempt and held in one preview DTO, never stored in bulk, so boxing the plan would add
/// an allocation to every successful restore to save bytes that are not being multiplied. The lint
/// is advisory here.
#[allow(clippy::large_enum_variant)]
pub enum RestoreVerdict {
    Refused(RestoreRefusal),
    Ready(RestorePlan),
}

/// A layer that cannot be restored at all (§8.5).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum RestoreRefusal {
    UnknownSchema {
        found: u32,
    },
    CorruptLayer {
        reason: String,
    },
    /// The chain flag is on and the Primary it needs is not available — absent from the layer
    /// (`F-09`) or gone from the catalogue.
    PrimaryMissingForChain {
        name_hint: String,
    },
}

/// The chain's place in the plan (§8.5).
///
/// `NotRestored` is deliberately not `Off`: the user turned the mode on, and a report that said
/// "off" would be claiming a state they did not choose. It reads as "the chain was not restored —
/// waiting for verification" and leaves the key that turns it on where it was.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ChainOutcome {
    Off,
    On,
    NotRestored,
}

/// A restore that can proceed, with everything that will be skipped and everything worth saying
/// (§8.5).
///
/// `aux` and `zapret` hold only what will actually be raised, in layer order; `skipped` is in layer
/// order too. `tier_armed` survives only when the resulting chain is `Off` and no exit is raised
/// (`P15`, `F-08`).
#[allow(clippy::struct_excessive_bools)]
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RestorePlan {
    pub profile_id: ProfileId,
    pub socks: bool,
    pub tun: bool,
    /// The AUX channel the TUN will ride, as a slot; `None` is a Primary TUN (`ADR-0169`).
    ///
    /// Carried as a slot rather than as a port for the same reason the layer does: the transaction
    /// turns it into `base_now + slot` at the moment it builds the target, and that is the one place
    /// that knows which base is in force.
    pub tun_slot: Option<u16>,
    /// The third-level channel the TUN will ride, as a third-level slot (`ADR-0242`). At most one of
    /// this and [`Self::tun_slot`] is set.
    pub tun_mega_slot: Option<u16>,
    pub system_proxy: bool,
    pub chain: ChainOutcome,
    pub primary: Option<LayerMember>,
    pub aux: Vec<LayerMember>,
    /// The third-level chains that will be raised, after the AUX set they depend on.
    pub mega: Vec<LayerMegaMember>,
    pub zapret: Vec<LayerExit>,
    pub tier_armed: bool,
    pub skipped: Vec<Skipped>,
    pub warnings: Vec<LayerWarning>,
}

/// One thing the restore will not bring back, and why (§8.5).
///
/// Every variant is a **struct** variant, including the three the handbook sketches as newtypes
/// (`Tun(SkipReason)` and friends). That is the codebase's own rule for a tagged enum: an
/// internally tagged enum flattens a struct variant, and a newtype over a non-map value compiles and
/// then fails at *serialization* — a failure an in-process test that only builds the value never
/// reaches. Spelling them as `{ reason }` is the same information on the wire and cannot fail.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "kind")]
pub enum Skipped {
    Primary {
        name_hint: String,
        reason: SkipReason,
    },
    Aux {
        name_hint: String,
        group_hint: String,
        reason: SkipReason,
    },
    /// One third-level chain (`ADR-0242`).
    Mega {
        name_hint: String,
        group_hint: String,
        reason: SkipReason,
    },
    Exit {
        strategy: String,
        reason: SkipReason,
    },
    Tun {
        reason: SkipReason,
    },
    SystemProxy {
        reason: SkipReason,
    },
    /// The chain itself was not restored (the gate is closed, `F-01`).
    Chain {
        reason: SkipReason,
    },
}

/// Why one element is skipped (§8.5).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "reason")]
pub enum SkipReason {
    ServerGone,
    StrategyGone,
    ContainerMissing,
    Unsupported {
        protocol_hint: String,
    },
    ChainNotRestored,
    ChainTunDisabled,
    ChainNoAuxLeft,
    NeedsPrimary,
    /// The AUX channel the TUN was riding is not in the plan, so there is no port to dial
    /// (`ADR-0169`).
    ///
    /// The AUX counterpart of [`SkipReason::NeedsPrimary`]: an AUX TUN needs no Primary at all, so
    /// the Primary's absence says nothing about it — what it needs is *its own* channel, and a
    /// channel that was skipped for any reason (gone, busy, chain gate) takes the TUN with it.
    TunChannelGone,
    /// The AUX channel a third level entered through is not in the plan, so there is no entry to
    /// hop from (`ADR-0242`). The third-level counterpart of [`Self::TunChannelGone`]: a child is a
    /// chain only while its parent channel is there.
    MegaParentGone,
    PortBusy {
        port: u16,
    },
    NotAuthorized,
    ExternallyModified,
    /// The exit's container could not be started or re-pointed (`T8`, §9.2).
    ///
    /// One of the two reasons the handbook assigns to `Skipped` without giving it a name: `T8` says a
    /// failing exit becomes a `Skipped::Exit` with no rollback, and §8.5's list has nothing for it.
    /// Without a reason the report could not say *why* an exit was not restored, which is the one
    /// thing a partial restore owes the user.
    StartFailed,
    /// The system proxy could not be pointed at the restored Primary (`T9`, §9.5 SP-3).
    ///
    /// The second such reason, for the same argument: `SP-3` names `Skipped::SystemProxy` as the
    /// outcome of a failed enable and §8.5's list has no reason for it.
    SystemProxyFailed,
    /// The row is a WARP node and its sidecar could not be had before the apply (`ADR-0112`).
    ///
    /// The ordinary connect paths ensure the sidecar as a prerequisite; the restore does the same,
    /// and a sidecar it cannot start is a member the machine cannot serve — a skip, not a rollback
    /// (the same shape `F-05` gives a busy port).
    WarpSidecarFailed,
}

/// Something the user should see even though the restore proceeds (§8.5).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "warning")]
pub enum LayerWarning {
    WarnedChainNode {
        name_hint: String,
    },
    /// A third-level node is restored with a caveat (`M-10`, `ADR-0242`): QUIC inside a chain is the
    /// same caveat one level down, judged against its **immediate** parent.
    WarnedMegaNode {
        name_hint: String,
    },
    /// A zapret exit is being raised while the chain is on: the raw tier never runs through a chain
    /// (`CD-13`, `M-6`), so this traffic goes directly.
    ZapretDirectWhileChain {
        strategy: String,
    },
    ChainNoAuxLeft,
    /// The layer was saved by a build that had no TUN target, so its TUN is taken to be the
    /// Primary's (`ADR-0169`).
    ///
    /// A warning and not a skip: the TUN **is** restored, on the only channel that version could
    /// have meant. What the user is owed is the fact that the build is guessing — a version 1 layer
    /// with `tun` set can only ever have been a Primary TUN, but saying so costs one line and turns
    /// a silent interpretation into a stated one.
    LegacyPrimaryTun {
        saved_schema: u32,
    },
    /// The snapshot's shuffle router was deleted. The connections are still restorable; routing is
    /// applied **off** instead (`ADR-0247`).
    ShuffleProfileGone,
}

impl LayerWarning {
    /// The warning as one line, for a message a human reads.
    ///
    /// On the type rather than on the two surfaces that print it — the restore's confirmation and
    /// the restore's outcome — because they print the **same** fact about the **same** plan, and a
    /// second copy is how the two come to disagree. A warning whose wording differs between "what
    /// this will do" and "what this did" reads as two different problems (`ADR-0037`).
    ///
    /// # Why every variant draws its verb
    ///
    /// A warning is not a skip, and the wording carries that: each line says the element **is**
    /// there and what is true *about* it, never that it was dropped. "zapret X runs directly, not
    /// through the chain" is a fact about a raised exit; "zapret X skipped" would be a loss, and
    /// saying so over a restore that raised it is the false failure `ADR-0149` exists to stop.
    #[must_use]
    pub fn text(&self) -> String {
        match self {
            Self::WarnedChainNode { name_hint } | Self::WarnedMegaNode { name_hint } => {
                format!("{name_hint} goes through the chain with a caveat")
            }
            Self::ZapretDirectWhileChain { strategy } => {
                format!("zapret {strategy} runs directly, not through the chain")
            }
            Self::ChainNoAuxLeft => {
                "the chain has no AUX member left, so it is restored as off".to_owned()
            }
            Self::LegacyPrimaryTun { saved_schema } => format!(
                "this layer was saved by an older build (schema {saved_schema}), so its TUN is \
                 restored on the Primary"
            ),
            Self::ShuffleProfileGone => {
                "the snapshot's shuffle router no longer exists, so routing is restored off"
                    .to_owned()
            }
        }
    }
}

// ── The decision (handbook §8.2) ─────────────────────────────────────────────────────────────────

/// The command that fixes a skip, when one does.
///
/// Platform-specific on purpose (iteration 66). The carrier differs by platform and a single sentence
/// would be wrong on two of the three: on macOS the container's egress rides Colima's VM, on Windows it
/// is a native `dockerd` inside WSL2 (Docker Desktop cannot desynchronise), and on Linux it is the
/// distribution's own daemon. The reader is looking at the restore line, so the line carries the command
/// for **their** machine rather than a link to a runbook.
///
/// `None` for a skip no command can undo — a server that left the catalogue is not a daemon that is
/// stopped, and offering `docker start` for it would teach the reader to distrust the line.
#[must_use]
pub fn skip_remedy(reason: &SkipReason) -> Option<&'static str> {
    match reason {
        SkipReason::NotAuthorized => Some(
            "run `nekotui helper install` (in a checkout, `just helper-install`), then restore again",
        ),
        SkipReason::ContainerMissing => Some(container_runtime_remedy()),
        _ => None,
    }
}

/// How to bring the zapret container carrier up on this platform.
fn container_runtime_remedy() -> &'static str {
    if cfg!(target_os = "macos") {
        "start the carrier: `colima start` — the container's egress rides the TUN, so the VM has to be \
         up before restoring; `docker context ls` shows which daemon holds the exits, and \
         `just zapret-ctr-doctor` reports what this machine can do"
    } else if cfg!(target_os = "windows") {
        "start the native carrier: `just zapret-ctr-carrier` (a dockerd inside WSL2; Docker Desktop \
         cannot desynchronise), and `just zapret-ctr-doctor` reports what this machine can do"
    } else {
        "start the runtime: `sudo systemctl start docker` (or the podman socket), and \
         `just zapret-ctr-doctor` reports what this machine can do"
    }
}

/// Decide whether `layer` can be restored against `facts` (§8.2).
///
/// Pure and deterministic: the same three inputs give the same verdict, and `skipped`/`aux` are in
/// layer order. The order of the checks is fixed by the handbook's table and the **first** refusal
/// stops the walk; a skip never does. The chain sub-table (§8.2a) is part of this function, and its
/// fail-closed rule is the point of `F-01`: with the chain gate closed, a layer that asked for the
/// chain has **every** AUX skipped rather than raised directly, because raising them directly is
/// the one outcome the user turned the mode on to prevent.
#[must_use]
pub fn plan_restore(
    layer: &RuntimeLayer,
    facts: &RestoreFacts,
    caps: RestoreCapabilities,
) -> RestoreVerdict {
    // P2 — a newer schema is refused before anything is read out of the payload. An older one is
    // read as-is: `integrity` (P3) is what decides whether the payload makes sense, and a version 1
    // layer has no field a version 2 build cannot already express (`ADR-0169`).
    if layer.schema_version > LAYER_SCHEMA_VERSION {
        return RestoreVerdict::Refused(RestoreRefusal::UnknownSchema {
            found: layer.schema_version,
        });
    }
    // P3 — a broken layer is refused, not repaired.
    if let Err(reason) = layer.integrity() {
        return RestoreVerdict::Refused(RestoreRefusal::CorruptLayer { reason });
    }
    // P4/P5 (`ADR-0247`): the router is **never** a refusal.
    //
    // A restore is the one gesture whose whole meaning is "put back what was running", and what was
    // running included a router. The service activates the snapshot's router before applying; if the
    // row was deleted, the restore applies with routing **off** instead and says so in one warning.
    // The absence of a shuffle table must not cost the user the connections the snapshot holds — the
    // router is a property of the run, not its transport.
    // P6 — the chain is on and the layer has no Primary to enter through.
    if layer.chain && layer.primary.is_none() {
        return RestoreVerdict::Refused(RestoreRefusal::PrimaryMissingForChain {
            name_hint: String::new(),
        });
    }
    // P7 — the chain is on and its Primary is no longer in the catalogue.
    if layer.chain
        && let Some(primary) = &layer.primary
        && !facts.servers.contains_key(&primary.server_id)
    {
        return RestoreVerdict::Refused(RestoreRefusal::PrimaryMissingForChain {
            name_hint: primary.server_name_hint.clone(),
        });
    }

    let mut skipped: Vec<Skipped> = Vec::new();
    let mut warnings: Vec<LayerWarning> = Vec::new();
    if !facts.profile_exists {
        warnings.push(LayerWarning::ShuffleProfileGone);
    }

    // P8 + P12 — the Primary.
    let mut plan_primary: Option<LayerMember> = None;
    if let Some(primary) = &layer.primary {
        if facts.servers.contains_key(&primary.server_id) {
            plan_primary = Some(primary.clone());
        } else {
            skipped.push(Skipped::Primary {
                name_hint: primary.server_name_hint.clone(),
                reason: SkipReason::ServerGone,
            });
        }
    }

    // P8 + P12 — the AUX set, in layer order.
    let mut plan_aux: Vec<LayerMember> = Vec::new();
    for member in &layer.aux {
        if !facts.servers.contains_key(&member.server_id) {
            skipped.push(Skipped::Aux {
                name_hint: member.server_name_hint.clone(),
                group_hint: member.group_name_hint.clone(),
                reason: SkipReason::ServerGone,
            });
            continue;
        }
        if let Some(port) = pinned_port(facts.base_now, member.slot)
            && facts.busy_ports.contains(&port)
        {
            skipped.push(Skipped::Aux {
                name_hint: member.server_name_hint.clone(),
                group_hint: member.group_name_hint.clone(),
                reason: SkipReason::PortBusy { port },
            });
            continue;
        }
        plan_aux.push(member.clone());
    }

    // P11 / P11a / P12 — the exits.
    let mut plan_zapret: Vec<LayerExit> = Vec::new();
    for exit in &layer.zapret {
        if !facts.strategies.contains(&exit.strategy) {
            skipped.push(Skipped::Exit {
                strategy: exit.strategy.clone(),
                reason: SkipReason::StrategyGone,
            });
            continue;
        }
        if !facts.container_runtime {
            skipped.push(Skipped::Exit {
                strategy: exit.strategy.clone(),
                reason: SkipReason::ContainerMissing,
            });
            continue;
        }
        if let Some(port) = pinned_port(facts.base_now, exit.slot)
            && facts.busy_ports.contains(&port)
        {
            skipped.push(Skipped::Exit {
                strategy: exit.strategy.clone(),
                reason: SkipReason::PortBusy { port },
            });
            continue;
        }
        plan_zapret.push(exit.clone());
    }

    // P10 — the chain (§8.2a).
    let chain = if !layer.chain {
        ChainOutcome::Off
    } else if !caps.chain_restore {
        // F-01: fail closed. Every AUX is skipped rather than raised without the chain the user
        // asked for, and the Primary is raised on its own so the machine is still usable.
        let drained: Vec<LayerMember> = std::mem::take(&mut plan_aux);
        for member in drained {
            skipped.push(Skipped::Aux {
                name_hint: member.server_name_hint,
                group_hint: member.group_name_hint,
                reason: SkipReason::ChainNotRestored,
            });
        }
        skipped.push(Skipped::Chain {
            reason: SkipReason::ChainNotRestored,
        });
        ChainOutcome::NotRestored
    } else {
        let mut kept: Vec<LayerMember> = Vec::new();
        for member in plan_aux.drain(..) {
            match facts
                .servers
                .get(&member.server_id)
                .map(|f| f.chain_support)
            {
                Some(ChainSupport::Unsupported(block)) => {
                    skipped.push(Skipped::Aux {
                        name_hint: member.server_name_hint,
                        group_hint: member.group_name_hint,
                        reason: SkipReason::Unsupported {
                            protocol_hint: protocol_hint(facts, member.server_id, block),
                        },
                    });
                }
                Some(ChainSupport::Warned(_)) => {
                    warnings.push(LayerWarning::WarnedChainNode {
                        name_hint: member.server_name_hint.clone(),
                    });
                    kept.push(member);
                }
                _ => kept.push(member),
            }
        }
        if kept.is_empty() {
            // F-10: a chain of one is not a chain. Turning it off is the honest answer, and the
            // warning says why.
            warnings.push(LayerWarning::ChainNoAuxLeft);
            ChainOutcome::Off
        } else {
            plan_aux = kept;
            ChainOutcome::On
        }
    };

    // P10a — the third level (`ADR-0242`). It is decided **after** the AUX set, because a child's
    // entry is one of those channels: a parent that was skipped takes its children with it, and a
    // chain that was not restored takes all of them. The order of the checks inside one child is the
    // AUX order one level down — gone, parent, busy, support — so the report explains a third level
    // the same way it explains a second one.
    let mut plan_mega: Vec<LayerMegaMember> = Vec::new();
    for child in &layer.mega {
        let skip = |reason: SkipReason| Skipped::Mega {
            name_hint: child.server_name_hint.clone(),
            group_hint: child.group_name_hint.clone(),
            reason,
        };
        if chain != ChainOutcome::On {
            skipped.push(skip(SkipReason::ChainNotRestored));
            continue;
        }
        let Some(child_facts) = facts.servers.get(&child.server_id) else {
            skipped.push(skip(SkipReason::ServerGone));
            continue;
        };
        let Some(parent) = plan_aux
            .iter()
            .find(|member| member.slot == Some(child.parent_slot))
        else {
            skipped.push(skip(SkipReason::MegaParentGone));
            continue;
        };
        let Some(parent_facts) = facts.servers.get(&parent.server_id) else {
            skipped.push(skip(SkipReason::MegaParentGone));
            continue;
        };
        if let Some(port) = ports::mega_port(facts.base_now, child.slot)
            && facts.busy_ports.contains(&port)
        {
            skipped.push(skip(SkipReason::PortBusy { port }));
            continue;
        }
        match mega_support_for(child_facts.protocol, parent_facts.protocol) {
            ChainSupport::Unsupported(_) => {
                skipped.push(skip(SkipReason::Unsupported {
                    protocol_hint: child_facts.protocol.to_string(),
                }));
            }
            ChainSupport::Warned(_) => {
                warnings.push(LayerWarning::WarnedMegaNode {
                    name_hint: child.server_name_hint.clone(),
                });
                plan_mega.push(child.clone());
            }
            ChainSupport::Supported => plan_mega.push(child.clone()),
        }
    }

    // P13 — TUN, on the Primary or on one of the AUX channels.
    //
    // The two targets ask different questions. A Primary TUN needs a Primary (`NeedsPrimary`); an
    // AUX TUN needs *its own channel* in the plan, because that channel's SOCKS port is the port the
    // TUN dials (`ADR-0169`). Everything after that — the chain gate and the authorization — is
    // about the composition and the machine, not about the role, so it is shared.
    let mut tun = layer.tun;
    let mut tun_slot = layer.tun_slot;
    let mut tun_mega_slot = layer.tun_mega_slot;
    if tun {
        if let Some(slot) = tun_mega_slot {
            // The third-level channel the TUN rides (`ADR-0242`). It needs *its* chain, exactly as an
            // AUX TUN needs its AUX channel: the channel's public port is what the capture dials.
            if !plan_mega.iter().any(|child| child.slot == slot) {
                let reason = if layer.chain && !caps.chain_restore {
                    SkipReason::ChainNotRestored
                } else {
                    SkipReason::TunChannelGone
                };
                skipped.push(Skipped::Tun { reason });
                tun = false;
                tun_slot = None;
                tun_mega_slot = None;
            }
        } else {
            match tun_slot {
                Some(slot) if plan_aux.iter().all(|member| member.slot != Some(slot)) => {
                    // The channel is gone for one of two reasons, and the report should name the one
                    // that applies: the chain gate dropped every AUX (`F-01`), or this one was skipped.
                    let reason = if layer.chain && !caps.chain_restore {
                        SkipReason::ChainNotRestored
                    } else {
                        SkipReason::TunChannelGone
                    };
                    skipped.push(Skipped::Tun { reason });
                    tun = false;
                    tun_slot = None;
                }
                None if plan_primary.is_none() => {
                    skipped.push(Skipped::Tun {
                        reason: SkipReason::NeedsPrimary,
                    });
                    tun = false;
                }
                _ => {}
            }
        }
    }
    if tun && layer.chain && !caps.tun_with_chain {
        skipped.push(Skipped::Tun {
            reason: SkipReason::ChainTunDisabled,
        });
        tun = false;
        tun_slot = None;
        tun_mega_slot = None;
    }
    if tun && !facts.tun_ready {
        skipped.push(Skipped::Tun {
            reason: SkipReason::NotAuthorized,
        });
        tun = false;
        tun_slot = None;
        tun_mega_slot = None;
    }

    // P14 — the system proxy.
    let mut system_proxy = layer.system_proxy;
    if system_proxy {
        if plan_primary.is_none() {
            skipped.push(Skipped::SystemProxy {
                reason: SkipReason::NeedsPrimary,
            });
            system_proxy = false;
        } else if !facts.system_proxy_free {
            skipped.push(Skipped::SystemProxy {
                reason: SkipReason::ExternallyModified,
            });
            system_proxy = false;
        }
    }

    // P15 — arming survives only when nothing else is steering (`F-08`).
    let tier_armed = layer.tier_armed && chain == ChainOutcome::Off && plan_zapret.is_empty();

    // A zapret exit raised while the chain is on goes directly (`CD-13`, `M-6`).
    if chain == ChainOutcome::On {
        for exit in &plan_zapret {
            warnings.push(LayerWarning::ZapretDirectWhileChain {
                strategy: exit.strategy.clone(),
            });
        }
    }

    // A version 1 layer cannot say where its TUN was, because there was nowhere else for it to be.
    // The fallback is the Primary, and the plan says so out loud rather than assuming it silently
    // (`ADR-0169`). Only when a TUN is actually being raised: an old layer with the TUN off has
    // nothing to interpret, and a warning about it would be noise.
    if tun && tun_slot.is_none() && layer.schema_version < LAYER_SCHEMA_VERSION {
        warnings.push(LayerWarning::LegacyPrimaryTun {
            saved_schema: layer.schema_version,
        });
    }

    RestoreVerdict::Ready(RestorePlan {
        profile_id: layer.profile_id,
        socks: layer.socks,
        tun,
        tun_slot,
        tun_mega_slot,
        system_proxy,
        chain,
        primary: plan_primary,
        aux: plan_aux,
        mega: plan_mega,
        zapret: plan_zapret,
        tier_armed,
        skipped,
        warnings,
    })
}

/// The port a slot pins for `base`, or `None` when there is no slot (`§5.4`).
fn pinned_port(base: u16, slot: Option<u16>) -> Option<u16> {
    slot.and_then(|slot| ports::aux_port(base, slot))
}

/// The protocol of a member, spelled for a skip message; `MASQUEx`/`Xray` blocks carry no protocol of
/// their own, so the fact is looked up and a bare block name is the fallback.
fn protocol_hint(facts: &RestoreFacts, server_id: ServerId, block: ChainBlock) -> String {
    let fallback = || match block {
        ChainBlock::Mu => "Mu".to_owned(),
        ChainBlock::XrayRequired => "xray-required".to_owned(),
        ChainBlock::WgDisabled => "WGx".to_owned(),
    };
    facts
        .servers
        .get(&server_id)
        .map_or_else(fallback, |server| server.protocol.to_string())
}

#[cfg(test)]
mod tests;
