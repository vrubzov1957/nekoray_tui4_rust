use crate::chain::{AppliedChain, ChainSession, ChainSnapshot};
use crate::{GroupId, ProfileId, ServerId};
use serde::{Deserialize, Serialize};
use std::net::SocketAddr;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RuntimeOwner {
    None,
    EmbeddedTui,
    Daemon,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[derive(Default)]
pub enum RuntimeStatus {
    #[default]
    Stopped,
    Starting,
    Running,
    Degraded,
    Failed,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RuntimeConnection {
    pub group_id: GroupId,
    pub server_id: ServerId,
    pub profile_id: ProfileId,
    pub socks_port: Option<u16>,
    pub primary: bool,
    pub share_lan: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DesiredRuntime {
    pub generation: u64,
    pub profile_id: ProfileId,
    pub socks_enabled: bool,
    pub tun_enabled: bool,
    /// Which AUX channel the TUN exits through, by its **port**; `None` means the Primary
    /// (`ADR-0169`).
    ///
    /// # Why a port and not a `ServerId`
    ///
    /// `shift+<n>` on a server row **replaces the occupant** of slot `n`: the plan drops the member
    /// that was there and pushes another one on the same port, in one apply. A target held as a
    /// server id would name a member that no longer exists after that gesture — the TUN would either
    /// have to be dropped (the switch the user asked for, undone) or rewritten by every plan edit.
    /// Held as a port, the channel is the thing the TUN is attached to, and the member behind it may
    /// change underneath: `normalize` drops the target only when **no** non-Primary member holds the
    /// port any more, which is exactly "the AUX channel was disconnected".
    ///
    /// `#[serde(default)]` because the field is newer than the row that carries the plan
    /// (`runtime_state.desired_json`): a plan written by an earlier build has no target, and its TUN
    /// was a Primary TUN — the only thing it could have meant.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tun_aux_port: Option<u16>,
    pub connections: Vec<RuntimeConnection>,
    /// Chain intent (`CD-01`). `Some` means the user asked for chain mode; the session's port and
    /// password are fixed for as long as it holds (`CD-05`).
    ///
    /// `#[serde(skip)]` for two reasons: the session carries the password, which must not reach the
    /// snapshot or the `runtime_state.desired_json` row (`R11`), and intent is deliberately not
    /// persisted at all (`CD-01`) — on the next launch the field deserialises to `None` and chain is
    /// off (`S-K`).
    #[serde(default, skip)]
    pub chain: Option<ChainSession>,
}

impl DesiredRuntime {
    /// Return the plan with its invariants restored: a valid SOCKS plan, and a Primary role that is
    /// held **zero or one** times.
    ///
    /// # The Primary is a role, not an axiom
    ///
    /// This used to *force* `connections[0]` to be the Primary — it located the flagged member and
    /// moved it to index 0, then set the flag to `index == 0` for everyone. That is correct when a
    /// Primary exists and wrong when none does: a set of AUX channels is a state the product can
    /// legitimately be in (`connect_primary` is not the only way to start a connection), and the old
    /// rule could not represent it. The caller that wanted an AUX-only set was left to *promote* a
    /// server instead, which is the reported defect: `shift+1` on a server row put it on 2080.
    ///
    /// So `normalize` now **preserves** the role rather than inventing it. If any member carries the
    /// flag it is moved to the front — every reader assumes "Primary first when there is one" — and
    /// nothing else is flagged. If none carries it, the order is left alone and nothing is promoted.
    ///
    /// # The AUX ceiling
    ///
    /// A plan may hold at most one Primary plus [`crate::ports::AUX_SLOTS`] auxiliaries, which is
    /// exactly one member per port in the distribution block. The old flat `> 16` check let a plan
    /// with no Primary hold sixteen AUX connections and bind a sixteenth port the block does not
    /// have; the check is now against the block, so the model and the port namespace cannot disagree.
    ///
    /// # The TUN's target is a member of this plan
    ///
    /// [`Self::tun_aux_port`] names a channel, and a channel is a member with a port. Normalising the
    /// pair here — rather than at each of the seven places that build a plan — is what makes "the AUX
    /// the TUN was on was disconnected" mean *the TUN came down* everywhere at once, including in a
    /// plan restored from a snapshot whose member did not survive (`ADR-0169`).
    pub fn normalize(mut self) -> Result<Self, &'static str> {
        if self.tun_enabled {
            self.socks_enabled = true;
        }
        if self.socks_enabled && self.connections.is_empty() {
            return Err("runtime requires at least one connection");
        }
        if !self.socks_enabled {
            self.connections.clear();
            self.tun_enabled = false;
            self.tun_aux_port = None;
            return Ok(self);
        }
        // The TUN's target is a fact about the plan, so it is kept consistent with the plan here
        // rather than at every caller: a target with no channel behind it is a capture whose exit has
        // no listener, and the honest reading of that state is "the TUN came down with its channel".
        // Two shapes produce it — `shift+<n>` removing the only member on that port, and a restored
        // plan whose target did not survive — and both mean the same thing.
        if !self.tun_enabled {
            self.tun_aux_port = None;
        } else if let Some(port) = self.tun_aux_port
            && !self
                .connections
                .iter()
                .any(|conn| !conn.primary && conn.socks_port == Some(port))
        {
            self.tun_aux_port = None;
            self.tun_enabled = false;
        }
        let has_primary = self.connections.iter().any(|c| c.primary);
        if has_primary {
            let primary_pos = self.connections.iter().position(|c| c.primary).unwrap_or(0);
            self.connections.swap(0, primary_pos);
        }
        let aux_count = self.connections.len() - usize::from(has_primary);
        if aux_count > usize::from(crate::ports::AUX_SLOTS) {
            return Err("too many AUX connections for the port block");
        }
        for (index, conn) in self.connections.iter_mut().enumerate() {
            conn.primary = has_primary && index == 0;
        }
        Ok(self)
    }

    /// The AUX port the TUN exits through, or `None` when it exits through the Primary.
    ///
    /// A read of the plan's own field, and the one question every reader that used to assume "the
    /// TUN bridges through the Primary" should ask instead: the compiler, the `m` window, the
    /// snapshot layer and the layer's restore all ask it here rather than testing `tun_enabled`
    /// and guessing.
    #[must_use]
    pub fn tun_aux_target(&self) -> Option<u16> {
        self.tun_aux_port.filter(|_| self.tun_enabled)
    }

    /// The connection the TUN exits through, when it exits through an AUX channel.
    #[must_use]
    pub fn tun_aux_connection(&self) -> Option<&RuntimeConnection> {
        let port = self.tun_aux_target()?;
        self.connections
            .iter()
            .find(|conn| !conn.primary && conn.socks_port == Some(port))
    }

    /// The member holding the Primary role, or `None` when the set is AUX-only.
    ///
    /// The one question every reader that used to write `connections[0]` should ask instead: the
    /// Primary carries the config TUN bridges through and the port the system proxy dials, so
    /// "which channel is the Primary" is a role lookup, answered by the flag, not by an index.
    #[must_use]
    pub fn primary(&self) -> Option<&RuntimeConnection> {
        self.connections.iter().find(|conn| conn.primary)
    }

    /// The AUX members, in order.
    ///
    /// The complement of [`Self::primary`], and the iterator every place that used `.skip(1)` should
    /// use: with the role now held zero or one times, skipping index 0 would drop an AUX channel
    /// whenever there is no Primary.
    pub fn aux(&self) -> impl Iterator<Item = &RuntimeConnection> {
        self.connections.iter().filter(|conn| !conn.primary)
    }

    /// Whether the set holds the Primary role.
    #[must_use]
    pub fn has_primary(&self) -> bool {
        self.connections.iter().any(|conn| conn.primary)
    }

    /// What the AUX key (`+` / `shift+<n>`) means for `server_id`, given the roles this plan holds
    /// (chain handbook §7.5 M-9).
    ///
    /// # Why this is a method and not an expression at the key's call site
    ///
    /// The predicate used to be inlined in `AppService::toggle_aux` as
    /// `!connections.iter().any(|c| c.server_id == id)` — "is this server anywhere in the plan". That
    /// asks the wrong question, and the wrong answer was a **defect**: a server in the plan as the
    /// **Primary** was read as "already an AUX", so `+` on the Primary row *removed* the Primary, and
    /// when the Primary was the only connection it stopped the runtime. The right question is about
    /// the **role**, and putting it here makes it a pure function of the plan — testable without a
    /// runtime, which is what the defect deserved and did not have.
    ///
    /// The three answers are mutually exclusive and total: a server holds at most one AUX entry
    /// ([`Self::normalize`] keeps the role zero-or-once), so `Remove` names the one entry there is.
    #[must_use]
    pub fn aux_key_intent(&self, server_id: ServerId) -> AuxKeyIntent {
        if let Some(index) = self
            .connections
            .iter()
            .position(|conn| conn.server_id == server_id && !conn.primary)
        {
            return AuxKeyIntent::Remove { index };
        }
        if self
            .connections
            .iter()
            .any(|conn| conn.server_id == server_id && conn.primary)
        {
            return AuxKeyIntent::RefusePrimaryRole;
        }
        AuxKeyIntent::Add
    }
}

/// What the AUX key means for one server (chain handbook §7.5 M-9).
///
/// The three states the key can be in, and the reason the question is about the **role** rather than
/// about membership: a server may hold the Primary role, and it is not therefore an AUX.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AuxKeyIntent {
    /// The server holds no AUX entry: the key adds one.
    Add,
    /// The server already holds an AUX entry, at this position in the plan: the key removes it.
    ///
    /// The position rather than a bare flag, because removal is what the caller does with it and
    /// re-deriving it at the call site would be a second copy of this predicate. It is valid for the
    /// plan this was asked of — the caller holds that plan for the duration.
    Remove {
        /// The index of the AUX entry, in [`DesiredRuntime::connections`].
        index: usize,
    },
    /// The server holds the Primary role and no AUX entry: the key is refused.
    ///
    /// A server cannot hold both roles at once: the compiled plan is keyed by `ServerId` and the WARP
    /// sidecar is keyed by the node id, so one server cannot carry two configurations. The refusal
    /// names that rule instead of performing the removal the old predicate produced.
    RefusePrimaryRole,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AppliedConnection {
    pub server_id: ServerId,
    pub socks_addr: SocketAddr,
    pub primary: bool,
    pub share_lan: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct SlotStates {
    pub primary: RuntimeStatus,
    pub tun: RuntimeStatus,
    pub aux: RuntimeStatus,
    /// The zapret raw-tier plane (§11.1). It is `Stopped` whenever no strategy is active, which is
    /// the normal state of an installation that never used the zapret track.
    pub zapret: RuntimeStatus,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AppliedRuntime {
    pub generation: u64,
    pub plan_hash: Option<String>,
    pub status: RuntimeStatus,
    pub connections: Vec<AppliedConnection>,
    pub slots: SlotStates,
    pub last_error: Option<crate::PublicError>,
    /// The chain fact (`CD-02`). Set only when the applied Primary carries `chain-in`.
    #[serde(default)]
    pub chain: Option<AppliedChain>,
}

impl Default for AppliedRuntime {
    fn default() -> Self {
        Self {
            generation: 0,
            plan_hash: None,
            status: RuntimeStatus::Stopped,
            connections: Vec::new(),
            slots: SlotStates::default(),
            last_error: None,
            chain: None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ObservedSlot {
    pub slot: RuntimeSlot,
    pub pid: Option<u32>,
    pub ready: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ObservedRuntime {
    pub owner: RuntimeOwner,
    pub slots: Vec<ObservedSlot>,
    pub ports: Vec<SocketAddr>,
    pub foreign_process_detected: bool,
}

impl Default for ObservedRuntime {
    fn default() -> Self {
        Self {
            owner: RuntimeOwner::None,
            slots: Vec::new(),
            ports: Vec::new(),
            foreign_process_detected: false,
        }
    }
}

/// One independently supervised runtime plane.
///
/// Base Handbook §25 rule 13 fixes three planes (Primary, TUN, AUX). The Zapret Handbook §11.1 adds a
/// fifth: the raw-tier packet engine, which owns no socket and no port because `WinDivert`, `NFQUEUE`
/// and `pf` operate below the layer at which "a proxy port" exists. Its only interaction with the
/// other planes is mutual exclusion against TUN (§1 п.11), and that is deliberately *not* expressed
/// here — this type names the slot, not the conflict.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RuntimeSlot {
    Primary,
    Tun,
    Aux,
    Zapret,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct RuntimeSnapshot {
    pub desired: Option<DesiredRuntime>,
    pub applied: AppliedRuntime,
    pub observed: ObservedRuntime,
    /// The chain state the UI and the API read (`§4.2`). Secret-free by construction.
    #[serde(default)]
    pub chain: ChainSnapshot,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SystemProxyStatus {
    Disabled,
    Enabled,
    ExternallyModified,
    Unsupported,
    Error,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SystemProxySnapshot {
    pub status: SystemProxyStatus,
    pub endpoint: Option<SocketAddr>,
    pub message: Option<String>,
}

impl Default for SystemProxySnapshot {
    fn default() -> Self {
        Self {
            status: SystemProxyStatus::Disabled,
            endpoint: None,
            message: None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{GroupId, ProfileId, ServerId};

    fn connection(primary: bool) -> RuntimeConnection {
        RuntimeConnection {
            group_id: GroupId::new(),
            server_id: ServerId::new(),
            profile_id: ProfileId::new(),
            socks_port: None,
            primary,
            share_lan: false,
        }
    }

    fn plan(connections: Vec<RuntimeConnection>) -> DesiredRuntime {
        DesiredRuntime {
            generation: 1,
            profile_id: ProfileId::new(),
            socks_enabled: true,
            tun_enabled: false,
            tun_aux_port: None,
            connections,
            chain: None,
        }
    }

    /// The state the old `normalize` could not represent: channels are up and none of them is the
    /// Primary. It must survive normalization **without** promoting one of them — the reported defect
    /// was exactly such a promotion happening behind the user's back.
    #[test]
    fn an_aux_only_set_keeps_no_primary() {
        let normalized = plan(vec![connection(false), connection(false)])
            .normalize()
            .expect("an AUX-only set is valid");
        assert!(!normalized.has_primary());
        assert!(normalized.primary().is_none());
        assert_eq!(normalized.aux().count(), 2);
        assert!(normalized.connections.iter().all(|conn| !conn.primary));
    }

    /// When a member does carry the role it is moved to the front and is the only one flagged, which
    /// is the guarantee every `connections[0]`-shaped reader relies on.
    #[test]
    fn a_primary_is_moved_first_and_is_the_only_flag() {
        let normalized = plan(vec![connection(false), connection(true), connection(false)])
            .normalize()
            .expect("a set with a Primary is valid");
        assert!(normalized.connections[0].primary);
        assert_eq!(
            normalized.connections.iter().filter(|c| c.primary).count(),
            1
        );
        assert_eq!(normalized.aux().count(), 2);
    }

    /// The ceiling follows the block: one Primary plus [`crate::ports::AUX_SLOTS`] auxiliaries is the
    /// widest plan, and a plan with no Primary has one fewer member, not the same count.
    #[test]
    fn the_ceiling_is_one_primary_plus_the_aux_block() {
        let mut full = vec![connection(true)];
        full.extend((0..crate::ports::AUX_SLOTS).map(|_| connection(false)));
        assert!(plan(full).normalize().is_ok());

        let mut aux_only: Vec<RuntimeConnection> = (0..crate::ports::AUX_SLOTS)
            .map(|_| connection(false))
            .collect();
        assert!(plan(aux_only.clone()).normalize().is_ok());
        aux_only.push(connection(false));
        assert!(plan(aux_only).normalize().is_err());
    }

    /// `CD-01`/`R11`: the chain session is not persisted and its password is not serialised. The
    /// store writes the whole `DesiredRuntime` to `runtime_state.desired_json`, so this is the
    /// guarantee that the session stays in memory only and that a restart starts chain off (`S-K`).
    #[test]
    fn a_chain_session_is_not_serialised_and_does_not_survive_a_round_trip() {
        use crate::chain::ChainSession;
        use crate::server::SecretString;
        let mut desired = plan(vec![connection(true)]);
        desired.chain = Some(ChainSession {
            port: 20_417,
            password: SecretString::new("session-secret"),
            generation: 4,
        });
        let json = serde_json::to_string(&desired).expect("serialise");
        assert!(
            !json.contains("session-secret"),
            "the password leaked: {json}"
        );
        assert!(!json.contains("20417"), "the port leaked: {json}");
        let restored: DesiredRuntime = serde_json::from_str(&json).expect("deserialise");
        assert!(
            restored.chain.is_none(),
            "intent must not survive a round trip (`CD-01`)"
        );
    }

    /// A plan that turns SOCKS off keeps nothing: the role is not a way to survive a shutdown.
    #[test]
    fn disabling_socks_clears_every_connection() {
        let mut desired = plan(vec![connection(true), connection(false)]);
        desired.socks_enabled = false;
        let normalized = desired.normalize().expect("a stopped plan is valid");
        assert!(normalized.connections.is_empty());
        assert!(!normalized.tun_enabled);
    }

    // ── the AUX key's intent (§7.5 M-9) ──────────────────────────────────────────────────────────

    /// A connection for a **named** server, so the predicate can be asked about a row rather than
    /// about "a row".
    fn connection_for(server_id: ServerId, primary: bool) -> RuntimeConnection {
        RuntimeConnection {
            group_id: GroupId::new(),
            server_id,
            profile_id: ProfileId::new(),
            socks_port: None,
            primary,
            share_lan: false,
        }
    }

    /// A server that holds the **Primary** role is **refused**, and — the whole point — is **not** read
    /// as an AUX that can be removed.
    ///
    /// This is the defect, pinned at its root. The old predicate asked "is this server in the plan",
    /// answered `true` for the Primary, and the caller therefore *removed* it: `+` on the Primary row
    /// tore the Primary down, and when it was the only connection it stopped the runtime. The
    /// assertion that matters is `RefusePrimaryRole` and not `Remove` — a regression to the old
    /// behaviour fails here rather than in a hand-driven session.
    #[test]
    fn the_aux_key_refuses_a_server_that_holds_the_primary_role() {
        let primary = ServerId::new();
        let desired = plan(vec![connection_for(primary, true)]);
        assert_eq!(
            desired.aux_key_intent(primary),
            AuxKeyIntent::RefusePrimaryRole,
            "the Primary is not an AUX, so the key cannot be a removal"
        );
    }

    /// A server that is not in the plan at all is an add, which is the ordinary case and the one the
    /// refusal above must not swallow.
    #[test]
    fn the_aux_key_adds_a_server_the_plan_does_not_hold() {
        let desired = plan(vec![connection_for(ServerId::new(), true)]);
        assert_eq!(desired.aux_key_intent(ServerId::new()), AuxKeyIntent::Add);
    }

    /// A server that holds an AUX entry is a removal, and the answer names **which** entry — the one
    /// the caller has to take out of the plan.
    #[test]
    fn the_aux_key_removes_an_existing_aux_and_names_its_position() {
        let primary = ServerId::new();
        let member = ServerId::new();
        let desired = plan(vec![
            connection_for(primary, true),
            connection_for(member, false),
        ]);
        assert_eq!(
            desired.aux_key_intent(member),
            AuxKeyIntent::Remove { index: 1 }
        );
        // And the Primary is still refused on the very same plan, so the two answers do not depend on
        // each other's absence.
        assert_eq!(
            desired.aux_key_intent(primary),
            AuxKeyIntent::RefusePrimaryRole
        );
    }

    /// An AUX-only plan: the key removes the member it names and adds any other. This is the plan
    /// `normalize` could not represent before iteration 43, and the predicate has to work on it.
    #[test]
    fn the_aux_key_works_on_a_plan_with_no_primary() {
        let member = ServerId::new();
        let desired = plan(vec![connection_for(member, false)]);
        assert_eq!(
            desired.aux_key_intent(member),
            AuxKeyIntent::Remove { index: 0 }
        );
        assert_eq!(desired.aux_key_intent(ServerId::new()), AuxKeyIntent::Add);
    }

    // ── The TUN's target (`ADR-0169`) ────────────────────────────────────────────────────────────

    /// A plan whose TUN exits through the AUX on `port`.
    fn plan_with_aux_tun(port: u16) -> DesiredRuntime {
        let mut member = connection(false);
        member.socks_port = Some(port);
        DesiredRuntime {
            tun_enabled: true,
            tun_aux_port: Some(port),
            ..plan(vec![connection(true), member])
        }
    }

    /// The ordinary case: the target is a member of the plan, so `normalize` leaves the pair alone
    /// and both readers answer.
    #[test]
    fn an_aux_tun_target_survives_when_its_channel_is_a_member() {
        let normalized = plan_with_aux_tun(2083)
            .normalize()
            .expect("a plan with an AUX TUN is valid");
        assert!(normalized.tun_enabled);
        assert_eq!(normalized.tun_aux_target(), Some(2083));
        assert_eq!(
            normalized.tun_aux_connection().map(|conn| conn.server_id),
            normalized.connections.get(1).map(|conn| conn.server_id),
            "the connection behind the target is the member that holds the port"
        );
    }

    /// The gesture the maintainer named: `shift+<n>` removes the **only** member on the TUN's port,
    /// so nothing is left behind it. The TUN must come down with its channel — a capture whose exit
    /// has no listener is not a state this model can hold.
    #[test]
    fn an_aux_tun_comes_down_when_its_channel_is_removed() {
        let mut desired = plan_with_aux_tun(2083);
        desired.connections.retain(|conn| conn.primary);
        let normalized = desired.normalize().expect("the Primary is still a member");
        assert!(!normalized.tun_enabled, "the TUN has no exit left");
        assert_eq!(normalized.tun_aux_port, None);
        assert_eq!(normalized.tun_aux_target(), None);
    }

    /// The other half of the same gesture: the port is still occupied — by **another** server, which
    /// is what `shift+<n>` on a different row produces — so the TUN stays up and now exits through the
    /// new member. This is the switch the maintainer asked not to break.
    #[test]
    fn an_aux_tun_survives_a_switch_onto_the_same_port() {
        let mut desired = plan_with_aux_tun(2083);
        let mut replacement = connection(false);
        // `shift+<n>` pushes the incoming server **on the pinned port**, which is the whole reason the
        // target is a port: the member changes, the channel does not.
        replacement.socks_port = Some(2083);
        let replacement_id = replacement.server_id;
        desired.connections[1] = replacement;
        let normalized = desired.normalize().expect("still a valid plan");
        assert!(normalized.tun_enabled);
        assert_eq!(normalized.tun_aux_target(), Some(2083));
        assert_eq!(
            normalized.tun_aux_connection().map(|conn| conn.server_id),
            Some(replacement_id)
        );
    }

    /// A plan that says "TUN on" with no target is a Primary TUN, which is what every plan written
    /// before this field existed meant. `normalize` must not invent a target for it.
    #[test]
    fn a_tun_without_a_target_is_a_primary_tun() {
        let mut desired = plan(vec![connection(true), connection(false)]);
        desired.tun_enabled = true;
        let normalized = desired.normalize().expect("valid");
        assert!(normalized.tun_enabled);
        assert_eq!(normalized.tun_aux_port, None);
        assert_eq!(normalized.tun_aux_target(), None);
    }

    /// A target with the TUN switched off is a leftover, not a request: the pair is written by
    /// `toggle_tun` and a plan that says "off" must not carry where it *was*.
    #[test]
    fn a_target_without_the_tun_is_cleared() {
        let mut desired = plan_with_aux_tun(2083);
        desired.tun_enabled = false;
        let normalized = desired.normalize().expect("valid");
        assert_eq!(normalized.tun_aux_port, None);
        assert!(!normalized.tun_enabled);
    }

    /// `socks_enabled = false` clears the whole plane, target included — the rule the flag already
    /// had for `tun_enabled` alone. Note the flag's own precedence: TUN forces SOCKS **on**, so the
    /// only plan that reaches this branch is one where both are off and a stale target was left
    /// behind, which is exactly the shape a hand-edited or migrated row can have.
    #[test]
    fn switching_socks_off_clears_the_target_too() {
        let mut desired = plan_with_aux_tun(2083);
        desired.tun_enabled = false;
        desired.socks_enabled = false;
        let normalized = desired.normalize().expect("an empty plan is valid");
        assert!(!normalized.tun_enabled);
        assert_eq!(normalized.tun_aux_port, None);
        assert!(normalized.connections.is_empty());
    }
}
