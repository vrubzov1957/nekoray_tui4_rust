use crate::chain::{AppliedChain, ChainSession, ChainSnapshot};
use crate::{GroupId, ProfileId, ServerId};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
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
    /// The **public** SOCKS port of the AUX channel this member enters through, when it is a
    /// third-level member (`Primary → AUX → AUXM`).
    ///
    /// # Why a port and not a `ServerId`
    ///
    /// The third level enters through a *channel*, and `shift+<n>` on another server row replaces the
    /// occupant of that channel without renaming it (`ADR-0169` made the same choice for the TUN's
    /// target). A reference by server id would go stale the moment the AUX is replaced — and replacing
    /// the AUX while keeping its third level is exactly the gesture the maintainer described.
    ///
    /// `None` is the ordinary case: the Primary and a second-level AUX both have no parent. The role
    /// is inferred — `primary` first, `parent_port` second — rather than stored as a third enum,
    /// because `primary` is already a field every reader understands and the two are mutually
    /// exclusive (`normalize` refuses a member that claims both).
    ///
    /// `#[serde(default)]` because the field is newer than the rows that carry a plan: an earlier
    /// build's `runtime_state.desired_json` has no third level, and its absence is the correct
    /// meaning. `skip_serializing_if` keeps an ordinary plan byte-identical to what it was.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent_port: Option<u16>,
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
    /// # The ceilings are the two port runs
    ///
    /// A plan may hold at most one Primary, [`crate::ports::AUX_SLOTS`] second-level channels and
    /// [`crate::ports::MEGA_SLOTS`] third-level members — one member per port in each run. The old
    /// flat `> 16` check let a plan with no Primary hold sixteen AUX connections and bind a sixteenth
    /// port the block does not have; the check is against the blocks, so the model and the port
    /// namespace cannot disagree.
    ///
    /// # The third level is a tree of depth exactly two
    ///
    /// A member with `parent_port` enters through a **first-level** AUX channel and nothing else. The
    /// engine does not enforce this (`sing-box check` accepted a self-referential `detour` in the
    /// research stand), so the depth is a model invariant: a parent may not itself be a third-level
    /// member, and a third-level member may not hold the Primary role. A plan that says otherwise is
    /// refused rather than compiled into a loop.
    ///
    /// # A third level without chain intent is not a plan
    ///
    /// `chain` is `#[serde(skip)]` (`CD-01`), so a plan restored after a restart has `chain == None`
    /// while its connections may still name a parent. Keeping them would start each third level as a
    /// **direct** listener on its `308n` port — the leak the chain track exists to prevent (`R2`).
    /// When intent is absent they are removed, and the TUN that named one of their ports follows the
    /// existing "the channel is gone" rule below.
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
        // Fail closed (`R2`): a third level is a promise about where traffic enters, and the promise
        // lives in a session that is deliberately not persisted (`CD-01`). Without it the member is
        // not a third level any more, and keeping its listener would turn it into a direct channel.
        if self.chain.is_none() {
            self.connections.retain(|conn| conn.parent_port.is_none());
            if self.connections.is_empty() {
                return Err("runtime requires at least one connection");
            }
        }
        // The two roles are mutually exclusive: a member cannot enter through itself. The flag is
        // recomputed below, so catching this here is what keeps the recomputation from silently
        // turning a contradictory member into a valid-looking one.
        if self
            .connections
            .iter()
            .any(|conn| conn.primary && conn.parent_port.is_some())
        {
            return Err("a third-level member cannot hold the Primary role");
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
        for (index, conn) in self.connections.iter_mut().enumerate() {
            conn.primary = has_primary && index == 0;
        }
        let aux_count = self
            .connections
            .iter()
            .filter(|conn| !conn.primary && conn.parent_port.is_none())
            .count();
        if aux_count > usize::from(crate::ports::AUX_SLOTS) {
            return Err("too many AUX connections for the port block");
        }
        let mega_count = self
            .connections
            .iter()
            .filter(|conn| conn.parent_port.is_some())
            .count();
        if mega_count > usize::from(crate::ports::MEGA_SLOTS) {
            return Err("too many mega-chain connections for the port block");
        }
        // One server, one role. Until the third level existed the key handlers were the only place
        // this was enforced; a duplicate now means one `ServerId` compiled into two processes and a
        // WARP sidecar chosen for both, so the model refuses it.
        let mut seen = HashSet::with_capacity(self.connections.len());
        if self
            .connections
            .iter()
            .any(|conn| !seen.insert(conn.server_id))
        {
            return Err("a server holds more than one role in the plan");
        }
        // Depth two: a parent is a first-level AUX, never another third-level member.
        for conn in &self.connections {
            let Some(parent) = conn.parent_port else {
                continue;
            };
            if self
                .connections
                .iter()
                .any(|other| other.parent_port.is_some() && other.socks_port == Some(parent))
            {
                return Err("a third-level member cannot be another member's parent");
            }
        }
        // A parent that is already addressable must exist. When some first-level channels have no port
        // yet the question cannot be answered here — the coordinator assigns ports after `normalize`
        // — so it is deferred rather than guessed, and `apply` re-asks it once the plan is complete.
        let aux_ports: Vec<u16> = self
            .connections
            .iter()
            .filter(|conn| !conn.primary && conn.parent_port.is_none())
            .filter_map(|conn| conn.socks_port)
            .collect();
        let every_aux_has_a_port = self
            .connections
            .iter()
            .filter(|conn| !conn.primary && conn.parent_port.is_none())
            .all(|conn| conn.socks_port.is_some());
        if every_aux_has_a_port {
            for conn in &self.connections {
                if let Some(parent) = conn.parent_port
                    && !aux_ports.contains(&parent)
                {
                    return Err("a third-level member's parent is not an AUX channel");
                }
            }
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

    /// The **second-level** AUX members, in order.
    ///
    /// The complement of [`Self::primary`] *within the first level*: a third-level member is not an
    /// AUX channel, and counting it as one would both inflate the footer's `N` and widen the AUX
    /// ceiling. The distinction is `parent_port`, not position — the same reason the role is read by
    /// the flag rather than by `connections[0]`.
    pub fn aux(&self) -> impl Iterator<Item = &RuntimeConnection> {
        self.connections
            .iter()
            .filter(|conn| !conn.primary && conn.parent_port.is_none())
    }

    /// The **third-level** members, in plan order.
    ///
    /// Every member that names a parent, whatever its `socks_port` currently is: the port is assigned
    /// later by the coordinator, and a member does not stop being a third level because its port is
    /// not known yet.
    pub fn mega(&self) -> impl Iterator<Item = &RuntimeConnection> {
        self.connections
            .iter()
            .filter(|conn| conn.parent_port.is_some())
    }

    /// The third-level member listening on `port`, if any.
    ///
    /// The port is the channel's identity (`DesiredRuntime.tun_aux_port` makes the same choice), so
    /// answering "what is on `3081`" is a lookup rather than a scan for a server or a slot number.
    /// Control uses it to decide whether `shift+<n>` adds a chain or rebuilds the one already there.
    #[must_use]
    pub fn mega_occupant(&self, port: u16) -> Option<&RuntimeConnection> {
        self.connections
            .iter()
            .find(|conn| conn.parent_port.is_some() && conn.socks_port == Some(port))
    }

    /// The third-level chains that enter through the AUX channel on `parent_port`.
    ///
    /// The preview a replacement needs (`ADR-0242`): replacing the AUX node does **not** dismantle its
    /// children — they enter by port, and the port keeps its number — so the interface can say that
    /// the chain will be rebuilt against the new node rather than lost. An empty iterator is the
    /// ordinary case.
    pub fn mega_children(&self, parent_port: u16) -> impl Iterator<Item = &RuntimeConnection> {
        self.connections
            .iter()
            .filter(move |conn| conn.parent_port == Some(parent_port))
    }

    /// The first third-level port the plan does not already hold, for a child added without one.
    ///
    /// Used by the layer restore and by a hand-built plan; the gestures name the port themselves
    /// (`shift+<n>`) and never call this. `base` is the configured base, because the third-level run
    /// belongs to the installation rather than to the Primary's possibly-shifted port (`ADR-0238`).
    #[must_use]
    pub fn first_free_mega_port(&self, base: u16) -> Option<u16> {
        (1..=crate::ports::MEGA_SLOTS)
            .filter_map(|slot| crate::ports::mega_port(base, slot))
            .find(|port| {
                !self
                    .connections
                    .iter()
                    .any(|conn| conn.socks_port == Some(*port))
            })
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
        if self
            .connections
            .iter()
            .any(|conn| conn.server_id == server_id && conn.primary)
        {
            return AuxKeyIntent::RefusePrimaryRole;
        }
        if self
            .connections
            .iter()
            .any(|conn| conn.server_id == server_id && conn.parent_port.is_some())
        {
            return AuxKeyIntent::RefuseMegaRole;
        }
        if let Some(index) = self.connections.iter().position(|conn| {
            conn.server_id == server_id && !conn.primary && conn.parent_port.is_none()
        }) {
            return AuxKeyIntent::Remove { index };
        }
        AuxKeyIntent::Add
    }

    /// What the **mega key** (`shift+<n>` while the third level is being managed) means for
    /// `server_id`, entering through the AUX channel on `parent_port` and listening on `target_port`.
    ///
    /// # The three gestures, and why they are one function
    ///
    /// The maintainer described `shift+<n>` in management mode as "the AUX key, for the third level":
    ///
    /// * the row is already this parent's child on that port → **remove** it;
    /// * the row is a third-level member somewhere else → **move** it here (and, if the target port is
    ///   occupied, replace the chain that is there: `mega_occupant` names it);
    /// * the row is not a third-level member, and the port is occupied by another server →
    ///   **replace** that chain with this row — the same "repoint the channel" gesture the AUX key
    ///   makes, and the reason the parent is named by port rather than by server;
    /// * otherwise → **add**.
    ///
    /// The answers are exclusive, and the caller composes the confirmation from them. Asking the
    /// question here rather than at the key's call site is what keeps the two gestures from drifting
    /// (`R12`): the AUX key and the mega key are the same question about two role sets.
    ///
    /// A server that holds the Primary or an AUX role is refused: one server cannot be compiled into
    /// two processes, and a second-level channel is not a third-level member. A parent that is not a
    /// first-level AUX channel of this plan is refused too — the key must not be able to invent a
    /// parent that has no listener.
    #[must_use]
    pub fn mega_key_intent(
        &self,
        parent_port: u16,
        target_port: u16,
        server_id: ServerId,
    ) -> MegaKeyIntent {
        let parent_exists = self.connections.iter().any(|conn| {
            !conn.primary && conn.parent_port.is_none() && conn.socks_port == Some(parent_port)
        });
        if !parent_exists {
            return MegaKeyIntent::RefuseParentMissing;
        }
        if self
            .connections
            .iter()
            .any(|conn| conn.server_id == server_id && conn.primary)
        {
            return MegaKeyIntent::RefusePrimaryRole;
        }
        if self
            .connections
            .iter()
            .any(|conn| conn.server_id == server_id && !conn.primary && conn.parent_port.is_none())
        {
            return MegaKeyIntent::RefuseAuxRole;
        }
        if let Some(index) = self
            .connections
            .iter()
            .position(|conn| conn.server_id == server_id && conn.parent_port.is_some())
        {
            let same_channel = self.connections[index].parent_port == Some(parent_port)
                && self.connections[index].socks_port == Some(target_port);
            return if same_channel {
                MegaKeyIntent::Remove { index }
            } else {
                MegaKeyIntent::Move { index }
            };
        }
        if let Some(index) = self
            .connections
            .iter()
            .position(|conn| conn.parent_port.is_some() && conn.socks_port == Some(target_port))
        {
            return MegaKeyIntent::Replace { index };
        }
        MegaKeyIntent::Add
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
    /// The server is a **third-level** member. The AUX key does not remove it: a third level is a
    /// chain, not a channel, and the gesture that owns it is the mega key. Removing it here would make
    /// the AUX key silently dismantle a working chain.
    RefuseMegaRole,
}

/// What the mega key (`shift+<n>` while managing a parent AUX) means for one server.
///
/// The mega key is the AUX key one level down: it adds, removes, moves or rebuilds a third-level
/// chain, and the answers mirror [`AuxKeyIntent`] with one addition — [`Self::Replace`], because a
/// third level's identity is its **port** and the row under the cursor may be a different server
/// from the chain already listening there.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MegaKeyIntent {
    /// The server holds no third-level entry and the target port is free: the key adds one.
    Add,
    /// The server is this parent's child on the target port: the key removes it.
    ///
    /// The position rather than a bare flag, for the same reason [`AuxKeyIntent::Remove`] carries it:
    /// removal is what the caller does with the answer.
    Remove {
        /// The index of the entry, in [`DesiredRuntime::connections`].
        index: usize,
    },
    /// The server is a third-level member of another parent or on another port: the key moves it
    /// here.
    ///
    /// When `mega_occupant(target_port)` also answers, the caller asks one combined confirmation:
    /// the move and the rebuild are one gesture, and the occupant is displaced by it.
    Move {
        /// The index of the entry the server already holds, in [`DesiredRuntime::connections`].
        index: usize,
    },
    /// The target port holds another server's chain: the key rebuilds it with this server.
    ///
    /// This is the maintainer's `shift+1` on another row: the port is the identity of the channel, and
    /// a chain there is replaced rather than refused. The displaced entry is named so the caller can
    /// warn before it acts.
    Replace {
        /// The index of the displaced entry, in [`DesiredRuntime::connections`].
        index: usize,
    },
    /// The server holds the Primary role and cannot also be a third level.
    RefusePrimaryRole,
    /// The server holds a second-level AUX role; one server holds one role.
    RefuseAuxRole,
    /// `parent_port` is not a first-level AUX channel of this plan, so there is no hop to enter
    /// through.
    RefuseParentMissing,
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
    /// The **third-level** planes (`Primary → AUX → AUXM`, `ADR-0240`).
    ///
    /// One aggregate rather than a status per chain: the chains are processes, and a caller that
    /// needs to know *which* one is up reads [`crate::ChainSnapshot::mega`], which names each applied
    /// chain by its channels. The aggregate is `Running` when every planned chain is running,
    /// `Degraded` when some are, and `Failed` when none is — the footer's `(N+M)` counts members, not
    /// this field.
    ///
    /// `#[serde(default)]` because the field is newer than the snapshots that carry it; an older
    /// daemon has no third level and its absence means `Stopped`.
    #[serde(default)]
    pub mega: RuntimeStatus,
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
///
/// `Mega` is the **third-level** plane (`ADR-0240`): one process per chain. Unlike the other
/// variants it can hold several live slots at once, so a reader that needs to tell them apart must
/// use the plan's or the snapshot's channel ports rather than the slot alone.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RuntimeSlot {
    Primary,
    Tun,
    Aux,
    Mega,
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
    use crate::chain::ChainSession;
    use crate::server::SecretString;
    use crate::{GroupId, ProfileId, ServerId};

    fn connection(primary: bool) -> RuntimeConnection {
        RuntimeConnection {
            group_id: GroupId::new(),
            server_id: ServerId::new(),
            profile_id: ProfileId::new(),
            socks_port: None,
            primary,
            share_lan: false,
            parent_port: None,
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
            parent_port: None,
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

    // ── the third level (`Primary → AUX → AUXM`) ────────────────────────────────────────────────

    fn session() -> ChainSession {
        ChainSession {
            port: 20_417,
            password: SecretString::new("session-secret"),
            generation: 1,
        }
    }

    /// A plan with chain intent, because a third level is only a plan while the promise holds.
    fn chained(connections: Vec<RuntimeConnection>) -> DesiredRuntime {
        DesiredRuntime {
            chain: Some(session()),
            ..plan(connections)
        }
    }

    /// One member with an explicit role, port and parent.
    fn member(
        server_id: ServerId,
        port: u16,
        primary: bool,
        parent_port: Option<u16>,
    ) -> RuntimeConnection {
        RuntimeConnection {
            group_id: GroupId::new(),
            server_id,
            profile_id: ProfileId::new(),
            socks_port: Some(port),
            primary,
            share_lan: false,
            parent_port,
        }
    }

    /// The ordinary shape: Primary on 2080, one AUX on 2081, one third level on 3081 through it.
    fn primary_aux_mega() -> (ServerId, ServerId, ServerId, DesiredRuntime) {
        let primary = ServerId::new();
        let aux = ServerId::new();
        let exit = ServerId::new();
        let desired = chained(vec![
            member(primary, 2080, true, None),
            member(aux, 2081, false, None),
            member(exit, 3081, false, Some(2081)),
        ]);
        (primary, aux, exit, desired)
    }

    /// The role iterators stop at their own level: a third level is not an AUX, so `N` in the
    /// footer cannot count it twice.
    #[test]
    fn the_role_iterators_stop_at_their_own_level() {
        let (primary, aux, exit, desired) = primary_aux_mega();
        let normalized = desired.normalize().expect("the shape is valid");
        assert_eq!(
            normalized.primary().map(|conn| conn.server_id),
            Some(primary)
        );
        assert_eq!(
            normalized
                .aux()
                .map(|conn| conn.server_id)
                .collect::<Vec<_>>(),
            vec![aux]
        );
        assert_eq!(
            normalized
                .mega()
                .map(|conn| conn.server_id)
                .collect::<Vec<_>>(),
            vec![exit]
        );
    }

    /// `CD-01` is why the third level fails closed. Intent is not persisted, so a restart
    /// deserialises `chain = None`; keeping the member would start it as a direct listener on 3081.
    #[test]
    fn a_third_level_is_dropped_when_chain_intent_is_absent() {
        let (_, _, _, mut desired) = primary_aux_mega();
        desired.chain = None;
        let normalized = desired.normalize().expect("the two first levels remain");
        assert_eq!(
            normalized.mega().count(),
            0,
            "no third level without a chain"
        );
        assert_eq!(normalized.aux().count(), 1);
        assert!(
            normalized
                .connections
                .iter()
                .all(|conn| conn.parent_port.is_none())
        );
    }

    /// And the converse: with intent present, nothing is dropped.
    #[test]
    fn a_third_level_survives_when_chain_intent_is_present() {
        let (_, _, exit, desired) = primary_aux_mega();
        let normalized = desired.normalize().expect("the shape is valid");
        assert_eq!(normalized.mega().count(), 1);
        assert_eq!(
            normalized.mega().next().map(|conn| conn.server_id),
            Some(exit)
        );
    }

    /// A member cannot enter through itself: the flag and the parent are mutually exclusive, and the
    /// model refuses instead of silently choosing one.
    #[test]
    fn a_third_level_cannot_hold_the_primary_role() {
        let desired = chained(vec![member(ServerId::new(), 2080, true, Some(2081))]);
        assert!(desired.normalize().is_err());
    }

    /// A parent must be a first-level channel. With every AUX port known, a parent that names none
    /// of them is a chain with no hop to enter through.
    #[test]
    fn a_third_level_parent_must_be_a_first_level_aux() {
        let desired = chained(vec![
            member(ServerId::new(), 2080, true, None),
            member(ServerId::new(), 2081, false, None),
            member(ServerId::new(), 3081, false, Some(2099)),
        ]);
        assert!(desired.normalize().is_err());
    }

    /// The parent may be unanswered when the AUX has no port yet: `normalize` runs before the
    /// coordinator assigns ports, so the link is deferred rather than guessed. `apply` re-asks once
    /// the plan is complete.
    #[test]
    fn a_third_level_may_name_a_parent_whose_port_is_not_assigned_yet() {
        // The AUX has no port: the question cannot be answered here, and `normalize` must not turn
        // "not yet known" into "gone".
        let mut desired = chained(vec![
            member(ServerId::new(), 2080, true, None),
            member(ServerId::new(), 2081, false, None),
            member(ServerId::new(), 3081, false, Some(2081)),
        ]);
        desired.connections[1].socks_port = None;
        assert!(desired.normalize().is_ok());
    }

    /// Depth is exactly two. The engine accepted a self-referential `detour` in the research stand,
    /// so a third level that is itself a parent would compile into a loop.
    #[test]
    fn the_chain_is_a_tree_of_depth_two() {
        let desired = chained(vec![
            member(ServerId::new(), 2080, true, None),
            member(ServerId::new(), 2081, false, None),
            member(ServerId::new(), 3081, false, Some(2081)),
            member(ServerId::new(), 3082, false, Some(3081)),
        ]);
        assert!(desired.normalize().is_err());
    }

    /// One server, one role: a duplicate id would be compiled into two processes and one WARP
    /// sidecar would be chosen for both.
    #[test]
    fn a_server_cannot_hold_two_roles() {
        let shared = ServerId::new();
        let desired = chained(vec![
            member(ServerId::new(), 2080, true, None),
            member(shared, 2081, false, None),
            member(shared, 3081, false, Some(2081)),
        ]);
        assert!(desired.normalize().is_err());
    }

    /// The third level has its own ceiling: fifteen members fill the run, a sixteenth does not.
    #[test]
    fn the_mega_ceiling_is_the_mega_block() {
        let mut connections = vec![
            member(ServerId::new(), 2080, true, None),
            member(ServerId::new(), 2081, false, None),
        ];
        connections.extend((1..=crate::ports::MEGA_SLOTS).map(|slot| {
            member(
                ServerId::new(),
                crate::ports::mega_port(2080, slot).expect("slot is in range"),
                false,
                Some(2081),
            )
        }));
        assert!(chained(connections.clone()).normalize().is_ok());
        connections.push(member(ServerId::new(), 3096, false, Some(2081)));
        assert!(
            chained(connections).normalize().is_err(),
            "a sixteenth member has no port in the run"
        );
    }

    /// The design decision the maintainer asked for: the parent is the **port**, so replacing the
    /// server on 2081 keeps the third level, and only its owner changes.
    #[test]
    fn replacing_the_aux_server_keeps_the_third_level_on_the_same_port() {
        let (_, aux, exit, desired) = primary_aux_mega();
        let desired = desired.normalize().expect("valid");
        let mut replacement = desired.clone();
        let replacement_id = ServerId::new();
        for conn in &mut replacement.connections {
            if conn.server_id == aux {
                conn.server_id = replacement_id;
            }
        }
        let normalized = replacement.normalize().expect("the port still exists");
        let mega = normalized.mega().next().expect("the third level survived");
        assert_eq!(mega.server_id, exit);
        assert_eq!(mega.parent_port, Some(2081));
        assert_eq!(
            normalized.aux().next().map(|conn| conn.server_id),
            Some(replacement_id)
        );
    }

    /// The TUN attaches to a channel port (`ADR-0169`), and a third-level port is a channel.
    #[test]
    fn a_tun_can_exit_through_a_third_level_port() {
        let (_, _, exit, mut desired) = primary_aux_mega();
        desired.tun_enabled = true;
        desired.tun_aux_port = Some(3081);
        let normalized = desired.normalize().expect("valid");
        assert_eq!(normalized.tun_aux_target(), Some(3081));
        assert_eq!(
            normalized.tun_aux_connection().map(|conn| conn.server_id),
            Some(exit)
        );
    }

    // ── serialisation ──────────────────────────────────────────────────────────────────────────

    /// A row written before the third level existed has no `parent_port`, and that means `None`.
    #[test]
    fn an_older_connection_reads_without_a_parent() {
        let json = r#"{"group_id":"00000000-0000-0000-0000-000000000001",
            "server_id":"00000000-0000-0000-0000-000000000002",
            "profile_id":"00000000-0000-0000-0000-000000000003",
            "socks_port":2081,"primary":false,"share_lan":false}"#;
        let conn: RuntimeConnection = serde_json::from_str(json).expect("an older row reads");
        assert_eq!(conn.parent_port, None);
    }

    /// An ordinary plan serialises exactly as it did: the key is absent rather than `null`, so the
    /// stored plan of a two-level installation is byte-compatible.
    #[test]
    fn an_ordinary_plan_does_not_grow_a_parent_key() {
        let desired = plan(vec![connection(true), connection(false)]);
        let json = serde_json::to_string(&desired).expect("serialise");
        assert!(!json.contains("parent_port"), "{json}");
    }

    /// And a third level round-trips with its parent port.
    #[test]
    fn a_third_level_round_trips_with_its_parent_port() {
        let (_, _, exit, desired) = primary_aux_mega();
        let json = serde_json::to_string(&desired).expect("serialise");
        let restored: DesiredRuntime = serde_json::from_str(&json).expect("deserialise");
        // The session is not persisted (`CD-01`), so the restored plan has no intent and the third
        // level is dropped by `normalize` — but the raw row still carried the parent port.
        let raw: serde_json::Value = serde_json::from_str(&json).expect("json");
        let connections = raw["connections"].as_array().expect("connections");
        let row = connections
            .iter()
            .find(|row| row["server_id"] == serde_json::json!(exit))
            .expect("the third level is in the row set");
        assert_eq!(row["parent_port"], serde_json::json!(2081));
        assert!(restored.chain.is_none());
        assert_eq!(restored.normalize().expect("valid").mega().count(), 0);
    }

    // ── the two keys ───────────────────────────────────────────────────────────────────────────

    /// `+` on a third-level row refuses: the AUX key owns the second level, and removing a chain is
    /// the mega key's gesture.
    #[test]
    fn the_aux_key_refuses_a_third_level_member() {
        let (_, _, exit, desired) = primary_aux_mega();
        let desired = desired.normalize().expect("valid");
        assert_eq!(desired.aux_key_intent(exit), AuxKeyIntent::RefuseMegaRole);
    }

    /// `shift+<n>` in management mode adds, removes, moves and rebuilds — the four gestures the
    /// maintainer described, each pinned here so the call site composes them rather than re-deciding.
    #[test]
    fn the_mega_key_has_the_four_gestures() {
        let (primary, aux, exit, desired) = primary_aux_mega();
        let desired = desired.normalize().expect("valid");
        let new_server = ServerId::new();
        assert_eq!(
            desired.mega_key_intent(2081, 3082, new_server),
            MegaKeyIntent::Add
        );
        assert_eq!(
            desired.mega_key_intent(2081, 3081, exit),
            MegaKeyIntent::Remove { index: 2 }
        );
        assert_eq!(
            desired.mega_key_intent(2081, 3082, exit),
            MegaKeyIntent::Move { index: 2 }
        );
        assert_eq!(
            desired.mega_key_intent(2081, 3081, new_server),
            MegaKeyIntent::Replace { index: 2 }
        );
        assert_eq!(
            desired.mega_key_intent(2081, 3082, primary),
            MegaKeyIntent::RefusePrimaryRole
        );
        assert_eq!(
            desired.mega_key_intent(2081, 3082, aux),
            MegaKeyIntent::RefuseAuxRole
        );
        assert_eq!(
            desired.mega_key_intent(2082, 3082, new_server),
            MegaKeyIntent::RefuseParentMissing
        );
    }

    /// The channel lookup control uses to warn about a replace: the member listening on the port,
    /// not the server the cursor is on.
    #[test]
    fn the_occupant_of_a_mega_port_is_the_member_that_owns_it() {
        let (_, _, exit, desired) = primary_aux_mega();
        let desired = desired.normalize().expect("valid");
        assert_eq!(
            desired.mega_occupant(3081).map(|conn| conn.server_id),
            Some(exit)
        );
        assert!(desired.mega_occupant(3082).is_none());
    }

    /// The composite the maintainer described: the exit row is a child of **another** AUX, and the
    /// target port holds yet another chain. Both facts are answered, so control can ask one combined
    /// confirmation instead of silently displacing either.
    #[test]
    fn a_move_onto_an_occupied_port_reports_both_facts() {
        let primary = ServerId::new();
        let aux_a = ServerId::new();
        let aux_b = ServerId::new();
        let exit = ServerId::new();
        let other = ServerId::new();
        let desired = chained(vec![
            member(primary, 2080, true, None),
            member(aux_a, 2081, false, None),
            member(aux_b, 2082, false, None),
            member(exit, 3082, false, Some(2082)),
            member(other, 3081, false, Some(2081)),
        ])
        .normalize()
        .expect("valid");
        assert_eq!(
            desired.mega_key_intent(2081, 3081, exit),
            MegaKeyIntent::Move { index: 3 }
        );
        assert_eq!(
            desired.mega_occupant(3081).map(|conn| conn.server_id),
            Some(other)
        );
    }

    // ── the third-level plane's status (`ADR-0240`) ─────────────────────────────────────────────

    /// A snapshot written before the third level existed has no `mega` slot state, and its absence
    /// means "no chains", not a missing field.
    #[test]
    fn an_older_slot_states_reads_as_no_third_level() {
        let json = r#"{"primary":"running","tun":"stopped","aux":"running","zapret":"stopped"}"#;
        let slots: SlotStates = serde_json::from_str(json).expect("an older snapshot reads");
        assert_eq!(slots.mega, RuntimeStatus::Stopped);
        assert_eq!(slots.aux, RuntimeStatus::Running);
    }

    /// The slot is part of the journal and the snapshot, so its wire spelling is a contract.
    #[test]
    fn the_third_level_slot_is_spelled_mega() {
        let json = serde_json::to_string(&RuntimeSlot::Mega).expect("serialise");
        assert_eq!(json, "\"mega\"");
        let restored: RuntimeSlot = serde_json::from_str(&json).expect("deserialise");
        assert_eq!(restored, RuntimeSlot::Mega);
    }

    /// Replacing an AUX keeps its children: the query the interface needs before it asks, and the
    /// reason the chain is rebuilt rather than lost (`ADR-0242`).
    #[test]
    fn the_children_of_a_channel_are_named_by_its_port() {
        let (primary, aux, child_a, child_b, other) = (
            ServerId::new(),
            ServerId::new(),
            ServerId::new(),
            ServerId::new(),
            ServerId::new(),
        );
        let desired = chained(vec![
            member(primary, 2080, true, None),
            member(aux, 2082, false, None),
            member(child_a, 3081, false, Some(2082)),
            member(child_b, 3083, false, Some(2082)),
            member(other, 3082, false, Some(2081)),
        ]);
        let children = desired
            .mega_children(2082)
            .map(|conn| conn.server_id)
            .collect::<Vec<_>>();
        assert_eq!(children, vec![child_a, child_b]);
        assert_eq!(desired.mega_children(2081).count(), 1);
        assert_eq!(desired.mega_children(2080).count(), 0);
    }

    /// A child added without a number lands on the first third-level port the plan does not hold —
    /// and never on an AUX slot.
    #[test]
    fn the_first_free_third_level_port_skips_what_the_plan_holds() {
        let (primary, aux, exit) = (ServerId::new(), ServerId::new(), ServerId::new());
        let desired = chained(vec![
            member(primary, 2080, true, None),
            member(aux, 2081, false, None),
            member(exit, 3081, false, Some(2081)),
        ]);
        assert_eq!(
            desired.first_free_mega_port(2080),
            crate::ports::mega_port(2080, 2)
        );
        let full = chained(vec![]);
        assert_eq!(
            full.first_free_mega_port(2080),
            crate::ports::mega_port(2080, 1)
        );
    }
}
