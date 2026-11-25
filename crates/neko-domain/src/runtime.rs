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
mod tests;
