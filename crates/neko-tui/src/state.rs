use crate::chain_view::{ChainIntercept, ChainPrompt};
use neko_domain::{
    AppliedConnection, AppliedRuntime, BackendMode, GroupId, GroupSummary, Profile, ProfileId,
    PublicLogEntry, RuleId, RuntimeFlowSummary, RuntimeSlot, RuntimeSnapshot, RuntimeStatus,
    ServerId, ServerLive, ServerSummary, ServiceSnapshot, SourceKind, SplitRule, StatusSnapshot,
    Subscription, SystemProxyStatus, TestOutcome, TrafficPoint, ZapretEngineSnapshot,
    ZapretEngineStatus, ZapretStrategyId, ZapretStrategySummary, ZapretTestDegree,
};
use std::{
    cmp::Ordering,
    collections::{HashMap, HashSet, VecDeque},
    time::{Duration, Instant},
};

pub const TRAFFIC_HISTORY_LIMIT: usize = 600;
pub const FOOTER_EVENT_TTL: Duration = Duration::from_secs(10);

/// Compare two group names the way a reader sorts them: case-insensitively, and per character so a
/// non-ASCII name is not split mid-codepoint.
///
/// `str::cmp` is a byte comparison, which puts every uppercase name above every lowercase one —
/// `"Zeta" < "alpha"` — and that reads as a bug to anyone scanning a list. Lowercasing into a
/// temporary would fix the order and allocate twice per comparison, which over a few hundred rows is
/// thousands of short-lived strings for no reason; `flat_map(char::to_lowercase)` compares in place.
fn group_name_cmp(left: &str, right: &str) -> Ordering {
    left.chars()
        .flat_map(char::to_lowercase)
        .cmp(right.chars().flat_map(char::to_lowercase))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FocusPanel {
    Servers,
    Log,
}

/// An entry of the main table's navigation order.
///
/// The virtual member is a *reference*, not a row: it never becomes a [`GroupSummary`], is never
/// written to `catalog-v1.sqlite3`, and carries no `GroupId` (`zapret-open-work.md` §4.2,
/// ADR-0035).
///
/// # There is one virtual entry, and `ADR-0112` is why there is not a second
///
/// Iterations 36–38 gave `WARP` a variant of its own, on the argument that a profile is not a
/// `servers` row and therefore needs a view no `GroupSummary` backs. The argument was wrong about the
/// group and right only about the catalogue: the `WARP` group **is** an ordinary `GroupKind::Manual`
/// row, and since the pivot its nodes are ordinary `servers` rows pointing at the profile's sidecar.
/// A virtual entry beside a real row of the same name is the same group drawn twice, and the second
/// drawing is what forced every key inside it to be re-pointed at a table the cursor did not index.
/// Hiding the group is now a filter on [`UiState::group_order`], which is what "a view" should always
/// have meant.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GroupRef {
    /// The virtual `Zapret` group: strategies, not servers.
    Zapret,
    /// A real group, by index into [`UiState::groups`].
    Real(usize),
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GraphMode {
    Off,
    /// The Primary controller's traffic, including the AUX payload it carries when a chain is on.
    Primary,
    /// The AUX controller's traffic — the auxiliary sing-box process, without the Primary.
    Aux,
    /// The running zapret container exits, summed.
    Zapret,
    /// The union: each payload once.
    All,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ServerSort {
    Original,
    Name,
    Latency,
    Speed,
    Traffic,
}

/// The order the **groups** are shown in: the `G` modal, the `[`/`]` walk and the group bar.
///
/// # A view order, never a stored one
///
/// Nothing here writes `groups.sort_order`. That is a deliberate choice rather than an unfinished
/// one, and it is what the "how heavy is this on the database" question comes down to:
///
/// * The whole group list is already in memory — `UiState::groups` is a `Vec<GroupSummary>` fetched
///   once per reload — and each row already carries the two keys a sort needs (`name`,
///   `server_count`). So sorting is `O(n log n)` over a few hundred rows, with no I/O at all.
/// * The alternative — writing the order back through `reorder_groups` — would send one UPDATE per
///   group inside a transaction, invalidate every `updated_at`, and *destroy* the order the user
///   arranged by hand, because `reorder_groups` numbers rows `0,10,20…` from the list it is handed.
///   A user who sorts by name and then clears the sort would not get their arrangement back.
/// * Server counts live in the `groups` table only as a `COUNT` computed by `GROUP_SELECT`, so a
///   sort by size is not even expressible as a stored column without a second write path.
///
/// `Original` is therefore "the order the database returned", which is insertion order until the
/// user drags a group — and dragging is remembered, because it is the only thing that writes.
///
/// # The two entries that are never sorted
///
/// The virtual `Zapret` entry is first whenever it is present, and that is not this enum's business:
/// it is not a row in `groups` at all, and `group_ref_at` places it ahead of position 0. The stored
/// `Default` group is pinned first *within* the sorted part, because it is where a new user's
/// servers land and where an import goes unless a group is named — a sort that buried it would hide
/// the one group that always has something in it. `Original` does not pin it: there the user's own
/// arrangement is the answer, and moving a group by hand is a statement about where they want it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GroupSort {
    /// The database's own order — insertion order until the user drags a group.
    Original,
    /// By name, A→Z.
    NameAsc,
    /// By name, Z→A.
    NameDesc,
    /// By server count, fewest first.
    ServersAsc,
    /// By server count, most first.
    ServersDesc,
}

impl GroupSort {
    /// The next mode in the cycle, which is what one press of the sort key does.
    ///
    /// Ascending before descending for each key, so the pair reads as one control pressed twice
    /// rather than two unrelated modes: a user who wants "the biggest group at the top" presses the
    /// key twice and watches the list flip, instead of hunting for the direction they meant.
    #[must_use]
    pub fn cycle(self) -> Self {
        match self {
            Self::Original => Self::NameAsc,
            Self::NameAsc => Self::NameDesc,
            Self::NameDesc => Self::ServersAsc,
            Self::ServersAsc => Self::ServersDesc,
            Self::ServersDesc => Self::Original,
        }
    }

    /// How the mode is named in the modal's hint line and in the flash after a press.
    #[must_use]
    pub fn label(self) -> &'static str {
        match self {
            Self::Original => "added",
            Self::NameAsc => "name ↑",
            Self::NameDesc => "name ↓",
            Self::ServersAsc => "servers ↑",
            Self::ServersDesc => "servers ↓",
        }
    }

    /// Whether the mode reorders anything at all.
    ///
    /// The one place the difference matters: a manual move (`K`/`J`) writes the database order, which
    /// is exactly what a non-`Original` view is not showing. Moving a row the user cannot see move is
    /// worse than refusing, so the modal refuses and says which key clears the sort.
    #[must_use]
    pub fn is_sorted(self) -> bool {
        self != Self::Original
    }
}

/// The stored group that is pinned to the top of every sorted view.
///
/// Named rather than flagged because the schema has no "this is the default group" column: the row
/// is created by the initial migration as `'Default'`, and nothing since has needed to tell it apart
/// from any other manual group. Matching on the name is the only signal the tree has, and it is
/// matched case-insensitively so a user who retyped the name is not silently un-pinned. A rename
/// therefore un-pins the group — which is the honest outcome of a rule this shallow, and it degrades
/// to "sorted like any other group" rather than to a wrong row.
const PINNED_GROUP_NAME: &str = "Default";

/// Whether a group carries the WARP label (`ADR-0117`).
///
/// A predicate over the **label**, not over the name: the group is an ordinary `GroupKind::Manual`
/// row, and a user who renames it keeps both the `a` key and the front-of-walk pin. The name was the
/// old identity, and matching on it meant a rename silently turned the group into an ordinary one.
///
/// `#[cfg]`-paired rather than a field read in the open, for the reason the field's own documentation
/// gives: [`UiState::group_order`] is `cfg`-free, but a **default build has no WARP group to hide**.
/// The pair is the established shape for exactly this — a `cfg`-free caller over a gated fact
/// (`WARP_BINDINGS` in `action.rs`, `warp_in_flight` in `app.rs`).
#[cfg(feature = "warp")]
fn is_warp_group(group: &GroupSummary) -> bool {
    group.warp_label
}

#[cfg(not(feature = "warp"))]
fn is_warp_group(_group: &GroupSummary) -> bool {
    false
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FlashSeverity {
    Neutral,
    Success,
    Error,
}

/// What the header's `Zapret` control says about the raw tier, which decides its colour.
///
/// Four states, and each one answers a question the user actually asks of the header:
///
/// * `Off` — the tier is off, so there is nothing to say.
/// * `Armed` — the tier is **on and serving**, but no strategy is steering. Blue, because the tier is
///   usable and waiting: the strategies are listed and `+` starts one.
/// * `Active` — the tier is on and at least one strategy's exit is up. Purple, the "lit" colour the
///   control has always used for a working tier.
/// * `Lost` — the tier is on but the container router it needs is gone. Red, because a lit control
///   that cannot do anything is the failure the user reported.
///
/// # Why `Armed` and `Active` had to split
///
/// Before the container placement the tier *was* one host process, so "enabled" and "an engine is
/// running" were the same fact and a lit control told the truth. Arming changed that: the tier can
/// be on with nothing chosen, which is a real state a user needs to read at a glance — "zapret is on
/// but nothing is going through it" is precisely the confusion this track exists to remove. Painting
/// it the same purple as a steering tier would be the claim ADR-0037 forbids.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ZapretControl {
    /// The tier is off. The control keeps its ordinary inactive colour.
    Off,
    /// The tier is on, its placement can serve, and **nothing is steering**. Blue.
    Armed,
    /// The tier is on and at least one strategy's exit is running. Purple.
    Active,
    /// The tier is on but the container router is **known** unavailable. Red, because a lit control
    /// that cannot do anything is the failure the user reported.
    Lost,
}

/// What the header's `Warp` control says, which decides its colour (`ADR-0104`, `ADR-0147`).
///
/// **Three** states, and the third one is back. `ADR-0117` had reduced this to two on the ground that
/// there is no WARP *phase* to report any more: a WARP tunnel used to be a subsystem with a state of
/// its own, and since then a WARP node is an ordinary row whose liveness the table paints. That
/// argument is right about the phase and silent about the question the maintainer then asked of the
/// header — "is anything of WARP carrying traffic right now" — which the table answers only for the
/// group the user happens to be looking at. `ADR-0147` puts the answer back in the header, and
/// derives it from **connections** rather than from a subsystem snapshot.
///
/// * `Hidden` — the group is out of the walk **and** no WARP node is connected. Muted.
/// * `Shown` — the group is in the walk, and no WARP node is connected. Blue, like an armed tier:
///   usable and waiting.
/// * `Active` — at least one WARP node is connected. Purple, which is the colour the zapret tier and
///   the chain control use for the same claim: this is carrying traffic, not merely switched on.
///
/// The order the states are **decided** in matters: `Active` is answered first, so a group the user
/// has put away with `w` while a node of it is still up does read as lit. Muting it would claim "WARP
/// is not in use" — the claim `ADR-0037` forbids — and `w` hides a group, it disconnects nothing.
///
/// Gated with the subsystem (`ADR-0084`): the enum is only ever constructed by
/// [`UiState::warp_control`], so an ungated `Warp` variant would be a control the default build could
/// not produce.
#[cfg(feature = "warp")]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WarpControl {
    /// The group is not part of the navigation order, and nothing of it is connected. Muted.
    Hidden,
    /// The group is part of the navigation order and nothing of it is connected. Blue.
    Shown,
    /// At least one node of the group is connected, whether or not the group is on screen. Purple.
    Active,
}

#[cfg(feature = "warp")]
impl WarpControl {
    /// Whether the control is lit at all — every state except `Hidden`.
    ///
    /// What the header's `active` flag means, and with three states it is no longer a synonym for
    /// "the group is on screen": `Active` is lit by traffic, which `w` does not stop. Counting it as
    /// lit is what keeps a hidden group with a live node from reading as an off control. The flag
    /// carries no colour of its own here — [`WarpControl`]'s state does that — so the only thing this
    /// has to be is honest about "not off".
    #[must_use]
    pub const fn is_shown(self) -> bool {
        !matches!(self, Self::Hidden)
    }
}

/// How many consecutive probes must fail before the product says the container router is gone.
///
/// # The report this number exists to answer
///
/// The `m` window intermittently printed "no container runtime" with the install-and-check recipes,
/// held it for a couple of seconds, and then went back to listing exits — on a machine whose runtime
/// never went anywhere. Every one of those flashes was **one** sample: the probe spawns the runtime's
/// CLI, and a spawn that fails or a command that does not answer inside the read's budget was taken as
/// a verdict about the machine rather than as one reading of it.
///
/// Three is the number because the two cheaper rules both fail on the reported machine. One is what
/// was there. Two still lets a pair of unlucky samples — a `fork` under load, then a slow
/// `docker info` — reach the screen, and the pair is not independent: the load that makes the first
/// spawn fail is the load that is still there a second later. Three costs two extra probes, each of
/// which is one cheap subprocess on a five-second cadence, and the reward is that a report the user
/// acts on ("rebuild something that was never broken") is no longer reachable by accident.
///
/// The number is the *whole* of the hysteresis, deliberately: it is a count, not a duration, so it
/// does not have to be re-argued when the cadence changes (see the confirmation interval in `app.rs`).
pub const ROUTER_UNAVAILABLE_STRIKES: u32 = 3;

/// One probe of the container router, as the surface that ran it saw it.
///
/// The two variants are the two ways a probe can end, and keeping them apart is the point: an
/// *answer* and a *silence* both count as a strike, but only an answer carries facts to keep, and
/// collapsing them would lose the distinction the `m` window needs between "the runtime says it has
/// no image" and "nothing said anything at all".
#[derive(Debug, Clone)]
pub enum RouterProbe {
    /// The runtime answered. The status is what it said — which may itself be "I cannot serve".
    Answered(neko_control::ZapretExitStatus),
    /// Nothing answered: the call was refused, or did not come back inside the read's budget.
    Silent,
}

/// What the product now says about the container router, after one probe was recorded.
///
/// The three states are what a caller branches on, and the middle one is the reason this type exists
/// rather than a `bool`: a probe that failed but has not yet been corroborated is **not** a claim that
/// the router is gone, and a caller that only had `bool` would have to make one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RouterVerdict {
    /// The router serves.
    Ready,
    /// A probe failed, but fewer than [`ROUTER_UNAVAILABLE_STRIKES`] have. Nothing is claimed.
    InDoubt { strikes: u32 },
    /// Enough consecutive probes have failed: the router does not serve.
    Unavailable { strikes: u32 },
}

impl RouterVerdict {
    /// Whether this probe is the one that turned "in doubt" into "unavailable".
    ///
    /// The **transition**, not the state, and the difference is a user-visible one: a router that
    /// stays down is re-probed every few seconds, and a warning raised on the state would re-open its
    /// modal over whatever the user had started reading, once per cadence, forever.
    #[must_use]
    pub const fn turned_unavailable(self) -> bool {
        matches!(self, Self::Unavailable { strikes } if strikes == ROUTER_UNAVAILABLE_STRIKES)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrafficConnectionMeta {
    pub server_id: ServerId,
    pub group_id: GroupId,
    pub endpoint: String,
    pub country: Option<String>,
    pub city: Option<String>,
    pub group_label: String,
}

#[derive(Debug, Clone)]
pub struct TrafficHistory {
    pub primary: VecDeque<TrafficPoint>,
    pub aux: VecDeque<TrafficPoint>,
    pub zapret: VecDeque<TrafficPoint>,
    pub all: VecDeque<TrafficPoint>,
}
impl TrafficHistory {
    #[must_use]
    pub fn new() -> Self {
        Self {
            primary: VecDeque::with_capacity(TRAFFIC_HISTORY_LIMIT),
            aux: VecDeque::with_capacity(TRAFFIC_HISTORY_LIMIT),
            zapret: VecDeque::with_capacity(TRAFFIC_HISTORY_LIMIT),
            all: VecDeque::with_capacity(TRAFFIC_HISTORY_LIMIT),
        }
    }
    /// Commit one completed graph sample into a one-second bucket.
    ///
    /// The collector owns provisional/high-frequency counter observations. Once it publishes a
    /// `TrafficSample`, that point is immutable UI history. Duplicate or out-of-order buckets are
    /// ignored instead of rewriting the last visible column. This prevents a late/replayed event
    /// or a sub-second producer from making already-drawn braille columns and visible-peak labels
    /// jump after they were committed.
    pub fn push(&mut self, scope: neko_domain::TrafficScope, mut point: TrafficPoint) -> bool {
        let ring = match scope {
            neko_domain::TrafficScope::Primary => &mut self.primary,
            neko_domain::TrafficScope::Aux => &mut self.aux,
            neko_domain::TrafficScope::Zapret => &mut self.zapret,
            neko_domain::TrafficScope::All => &mut self.all,
        };
        let second = point.at_ms.div_euclid(1_000);
        point.at_ms = second.saturating_mul(1_000);
        if ring
            .back()
            .is_some_and(|last| last.at_ms.div_euclid(1_000) >= second)
        {
            return false;
        }
        ring.push_back(point);
        while ring.len() > TRAFFIC_HISTORY_LIMIT {
            ring.pop_front();
        }
        true
    }
    #[must_use]
    pub fn active(&self, mode: GraphMode) -> &VecDeque<TrafficPoint> {
        match mode {
            GraphMode::Primary => &self.primary,
            GraphMode::Aux => &self.aux,
            GraphMode::Zapret => &self.zapret,
            GraphMode::All | GraphMode::Off => &self.all,
        }
    }
}
impl Default for TrafficHistory {
    fn default() -> Self {
        Self::new()
    }
}

#[derive(Debug, Clone)]
pub struct UiCatalog {
    pub revision: u64,
    pub summaries: Vec<ServerSummary>,
    pub by_id: HashMap<ServerId, usize>,
    pub projection: Vec<usize>,
    pub projection_pos: HashMap<ServerId, usize>,
}
impl UiCatalog {
    #[must_use]
    pub fn empty() -> Self {
        Self {
            revision: 0,
            summaries: Vec::new(),
            by_id: HashMap::new(),
            projection: Vec::new(),
            projection_pos: HashMap::new(),
        }
    }
    pub fn replace(
        &mut self,
        revision: u64,
        rows: Vec<ServerSummary>,
        sort: ServerSort,
        old_cursor: Option<ServerId>,
    ) -> Option<ServerId> {
        let old_pos = self.cursor_pos(old_cursor);
        self.revision = revision;
        self.summaries = rows;
        self.by_id = self
            .summaries
            .iter()
            .enumerate()
            .map(|(i, row)| (row.id, i))
            .collect();
        self.rebuild_projection(sort);
        if let Some(id) = old_cursor
            && self.projection_pos.contains_key(&id)
        {
            return Some(id);
        }
        if self.projection.is_empty() {
            return None;
        }
        let pos = old_pos.unwrap_or(0).min(self.projection.len() - 1);
        self.row_by_projection(pos).map(|row| row.id)
    }
    pub fn rebuild_projection(&mut self, sort: ServerSort) {
        self.projection = (0..self.summaries.len()).collect();
        match sort {
            ServerSort::Original => self
                .projection
                .sort_by_key(|&i| (self.summaries[i].sort_order, self.summaries[i].id)),
            ServerSort::Name => self.projection.sort_by(|&a, &b| {
                self.summaries[a]
                    .search_key
                    .cmp(&self.summaries[b].search_key)
            }),
            ServerSort::Latency => self
                .projection
                .sort_by_key(|&i| self.summaries[i].latency_ms.unwrap_or(u32::MAX)),
            ServerSort::Speed => self.projection.sort_by(|&a, &b| {
                self.summaries[b]
                    .speed_down_mbps
                    .unwrap_or(-1.0)
                    .total_cmp(&self.summaries[a].speed_down_mbps.unwrap_or(-1.0))
            }),
            ServerSort::Traffic => self.projection.sort_by_key(|&i| {
                std::cmp::Reverse(
                    self.summaries[i]
                        .traffic_down_total
                        .saturating_add(self.summaries[i].traffic_up_total),
                )
            }),
        }
        self.projection_pos.clear();
        for (pos, &idx) in self.projection.iter().enumerate() {
            self.projection_pos.insert(self.summaries[idx].id, pos);
        }
    }
    #[must_use]
    pub fn cursor_pos(&self, id: Option<ServerId>) -> Option<usize> {
        id.and_then(|value| self.projection_pos.get(&value).copied())
    }
    #[must_use]
    pub fn row_by_projection(&self, p: usize) -> Option<&ServerSummary> {
        let idx = *self.projection.get(p)?;
        self.summaries.get(idx)
    }
    /// The summary for `id`, if the catalogue holds one.
    ///
    /// The read half of [`Self::row_mut`], and it exists for the same reason that one does: a caller
    /// that has an id and no projection position. The first such caller is the key handler's
    /// "does this connect carry a sidecar prerequisite" question — it is asked *before* the key is
    /// dispatched, and the cursor's id is all the handler has.
    #[must_use]
    pub fn row(&self, id: ServerId) -> Option<&ServerSummary> {
        let idx = *self.by_id.get(&id)?;
        self.summaries.get(idx)
    }
    pub fn row_mut(&mut self, id: ServerId) -> Option<&mut ServerSummary> {
        let idx = *self.by_id.get(&id)?;
        self.summaries.get_mut(idx)
    }
}

/// What the WARP acquire panel is currently doing (`ADR-0217`).
///
/// The panel has two sections and both can start work: the top obtains a device, the bottom
/// measures endpoints. A single value rather than two flags, because the footer's `Esc` line asks
/// one question — "is anything in flight" — and two flags would make it ask two.
#[cfg(feature = "warp")]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WarpBusy {
    Idle,
    /// Registering or importing a device in the top section.
    CreatingDevice,
    /// Measuring a batch in the bottom section. `scanned` is what the panel asked for, not what the
    /// backend has already finished: the backend answers once, with the whole batch. `started` is
    /// only there to animate the dots on the `Scan` row: a batch can take seconds, and a frozen
    /// button is indistinguishable from a key that did nothing.
    Scanning {
        scanned: usize,
        budget: usize,
        started: std::time::Instant,
    },
    /// Writing the accepted node.
    Accepting,
    /// A scan was asked to stop and has not returned yet. Still in flight: a second `Esc` must not
    /// close the panel over sidecars that are still being stopped, and a new scan must not start
    /// beside them.
    Cancelling,
}

#[cfg(feature = "warp")]
impl WarpBusy {
    /// Whether a request is in flight; the first `Esc` cancels, the second closes.
    #[must_use]
    pub const fn in_flight(self) -> bool {
        !matches!(self, Self::Idle)
    }
}

/// The **mega-chain management mode** (`ADR-0243`, the maintainer's `shift+m`).
///
/// One field, holding the AUX channel the mode was armed on. Nothing else is needed: the exit node
/// is the row under the cursor when a number is pressed, and the third-level port is the number
/// (`mega_port(base, n)`). Both are decided by the gesture, so a stored copy would be a second
/// answer that could disagree with the plan.
///
/// # Why the *port* and not the server
///
/// The parent is a **channel**, not a node (`ADR-0237`): replacing the AUX with another server keeps
/// the chain, and the mode stays armed on the same channel. A `ServerId` would go stale the moment
/// the user swapped the node, which is exactly the gesture the mode exists to survive.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MegaControl {
    /// The public SOCKS port of the AUX channel the mode was armed on, e.g. `2082`.
    pub parent_port: u16,
}

#[derive(Debug, Clone)]
pub enum ModalState {
    /// The `?` screen: every binding this build has, grouped by context.
    ///
    /// It carries a scroll offset because the list is longer than the window — with the WARP row and
    /// the modal keys the help screen runs past 86 % of a 40-row terminal, and before this field the
    /// bottom of the list was simply unreachable: the modal swallowed every press, so the arrows did
    /// nothing and the last contexts could not be read at all.
    ///
    /// The offset is **clamped by the render**, which is the only code that knows how tall the view
    /// is (`modal::render`), and written back the same way the `m` window's is. `u16::MAX` from `End`
    /// is therefore a legal stored value: the next frame lands it on the last page.
    Help {
        scroll: u16,
    },
    AddServers {
        input: String,
        source_kind: SourceKind,
        title: String,
    },
    ServerDetails {
        server_id: ServerId,
        title: String,
        body: String,
        canonical_uri: Option<String>,
        /// The AmneziaWG `.conf` text this node can export, when it is a `Wg` node.
        ///
        /// Formatted where the details are read, not on the keypress: a `Wg` spec is
        /// self-contained and does not change while the window is open, and the title needs to know
        /// whether `C` does anything **before** the user presses it.
        amnezia_conf: Option<String>,
    },
    EditServer {
        server_id: ServerId,
        input: String,
    },
    ConfirmDelete,
    NewGroup {
        name: String,
        subscription: bool,
        url: String,
        field: u8,
        manager_index: Option<usize>,
        error: Option<String>,
    },
    EditGroup {
        group_id: GroupId,
        revision: u64,
        name: String,
        subscription: bool,
        url: String,
        field: u8,
        manager_index: Option<usize>,
        error: Option<String>,
    },
    GroupDeleteConfirm {
        group_id: GroupId,
        revision: u64,
        name: String,
        manager_index: usize,
        error: Option<String>,
    },
    /// What `D` opens **instead of** a delete confirmation, for the two rows a user asks to delete
    /// by mistake and must not be able to.
    ///
    /// A modal rather than the inline `error` line the other refusals in the group manager use,
    /// because the sentence the user needs is three clauses and a key, and the error line is one
    /// line of a list they are scrolling past. The two rows are:
    ///
    /// * the virtual `Zapret` entry — a view over the raw tier's strategies, not a stored row, so
    ///   there is nothing to delete; and
    /// * the `WARP` group — a real, deletable-looking row that is where acquired nodes live.
    ///
    /// Both answers are only useful with the key that does what the user actually wanted, which is
    /// why the body names `z` and `w` rather than just refusing.
    GroupDeleteRefused {
        title: String,
        body: String,
        /// The walk-order position the refusal was raised on, so dismissing returns the cursor to
        /// the row the user was on rather than to the top of the list.
        manager_index: usize,
    },
    /// The question `w`/`z` asks before a live group goes away (`ADR-0252`).
    ///
    /// Closing and hiding are different operations and the interface must not choose one on the
    /// user's behalf: closing tears down the connections (and everything chained through them),
    /// while hiding only takes the row out of the walk so it can be brought back. The reported
    /// defect was exactly this ambiguity — `w` hid the group while WARP stayed connected, and the
    /// group then could not be found.
    ///
    /// `group_id` is `None` for the virtual `Zapret` entry, which has no stored group: closing it
    /// stops the raw tier, hiding it keeps the tier on and puts the entry away for the session.
    /// `cursor` is the highlighted row: `0` close · `1` hide · `2` cancel.
    GroupClose {
        group_id: Option<GroupId>,
        name: String,
        cursor: u8,
    },
    GroupManager {
        index: usize,
        /// The first visible line of the row list, clamped and written back by the draw.
        ///
        /// Stored rather than derived from `index`, because a derived bottom-anchored offset glues
        /// the highlight to the last visible line: every `↑` would scroll the list under a cursor
        /// that never moves. The draw follows the cursor only when it would leave the window, the
        /// behaviour every other list in the interface has.
        scroll: u16,
        error: Option<String>,
    },
    /// The `P` window: the routers (`ADR-0247`).
    ///
    /// The cursor is a position in `state.profiles`, whose order the backend fixes (active first,
    /// then creation). `scroll` is the same pinned-footer list offset the `G` window uses, and
    /// `error` is where a refused activation is said — inline, because a refusal is not a reason to
    /// lose the list.
    ProfileManager {
        index: usize,
        scroll: u16,
        error: Option<String>,
    },
    /// One router's settings: the fields, the port set and the always-visible rule table.
    ///
    /// `candidates` is the set of SOCKS ports the plan currently offers (Primary, AUX, third level,
    /// plus whatever the router already names), and `served` is the subset this router is applied to.
    /// Stored at open rather than derived per frame: the plan can change under the window, and a
    /// checkbox list that reordered itself mid-edit would move the row under the cursor.
    ProfileEdit {
        profile_id: Option<ProfileId>,
        name: String,
        candidates: Vec<u16>,
        served: Vec<u16>,
        ports_index: usize,
        rules: Vec<SplitRule>,
        rules_index: usize,
        /// The section the cursor is in: `0` the settings form, `1` the port list, `2` the rule
        /// table (`ADR-0247`).
        ///
        /// The list halves are **entered** from a row of the form (`Enter` on `Ports`/`Rules`) and
        /// left with `Esc`, the shape the WARP panel uses (`ADR-0217`): a cursor that walks every
        /// row of a table while the same arrow keys also choose a value is a screen where nobody can
        /// tell what `↑` is about to do. In the port and rule sections `↑`/`↓` move inside that
        /// table and nothing else.
        section: u8,
        /// The row inside the settings form: `0` name · `1` inbound ports · `2` shuffle rules ·
        /// `3` save.
        field: u8,
        /// The first visible rule line, clamped and written back by the draw.
        scroll: u16,
        error: Option<String>,
    },
    /// One shuffle rule: a domain condition and the channel its traffic leaves through.
    ///
    /// `field` is `0` condition (`has`/`not has`) · `1` domain pattern · `2` target port ·
    /// `3` enabled.
    SplitRuleEdit {
        profile_id: ProfileId,
        rule_id: Option<RuleId>,
        value: String,
        negate: bool,
        target_port: u16,
        enabled: bool,
        /// The local SOCKS ports this rule may target: the plan's channels minus the ports the
        /// router itself shuffles, because a target equal to one of them is a no-op loop.
        allowed: Vec<u16>,
        field: u8,
    },
    Connections {
        error: Option<String>,
        /// How many wrapped lines the body is scrolled down by.
        ///
        /// The window is one paragraph of five sections and the flow list is unbounded, so a list
        /// taller than the modal simply could not be read — the maintainer's report. The value is
        /// clamped **in the render** and written back there, because the render is the only place that
        /// knows the view height: a stored offset left beyond the end would make the first few `↑`
        /// presses look dead the moment the list shrank. `End` stores `u16::MAX` and lets that same
        /// clamp land it on the last page, which is why nothing here needs to know the height either.
        scroll: u16,
    },
    Info {
        body: String,
    },
    /// A zapret strategy was asked to become the Primary connection, which it can never be.
    ///
    /// A modal rather than a notice because the refusal has to be *actionable*: the key that was
    /// pressed does nothing here, and the keys that work are two keystrokes away on the same row.
    /// ADR-0042 decision 1 makes this a likely action rather than a rare one — `Enter` is the most
    /// pressed key in the interface, and a strategy row looks exactly like a server row.
    ZapretAuxOnly {
        strategy: String,
    },
    /// Opening the `Zapret` view found the container router unable to serve.
    ///
    /// The strategy list is a view over a placement, and a placement that has gone away is not
    /// something a table of rows can say: the rows would look startable and none of them would start.
    /// The modal names the state and the commands that bring the ecosystem back, which is what the
    /// user has to do next — the one moment this subsystem owes an instruction rather than a status.
    ZapretEngineUnavailable {
        message: String,
    },
    ImportPreview {
        token: String,
        format: String,
        valid: usize,
        invalid: usize,
        duplicates: usize,
        warnings: Vec<String>,
        /// Why each rejected entry was rejected, in the importer's own words.
        ///
        /// A count alone is not an answer: "Invalid: 1" on a nine-line plan and a server-only
        /// Amnezia export is indistinguishable to the user, and the reason is the only thing that
        /// says what to do next (`ADR-0206`).
        invalid_reasons: Vec<String>,
    },
    /// The `a` modal inside the `WARP` group (`ADR-0104`): where a profile is generated or imported.
    ///
    /// One modal rather than two, because the device and the endpoint are two halves of one choice.
    /// The `field` is a small `u8` rather than an enum for the reason the group modal counts
    /// positions: it is a selected row, the keys move it, and an enum would only add a second name
    /// for a number.
    ///
    /// The WARP group **generates** devices. Importing a `.conf` is the ordinary importer's job and
    /// lands in an ordinary group; a WARP panel that also read a file grew a source row and a path
    /// row for one arm, which is the form clutter the maintainer asked to remove.
    ///
    /// Gated with the subsystem (`ADR-0084`): the variant names [`WarpTunnelKind`], which does not
    /// exist without the feature.
    #[cfg(feature = "warp")]
    WarpAdd {
        /// The transport a new device registers as. A selected device shows its own transport here
        /// read-only instead, so the row never disappears.
        transport: neko_domain::WarpTunnelKind,
        /// The loopback SOCKS5 port the Cloudflare registration is sent through (`ADR-0203`), or
        /// `None` for a direct request.
        ///
        /// Stored as a **port**, not a URL, because the list it is chosen from is derived from the
        /// applied plan on every draw: a stored URL would be a second spelling of an address the
        /// runtime already owns. A port that is no longer listening reads as `—` rather than being
        /// passed to the registrar.
        via: Option<u16>,
        /// The **row the cursor is on**: 0 = device, 1 = transport, 2 = via, 3 = action.
        ///
        /// `Up`/`Down` move the cursor and `Left`/`Right` change the value **on the row it is on**,
        /// so the two are separate axes. The last row is an *action* rather than a value, which is
        /// why it is named here and not a fourth setting — a cursor list whose bottom row is what
        /// the user came to do is what makes `Enter` mean "do it" without a modifier.
        field: u8,
        /// The last refusal, shown **inside** the modal rather than as a notice: the modal stays open
        /// so the user can correct the thing that was refused, and a notice would have dismissed it.
        ///
        /// A refusal from a *deferred* create reopens the modal with this filled in — the render
        /// thread owns the state and the task that failed must not write it (see `PendingWarp`).
        error: Option<String>,
        /// Which half of the panel the cursor is in: 0 the device section, 1 the endpoint list.
        ///
        /// It is **derived by the navigation**, not selected by a key: `Down` from the device action
        /// row enters the endpoint half at `Scan`, and `Up` from `Scan` returns to the action row.
        #[cfg(feature = "warp")]
        section: u8,
        /// The stored devices, newest last. `device_index == devices.len()` is the "New" pseudo-row.
        #[cfg(feature = "warp")]
        devices: Vec<neko_domain::WarpDeviceSummary>,
        #[cfg(feature = "warp")]
        device_index: usize,
        /// Whether the first device read has landed. A modal that has not read yet must not show
        /// "no devices" — that is an observation, not the empty state.
        #[cfg(feature = "warp")]
        devices_loaded: bool,
        /// The measured endpoints of the selected device, sorted by the panel's rule.
        #[cfg(feature = "warp")]
        endpoints: Vec<neko_domain::WarpEndpointSummary>,
        /// The device id these endpoints belong to, so a device switch can tell it must reload.
        #[cfg(feature = "warp")]
        endpoints_for: Option<String>,
        /// The endpoint the user marked (the `*` column) and `y` will accept.
        #[cfg(feature = "warp")]
        endpoint_index: usize,
        /// The row the cursor is on in the endpoint half (`ADR-0217`): `0` is Scan, `1` is Select
        /// node, `2` is Create. While [`Self::WarpAdd::picking`] is set it is instead the index of
        /// the highlighted measured row.
        ///
        /// A separate index from [`Self::WarpAdd::endpoint_index`] because the cursor may sit on a
        /// button, and the chosen endpoint must survive that: pressing `↓` through the buttons must
        /// not clear the star.
        #[cfg(feature = "warp")]
        bottom_row: usize,
        /// Whether the endpoint list is in its navigation mode (`ADR-0217`).
        ///
        /// The list is only walked after `Select node` is activated, and the star only moves when
        /// `Enter` lands on a row — moving the cursor over the list is not choosing. Outside the
        /// mode `↑`/`↓` walk the three buttons, so brushing past the list never changes what
        /// `Create` would build.
        #[cfg(feature = "warp")]
        picking: bool,
        /// What the panel is waiting for; drives the grey section, the footer and the first `Esc`.
        #[cfg(feature = "warp")]
        busy: WarpBusy,
        /// The shuffle seed of this panel's scan. Kept so "next" resumes the same order.
        #[cfg(feature = "warp")]
        seed: u64,
        /// How many batches this seed has already measured.
        #[cfg(feature = "warp")]
        round: usize,
    },
    /// A notice over the acquire panel (`ADR-0217`): a duplicate pair, or an accept with a part
    /// missing.
    ///
    /// A modal of its own rather than a line inside the panel, because the user asked for a notice
    /// and because the panel it covers must survive the answer: `previous` is the whole `WarpAdd`
    /// state, restored when this closes. The title says which refusal this is; the message says what
    /// to do about it, and the panel underneath is where it is done.
    #[cfg(feature = "warp")]
    WarpNotice {
        title: String,
        message: String,
        previous: Box<ModalState>,
    },
    ConfigImportConfirm {
        source: String,
        json: String,
        bytes: usize,
    },
    /// A write needed privilege and no authorization was live (`ErrorCode::TunAuthorizationRequired`).
    ///
    /// Named for its first consumer, like the error code it renders: TUN was the only operation that
    /// elevated when this variant was added, and it no longer is — the system resolver elevates
    /// through the same helper, and its own writes map to the same code when the `sudo` lease has
    /// expired. So the body is deliberately **subject-neutral**: a modal that said "TUN
    /// authorization" over a resolver failure would be the interface claiming a state it is not in
    /// (ADR-0037), which is the same mistake as a lit control with nothing behind it.
    TunAuthorization {
        message: String,
    },
    /// `shift+t` — attach the TUN to the **row under the cursor's** AUX channel (`ADR-0169`).
    ///
    /// Three variants rather than one with a flag, because the three answers carry different keys:
    /// only the confirmation has anything for `Enter` to do, and the other two are `Esc`-only. A
    /// single variant with an `enabled: bool` would make "nothing to confirm" and "confirm" the same
    /// state with a hidden difference — the shape this codebase refuses everywhere else.
    ///
    /// The bodies are composed when the key is pressed, from the snapshot the press was made
    /// against, for the reason `ChainPrompt` and the layer bodies are: a modal that recomputed its
    /// text at render time would rewrite itself under the user's cursor.
    ///
    /// # Three fields, three jobs — and the keys are **not** in the body
    ///
    /// `title` is the line the box opens with (`AUX TUN: Confirmation`), `body` is the prose, and
    /// `hint` is the key line the renderer **pins to the bottom** of the box. The hint used to be the
    /// last sentence of `body`, which meant it moved with the prose and sat among it; splitting it out
    /// is what lets the modal look like the `m` window, where the actions are one row of their own.
    /// It is composed here rather than derived at render time for the same reason the body is: the
    /// keys a modal offers are a property of the answer it gives, and the confirmation's `Enter` has
    /// no counterpart in the two refusals.
    TunAuxConfirm {
        /// The server whose AUX channel will carry the TUN. Carried rather than re-derived at
        /// confirm time, because the cursor may have moved: the modal names a row, and `Enter` must
        /// act on the row it named.
        server_id: ServerId,
        title: String,
        body: String,
        hint: String,
    },
    /// The row has no AUX channel, so there is nothing to attach the TUN to. `Esc` only — and the
    /// body names `+` and `shift+<n>`, because the fix is one keystroke away and a refusal that does
    /// not say so is a dead end.
    TunAuxNeedsAux {
        title: String,
        body: String,
        hint: String,
    },
    /// `shift+o` — point the machine's system proxy at the **row under the cursor's** AUX channel
    /// (`ADR-0200`).
    ///
    /// Two variants in the same shape as `TunAuxConfirm`/`TunAuxNeedsAux`: the confirmation is the
    /// only one with anything for `Enter` to do, and the refusal is `Esc`-only. Kept separate from
    /// the TUN pair because the plane being moved is the sentence the user has to be able to read at
    /// a glance — a modal that says "TUN" while the OS proxy changes would be worse than none.
    SystemProxyAuxConfirm {
        /// The server whose AUX channel the OS proxy will dial. Carried rather than re-derived at
        /// confirm time: the cursor may have moved, and `Enter` must act on the row the modal named.
        server_id: ServerId,
        title: String,
        body: String,
        hint: String,
    },
    /// The row has no AUX channel, so there is nothing to point the OS proxy at. `Esc` only, and the
    /// body names `+` and `shift+<n>`: a refusal that does not say how to fix it is a dead end.
    SystemProxyAuxNeedsAux {
        title: String,
        body: String,
        hint: String,
    },
    /// The row is a zapret strategy, and a TUN on the raw tier is the one placement this product
    /// cannot serve (`ADR-0169`): the exit's egress is a container whose own traffic goes through the
    /// TUN, so pointing the TUN at the exit closes a loop instead of opening a path.
    ///
    /// A modal rather than a notice, and it names the alternative — the exit's own SOCKS port — which
    /// is what the user actually wanted from `shift+t`.
    TunAuxZapret {
        title: String,
        body: String,
        hint: String,
    },
    BackendTransition {
        target: BackendMode,
        uninstall_service: bool,
    },
    /// The confirmation shown before the whole runtime is reset (`shift+enter` / `\`).
    ///
    /// Reset tears down every plane at once — Primary, the AUX set, TUN and the zapret raw tier — and
    /// it sits one keystroke away from Enter, so it is confirmed rather than immediate. The body
    /// names *what* will stop, counted at the moment the modal was raised: a prompt that asks
    /// "reset everything?" without a subject is not a question the user can answer, and telling the
    /// user what is about to change is the whole complaint this track comes from.
    ResetRuntimeConfirm {
        body: String,
    },
    /// The confirmation shown before the DNS resolver is turned on (`shift+h`).
    ///
    /// Pointing the machine's resolver at a local container is the one operation in this product
    /// that can leave a user with no names at all, so it is gated rather than immediate: the modal
    /// names the two preconditions (Docker plus the initialised extra-modules subsystem) and the
    /// one consequence that outlives the program — the system DNS setting the app writes is not
    /// removed if the process dies unexpectedly. Nothing is enabled until `Enter` is pressed.
    DnsEnableConfirm,
    /// The confirmation shown before chain intent changes (`Shift+C`, handbook §7.5 M-1…M-3).
    ///
    /// The body is composed when the key is pressed, from the snapshot the press was made against —
    /// `crate::chain_view::ChainPrompt::for_press` — because the three cases M-1/M-2/M-3 differ by
    /// facts (is a Primary connected? is the chain applied?) that the modal itself must not re-read:
    /// a prompt that recomputed them at render time would change its text under the user's cursor.
    ///
    /// The whole prompt travels in the variant, not just a `bool`: the title and the body are what
    /// the renderer prints, and the `enable` flag is what the confirm handler sends.
    Chain(ChainPrompt),
    /// A flow chain mode must interrupt (handbook §7.5, M-4…M-10).
    ///
    /// One variant for the six intercepts, because they are one shape: a sentence composed when the
    /// key was pressed, from the facts the press was made against
    /// (`crate::chain_view::ChainIntercept`), and — for four of them — the action the confirmation
    /// releases. The action is **not** stored here: it is re-derived from the intercept's own data at
    /// confirm time, so a modal left open while the plan moved cannot release a stale command
    /// (`§5.4`: the modal remembers the intent, not the command).
    ChainIntercept(ChainIntercept),
    /// `shift+m` was pressed where it cannot arm the mode (`ADR-0243`, `ADR-0246`).
    ///
    /// A warning and not a notice: the key the user needs is `shift+c`, `+`, `shift+<n>` or `]`, and
    /// a one-second footer line is not where a prerequisite belongs. The body names it, and there is
    /// nothing to confirm — `Enter` and `Esc` both close it.
    MegaWarning {
        title: String,
        body: String,
        hint: String,
    },
    /// One third-level gesture waiting for a confirmation (`ADR-0243`).
    ///
    /// Raised when the number's port is occupied (move + rebuild) or when the gesture would replace
    /// another chain. The three facts are all `toggle_mega` needs, so `Enter` re-issues the gesture
    /// exactly as the number described it; the flag that is **not** stored is the intent — the daemon
    /// re-derives add/remove/move/replace from the plan at call time (`mega_key_intent`).
    MegaConfirm {
        server_id: ServerId,
        parent_port: u16,
        target_port: u16,
        title: String,
        body: String,
        hint: String,
    },
    QuitRuntime,
    /// The snapshot layer's four modals (snapshot handbook §13.5).
    ///
    /// One variant per question the interface asks, and each carries the text it prints. The bodies
    /// are composed by [`crate::layer_view`] **when the key is pressed**, from the snapshot the press
    /// was made against — the rule `ChainPrompt` already follows, so a modal cannot rewrite its own
    /// text under the user's cursor while it is open.
    ///
    /// `LayerRestoreConfirm` carries the generation the confirmation was built against, and that is
    /// not an optimisation: it is the token the restore sends back, which is what turns "the plan
    /// moved while the modal was open" into a `StaleRevision` instead of a restore of the wrong
    /// thing (`§8.3`).
    LayerNoSnapshot,
    LayerSaveConfirm {
        body: String,
    },
    LayerRestoreConfirm {
        body: String,
        expected_generation: u64,
    },
    LayerRefused {
        body: String,
    },
    Error {
        message: String,
    },
    /// The Share-over-LAN modal (`nekotui-lan-share-implementation-handbook-v1.md`, `D-01`).
    ///
    /// One variant carrying the whole [`ShareState`], like the other modals that own a cursor and a
    /// set of fields. What makes it different from its neighbours is what it does **not** carry: the
    /// stage. It is computed by [`share_stage`] from `applied` and the pending slot, so the modal
    /// cannot claim a state the runtime is not in (`R-01`).
    Share(ShareState),
}

/// Where a runtime move was started from, so that its outcome lands where it belongs (`D-07`, §6.6).
///
/// The distinction exists for exactly one reason: a failure must not be reported the same way to two
/// different surfaces. The keys report one by **replacing** whatever is on screen with the error modal
/// — the behaviour every move has always had — while the Share modal has to stay open with the reason
/// *inside* it, because the whole point of the modal is that the user can correct the thing that was
/// refused without losing the connection list and the address they were looking at. Before this type
/// the second case did not exist and a refused enable closed the modal it was started from.
///
/// Defined here rather than beside [`crate::app::PendingWork`] (which holds it) because [`share_stage`]
/// reads it and this module's only intra-crate dependency is [`crate::chain_view`] — a pure view-model
/// with no dependency of its own. `app` depends on `state`, not the other way round.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConnectOrigin {
    /// `Enter`, `+`, `shift+<n>`, `_`: a failure goes to the error modal, as it always has.
    Key,
    /// The Share modal: a failure goes into [`ShareState::error`] and the modal stays open.
    Share { enabled: bool },
}

/// The Share modal's stored state (`HB` §6.5).
///
/// The **stage is not stored** (`D-06`): [`share_stage`] computes it from `applied`, the pending slot
/// and this struct, so there is no second copy of "is this connection shared" that can disagree with
/// the runtime. What is stored is what a computation cannot recover — the cursor, the selection, the
/// sampled addresses, the last refusal, and two caches.
#[derive(Debug, Clone, Default)]
pub struct ShareState {
    /// The cursor in the connection list, during Pick.
    pub cursor: usize,
    /// The connection the user chose. `None` means the modal is still picking.
    pub selected: Option<ServerId>,
    /// The addresses sampled when the modal opened and on `r`.
    ///
    /// **Never** sampled in a draw (`R-05`): enumerating interfaces is a syscall, and running one per
    /// frame is the freeze the `m` window already had to be fixed for. `Tab` walks this list rather
    /// than re-enumerating, so it is a snapshot by design and not by accident.
    pub addresses: Vec<neko_platform::net::LanInterface>,
    /// Which of [`Self::addresses`] `Tab` is showing.
    pub address_index: usize,
    /// The last refusal or failure, shown over the Pick stage. Cleared by the next action.
    pub error: Option<String>,
    /// The `m` window's scroll offset to restore when the modal was opened from there (`U5`).
    pub return_scroll: Option<u16>,
    /// The QR matrix, cached against the URI it was built for. Recomputed only when the URI changes.
    pub qr: Option<(String, Vec<Vec<bool>>)>,
}

impl ShareState {
    /// The address the modal is currently showing, if it found any (`D-08`, `D-21`).
    ///
    /// A read of the cached list, never a sample. `address_index` is kept in range by the `Tab`
    /// handler rather than clamped here, because the render is not the place to fix a stored offset —
    /// the same rule the `m` window's scroll follows.
    #[must_use]
    pub fn current_address(&self) -> Option<&neko_platform::net::LanInterface> {
        self.addresses.get(self.address_index)
    }
}

/// Which of the Share modal's three screens is current (`HB` §9.2).
///
/// Computed, never stored (`D-06`). The `enabled` on [`Self::Enabling`] is what lets the one screen
/// say "Enabling…" or "Disabling…", which is the difference between a modal that explains the wait and
/// one that leaves the user guessing which way their keypress went.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShareStage {
    /// Choose a connection.
    Pick,
    /// A move is in flight; `enabled` is the direction it is going.
    Enabling { enabled: bool },
    /// The chosen connection is shared, per `applied`.
    Ready,
}

/// Which screen the Share modal is on, from the applied truth and the pending slot (`HB` §6.5).
///
/// # Why this is a function and not a field
///
/// A stored stage is a second copy of "is this connection shared", and the two copies drift the
/// moment an apply fails: `apply_failure` keeps the *intent* in `desired` and leaves `applied` alone
/// (`F-3`), so a stage written optimistically on the keypress would claim a success the runtime never
/// produced. Reading `applied` every frame means the modal cannot say "enabled" about a connection
/// that is not (`R-01`).
///
/// # The order of the two questions
///
/// The pending slot is asked **first**, and the order matters: while a move is in flight the runtime's
/// answer is still the *old* one, so reading `applied` first would show Pick for the whole of an
/// enable and then jump to Ready — which is exactly the "it did nothing" reading the Enabling screen
/// exists to prevent.
#[must_use]
pub fn share_stage(
    share: &ShareState,
    applied: &AppliedRuntime,
    pending: Option<&ConnectOrigin>,
) -> ShareStage {
    if let Some(ConnectOrigin::Share { enabled }) = pending {
        return ShareStage::Enabling { enabled: *enabled };
    }
    match share.selected {
        Some(id)
            if applied
                .connections
                .iter()
                .any(|connection| connection.server_id == id && connection.share_lan) =>
        {
            ShareStage::Ready
        }
        _ => ShareStage::Pick,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BackendTransitionRequest {
    pub target: BackendMode,
    pub uninstall_service: bool,
}

#[derive(Debug, Clone)]
pub struct UiState {
    pub mode: BackendMode,
    /// The base port of the distribution block, as the **owner** reports it.
    ///
    /// Read from [`InfoSnapshot::base_port`] rather than from a local configuration, because in remote
    /// mode this process has no local configuration and the daemon's block is the one actually in
    /// use: a TUI that invented 2080 would direct `shift+<n>` at ports the daemon is not listening on.
    /// The derivations live in [`neko_domain::ports`]; this is only the value they are applied to.
    pub base_port: u16,
    pub status: StatusSnapshot,
    pub service: ServiceSnapshot,
    /// The groups the user manages — **never** the raw tier's storage partition.
    ///
    /// A `GroupKind::Zapret` row is not a group in this sense: it is the row
    /// `zapret_strategies.group_id` hangs from, created by the `zapret-ctr-setup` import, and it holds
    /// no servers at all (`zapret_strategies` and `servers` are different tables, so its
    /// `server_count` is `0` by construction). Its strategies are shown by the **virtual `Zapret`
    /// entry**, which [`Self::zapret_entry_present`] puts in the walk order beside the pinned
    /// `Default` group and which is derived from `zapret_catalog` rather than from a row here.
    ///
    /// Listing the partition as well was the reported defect: the same catalog appeared twice, once
    /// under a name that looked manageable and once as the view that actually is, and the manageable
    /// one read as empty because it counted servers. Deleting it took the catalog with it through
    /// `ON DELETE CASCADE`.
    ///
    /// # Why this is an invariant and not a filter applied at render time
    ///
    /// Every surface that numbers or walks the list — the `G` modal's rows, `[`/`]`, the group bar's
    /// `i/n` — reads this one vector, and they must agree about what a group is or the cursor points
    /// at one row while `Enter` acts on another. So the row list is filtered **once, on the way in**,
    /// by [`Self::set_groups`] and [`Self::from_bootstrap`]; the readers can then take the vector at
    /// face value. `neko-control` already hides partitions (`AppService::groups`), and this is the
    /// second half of the same rule: a TUI talking to a daemon of an older build still does not show
    /// the row.
    pub groups: Vec<GroupSummary>,
    pub profiles: Vec<Profile>,
    /// Every router's rules, loaded when the `P` window opens (`ADR-0247`).
    ///
    /// Beside `profiles` rather than inside it because rules are a second table with their own
    /// revision; the window needs them to draw the always-visible table and to know which target
    /// ports are missing, and one map is cheaper than a call per row per frame.
    pub profile_rules: HashMap<ProfileId, Vec<SplitRule>>,
    pub subscriptions: Vec<Subscription>,
    pub catalog: UiCatalog,
    /// The admitted WARP sessions' own facts, by row (`ADR-0219`).
    ///
    /// Deliberately **beside** [`Self::catalog`] rather than inside it: a group switch replaces the
    /// catalogue's rows, but a session on a row in another group is still running, and a live fact is
    /// not a property of the row being displayed. The id is the key, so an entry costs one hash lookup
    /// on a draw and disappears when the backend says the session did.
    pub live: HashMap<ServerId, ServerLive>,
    pub focus: FocusPanel,
    pub cursor_id: Option<ServerId>,
    pub viewport_start: usize,
    /// Whether the main table is showing the **virtual** `Zapret` group instead of a real group.
    ///
    /// TUI-local and never persisted: the virtual group is a view over `zapret_catalog` + the engine
    /// snapshot, not a row in `groups`, so `status.current_group_id` is left exactly as it was —
    /// leaving the view restores the server catalog with no API call and no fabricated `GroupId`
    /// (`zapret-open-work.md` §4.2).
    pub zapret_view: bool,
    /// The cursor inside the `Zapret` view, as the strategy it is on.
    ///
    /// Separate from [`Self::cursor_id`] on purpose: the two cursors describe different tables, and
    /// overwriting the server cursor with a strategy id would move the user's place in the real
    /// group every time they glanced at the zapret strategies.
    pub zapret_cursor: Option<neko_domain::ZapretStrategyId>,
    /// The window into the `Zapret` view's rows — [`Self::viewport_start`]'s counterpart.
    pub zapret_viewport_start: usize,
    /// Whether the user put the `WARP` group away **in this session** (`ADR-0106`, `ADR-0112`).
    ///
    /// A session fact and nothing more: "there is a catalogue" is a fact about the machine, but "I do
    /// not want to see that group right now" is a fact about this session that nothing else can
    /// answer. It starts `false`, so a restart shows the group again — which is the fix for the
    /// reported "it was on, we restarted, it was off": the group is there after a restart because it
    /// **has nodes**, not because a bit was saved.
    ///
    /// Deliberately **not** gated with the subsystem. [`Self::group_order`] is the function every
    /// navigation path goes through — `[`/`]`, the `G` modal's cursor, the group bar's `i/n` — and a
    /// `cfg` on the field would put one on all of them. A build without the feature can never set it,
    /// and [`is_warp_group`] answers `false` there, so the filter this drives is inert rather than
    /// absent.
    pub warp_hidden: bool,
    /// Whether the user put the virtual `Zapret` entry away **in this session** while the tier kept
    /// running (`ADR-0252`).
    ///
    /// The counterpart of [`Self::warp_hidden`], and it exists for the same reason: hiding a live
    /// group must not be indistinguishable from stopping it. The tier's own state is untouched —
    /// packets are still steered — and the entry comes back with `z`. It is cleared whenever the tier
    /// leaves the order on its own (stopped from another path), so the next arm shows the entry
    /// again instead of starting hidden.
    pub zapret_hidden: bool,
    /// The QUIC rows the chain warning has already been shown for **in this session** (`§7.5` M-10).
    ///
    /// A set of rows rather than one `bool`: the handbook says *first per session*, and a user who
    /// connects a second QUIC node has not been warned about that one — a single flag would silence
    /// every warning after the first. Not persisted, like every other field here: `R1` keeps chain out
    /// of storage, and a restart re-asks a question the user answered in a different session.
    pub chain_quic_warned: HashSet<ServerId>,
    /// The AUX channel the mega-chain management mode is armed on (`ADR-0243`), or `None`.
    ///
    /// TUI-local and never persisted: the mode is a **gesture**, not a runtime state — nothing changes
    /// until a number is pressed, and a restart re-asks a question the user answered in a session they
    /// have left. Cleared only by `Esc`, by a second `shift+m`, and by
    /// [`Self::reconcile_mega_control`] when the channel it named is gone or the `Zapret` view takes
    /// the numbers (`ADR-0246`). A number, a group switch and a modal all leave it armed: arming once
    /// has to survive adding several exits and reading a window.
    ///
    /// While it is set the **whole title bar turns yellow** and the footer's chain chip names the
    /// channel. `ADR-0037` forbids a state shown only as a colour, so the chip's text carries the
    /// state too; the yellow is what makes the mode the context of the screen rather than one more
    /// badge on it.
    pub mega_control: Option<MegaControl>,
    pub sort: ServerSort,
    /// The order the group list is shown in. A view order — see [`GroupSort`].
    pub group_sort: GroupSort,
    pub selected_id: Option<ServerId>,
    pub runtime: RuntimeSnapshot,
    /// The zapret engine's own last report. Kept beside `runtime` because the button's lit state is
    /// `runtime.applied.slots.zapret`, which a `zapret_engine` refresh augments with the strategy id
    /// and last error.
    pub zapret: ZapretEngineSnapshot,
    /// The DNS subsystem's last observed state, pushed by the backend.
    ///
    /// Beside `zapret` rather than inside `status`, because that is exactly what it is: a machine-wide
    /// subsystem whose *observable* state is what the `DoH` button may paint (ADR-0037/0052). It is a
    /// separate field from `status.system_proxy` for the same reason the two are separate snapshots in
    /// the backend — a resolver and a proxy are orthogonal, and one must never be read as evidence
    /// about the other.
    ///
    /// Never written by the TUI itself: every value here arrives in an
    /// [`neko_domain::Event::DnsStateChanged`], so the button cannot claim a state this process only
    /// *asked* for.
    pub dns: neko_domain::DnsSnapshot,
    /// The zapret catalog, loaded lazily. Needed to pick a strategy for the `z` toggle, because that
    /// button has no selection of its own until the virtual group exists (§4.2).
    pub zapret_catalog: neko_control::ZapretCatalog,
    /// The row a running sweep is measuring **right now**, TUI-local and never persisted.
    ///
    /// `TestOutcome::Testing` is an event, not a store row: `zapret_record_test` never writes it, so
    /// every full catalog re-read (`OperationFinished`, a restore, a late `PendingZapret`) arrives
    /// without it and the row falls back to its previous verdict while the probe is still running.
    /// That is the "status testing disappears" regression `ADR-0197` records. The id is remembered
    /// by the one function that applies patches, and [`Self::replace_zapret_catalog`] re-applies the
    /// transient verdict to that row after every replacement. One owner, one writer: no second
    /// place decides which row is in flight.
    pub zapret_in_flight: Option<ZapretStrategyId>,
    /// The container exits, or `None` before anything has asked for them.
    ///
    /// `Option` rather than an empty list, because "we have not looked" and "there are none" are
    /// different claims and the `m` window must not make the second one out of the first: a machine
    /// with a stopped container daemon would otherwise show "no exits" as though it had checked.
    /// Fetched when the `m` window opens and on `r` rather than on its one-second tick, because
    /// listing containers spawns the runtime's CLI and the list changes only when the user acts.
    pub zapret_exits: Option<neko_control::ZapretExitStatus>,
    /// Whether the raw tier was on when the running restore began (`ADR-0149`).
    ///
    /// Remembered rather than re-derived, because during a restore there is nothing true to derive
    /// it from. A restore is **one transaction** and the raw tier is one of the surfaces it
    /// rewrites: `zapret_prepare` stops every exit as its opening move (`ZT-3`/`ZT-4`), and the
    /// raise that follows is a container-placement write, which updates the store row and emits
    /// nothing (`ADR-0041`). So the single event the window does carry says `Idle` over a tier the
    /// transaction is in the middle of raising, and reading it as an answer is what made the
    /// control go white and the virtual group vanish for the whole restore, then come back.
    ///
    /// Held only while a restore runs, and only when the tier was on when it began: with the tier
    /// off and a snapshot that leaves it off, claiming otherwise would be the same falsehood in the
    /// other direction. The transaction's own end settles it — the read-back on
    /// `OperationFinished`, which is also what makes this a hold rather than a claim.
    pub restore_tier_hold: bool,
    /// The machine's LAN interface, sampled when the `m` window opens and on `r`.
    ///
    /// Cached here rather than computed where it is printed, and that is a **performance** decision
    /// with a visible consequence: `neko_platform::net::lan_interface` enumerates every interface on
    /// the machine (plus a UDP socket for the route hint), and the `m` window's render arm used to call
    /// it on **every frame** — up to sixty times a second while anything was animating, for a value
    /// that changes when the machine's network changes and at no other time. The maintainer reported
    /// the window freezing for over a second; this call in the draw path was the clearest inefficiency
    /// in it.
    ///
    /// `None` means "not sampled yet", which is a different claim from "the machine has no LAN
    /// address" — the same distinction [`Self::zapret_exits`] makes, for the same reason. Sampling is
    /// part of opening the window, so a drawn window always has one.
    pub lan_interface: Option<neko_platform::net::LanInterface>,
    /// The saved snapshot's summary, or `None` when there is none (snapshot handbook §10.2).
    ///
    /// It comes from the bootstrap and is refreshed by every capture, so it is the single answer to
    /// both questions the interface asks of it: whether the restore hint is shown as a *button* (it
    /// is, whenever this is `Some`) and whether `f` opens the confirmation or the "no snapshot"
    /// modal. `Option` and not a `bool`, because the hint's `●` marker is only half of what the
    /// summary says — the second line prints nothing else, and the modals read the rest.
    pub layer: Option<neko_domain::LayerSummary>,
    /// The live flow list the `m` window shows, or `None` before anything has read it.
    ///
    /// # Why this is not inside [`ModalState::Connections`] any more
    ///
    /// It used to be, and that is what made the window freeze: the read that fills it was awaited on
    /// the thread that draws the interface — on open, and again **every second** while the window was
    /// up. `AppService::runtime_flows` queries up to three sing-box clash controllers with a 1.2 s
    /// budget each, so a single unresponsive slot is a second of frozen interface, per refresh, with
    /// no relation to how few flows there are. That is exactly what the maintainer reported.
    ///
    /// The read is now issued off the render thread and lands here when it finishes
    /// (`app::request_flows` / `apply_pending_flows`), which needs a home that outlives the modal:
    /// the window can be closed and reopened while a read is in flight, and a field on the modal would
    /// either lose the answer or need a second copy of it.
    ///
    /// `Option` for the same reason [`Self::zapret_exits`] is one: **"we have not looked" and "there
    /// are none" are different claims**, and a window that printed `(none)` out of a read it had not
    /// got would be making the second one out of the first.
    pub live_flows: Option<Vec<RuntimeFlowSummary>>,
    /// The endpoint of every server row this session has loaded, keyed by id.
    ///
    /// # Why the catalogue alone is not enough
    ///
    /// [`UiCatalog`] holds the **current group's** rows, and a WARP node lives in a group of its own
    /// (`ADR-0112`). So a chain whose Primary is a WARP node has no row to resolve while the user is
    /// looking at a subscription group, and the `m` window's chain map printed `unknown` for a server
    /// whose address the product obviously knows. That is the maintainer's report.
    ///
    /// This is the TUI's own memory of what it has seen, filled from every catalogue it installs and
    /// never fetched: connecting a node as the Primary means its group was on screen, so the common
    /// case resolves. A server never loaded this session still reads `unknown` — the same answer as
    /// before, so this is strictly an improvement and never a fabricated one.
    ///
    /// `Arc<str>` for the host, because the rows already hold one and the cache should not be a second
    /// copy of the strings.
    pub seen_endpoints: HashMap<ServerId, (std::sync::Arc<str>, u16)>,
    /// The **designation** the graph header would print for a server this session has resolved, for
    /// the `m` window's slot rows.
    ///
    /// [`Self::seen_endpoints`]'s twin, and needed for the same reason: a slot row prints
    /// `endpoint [country, city] (group)`, and a server whose group is not the one on screen has no
    /// row to read that from. A host and a port are not a label, which is why this is a second map
    /// rather than a wider first one. Both are filled by the one call that learns a server
    /// ([`Self::remember_endpoint`]), because one answer fills both — and the defect the pair exists
    /// for was the two halves being filled separately: `unknown` in the chain map beside an empty
    /// tail in the slots, for a **restored** snapshot whose servers this session had never opened.
    pub seen_labels: HashMap<ServerId, TrafficConnectionMeta>,
    /// Consecutive router probes that found the container router unable to serve.
    ///
    /// Counted here rather than in the service because it is a **presentation** policy: how long a
    /// transient failure must persist before this session paints the user's screen red. A diagnostic
    /// (`nekotui zapret exit status`) must keep reporting the sample it just took, and a service that
    /// damped its own answers would make the one command a user runs *because* something looks wrong
    /// the least trustworthy surface in the product.
    ///
    /// Zero means the router serves or has not been asked. See [`ROUTER_UNAVAILABLE_STRIKES`].
    pub zapret_router_strikes: u32,
    pub logs: Vec<PublicLogEntry>,
    pub log_scroll: usize,
    pub log_follow: bool,
    pub log_unseen_lines: usize,
    pub graph: GraphMode,
    pub traffic: TrafficHistory,
    pub traffic_connection: Option<TrafficConnectionMeta>,
    pub modal: Option<ModalState>,
    pub flash: Option<String>,
    pub flash_severity: FlashSeverity,
    pub flash_expires_at: Option<Instant>,
    pub rows_formatted_this_frame: usize,
    pub projection_dirty: bool,
    pub effects_enabled: bool,
    pub effects_tick: u64,
    pub exit_requested: bool,
    pub backend_transition: Option<BackendTransitionRequest>,
}
impl UiState {
    /// Install a catalogue snapshot, and remember the endpoints it carries.
    ///
    /// The two halves belong together, which is why this exists instead of a second call at each site:
    /// a row's endpoint is exactly the fact that has to outlive the group it was loaded from
    /// ([`Self::seen_endpoints`]), so a caller that installed a catalogue and forgot the cache would
    /// reintroduce the `unknown`-Primary report the cache was added for.
    pub fn install_catalog(
        &mut self,
        revision: u64,
        rows: Vec<ServerSummary>,
        sort: ServerSort,
        old_cursor: Option<ServerId>,
        live: Vec<ServerLive>,
    ) -> Option<ServerId> {
        self.live = live
            .into_iter()
            .map(|entry| (entry.server_id, entry))
            .collect();
        let cursor = self.catalog.replace(revision, rows, sort, old_cursor);
        self.remember_endpoints();
        cursor
    }

    /// Remember the endpoint of every row the catalogue currently holds.
    ///
    /// Additive and never a removal: the catalogue is one group's rows, so clearing the cache on every
    /// install would throw away the very entries it exists to keep — the ones from groups the user is
    /// not looking at. See [`Self::seen_endpoints`] for why the cache is needed at all.
    ///
    /// The two memories are written through [`insert_remembered_server`] rather than field by field,
    /// because they are one answer: a caller that filled the endpoints and forgot the labels would
    /// reproduce exactly the split this pair was consolidated to close.
    pub fn remember_endpoints(&mut self) {
        let group_labels: HashMap<GroupId, String> = self
            .groups
            .iter()
            .map(|group| (group.id, group.name.trim().to_owned()))
            .filter(|(_, name)| !name.is_empty())
            .collect();
        let UiState {
            catalog,
            seen_endpoints,
            seen_labels,
            ..
        } = self;
        for row in &catalog.summaries {
            let label = group_labels
                .get(&row.group_id)
                .cloned()
                .unwrap_or_else(|| row.group_id.to_string());
            insert_remembered_server(seen_endpoints, seen_labels, row, label);
        }
    }

    /// Remember one server this session has resolved, for both of the memories that need it.
    ///
    /// The runtime's own servers are the caller: `app::resolve_runtime_servers` reads a row through
    /// `server_details` for every id the runtime names that this session cannot name itself, and this
    /// is where the answer is kept. It is what makes a **restored** snapshot legible — a snapshot is a
    /// plan of ids, and after `f` the groups those ids belong to may never have been opened, so
    /// neither the catalogue nor the session's memory could answer and the `m` window showed an
    /// `AUX 127.0.0.1:2081` with nothing after it beside `unknown` in the chain map, on a connection
    /// that was carrying traffic correctly.
    pub fn remember_endpoint(&mut self, summary: &ServerSummary) {
        let label = self.group_label(summary.group_id);
        insert_remembered_server(
            &mut self.seen_endpoints,
            &mut self.seen_labels,
            summary,
            label,
        );
    }

    /// The servers the runtime names that this session cannot yet name itself.
    ///
    /// Every applied connection, plus the chain's Primary and every one of its hops, minus whatever
    /// the catalogue and the two memories already answer. Deduplicated, because a server that is both
    /// an applied connection and a chain hop is one read, not two.
    #[must_use]
    pub fn unresolved_runtime_servers(&self) -> Vec<ServerId> {
        let mut seen = HashSet::new();
        let mut unresolved = Vec::new();
        for id in self
            .runtime
            .applied
            .connections
            .iter()
            .map(|connection| connection.server_id)
            .chain(self.runtime.chain.primary)
            .chain(
                self.runtime
                    .chain
                    .members
                    .iter()
                    .map(|member| member.server),
            )
        {
            if seen.insert(id) && self.server_endpoint(id).is_none() {
                unresolved.push(id);
            }
        }
        unresolved
    }

    /// The name the interface prints for a group: its trimmed name, or the id when the group is gone
    /// or unnamed.
    ///
    /// One composer, because three surfaces must agree — the graph header's meta, the `m` window's
    /// slot rows and the runtime-server memory. They disagreed once: the header fell back to the id
    /// while the slot row printed nothing at all, so one server had two answers on one screen.
    #[must_use]
    pub fn group_label(&self, id: GroupId) -> String {
        self.groups
            .iter()
            .find(|group| group.id == id)
            .map(|group| group.name.trim())
            .filter(|name| !name.is_empty())
            .map_or_else(|| id.to_string(), str::to_owned)
    }

    /// The endpoint of a server this session has loaded, for the chain map.
    ///
    /// The catalogue first, then the cache: the catalogue is the live answer for the current group and
    /// should win if a row was edited, and the cache is the fallback that makes a WARP-group Primary
    /// resolvable from a subscription group.
    #[must_use]
    pub fn server_endpoint(&self, id: ServerId) -> Option<(String, u16)> {
        self.catalog
            .row(id)
            .map(|row| (row.address.to_string(), row.port))
            .or_else(|| {
                self.seen_endpoints
                    .get(&id)
                    .map(|(host, port)| (host.to_string(), *port))
            })
    }

    #[must_use]
    pub fn from_bootstrap(b: neko_domain::BootstrapSnapshot) -> Self {
        let mut catalog = UiCatalog::empty();
        let mut cursor = None;
        let mut live = HashMap::new();
        if let Some(c) = b.catalog {
            live = c
                .live
                .into_iter()
                .map(|entry| (entry.server_id, entry))
                .collect();
            cursor = c.rows.first().map(|r| r.id);
            cursor = catalog.replace(c.revision, c.rows, ServerSort::Original, cursor);
        }
        let mut state = Self {
            mode: b.info.mode,
            base_port: b.info.base_port,
            status: b.status.clone(),
            service: ServiceSnapshot::default(),
            // Filled by [`Self::set_groups`] below rather than here, so the bootstrap goes through the
            // same funnel as every reload — a struct literal is the one place a filter is easy to
            // forget, and forgetting it here would be the worst of the six: this is the first list the
            // `G` modal ever renders. See the field's own documentation for the invariant.
            groups: Vec::new(),
            profiles: b.profiles,
            profile_rules: HashMap::new(),
            subscriptions: b.subscriptions,
            catalog,
            live,
            focus: FocusPanel::Servers,
            cursor_id: cursor,
            viewport_start: 0,
            zapret_view: false,
            zapret_cursor: None,
            zapret_viewport_start: 0,
            // The group is not put away until the user says so, and it is the *only* thing this flag
            // records (`ADR-0106`): whether the group exists at all is a fact about `groups`, which the
            // walk order reads directly. A machine that has nodes therefore sees the group again after
            // a restart, which is the reported defect; a machine that has none has no row to hide.
            warp_hidden: false,
            zapret_hidden: false,
            chain_quic_warned: HashSet::new(),
            mega_control: None,
            sort: ServerSort::Original,
            group_sort: GroupSort::Original,
            selected_id: b.status.selected_primary_server_id,
            runtime: b.status.runtime,
            zapret: ZapretEngineSnapshot::default(),
            dns: neko_domain::DnsSnapshot::default(),
            zapret_catalog: neko_control::ZapretCatalog::default(),
            zapret_in_flight: None,
            zapret_exits: None,
            // A rebuild cannot be mid-transaction: the operations list comes from the bootstrap's
            // own status, so the hold is re-taken by `upsert_operation` the moment a running
            // restore is reported to this state.
            restore_tier_hold: false,
            lan_interface: None,
            layer: b.layer,
            live_flows: None,
            seen_endpoints: HashMap::new(),
            seen_labels: HashMap::new(),
            zapret_router_strikes: 0,
            logs: b.log_tail,
            log_scroll: 0,
            log_follow: true,
            log_unseen_lines: 0,
            graph: GraphMode::Off,
            traffic: TrafficHistory::new(),
            traffic_connection: None,
            modal: None,
            flash: None,
            flash_severity: FlashSeverity::Neutral,
            flash_expires_at: None,
            rows_formatted_this_frame: 0,
            projection_dirty: false,
            effects_enabled: b.info.effects_enabled,
            effects_tick: 0,
            exit_requested: false,
            backend_transition: None,
        };
        if state.socks_channel_count() > 0 {
            state.graph = state.initial_graph_mode();
        }
        state.set_groups(b.groups);
        state.sync_traffic_connection_from_catalog();
        state.remember_endpoints();
        state
    }

    /// Replace the group list, keeping the raw tier's storage partition out of it, and re-derive the
    /// one thing that names a group.
    ///
    /// The funnel every assignment to [`Self::groups`] goes through — the bootstrap, a reload, a
    /// reorder, a refresh and an import — so the invariant the field documents holds by construction
    /// rather than by five call sites remembering it.
    ///
    /// It filters with `neko_control::user_groups`, the same predicate `AppService::groups` applies,
    /// which is what makes the two halves agree: a daemon that already hid the partition and a TUI
    /// that filters it again reach the same list, and a TUI talking to a daemon of an older build is
    /// corrected here rather than showing the row until the next upgrade.
    ///
    /// # Why it also refreshes the traffic label
    ///
    /// `TrafficConnectionMeta::group_label` is the group's **name** looked up in this list, and it
    /// falls back to the raw `group_id` when the lookup misses. So a list that changes without the
    /// label following is a header that shows a UUID where it used to show a name — the same class of
    /// defect as the partition row, one layer down, and one nothing else would correct until the next
    /// event. Doing it here rather than at each caller is the same argument as the filter: a rule that
    /// every caller has to remember is a rule the sixth caller will not.
    ///
    /// A reorder goes through this too, and that is deliberate: the reorder names the groups the user
    /// can see, and the control layer completes the permutation with the partitions it keeps hidden
    /// (`neko_control::complete_group_reorder`). Filtering here cannot drop one of them from the
    /// store, because the caller never held them in the first place.
    pub fn set_groups(&mut self, groups: Vec<GroupSummary>) {
        self.groups = neko_control::user_groups(groups);
        self.refresh_traffic_connection_group_label();
    }

    /// Whether this backend offers the snapshot layer (snapshot handbook §10.3).
    ///
    /// The capability, not the minor version: a daemon of an older build answers without the key, and
    /// a key that appears to do nothing is worse than one that is not there. Every layer key and
    /// every layer modal is behind this.
    #[must_use]
    pub fn layer_capable(&self) -> bool {
        self.status
            .info
            .capabilities
            .iter()
            .any(|capability| capability == "layer")
    }

    /// Whether this backend offers LAN sharing (`HB` `D-17`).
    ///
    /// The capability, not the minor version, for the same reason [`Self::layer_capable`] reads the
    /// capability: a daemon of an older build answers without the key, and a key that appears to do
    /// nothing is worse than one that is not there. Every Share key and the modal itself are behind
    /// this — a build whose daemon does not announce `lan_share` says so and opens nothing.
    ///
    /// The name comes from `neko_domain::CAP_LAN_SHARE`, which is the single definition of the
    /// contract; a literal here would be a second one and a typo would hide the feature silently.
    #[must_use]
    pub fn lan_share_capable(&self) -> bool {
        self.status
            .info
            .capabilities
            .iter()
            .any(|capability| capability == neko_domain::CAP_LAN_SHARE)
    }

    /// The connections the Share modal offers, in the runtime's own order (`HB` §9.2).
    ///
    /// Read from **`applied`**, which is the truth about what is listening, and filtered by
    /// [`Self::effective_connection`] so a connection whose slot is not ready is not offered: sharing
    /// a listener that is not up would produce an address and a URI that nothing answers.
    ///
    /// `desired` is deliberately not consulted. It holds intent, and after a refused apply the two
    /// disagree (`F-3`) — a list built from it would offer a connection that is not running, which is
    /// the claim `R-01` forbids the interface to make.
    #[must_use]
    pub fn shareable_connections(&self) -> Vec<AppliedConnection> {
        self.runtime
            .applied
            .connections
            .iter()
            .filter(|connection| self.effective_connection(connection.server_id).is_some())
            .cloned()
            .collect()
    }

    /// Every live loopback SOCKS5 endpoint the acquire modal may route the registration through.
    ///
    /// **Derived on every call, never stored.** The list is the running plan, not a configuration
    /// value: the Primary and every AUX connection come from `applied.connections` (the ports the
    /// runtime actually bound, `D-22`), and the zapret exits come from the corroborated exit list.
    /// A port that is not listening cannot be offered, which is the whole reason this is computed
    /// rather than remembered.
    ///
    /// **A wildcard bind is offered, a specific foreign address is not.** `_` (LAN sharing) makes the
    /// runtime bind `0.0.0.0`/`::`, which is still reachable at `127.0.0.1:<port>` — that is what a
    /// wildcard means. Filtering on `is_loopback()` hid the whole Primary/AUX plan of every user who
    /// had ever shared a channel, and left only the zapret exits in the row. The list therefore
    /// accepts a loopback **or an unspecified** address and skips only a listener pinned to another
    /// interface, which this machine's registrar cannot dial through loopback.
    /// Duplicates are collapsed — the same port can be both an applied connection and an exit only if
    /// the plan is broken, and offering it twice would make `←/→` look stuck.
    #[must_use]
    pub fn warp_via_ports(&self) -> Vec<u16> {
        let mut ports = Vec::new();
        for connection in &self.runtime.applied.connections {
            let ip = connection.socks_addr.ip();
            if ip.is_loopback() || ip.is_unspecified() {
                let port = connection.socks_addr.port();
                if !ports.contains(&port) {
                    ports.push(port);
                }
            }
        }
        if let Some(status) = &self.zapret_exits {
            for exit in status.exits.iter().filter(|exit| exit.running) {
                let Some(port) = exit.host_port else {
                    continue;
                };
                if !ports.contains(&port) {
                    ports.push(port);
                }
            }
        }
        ports
    }

    /// The via entry that is actually usable right now.
    ///
    /// The modal stores a port; this answers whether that port is still in the derived list. A
    /// selection that went away reads as `None` (the default `—`) rather than being passed to the
    /// registrar, so a create can never be sent through a listener that stopped between the draw and
    /// the keypress.
    #[must_use]
    pub fn warp_via_selected(&self, via: Option<u16>) -> Option<u16> {
        let port = via?;
        self.warp_via_ports().contains(&port).then_some(port)
    }

    /// Whether `colo` is in the configuration's undesirable list (`ADR-0217`).
    ///
    /// Case-insensitive and trimmed on both sides: the config is hand-written and `dme` means the
    /// same platform as `DME`. An empty code is never undesirable.
    #[must_use]
    pub fn colo_is_unwanted(&self, colo: &str) -> bool {
        let colo = colo.trim();
        !colo.is_empty()
            && self
                .status
                .warp_unwanted_colos
                .iter()
                .any(|code| code.eq_ignore_ascii_case(colo))
    }

    /// The acquire panel's endpoint order: desirable colos first, then ping, then address.
    ///
    /// Recomputed wherever the list changes (a scan appended rows, a device switched), so a new row
    /// lands in the right place immediately rather than waiting for a redraw that re-sorts.
    #[must_use]
    pub fn sorted_warp_endpoints(
        &self,
        endpoints: &[neko_domain::WarpEndpointSummary],
    ) -> Vec<neko_domain::WarpEndpointSummary> {
        let mut rows = endpoints.to_vec();
        rows.sort_by(|left, right| {
            let unwanted = |row: &neko_domain::WarpEndpointSummary| {
                row.colo
                    .as_deref()
                    .is_some_and(|colo| self.colo_is_unwanted(colo))
            };
            unwanted(left)
                .cmp(&unwanted(right))
                .then_with(|| {
                    left.latency_ms
                        .unwrap_or(u32::MAX)
                        .cmp(&right.latency_ms.unwrap_or(u32::MAX))
                })
                .then_with(|| left.address.cmp(&right.address))
                .then_with(|| left.port.cmp(&right.port))
        });
        rows
    }

    /// The canonical URI the Share modal shows for its current selection (`D-09`, `D-22`).
    ///
    /// Both halves come from sources that cannot invent a value: the **address** from the modal's own
    /// sampled list — never `127.0.0.1` or `0.0.0.0`, which `HB` §9.7 forbids — and the **port** from
    /// `applied.connections[].socks_addr`, which is the port the runtime actually bound and not
    /// necessarily the default, because the whole block moves with `NEKOTUI_BASE_PORT` (`D-22`).
    ///
    /// The name after the `#` is generated by the same call from the same two numbers (`ADR-0146`),
    /// so the label a client shows cannot name a different channel than the address it follows.
    ///
    /// `None` when there is nothing to build: no selection, no sampled address, or no applied
    /// connection for the selection. The caller renders the absence rather than a URI made of a guess,
    /// and the one place the string is built is `neko_domain::lan::share_uri` (`R-07`).
    #[must_use]
    pub fn share_uri_for(&self, share: &ShareState) -> Option<String> {
        let id = share.selected?;
        let address = share.current_address()?;
        let port = self
            .runtime
            .applied
            .connections
            .iter()
            .find(|connection| connection.server_id == id)?
            .socks_addr
            .port();
        Some(neko_domain::lan::share_uri(address.address, port))
    }

    /// Whether a snapshot restore is running (snapshot handbook §13.3 UI-1, UI-2).
    ///
    /// Read from the operation list rather than from a flag of our own: the operation is the daemon's
    /// record of the transaction, and a local flag would drift the moment the TUI reconnected to a
    /// daemon that had started one — or lost a `ResyncRequired`.
    #[must_use]
    pub fn layer_restore_running(&self) -> bool {
        self.status.operations.iter().any(|operation| {
            operation.kind == neko_domain::OperationKind::LayerRestore
                && matches!(
                    operation.state,
                    neko_domain::OperationState::Pending | neko_domain::OperationState::Running
                )
        })
    }

    pub fn set_flash(&mut self, message: String) {
        self.set_flash_with_severity(message, FlashSeverity::Success);
    }

    pub fn set_notice(&mut self, message: String) {
        self.set_flash_with_severity(message, FlashSeverity::Neutral);
    }

    pub fn set_error_flash(&mut self, message: String) {
        self.set_flash_with_severity(message, FlashSeverity::Error);
    }

    pub fn set_flash_with_severity(&mut self, message: String, severity: FlashSeverity) {
        self.flash = Some(message);
        self.flash_severity = severity;
        self.flash_expires_at = Some(Instant::now() + FOOTER_EVENT_TTL);
    }

    pub fn expire_flash(&mut self, now: Instant) -> bool {
        if self.flash.is_some()
            && self
                .flash_expires_at
                .is_some_and(|expires_at| now >= expires_at)
        {
            self.flash = None;
            self.flash_severity = FlashSeverity::Neutral;
            self.flash_expires_at = None;
            true
        } else {
            false
        }
    }
    #[must_use]
    pub fn current_group_index(&self) -> Option<usize> {
        let id = self.status.current_group_id?;
        self.groups.iter().position(|g| g.id == id)
    }

    /// The stored groups in the order the table walks them: `groups` indices, permuted by
    /// [`Self::group_sort`] and with the hidden `WARP` group left out.
    ///
    /// # Computed, not cached
    ///
    /// There is deliberately no `group_order: Vec<usize>` field. `groups` is assigned from six
    /// different places (the bootstrap, a reload, a reorder, a delete, a refresh, an import), and a
    /// cached permutation would have to be invalidated at every one of them — the failure mode being
    /// a cursor that points at one row while `Enter` acts on another, which is the exact class of bug
    /// the virtual entry's offset already had to be written out of the code once. The sort is
    /// `O(n log n)` over a few hundred in-memory rows, which is microseconds, and it is called at
    /// most a handful of times per keystroke and per frame. Correctness over a cache that cannot be
    /// wrong is the right trade here.
    ///
    /// # The hidden group is filtered here, and here only
    ///
    /// `ADR-0112`: hiding the `WARP` group is *a filter on the walk*, not a second group the order
    /// has to be told about. The filter is applied before the sort so the two directions of
    /// [`Self::group_ref_at`] and [`Self::group_ref_position`] cannot disagree about which rows are in
    /// the order — the property `[`/`]`, the `G` modal's cursor and the group bar's `i/n` all rest on.
    /// Doing it in the renderer instead would leave the arrow keys landing on a row the bar does not
    /// list, which is the same "cursor and action disagree" failure the missing cache is about.
    ///
    /// # The `WARP` group is pinned to the front, and that is not a sort
    ///
    /// `ADR-0113`: the group `w` reveals sits **beside the virtual `Zapret` entry and ahead of
    /// `Default`**, so it is extracted before the sort is even consulted. Pinning it inside the sorted
    /// branch would make its position depend on `group_sort`, and `Original` — the state the order is
    /// in until the user asks for something else — returns the database order untouched. A group the
    /// user can neither rename nor move has to have a place that no sort can take away from it, and
    /// this is that place. It is a *position*, not a fourth difference of the node: the contents are
    /// ordinary rows and nothing here looks at them.
    ///
    /// # Stability is load-bearing
    ///
    /// `sort_by` is stable, so rows that compare equal keep the database's order. Without that, two
    /// groups with the same server count would shuffle on every keystroke — and `Original` returns
    /// the identity permutation untouched, which is what makes clearing the sort restore the order
    /// the user arranged by hand.
    #[must_use]
    pub fn group_order(&self) -> Vec<usize> {
        let visible: Vec<usize> = (0..self.groups.len())
            .filter(|&index| !(self.warp_hidden && is_warp_group(&self.groups[index])))
            .collect();
        let (mut warp, rest): (Vec<usize>, Vec<usize>) = visible
            .into_iter()
            .partition(|&index| is_warp_group(&self.groups[index]));
        if !self.group_sort.is_sorted() {
            warp.extend(rest);
            return warp;
        }
        // Partition first, then sort only the tail: `Default` is pinned, and pinning it by sorting it
        // into place would need a key no other row can have.
        let (pinned, mut rest): (Vec<usize>, Vec<usize>) = rest.into_iter().partition(|&index| {
            self.groups[index]
                .name
                .eq_ignore_ascii_case(PINNED_GROUP_NAME)
        });
        let sort = self.group_sort;
        rest.sort_by(|&left, &right| {
            let (left, right) = (&self.groups[left], &self.groups[right]);
            match sort {
                GroupSort::Original => Ordering::Equal,
                GroupSort::NameAsc => group_name_cmp(&left.name, &right.name),
                GroupSort::NameDesc => group_name_cmp(&right.name, &left.name),
                GroupSort::ServersAsc => left.server_count.cmp(&right.server_count),
                GroupSort::ServersDesc => right.server_count.cmp(&left.server_count),
            }
        });
        warp.extend(pinned);
        warp.extend(rest);
        warp
    }

    /// The 0-based position of the current entry in that order — the `G` modal's cursor.
    ///
    /// The modal's cursor is a **position**, so opening it on [`Self::current_group_index`] put the
    /// cursor on whichever group happened to sit at that slot in the walk order: identical while the
    /// order is the database's own, and wrong the moment a sort or the virtual entry shifts it. One
    /// conversion, here, for every caller that opens the modal on "the group the table is showing".
    #[must_use]
    pub fn current_group_position(&self) -> Option<usize> {
        self.current_group_ref()
            .and_then(|reference| self.group_ref_position(reference))
    }

    /// The 1-based position of the **current entry** in the whole walk — the virtual `Zapret` entry
    /// counted when it is present — or `None` when nothing is selected at all.
    ///
    /// The group bar's `i/n` reads this rather than [`Self::current_group_index`], and it has to:
    /// `]` steps through the walk, so a bar numbering the database's order would count `3/40` and
    /// then `37/40` on the next press. The two numbers must come from the same walk.
    ///
    /// # Why the virtual entry is counted (`ADR-0114`)
    ///
    /// The walk is **one** sequence: `Zapret` when the tier is up, then the `WARP` group, then
    /// `Default` and the rest. The bar used to number the stored half of it, which is why a machine
    /// with the tier armed read `1/93` on the `WARP` group while `[` from that same group lands on
    /// `Zapret` first — the numerator and the key disagreed about where the user was standing. The
    /// three now read `1/94`, `2/94`, `3/94`, which is the order `[`/`]` walks and the order the `G`
    /// modal lists; with the tier down the same machine reads `1/93` on `WARP`, because the walk is
    /// one shorter.
    ///
    /// The denominator that goes with this is [`Self::group_count`], never `groups.len()` — the pair
    /// is one walk read in two places, and mixing them is what produced the `2/1` reading the old
    /// numerator was written to avoid.
    #[must_use]
    pub fn current_group_number(&self) -> Option<usize> {
        self.current_group_ref()
            .and_then(|reference| self.group_ref_position(reference))
            .map(|position| position.saturating_add(1))
    }

    /// Whether the virtual `Zapret` entry is part of the navigation order.
    ///
    /// The entry is present while the raw tier is **on** — which is §4's own rule ("`z` enables … a
    /// virtual group appear", "`z` again … the virtual group disappears") and the one the user asked
    /// for — **or while its last start failed**. ADR-0036 made it unconditional to keep `i/n` from
    /// moving under the reader; ADR-0037 reverses that, and the movement is bounded by the fact that
    /// the only thing which changes this flag is an explicit plane transition.
    ///
    /// It reads [`Self::zapret_enabled`] rather than [`Self::zapret_active`] because "on" now includes
    /// an armed-but-idle tier, and the group is the only route to the strategies: deciding this on
    /// "steering" would hide the group the instant the user armed it.
    ///
    /// # Why `Failed` is present and `Idle` is not
    ///
    /// `Failed` is a *result*, not an off switch: a strategy start failed, and the tier the user
    /// established has not been taken away by anyone. The report that produced ADR-0160 was the
    /// opposite: a failed **host-engine fallback** published `Failed` on the engine watch, and the
    /// group disappeared as if `z` had been pressed, taking with it the rows the user needed to
    /// retry. Presence is therefore "on **or** the last attempt failed", and `z` on `Failed` still
    /// means **arm again** ([`crate::app`]'s `zapret_toggle_stops` reads the narrower predicates) —
    /// so a failure cannot hide the way out of itself.
    ///
    /// `Starting`/`Stopping` are present through [`Self::zapret_plane_held`], which is the predicate
    /// that already knows a transition is not `Idle`; consulting only `zapret_enabled` made the group
    /// blink for the length of a host-engine transition.
    #[must_use]
    pub fn zapret_entry_present(&self) -> bool {
        self.zapret_entry_available() && !self.zapret_hidden
    }

    /// Whether the tier is on at all, regardless of the session's hide (`ADR-0252`).
    ///
    /// Split from [`Self::zapret_entry_present`] so the key handler can tell "there is a live tier
    /// behind a hidden row" from "the tier is off": the first is a reveal, the second is an arm.
    #[must_use]
    pub fn zapret_entry_available(&self) -> bool {
        self.zapret_enabled()
            || self.zapret_plane_held()
            || self.zapret.status == ZapretEngineStatus::Failed
    }

    /// Whether the group the table is showing is the `WARP` group (`ADR-0112`).
    ///
    /// The one predicate the two remaining differences are built on: `a` opens the tunnel modal
    /// (`D1`) and a paste is refused (`D2`) exactly when this is true, and both read the answer from
    /// here rather than from a second copy of the name test — the same argument `paste_refusal` makes
    /// for its two callers.
    ///
    /// It is a fact about the **selection**, not about the `warp` snapshot: the group's nodes are
    /// ordinary `servers` rows in [`Self::catalog`], so "the user is looking at WARP" is answered by
    /// which group `status.current_group_id` names, exactly as it is for every other group.
    ///
    /// `cfg`-free, paired with [`is_warp_group`]'s two arms: the caller is the key handler, which
    /// exists in every build, and a `cfg` on it would put one on `Action::AddServers`.
    #[must_use]
    pub fn in_warp_group(&self) -> bool {
        !self.zapret_view
            && self
                .current_group_index()
                .is_some_and(|index| is_warp_group(&self.groups[index]))
    }

    /// One entry of the main table's navigation order — the virtual group first, then every real
    /// group.
    ///
    /// The order is *derived* rather than stored, so a virtual member cannot drift out of sync with
    /// `groups`, and the one virtual entry is a `GroupRef` rather than a `GroupSummary` because a
    /// fabricated summary would claim a `GroupId` that no `groups` row backs — exactly the collision
    /// §4.2 exists to prevent.
    ///
    /// `Zapret` is first when it is present, which is the order `ADR-0100` fixed: the raw tier is the
    /// older subsystem and the one that sits closest to the traffic. The `WARP` group is a real group
    /// and takes its place among the others (`ADR-0112`) — except that [`Self::group_order`] drops it
    /// while [`Self::warp_hidden`] is set, which is why this counts the walk rather than `groups`.
    #[must_use]
    pub fn group_count(&self) -> usize {
        self.group_order()
            .len()
            .saturating_add(usize::from(self.zapret_entry_present()))
    }

    /// Which entry the group bar is on, if any.
    ///
    /// `None` when no real group is selected *and* the virtual view is not current — the state a fresh
    /// install is in, where the bar says "no groups".
    ///
    /// It is also `None` for a real group that the walk order does not hold, which since `ADR-0112` is
    /// reachable: hiding the `WARP` group leaves `status.current_group_id` naming a row the bar no
    /// longer lists. `w` moves the selection off the group in the same keypress, so the bar is right in
    /// the frame that matters; this guard is what keeps it right in any other.
    #[must_use]
    pub fn current_group_ref(&self) -> Option<GroupRef> {
        if self.zapret_view && self.zapret_entry_present() {
            return Some(GroupRef::Zapret);
        }
        let index = self.current_group_index()?;
        self.group_order()
            .contains(&index)
            .then_some(GroupRef::Real(index))
    }

    /// The entry at a position in that order, the virtual one first when it is present.
    ///
    /// The stored half goes through [`Self::group_order`], so a position means the row the user is
    /// looking at rather than the row the database happens to hold there: `[`/`]`, the `G` modal's
    /// cursor and the group bar all walk this one function, which is what keeps a sorted view from
    /// being a view the navigation disagrees with — and, since `ADR-0112`, a *hidden* group from being
    /// a row the arrow keys still land on.
    ///
    /// The virtual slot is conditional, so the offset applied to the stored half is its presence
    /// rather than a constant: with the raw tier up, position 0 is `Zapret` and position 1 is the first
    /// real group, and the same code has to answer correctly when it is not.
    #[must_use]
    pub fn group_ref_at(&self, position: usize) -> Option<GroupRef> {
        let zapret = usize::from(self.zapret_entry_present());
        if zapret == 1 && position == 0 {
            return Some(GroupRef::Zapret);
        }
        let index = self
            .group_order()
            .get(position.saturating_sub(zapret))
            .copied()?;
        Some(GroupRef::Real(index))
    }

    /// The position of an entry in that order — the inverse of [`Self::group_ref_at`].
    ///
    /// `None` for an entry that is not in the order, which is why the virtual arm tests its own
    /// presence rather than returning a constant: with `Zapret` down, a `Zapret` that answered
    /// `Some(0)` would claim the slot the first real group occupies.
    ///
    /// It is also `None` for a stored group the order does not hold, and since `ADR-0112` that is a
    /// reachable state rather than a defensive one: the `WARP` group the user put away is a row in
    /// `groups` and not in the walk. The callers would rather skip a step than move the cursor to row
    /// 0 on a group they cannot find — and `w` is what moves the selection when it hides one.
    #[must_use]
    pub fn group_ref_position(&self, reference: GroupRef) -> Option<usize> {
        let zapret = usize::from(self.zapret_entry_present());
        match reference {
            GroupRef::Zapret => self.zapret_entry_present().then_some(0),
            GroupRef::Real(index) => self
                .group_order()
                .iter()
                .position(|&row| row == index)
                .map(|position| position.saturating_add(zapret)),
        }
    }

    /// Leave the virtual `Zapret` view when the entry has left the order.
    ///
    /// Called after anything that can change the plane's liveness. Leaving the view is all that is
    /// needed to hand focus to its neighbour: the view never touched `status.current_group_id`, so
    /// the bar and the table return to the real group that was already selected. Returns whether
    /// anything changed, so the caller can repaint only when it did.
    pub fn reconcile_zapret_view(&mut self) -> bool {
        // A tier that left the order on its own — stopped from another path, or a reset — also
        // releases the session's hide. Keeping the flag set would start the *next* arm hidden,
        // which is the one state the user never asked for.
        if !self.zapret_entry_available() {
            self.zapret_hidden = false;
        }
        if self.zapret_view && !self.zapret_entry_present() {
            self.zapret_view = false;
            return true;
        }
        false
    }

    /// Record the session's own hide of the virtual `Zapret` entry (`ADR-0252`).
    ///
    /// One setter, the counterpart of [`Self::set_warp_hidden`]. Hiding does not touch the tier.
    pub fn set_zapret_hidden(&mut self, hidden: bool) {
        self.zapret_hidden = hidden;
    }

    /// Record the session's own hide (`ADR-0106`, `ADR-0112`).
    ///
    /// One setter for the one field `w` owns. There is no derivation to follow it any more: the walk
    /// order reads the field directly, so the frame after the keypress shows the group — or does not —
    /// with no reconcile in between.
    pub fn set_warp_hidden(&mut self, hidden: bool) {
        self.warp_hidden = hidden;
    }

    /// Every strategy in the `Zapret` view, in catalog order.
    #[must_use]
    pub fn zapret_strategies(&self) -> Vec<&ZapretStrategySummary> {
        self.zapret_catalog.strategies()
    }

    /// Where the `Zapret` view's cursor is, by position.
    #[must_use]
    pub fn zapret_cursor_pos(&self) -> Option<usize> {
        let cursor = self.zapret_cursor.as_ref()?;
        self.zapret_strategies()
            .iter()
            .position(|strategy| &strategy.id == cursor)
    }

    /// Patch one strategy row from a test observation, refusing a stale one.
    ///
    /// The `update_rev` guard is the same one the `ServerPatched` arm applies: a sweep rewrites one
    /// row every few seconds and its observations can overtake each other on the wire, so an older
    /// one must not overwrite a newer one. Returns whether the row changed, which is what lets the
    /// caller skip a repaint for an event it already had.
    ///
    /// `outcome` and `degree` are taken together rather than separately because the store writes the
    /// columns behind them in one statement: a row showing a fresh verdict next to the previous
    /// numbers would be exactly the disagreement the degree exists to remove.
    #[must_use]
    pub fn apply_zapret_strategy_patch(
        &mut self,
        id: &neko_domain::ZapretStrategyId,
        update_rev: u64,
        outcome: Option<TestOutcome>,
        degree: Option<ZapretTestDegree>,
    ) -> bool {
        let Some(row) = self
            .zapret_catalog
            .groups
            .iter_mut()
            .flat_map(|group| group.strategies.iter_mut())
            .find(|strategy| &strategy.id == id)
        else {
            return false;
        };
        if update_rev < row.update_rev {
            return false;
        }
        row.last_test = outcome;
        row.last_test_degree = degree;
        row.update_rev = update_rev;
        // The one place that knows which row is in flight. An announcement sets it; any later
        // observation of that row (the step's patch, a restore, or a re-emitted row) clears it. A
        // refused patch returns above and moves nothing, so a stale announcement cannot win.
        if outcome == Some(TestOutcome::Testing) {
            self.zapret_in_flight = Some(*id);
        } else if self.zapret_in_flight == Some(*id) {
            self.zapret_in_flight = None;
        }
        true
    }

    /// Replace the whole catalog and keep the in-flight row visible (`ADR-0197`).
    ///
    /// Every full re-read goes through here. A plain assignment silently drops
    /// [`TestOutcome::Testing`], because the store never persists it and a freshly read row therefore
    /// holds only its previous verdict. Re-applying the transient verdict at the row's **own**
    /// revision keeps the step's later patch — which carries the bumped revision — able to replace
    /// it, and keeps the revision out of the business of a value no store wrote.
    pub fn replace_zapret_catalog(&mut self, catalog: neko_control::ZapretCatalog) {
        self.zapret_catalog = catalog;
        self.reapply_zapret_in_flight();
    }

    fn reapply_zapret_in_flight(&mut self) {
        let Some(id) = self.zapret_in_flight else {
            return;
        };
        let Some(row) = self
            .zapret_catalog
            .groups
            .iter_mut()
            .flat_map(|group| group.strategies.iter_mut())
            .find(|strategy| strategy.id == id)
        else {
            // The row is gone. A marker for a row no step patch can ever name would be re-applied
            // forever, so the replacement that removed the row also ends the in-flight state.
            self.zapret_in_flight = None;
            return;
        };
        row.last_test = Some(TestOutcome::Testing);
        row.last_test_degree = None;
    }

    /// Forget the in-flight row when the operation that owned it has finished.
    ///
    /// A cancelled or failed sweep can end between the announcement and the step that would have
    /// replaced it. The step's patch normally clears the marker; this is the path that has no step.
    pub fn clear_zapret_in_flight(&mut self) {
        self.zapret_in_flight = None;
    }

    /// The strategy the `Zapret` view's cursor is on.
    #[must_use]
    pub fn zapret_row_at(&self, position: usize) -> Option<&ZapretStrategySummary> {
        self.zapret_strategies().get(position).copied()
    }
    #[must_use]
    pub fn cursor_row(&self) -> Option<&ServerSummary> {
        let pos = self.catalog.cursor_pos(self.cursor_id)?;
        self.catalog.row_by_projection(pos)
    }
    #[must_use]
    pub fn current_subscription(&self) -> Option<&Subscription> {
        let group = self.status.current_group_id?;
        self.subscriptions.iter().find(|s| s.group_id == group)
    }

    #[must_use]
    pub fn effective_connection(&self, server_id: ServerId) -> Option<&AppliedConnection> {
        self.runtime.applied.connections.iter().find(|connection| {
            connection.server_id == server_id && self.connection_ready(connection)
        })
    }

    /// Whether an applied connection is a **running** channel (`ADR-0243`).
    ///
    /// The Primary and the AUX set are read from their slots. A third-level row is deliberately not:
    /// [`RuntimeSlot::Mega`] is an **aggregate** — `Degraded` as soon as one of several planned
    /// chains failed (`ADR-0240`) — so reading it per row would blank the healthy siblings exactly
    /// when the user most needs to see which one survived. `ChainSnapshot::mega` is the per-chain
    /// fact (`ADR-0241`): presence there means that child's own process started and its listeners
    /// bound, and the port match keeps the answer tied to the listener this connection describes.
    fn connection_ready(&self, connection: &AppliedConnection) -> bool {
        if connection.primary {
            return runtime_slot_ready(&self.runtime, RuntimeSlot::Primary);
        }
        if self.mega_parent_port(connection.server_id).is_some() {
            let port = connection.socks_addr.port();
            return self
                .runtime
                .chain
                .mega
                .iter()
                .any(|mega| mega.server == connection.server_id && mega.port == port);
        }
        runtime_slot_ready(&self.runtime, RuntimeSlot::Aux)
    }

    /// The AUX channel a server enters through when it is a **third-level** member (`ADR-0243`).
    ///
    /// Read from the **plan**, because that is where the role lives: an applied connection carries
    /// only `primary`, so a third-level row and an AUX row are indistinguishable in the snapshot. A
    /// `None` means "an ordinary connection" — Primary or second-level AUX — and is the answer for
    /// every row before the third level existed.
    #[must_use]
    pub fn mega_parent_port(&self, server_id: ServerId) -> Option<u16> {
        self.runtime
            .desired
            .as_ref()?
            .connections
            .iter()
            .find(|connection| connection.server_id == server_id)?
            .parent_port
    }

    /// The public SOCKS port `server_id` holds as a **channel**, or `None`.
    ///
    /// "Channel" is deliberately wider than "AUX": a third-level exit is a listener too, and
    /// `shift+t` / `shift+o` on such a row must work exactly as they do one level up (`ADR-0243`).
    /// The role the row holds is the caller's business — [`Self::mega_parent_port`] answers it.
    ///
    /// Read from the **applied** snapshot, and that is the point: "this server has a channel" is a
    /// fact about a bound listener, not about an intent. A server whose enable is still in flight has
    /// no port yet, and the honest answer for it is the same one a server with no channel gets.
    #[must_use]
    pub fn aux_channel_port(&self, server_id: ServerId) -> Option<u16> {
        self.runtime
            .applied
            .connections
            .iter()
            .find(|connection| !connection.primary && connection.server_id == server_id)
            .map(|connection| connection.socks_addr.port())
    }

    /// The SOCKS ports the plan currently offers to a router (`ADR-0247`).
    ///
    /// The Primary's configured base is always present — it is the port a stopped runtime will bind
    /// first, and a router has to be editable before the runtime starts. Everything else comes from
    /// the desired and applied plans, so the settings screen lists real channels and not a block of
    /// numbers nobody asked for.
    #[must_use]
    pub fn router_candidate_ports(&self) -> Vec<u16> {
        let mut ports = vec![self.base_port];
        if let Some(desired) = &self.runtime.desired {
            ports.extend(
                desired
                    .connections
                    .iter()
                    .filter_map(|conn| conn.socks_port),
            );
        }
        ports.extend(
            self.runtime
                .applied
                .connections
                .iter()
                .map(|conn| conn.socks_addr.port()),
        );
        ports.sort_unstable();
        ports.dedup();
        ports
    }

    /// The ports that are **bound right now**, which is what "доступен" means for a rule target.
    ///
    /// An applied connection is the only observation that a listener exists; a planned one is an
    /// intent. A stopped runtime answers empty, and the caller treats that as "do not judge" rather
    /// than as "every target is missing".
    #[must_use]
    pub fn listening_ports(&self) -> Vec<u16> {
        if !matches!(
            self.runtime.applied.status,
            RuntimeStatus::Running | RuntimeStatus::Degraded
        ) {
            return Vec::new();
        }
        let mut ports: Vec<u16> = self
            .runtime
            .applied
            .connections
            .iter()
            .map(|conn| conn.socks_addr.port())
            .collect();
        ports.extend(self.runtime.chain.mega.iter().map(|child| child.port));
        ports.sort_unstable();
        ports.dedup();
        ports
    }

    /// Whether the routers list's `Off` entry is selected (`ADR-0247`).
    ///
    /// A state of the active router, not the absence of one: the row keeps its id, its stored ports
    /// and its remembered selection, and only stops applying its rules to the channels.
    #[must_use]
    pub const fn routing_off(&self) -> bool {
        self.status.routing_off
    }

    /// The profile the list draws at `index`, where position `0` is the virtual `Off` entry.
    #[must_use]
    pub fn router_at(&self, index: usize) -> Option<&Profile> {
        index
            .checked_sub(1)
            .and_then(|index| self.profiles.get(index))
    }

    /// The list position of a stored router, one past the virtual `Off` entry.
    #[must_use]
    pub fn router_position(&self, profile_id: ProfileId) -> usize {
        self.profiles
            .iter()
            .position(|profile| profile.id == profile_id)
            .map_or(0, |position| position + 1)
    }

    /// The active router, when it actually routes at least one port (`ADR-0247`).
    ///
    /// `None` covers "no active row", "the active router is off", and "the list's `Off` entry is
    /// selected": a router that applies nothing must not make the header print `ROUTE`.
    #[must_use]
    pub fn active_router(&self) -> Option<&Profile> {
        if self.status.routing_off {
            return None;
        }
        self.profiles
            .iter()
            .find(|profile| profile.active && !profile.routed_ports().is_empty())
    }

    /// The target ports a router names but nothing is listening on (`ADR-0247`).
    ///
    /// Empty when the runtime is not up: the window must not paint a router red for a machine that
    /// simply has no runtime yet.
    #[must_use]
    pub fn router_missing_ports(&self, profile: &Profile) -> Vec<u16> {
        let live = self.listening_ports();
        if live.is_empty() {
            return Vec::new();
        }
        let Some(rules) = self.profile_rules.get(&profile.id) else {
            return Vec::new();
        };
        let mut wanted = profile.shuffle_targets(rules);
        wanted.retain(|port| !live.contains(port));
        wanted
    }

    #[must_use]
    pub fn effective_connection_count(&self) -> usize {
        self.runtime
            .applied
            .connections
            .iter()
            .filter(|connection| self.connection_ready(connection))
            .count()
    }

    /// How many of the ready channels are **third-level** exits (`ADR-0243`).
    ///
    /// Its own number because the reset prompt names what it stops, and a third level is not an AUX
    /// channel: adding it to the AUX count would tell the user two channels are going down when one
    /// of them is a chain. `effective_connection_count` includes both, so a caller that wants the
    /// second level subtracts this one and the Primary.
    #[must_use]
    pub fn mega_connection_count(&self) -> usize {
        self.runtime
            .applied
            .connections
            .iter()
            .filter(|connection| {
                !connection.primary
                    && self.mega_parent_port(connection.server_id).is_some()
                    && self.connection_ready(connection)
            })
            .count()
    }

    /// How many of the ready channels are also published on the LAN.
    ///
    /// The header's `(N LAN)` counter. It is a **subset** of [`Self::effective_connection_count`],
    /// not a third population: the same readiness filter decides both, so the parenthesised number
    /// can never exceed the one in front of it. `share_lan` is the applied fact — the listener is
    /// bound to a LAN address rather than to loopback — so nothing here re-derives it.
    #[must_use]
    pub fn lan_shared_connection_count(&self) -> usize {
        self.runtime
            .applied
            .connections
            .iter()
            .filter(|connection| connection.share_lan && self.connection_ready(connection))
            .count()
    }

    /// The AUX channel the mega-chain mode is armed on, if the channel is still there (`ADR-0243`).
    ///
    /// `None` is the answer for three different reasons that all mean the same thing to the screen:
    /// the mode is off, the chain intent is gone, or that channel is no longer in the plan. Reading
    /// the plan rather than a stored flag is what makes replacing the AUX node keep the mode and
    /// disconnecting it drop the mode, with no second bookkeeping value to keep in step.
    #[must_use]
    pub fn mega_control_parent_port(&self) -> Option<u16> {
        let control = self.mega_control?;
        if !self.runtime.chain.applied {
            return None;
        }
        let plan = self.runtime.desired.as_ref()?;
        plan.aux()
            .any(|connection| connection.socks_port == Some(control.parent_port))
            .then_some(control.parent_port)
    }

    /// Leave the mode when what it named is gone, and say why.
    ///
    /// Called once per tick from the main loop, the way [`Self::reconcile_zapret_view`] is: a chain
    /// turned off, a parent disconnected, or a restore that replaced the plan all arrive through the
    /// runtime snapshot, and this is the one place those facts converge. The `Zapret` view is the
    /// other source: its numbers mean strategies, and `cursor_id` still names a server row the user
    /// cannot see, so a mode armed on a server's channel is not a mode that can be used there.
    ///
    /// **A window is deliberately not a source** (`ADR-0246`): a modal swallows keys, but the mode
    /// survives it and is still armed when the window closes. That is what lets an import preview, a
    /// confirmation or the group manager be opened mid-session without losing the channel.
    ///
    /// Returns whether something changed, which is what asks for a repaint.
    pub fn reconcile_mega_control(&mut self) -> bool {
        if self.mega_control.is_none() {
            return false;
        }
        // Two facts take the mode away, and neither is a window: the `Zapret` view maps the numbers
        // to strategies, and a channel that left the plan has nothing left to enter through. A group
        // switch, a modal, a confirmation and a finished number all leave the mode armed — the
        // maintainer's report was that arming once and adding several exits meant arming again after
        // every one of them (`ADR-0246`).
        let reason = if self.zapret_view {
            Some("the zapret view is not a server row · `]` back to a group, then `shift+m`")
        } else if self.mega_control_parent_port().is_none() {
            Some("its AUX channel is no longer connected")
        } else {
            None
        };
        let Some(reason) = reason else {
            return false;
        };
        self.mega_control = None;
        self.set_notice(format!(
            "third-level chain arming off · {reason} · press shift+m to arm it again"
        ));
        true
    }

    /// How many zapret exits are serving as SOCKS channels right now.
    ///
    /// A zapret exit **is** an AUX channel: it publishes a local port, a client dials it, and the only
    /// thing separating it from a server's AUX connection is that the storage is a container rather
    /// than a slot (`ADR-0042`). The header counts it for that reason — a machine whose only way out
    /// is a strategy used to read `RUNTIME OFF` in grey while a listener was answering on
    /// `127.0.0.1:<port>`, which is the claim `ADR-0037` forbids this interface to make.
    ///
    /// Read from [`neko_control::ZapretExitRow::is_connected_channel`] and deliberately **not** from
    /// `RuntimeSlot::Zapret`: the slot says the engine is up, the row says a listener answers. A tier
    /// that is running with no published port serves nothing a user can point at, so counting it
    /// would put a number in the header that no client can use.
    #[must_use]
    pub fn zapret_channel_count(&self) -> usize {
        self.zapret_exits.as_ref().map_or(0, |status| {
            status
                .exits
                .iter()
                .filter(|row| row.is_connected_channel())
                .count()
        })
    }

    /// The subset of [`Self::zapret_channel_count`] another device can reach.
    ///
    /// `lan_endpoint` rather than `share_lan`, and the difference is not pedantry: for a container
    /// exit `share_lan` is the *container's* publish address, which on Windows lives inside the WSL2
    /// distribution where no phone can reach it (`ADR-0159`). `lan_endpoint` is stamped only when the
    /// host-side publication is actually running, so it is the field that means "reachable".
    #[must_use]
    pub fn zapret_lan_channel_count(&self) -> usize {
        self.zapret_exits.as_ref().map_or(0, |status| {
            status
                .exits
                .iter()
                .filter(|row| row.is_connected_channel() && row.lan_endpoint.is_some())
                .count()
        })
    }

    /// Every SOCKS channel the header counts: the runtime's own connections **plus** the zapret exits.
    ///
    /// One number, one place. The title row and the header's colour both read this, so the count can
    /// never say `1 SOCKS` on a grey header or `RUNTIME OFF` next to a serving listener.
    #[must_use]
    pub fn socks_channel_count(&self) -> usize {
        self.effective_connection_count() + self.zapret_channel_count()
    }

    /// The LAN-shared subset of [`Self::socks_channel_count`].
    ///
    /// A subset of the number in front of it, by construction: both halves add the same two
    /// populations in the same order.
    #[must_use]
    pub fn socks_lan_channel_count(&self) -> usize {
        self.lan_shared_connection_count() + self.zapret_lan_channel_count()
    }

    #[must_use]
    pub fn primary_connection(&self) -> Option<&AppliedConnection> {
        if !runtime_slot_ready(&self.runtime, RuntimeSlot::Primary) {
            return None;
        }
        self.runtime
            .applied
            .connections
            .iter()
            .find(|connection| connection.primary)
    }

    #[must_use]
    pub fn primary_active(&self) -> bool {
        self.primary_connection().is_some()
    }

    /// Whether a **proxy server** — a node on the Primary or the AUX role — is serving.
    ///
    /// This is the header's green, and it is deliberately narrower than
    /// [`Self::socks_channel_count`] > 0: a zapret exit is a *channel* (it counts in the title
    /// row's number) but it is not a proxy *server* — the machine is exiting through a strategy's
    /// container, and no node of the catalogue is connected. The maintainer's revision is explicit:
    /// green means "a proxy server is on", and a runtime whose only way out is an exit keeps the
    /// channel grey instead. One predicate, read by the colour alone — the count keeps its own,
    /// wider one, so neither can drift into the other's meaning.
    #[must_use]
    pub fn proxy_server_active(&self) -> bool {
        self.effective_connection_count() > 0
    }

    /// Whether an AUX channel is up while the Primary role is not.
    ///
    /// The state the header's sixth colour exists for. An AUX-only runtime is a listener that is
    /// serving traffic while nothing holds the Primary role — neither [`Self::primary_active`] (which
    /// is false) nor "nothing is running" (which is false too) describes it, and before this predicate
    /// the header fell through to `SERVER SELECTED` or `RUNTIME OFF`, i.e. it said nothing was up
    /// while a channel was listening. Read from the observed AUX slot, like every other readiness
    /// predicate here: intent alone never paints the header as connected.
    #[must_use]
    pub fn aux_only_active(&self) -> bool {
        !self.primary_active() && runtime_slot_ready(&self.runtime, RuntimeSlot::Aux)
    }

    /// Whether the TUN is up **and has a channel to exit through**.
    ///
    /// The second half is not pedantry. The slot is the observed fact, but a TUN slot with nothing
    /// behind it is a capture that would black-hole the machine, so the plane is only "active" when
    /// the thing it dials is up too. Before `ADR-0169` that thing could only be the Primary, which is
    /// why this used to read `primary_active()`. Now the TUN can ride an AUX channel, and an
    /// AUX-only runtime — no Primary at all — is a perfectly ordinary state for it, so the condition
    /// is "the Primary **or** the channel the TUN is attached to".
    #[must_use]
    pub fn tun_active(&self) -> bool {
        runtime_slot_ready(&self.runtime, RuntimeSlot::Tun)
            && (self.primary_active() || self.tun_aux_target().is_some())
    }

    /// The port the TUN exits through when it rides an AUX channel, or `None` for a Primary TUN or
    /// no TUN at all (`ADR-0169`).
    ///
    /// Read from the **desired** plan rather than from the applied connections, because the target
    /// is an intent: it is what the next apply will dial, and the gesture that sets it is answered
    /// before the port is bound.
    #[must_use]
    pub fn tun_aux_target(&self) -> Option<u16> {
        self.runtime
            .desired
            .as_ref()
            .and_then(neko_domain::DesiredRuntime::tun_aux_target)
    }

    /// The connection the TUN exits through — the Primary's, or the AUX channel it is attached to.
    ///
    /// `None` when the TUN is down, and also when it is up but its channel is not in the applied
    /// snapshot yet: the second is a real state for the moment between the apply and the connection
    /// landing, and naming a channel that is not there would be the interface claiming a datapath it
    /// cannot see.
    #[must_use]
    pub fn tun_carrier(&self) -> Option<&neko_domain::AppliedConnection> {
        if !runtime_slot_ready(&self.runtime, RuntimeSlot::Tun) {
            return None;
        }
        match self.tun_aux_target() {
            Some(port) => self
                .runtime
                .applied
                .connections
                .iter()
                .find(|connection| !connection.primary && connection.socks_addr.port() == port),
            None => self
                .runtime
                .applied
                .connections
                .iter()
                .find(|connection| connection.primary),
        }
    }

    /// Whether the zapret raw tier is live.
    ///
    /// Derived from the observed slot, like [`Self::tun_active`]: the raw tier owns no socket and no
    /// proxy connection, so it is the slot and nothing else that says whether it is steering.
    ///
    /// "Steering" is the narrow question, and [`Self::zapret_enabled`] is the wide one. They were the
    /// same question until the container placement made a strategy-less tier possible; see that
    /// method for why the distinction is not pedantry.
    #[must_use]
    pub fn zapret_active(&self) -> bool {
        // Both sources are consulted because they answer different questions: the observed slot is
        // "the runtime is steering traffic" and the snapshot is "the engine says it is running". A
        // daemon left live by a previous session shows up in the snapshot before the runtime slot
        // catches up, and the toggle must see it either way.
        runtime_slot_ready(&self.runtime, RuntimeSlot::Zapret)
            || self.zapret.status == ZapretEngineStatus::Running
    }

    /// Whether the raw tier is **on** — armed, or actually steering.
    ///
    /// The wide predicate, and the one the virtual group's presence and the `z` toggle are decided
    /// on. The narrow one is [`Self::zapret_active`], which answers "is a packet being touched".
    ///
    /// # Why the two are different
    ///
    /// On the main path there is no host-side engine process: each strategy runs in its own container
    /// exit, so a user can legitimately enable the tier and start nothing. That state is
    /// [`ZapretEngineStatus::Armed`], and folding it into `zapret_active` would be wrong in both
    /// directions at once — the header and the reset prompt ask the narrow question (nothing is
    /// steering, so nothing is at risk) while the group and the toggle ask the wide one (the tier is
    /// on, so the strategies are reachable and `z` means "off").
    ///
    /// Treating an armed tier as *off* is the failure this prevents, and it is not cosmetic: the
    /// group would vanish the moment the user armed it, taking the strategies with it.
    #[must_use]
    pub fn zapret_enabled(&self) -> bool {
        // The third disjunct is the transaction's, and it is last because it is the one that is not
        // a fact about the tier: it is "the tier's answer has been taken out of the machine's hands
        // until this restore finishes". See [`Self::restore_tier_hold`]. The tier reads `Armed`
        // (blue, *on and waiting*) for the length of it rather than `Off`, which is the reading the
        // transaction's own stop would otherwise produce and which is not what is happening.
        self.zapret_active()
            || self.zapret.status == ZapretEngineStatus::Armed
            || (self.restore_tier_hold && self.layer_restore_running())
    }

    /// Whether the **raw tier** holds the packet path.
    ///
    /// Wider than [`Self::zapret_active`] in one direction and narrower in another. Wider: an engine
    /// in `Starting` or `Stopping` is between two states with its packet filter loaded for part of
    /// the window, so it counts as holding the path; `Idle` and `Failed` do not, because nothing is
    /// steering then — "the engine exists" is not the question. The engine's own snapshot is
    /// consulted alongside the applied slot for the reason [`Self::zapret_active`] gives: a daemon
    /// left live by a previous process is invisible in this process's slots.
    ///
    /// # What it is for now
    ///
    /// It is **not** a TUN gate any more. Until ADR-0048 it existed as one half of the TUN ⇄ raw-tier
    /// exclusion, and the TUN half has been deleted with the exclusion itself: an exit steers inside
    /// its own network namespace, so a host TUN route cannot contend with it and there is nothing to
    /// refuse. What remains is the one question it still answers correctly — "is the tier between two
    /// states" — and its only caller is [`crate::app`]'s `zapret_toggle_stops`, which needs to know
    /// that a tier in `Starting`/`Stopping` must still be told to stop rather than armed again.
    ///
    /// [`ZapretEngineStatus::Armed`] is deliberately **absent** from the set: an armed tier has no
    /// packet filter loaded anywhere, which is what arming means.
    #[must_use]
    pub fn zapret_plane_held(&self) -> bool {
        self.runtime.applied.slots.zapret == RuntimeStatus::Running
            || matches!(
                self.zapret.status,
                ZapretEngineStatus::Starting
                    | ZapretEngineStatus::Running
                    | ZapretEngineStatus::Stopping
            )
    }

    /// The strategy the engine reports as running, when it reports one.
    ///
    /// The **engine's** answer, not the catalog's `active` flag: the catalog row is written by
    /// `ZapretService::enable`/`disable` and read back only when the TUI asks, so it is a record of
    /// what the *database* last heard rather than of what is steering. The two disagree in exactly
    /// the window the user acts in — right after a toggle, or after a crash that left the row
    /// behind — and the row marker used to be drawn from the stale one, which is why a strategy
    /// could carry the "active" star while the plane was down (ADR-0037 decision 3).
    #[must_use]
    pub fn zapret_running_strategy(&self) -> Option<neko_domain::ZapretStrategyId> {
        if self.zapret.status != ZapretEngineStatus::Running {
            return None;
        }
        self.zapret.active_strategy_id
    }

    /// The local port the exit running `strategy` publishes on, when one is running.
    ///
    /// This is the whole of what the `m` window shows for a zapret row, and it is a *port* rather
    /// than an address because an exit has no outbound address: it is a SOCKS listener on loopback
    /// whose traffic leaves through the container's own netns. Printing the container's endpoint
    /// there would answer a question nobody asked — what an application needs to know is which local
    /// port reaches which strategy.
    ///
    /// # Matching is by `(name, engine)`
    ///
    /// An exit carries its strategy's **name** in a container label, because a name is what a human
    /// reads in `docker ps`. Since `ADR-0086` that name is deliberately *not* unique: `general ALT11
    /// [flowseal]` names one row on `nfqws1` and another on `nfqws2`. The engine is carried in a
    /// label beside the name and is matched with it, so a lookup answers for the row the user is
    /// looking at rather than for whichever engine's container happened to be listed first.
    #[must_use]
    pub fn zapret_exit_port(
        &self,
        strategy: &str,
        engine: neko_control::EngineFamily,
    ) -> Option<u16> {
        self.zapret_exits
            .as_ref()?
            .exits
            .iter()
            .find(|row| {
                row.strategy.as_deref() == Some(strategy)
                    && row.engine == Some(engine)
                    && row.is_connected_channel()
            })
            .and_then(|row| row.host_port)
    }

    /// The exit row a strategy's `(name, engine)` matches, when the list has been read.
    ///
    /// The same `(name, engine)` matching [`Self::zapret_exit_port`] documents, and the same reason:
    /// an exit carries its strategy's **name** and **engine** in container labels. Split out so the
    /// `C` column and the LAN state read one lookup rather than two copies of the same `find`.
    ///
    /// # Only a channel, never a measurement's instrument
    ///
    /// A probe exit is a `Running` container with a strategy and a published port — identical to a
    /// channel in every field a reader could otherwise check — so it is excluded here rather than at
    /// each caller. This is the fix for a real report: a sweep's transient exit was read as a
    /// connection, which drew a strategy that was merely *being measured* as connected and turned its
    /// row green. A test must not be able to claim a state the user did not establish (ADR-0037), and
    /// the one place that distinction can be enforced for every reader at once is here.
    #[must_use]
    pub fn zapret_exit_row(
        &self,
        strategy: &str,
        engine: neko_control::EngineFamily,
    ) -> Option<&neko_control::ZapretExitRow> {
        self.zapret_exits.as_ref()?.exits.iter().find(|row| {
            row.strategy.as_deref() == Some(strategy)
                && row.engine == Some(engine)
                && row.is_transport()
        })
    }

    /// Whether `strategy` is connected as an AUX channel right now.
    ///
    /// "Connected" means an exit is *running* and publishing a port: a stopped container the runtime
    /// still lists is not a channel anything can reach, and a row with no port label names no
    /// listener. The distinction matters because the marker is the only per-row statement the table
    /// makes about the machine, and drawing it from "a container exists" is the claim ADR-0037's rule
    /// is about.
    ///
    /// The transport half of the test lives in [`Self::zapret_exit_row`], so it is applied to every
    /// reader of the row rather than being restated here.
    #[must_use]
    pub fn zapret_exit_connected(
        &self,
        strategy: &str,
        engine: neko_control::EngineFamily,
    ) -> bool {
        self.zapret_exit_row(strategy, engine)
            .is_some_and(neko_control::ZapretExitRow::is_connected_channel)
    }

    /// The `C` column's marker for `strategy`: `=` shared to the LAN, `-` connected, blank otherwise.
    ///
    /// The server table's convention, applied to strategies: `-` is an AUX channel that only this
    /// machine can reach, `=` is the same channel opened to the network. A strategy has no `*` state
    /// because it can never be the Primary (ADR-0042 decision 1).
    ///
    /// # `=` is reachability, not intent
    ///
    /// The marker used to read the container's own label, which says the container published on its
    /// wildcard — and on Windows that wildcard is inside the WSL2 VM, where no other device can reach
    /// it. The reported "it says shared, but YouTube does not work from the phone" was that marker
    /// claiming a state the machine was not in (`ADR-0037`). Since `ADR-0159` the row carries the
    /// address the product really published, so `=` means a device can dial this exit and `-` means only
    /// this machine can.
    #[must_use]
    pub fn zapret_exit_marker(
        &self,
        strategy: &str,
        engine: neko_control::EngineFamily,
    ) -> &'static str {
        match self.zapret_exit_row(strategy, engine) {
            Some(row) if row.is_connected_channel() && row.lan_endpoint.is_some() => "=",
            Some(row) if row.is_connected_channel() => "-",
            _ => " ",
        }
    }

    /// Whether `strategy` is connected *and* shared to the LAN — `shift+-`'s current state.
    #[must_use]
    pub fn zapret_exit_shared(&self, strategy: &str, engine: neko_control::EngineFamily) -> bool {
        self.zapret_exit_row(strategy, engine)
            .is_some_and(|row| row.is_connected_channel() && row.share_lan)
    }

    /// Whether the container-router subsystem can serve, as far as the last checks know.
    ///
    /// `None` means "not known to be unavailable", which is deliberately distinct from `Some(false)`:
    /// a session that has not asked must not paint the raw tier's control red (task 5), and a session
    /// that asked and got a *corroborated* refusal must.
    ///
    /// # Why the strike count is consulted before the status
    ///
    /// The status is the last **corroborated** answer — [`Self::record_router_probe`] does not adopt a
    /// refusal until [`ROUTER_UNAVAILABLE_STRIKES`] probes agree — so for a refusal the two agree. For
    /// a *silence* they do not: nothing answered, so nothing was adopted, and the strike count is the
    /// only witness. Reading it first is what makes three silent probes as conclusive as three
    /// answered ones, which matters because a wedged daemon is the shape this report was about.
    ///
    /// The sources are the same readiness the arming path verifies, so the control and the arming
    /// refusal cannot disagree.
    #[must_use]
    pub fn zapret_router_available(&self) -> Option<bool> {
        if self.zapret_router_unavailable() {
            return Some(false);
        }
        self.zapret_exits
            .as_ref()
            .map(neko_control::ZapretExitStatus::ready)
    }

    /// Whether enough consecutive probes have failed that the router is called unavailable.
    #[must_use]
    pub fn zapret_router_unavailable(&self) -> bool {
        self.zapret_router_strikes >= ROUTER_UNAVAILABLE_STRIKES
    }

    /// Record one probe of the container router, and say what the product now believes.
    ///
    /// # The one place a probe becomes a fact
    ///
    /// Every reader of `zapret_exits` — the `m` window's rows, the `C` column, the header's colour —
    /// goes through here, so a transient failure cannot reach one surface and not another. That was
    /// the shape of the report: the `m` window printed the install recipes for a couple of seconds
    /// while the exits it had just listed were still running.
    ///
    /// # The three rules, and why each is where it is
    ///
    /// * **A ready answer is adopted immediately and clears the strikes.** Corroborating *good* news
    ///   would be a second way to show a stale screen, and there is nothing to protect the user from.
    /// * **A refusal is counted, not adopted, until the strikes agree.** This is the whole of the fix:
    ///   `zapret_exits` keeps the last corroborated answer, so the window keeps its rows and the header
    ///   keeps its colour while the doubt is unresolved.
    /// * **A silence is counted and never adopted.** There is nothing to adopt, and keeping the last
    ///   answer is the honest thing to do with a read that did not happen.
    ///
    /// A strike is never reset by anything but a ready answer, so the count is "consecutive" in the
    /// strict sense and a machine that flaps on every other probe is reported as healthy — which it is,
    /// for the purpose the colour serves.
    pub fn record_router_probe(&mut self, probe: RouterProbe) -> RouterVerdict {
        if matches!(&probe, RouterProbe::Answered(status) if status.ready()) {
            self.zapret_router_strikes = 0;
            if let RouterProbe::Answered(status) = probe {
                self.zapret_exits = Some(status);
            }
            return RouterVerdict::Ready;
        }
        self.zapret_router_strikes = self.zapret_router_strikes.saturating_add(1);
        if self.zapret_router_strikes < ROUTER_UNAVAILABLE_STRIKES {
            return RouterVerdict::InDoubt {
                strikes: self.zapret_router_strikes,
            };
        }
        if let RouterProbe::Answered(status) = probe {
            self.zapret_exits = Some(status);
        }
        RouterVerdict::Unavailable {
            strikes: self.zapret_router_strikes,
        }
    }

    /// Whether the embedded runtime owns a plane that has to be torn down before the process exits.
    ///
    /// Wider than [`Self::effective_connection_count`]: that counts *proxy connections*, and the raw
    /// tier owns none. A session with only a zapret strategy live therefore looked idle to the quit
    /// path, which skipped the awaited `stop_runtime()` and let an embedded `zapretd` child outlive
    /// the TUI (ADR-0037 decision 1).
    #[must_use]
    pub fn runtime_owns_live_plane(&self) -> bool {
        self.effective_connection_count() > 0 || self.tun_active() || self.zapret_active()
    }

    /// Whether at least one strategy is actually steering — an exit is up and published.
    ///
    /// # Why this is not `zapret_active()`
    ///
    /// `zapret_active` reads the persisted engine row and this process's runtime slot. Under the
    /// container placement neither is per-strategy: several exits can run at once (Р9), each is a
    /// container the runtime journal knows nothing about, and the engine row is a **last write**
    /// rather than a live report — `exit_down` does not rewrite it, so stopping the last exit leaves
    /// the row saying `Running` with an `active_strategy_id` that no container is serving. A colour
    /// derived from that would stay purple over a tier that is steering nothing, which is exactly
    /// the lie this control exists to stop telling.
    ///
    /// The live exit list is the honest source, and it is the same list the `C` column and the `m`
    /// window read — one reader, so the header cannot disagree with the table. `None` (never read
    /// this session) is *not* "nothing is running": it is "not known", and the caller paints the
    /// armed colour rather than claiming a purple it cannot back up.
    ///
    /// The legacy host placement is folded in because it has no exit to report: there the engine
    /// itself is the steering thing, and this process's own slot is the only witness.
    ///
    /// A **probe** exit does not count, and that is the point of the role: a measurement's instrument
    /// is alive for a few seconds and steers nothing a user asked for, so a sweep must not be able to
    /// paint the header purple. That is the same complaint the `C` column's fix addresses, one level
    /// up — the header would have gone purple over a tier that was only being measured.
    #[must_use]
    pub fn zapret_strategy_steering(&self) -> bool {
        let exit_up = self.zapret_exits.as_ref().is_some_and(|status| {
            status
                .exits
                .iter()
                .any(|row| row.is_connected_channel() && row.strategy.is_some())
        });
        exit_up || runtime_slot_ready(&self.runtime, RuntimeSlot::Zapret)
    }

    /// What the header's `Zapret` control should say, and therefore what colour it is.
    ///
    /// `Off` when the tier is off. Then `Lost` when it is on *and* the router is known unable to serve
    /// — that is the most urgent of the three "on" states, because a lit control that cannot act is the
    /// failure the user reported, and it outranks the other two: a router that has gone away takes any
    /// running exit with it. Availability that has never been checked is deliberately **not** `Lost`: a
    /// session that has not asked must not paint a false alarm, and the check is what turns it red (see
    /// `enter_zapret_view`'s asynchronous probe, and the periodic one behind it).
    ///
    /// "Known" is the load-bearing word, and [`ROUTER_UNAVAILABLE_STRIKES`] is what it means: a single
    /// failed probe is a doubt, not a verdict, so this cannot go red on one slow `docker info` — the
    /// intermittent red the user reported on a machine whose router never moved.
    ///
    /// Between the two healthy states the question is whether anything is steering: `Active` when a
    /// strategy's exit is up, `Armed` when the tier is on and waiting.
    #[must_use]
    pub fn zapret_control(&self) -> ZapretControl {
        if !self.zapret_enabled() {
            return ZapretControl::Off;
        }
        if self.zapret_router_available() == Some(false) {
            return ZapretControl::Lost;
        }
        if self.zapret_strategy_steering() {
            return ZapretControl::Active;
        }
        ZapretControl::Armed
    }

    /// The strategy the `z` toggle would activate: the `Zapret` view's cursor when it is current,
    /// else the row the engine itself reports as active, else nothing.
    ///
    /// # Why nothing is a legitimate answer
    ///
    /// This used to fall back to `last_strategy_id` — the strategy the user last chose, persisted so
    /// that stopping the plane and starting it again did not forget it (ADR-0040) — and then to the
    /// catalog's first row. Both rungs are **gone**, and removing them is a deliberate reversal
    /// rather than a simplification: with the engine in a container exit, enabling a strategy is
    /// *starting an exit*, and an exit is a per-strategy object that occupies an AUX slot (ADR-0042).
    /// A plane that silently picks a strategy on behalf of the user therefore picks a **traffic path**
    /// on their behalf, and the remembered choice made that worse rather than better: it re-armed the
    /// strategy from the previous session at the moment the user was least likely to be thinking about
    /// which one it was.
    ///
    /// So the rule is now: `z` activates a strategy only when the user has *named* one — by moving the
    /// cursor in the `Zapret` view, which is that view being a selection — or when the engine itself
    /// says one is already active. `None` is not a failure to be papered over; it is the answer, and
    /// the caller turns it into a notice that names the keys that choose one.
    ///
    /// The catalog's `active` rung stays, and it is not a memory of a choice: it is what the machine
    /// reports, and it survives only to carry an upgrade forward from a database written before the
    /// remembered column existed (ADR-0040 decision 2).
    #[must_use]
    pub fn active_zapret_selector(&self) -> Option<String> {
        let strategies = self.zapret_catalog.strategies();
        if self.zapret_view
            && let Some(cursor) = &self.zapret_cursor
            && strategies.iter().any(|strategy| &strategy.id == cursor)
        {
            return Some(cursor.to_string());
        }
        strategies
            .iter()
            .find(|strategy| strategy.active)
            .map(|strategy| strategy.id.to_string())
    }

    #[must_use]
    pub fn system_proxy_active(&self) -> bool {
        self.primary_active() && self.status.system_proxy.status == SystemProxyStatus::Enabled
    }

    /// Record the DNS subsystem's observed state.
    ///
    /// The one way `dns` changes, and it takes the backend's snapshot verbatim: a TUI that merged or
    /// adjusted it would be inventing the state it then painted, which is the claim ADR-0037 forbids.
    pub fn set_dns(&mut self, snapshot: neko_domain::DnsSnapshot) {
        self.dns = snapshot;
    }

    /// Whether the resolver is serving **and** the system resolver points at it.
    ///
    /// The predicate the `DoH` button paints lilac on, and deliberately stricter than
    /// [`neko_domain::DnsState::is_engaged`]: the button claims what the *machine* is doing, so a
    /// `Degraded` snapshot — applied, but the canary no longer passing — must not light it the way a
    /// healthy `On` does.
    #[must_use]
    pub fn dns_on(&self) -> bool {
        self.dns.state == neko_domain::DnsState::On
    }

    /// What the header's `Warp` control says, and therefore what colour it takes (`ADR-0104`).
    ///
    /// `Hidden` means "the user put the group away and nothing of it is running"; `Shown` means "the
    /// group is in the walk and nothing of it is running". Since `ADR-0147` the control also owns
    /// **whether a node of the group is connected**, which is answered first and painted purple: the
    /// two older facts are about the session and the session is what `w` moves, while a connection is
    /// a fact about traffic that `w` does not touch.
    #[cfg(feature = "warp")]
    #[must_use]
    pub fn warp_control(&self) -> WarpControl {
        if self.warp_node_connected() {
            WarpControl::Active
        } else if self.warp_hidden {
            WarpControl::Hidden
        } else {
            WarpControl::Shown
        }
    }

    /// Whether at least one node of the `WARP` group is connected (`ADR-0147`).
    ///
    /// Read from the runtime's **applied** connections, filtered by [`Self::effective_connection`] so
    /// a slot that is not ready does not light the control — the same rule `shareable_connections`
    /// uses, and for the same reason: a channel that is not serving is not carrying traffic.
    ///
    /// `desired` is not consulted. It holds intent, and after a refused apply the two disagree — a
    /// control lit from a plan would claim traffic over a connection that never came up.
    ///
    /// In a chain the AUX nodes are applied connections too, so a WARP node going through the Primary
    /// counts exactly as one connected on its own does, which is what was asked for: chain or not
    /// chain, the colour means the same thing.
    ///
    /// `false` when there is no `WARP` group at all, which is the honest answer to "is one of its
    /// nodes connected" and not an error to report.
    #[cfg(feature = "warp")]
    #[must_use]
    pub fn warp_node_connected(&self) -> bool {
        let Some(group) = self.warp_group_id() else {
            return false;
        };
        self.runtime
            .applied
            .connections
            .iter()
            .filter(|connection| self.effective_connection(connection.server_id).is_some())
            .any(|connection| self.server_group(connection.server_id) == Some(group))
    }

    /// The id of the group carrying the `WARP` label, if one exists.
    ///
    /// Found rather than remembered: the label is a property of a `groups` row (`ADR-0117`), and a
    /// cached id would be a second answer that a group refresh could leave pointing at a deleted row.
    #[cfg(feature = "warp")]
    #[must_use]
    fn warp_group_id(&self) -> Option<GroupId> {
        self.groups
            .iter()
            .find(|group| is_warp_group(group))
            .map(|group| group.id)
    }

    /// The group `id` belongs to, when this session can still name it.
    ///
    /// Two sources, in this order, and the second is the one that makes the control work at all: the
    /// **catalogue** holds only the group the table is showing, so a WARP node connected from the
    /// WARP group and then left behind by a group switch has no row in it. [`Self::seen_labels`] is
    /// the session's memory of every server it has ever had a row for, and it carries the group id,
    /// which is why the colour survives the switch.
    ///
    /// `None` for a server this session has never loaded — a node restored from a snapshot whose
    /// group was never opened, before the runtime resolver has made its one read. The control then
    /// says "not connected", which is what it said before this existed and never a fabricated claim.
    #[cfg(feature = "warp")]
    #[must_use]
    fn server_group(&self, id: ServerId) -> Option<GroupId> {
        self.catalog
            .row(id)
            .map(|row| row.group_id)
            .or_else(|| self.seen_labels.get(&id).map(|meta| meta.group_id))
    }

    /// Replace the runtime snapshot while keeping graph activation tied to observed-ready
    /// connections. User-selected Off is preserved while a runtime stays active; a fresh
    /// inactive -> active transition defaults to the Primary graph, matching the reference UI.
    pub fn replace_runtime(&mut self, runtime: RuntimeSnapshot) {
        let was_active = self.socks_channel_count() > 0;
        self.runtime = runtime;
        let now_active = self.socks_channel_count() > 0;
        if !now_active {
            self.graph = GraphMode::Off;
        } else if !was_active {
            self.graph = self.initial_graph_mode();
        }
        self.sync_traffic_connection_from_catalog();
    }

    /// The graph a freshly active session should open on.
    ///
    /// The most specific live source, in the order the `g` cycle names them: a Primary if one is
    /// running, otherwise AUX, otherwise the zapret exits. This is what makes an exit-only session
    /// show zapret traffic instead of an empty Primary line.
    #[must_use]
    fn initial_graph_mode(&self) -> GraphMode {
        if runtime_slot_ready(&self.runtime, RuntimeSlot::Primary) {
            GraphMode::Primary
        } else if runtime_slot_ready(&self.runtime, RuntimeSlot::Aux) {
            GraphMode::Aux
        } else if self.zapret_channel_count() > 0 {
            GraphMode::Zapret
        } else {
            GraphMode::Off
        }
    }

    pub fn clear_traffic_connection(&mut self) {
        self.traffic_connection = None;
    }

    pub fn set_traffic_connection_summary(&mut self, summary: &ServerSummary) {
        let Some(primary_id) = self
            .primary_connection()
            .map(|connection| connection.server_id)
        else {
            self.traffic_connection = None;
            return;
        };
        if summary.id != primary_id {
            return;
        }
        self.traffic_connection =
            Some(connection_meta(summary, self.group_label(summary.group_id)));
    }

    /// Refresh the small Primary graph header snapshot from the currently loaded compact catalog.
    /// If the user switches to another group while the runtime stays connected, an existing
    /// snapshot for the same Primary is retained; the caller may resolve it through `server_details`
    /// without making graph rendering depend on catalog membership.
    pub fn sync_traffic_connection_from_catalog(&mut self) -> bool {
        let Some(primary_id) = self
            .primary_connection()
            .map(|connection| connection.server_id)
        else {
            let changed = self.traffic_connection.take().is_some();
            return changed;
        };
        if let Some(summary) = self
            .catalog
            .summaries
            .iter()
            .find(|summary| summary.id == primary_id)
            .cloned()
        {
            let before = self.traffic_connection.clone();
            self.set_traffic_connection_summary(&summary);
            return self.traffic_connection != before;
        }
        if self
            .traffic_connection
            .as_ref()
            .is_some_and(|meta| meta.server_id == primary_id)
        {
            return false;
        }
        self.traffic_connection = None;
        true
    }

    pub fn refresh_traffic_connection_group_label(&mut self) -> bool {
        let Some(group_id) = self.traffic_connection.as_ref().map(|meta| meta.group_id) else {
            return false;
        };
        // Through [`Self::group_label`] like every other surface: the header, the slot rows and the
        // runtime-server memory must spell a group the same way, and this was a fourth copy of the
        // fallback that had to be kept in step by hand.
        let next = self.group_label(group_id);
        let Some(meta) = self.traffic_connection.as_mut() else {
            return false;
        };
        if meta.group_label == next {
            return false;
        }
        meta.group_label = next;
        true
    }

    #[must_use]
    pub fn traffic_sample_visible(&self, scope: neko_domain::TrafficScope) -> bool {
        if self.socks_channel_count() == 0 {
            return false;
        }
        matches!(
            (self.graph, scope),
            (GraphMode::Primary, neko_domain::TrafficScope::Primary)
                | (GraphMode::Aux, neko_domain::TrafficScope::Aux)
                | (GraphMode::Zapret, neko_domain::TrafficScope::Zapret)
                | (GraphMode::All, neko_domain::TrafficScope::All)
        )
    }
}

/// The graph header's metadata for a row, as the header itself composes it.
///
/// The endpoint prefers the address and falls back to the name — the header's own choice, because an
/// address is what a user checks against the exit they are pointed at. One function, so the header's
/// live meta and the `m` window's remembered labels cannot drift apart.
fn connection_meta(summary: &ServerSummary, group_label: String) -> TrafficConnectionMeta {
    TrafficConnectionMeta {
        server_id: summary.id,
        group_id: summary.group_id,
        endpoint: if summary.address.trim().is_empty() {
            summary.name.trim().to_owned()
        } else {
            summary.address.trim().to_owned()
        },
        country: summary
            .geo_country_code
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(str::to_owned),
        city: summary
            .geo_city
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(str::to_owned),
        group_label,
    }
}

/// Write one resolved row into both of the session's memories.
///
/// The single place the pair is written, and deliberately so: the two answer two different questions
/// — the chain map asks `host:port`, the `m` window's slot row asks for a label — and the report that
/// produced them was one of the two being filled and the other left empty, on the same server, in the
/// same window.
fn insert_remembered_server(
    endpoints: &mut HashMap<ServerId, (std::sync::Arc<str>, u16)>,
    labels: &mut HashMap<ServerId, TrafficConnectionMeta>,
    summary: &ServerSummary,
    group_label: String,
) {
    endpoints.insert(summary.id, (summary.address.clone(), summary.port));
    labels.insert(summary.id, connection_meta(summary, group_label));
}

pub(crate) fn runtime_slot_ready(runtime: &RuntimeSnapshot, slot: RuntimeSlot) -> bool {
    let applied = match slot {
        RuntimeSlot::Primary => runtime.applied.slots.primary,
        RuntimeSlot::Tun => runtime.applied.slots.tun,
        RuntimeSlot::Aux => runtime.applied.slots.aux,
        // The third-level plane is an aggregate: ready only when every planned chain is running and
        // at least one is observed. Which chains those are is `ChainSnapshot.mega`, not this helper.
        RuntimeSlot::Mega => runtime.applied.slots.mega,
        // The raw-tier plane never reports `Running` without a live observation, for the same reason
        // the others do not: `nfqws` can exit between two health polls and the applied status alone
        // would keep the badge green.
        RuntimeSlot::Zapret => runtime.applied.slots.zapret,
    };
    applied == RuntimeStatus::Running
        && runtime
            .observed
            .slots
            .iter()
            .any(|observed| observed.slot == slot && observed.ready)
}

#[cfg(test)]
mod warp_via_tests {
    use super::*;
    use neko_control::{ZapretExitRow, ZapretExitStatus};

    fn connection(addr: &str, primary: bool) -> AppliedConnection {
        AppliedConnection {
            server_id: ServerId::new(),
            socks_addr: addr.parse().expect("a literal address"),
            primary,
            share_lan: false,
        }
    }

    fn exit(port: Option<u16>, running: bool) -> ZapretExitRow {
        ZapretExitRow {
            name: format!("exit-{}", port.unwrap_or(0)),
            host_port: port,
            strategy: Some("general".to_owned()),
            engine: None,
            share_lan: false,
            running,
            probe: false,
            state: String::new(),
            lan_endpoint: None,
            lan_error: None,
        }
    }

    /// The selector's list is the **live plan**: every loopback listener the runtime reports, the
    /// running exits, no duplicates, and nothing that would not answer.
    ///
    /// A `0.0.0.0` bind is the shape `_` (LAN sharing) produces, and it **is** a path from this
    /// machine: the wildcard includes loopback. The old filter dropped it, which is why a plan with
    /// one Primary and three AUX channels showed only the zapret exits.
    #[test]
    fn the_selector_lists_the_live_loopback_plan_once() {
        let mut state = test_state();
        state.runtime.applied.connections = vec![
            connection("127.0.0.1:2080", true),
            connection("127.0.0.1:2085", false),
            connection("127.0.0.1:2080", false),
            // Published to the LAN: a wildcard bind, still dialable on loopback.
            connection("0.0.0.0:2090", false),
            // A specific foreign interface is not a loopback path, whatever the port holds.
            connection("192.168.1.10:2091", false),
        ];
        state.zapret_exits = Some(ZapretExitStatus {
            runtime: Some("docker".to_owned()),
            daemon: true,
            image: "nekotui-zapret-exit".to_owned(),
            image_present: true,
            exits: vec![
                exit(Some(2081), true),
                exit(Some(2081), true),
                exit(None, true),
                exit(Some(2083), false),
            ],
            guidance: None,
        });

        assert_eq!(state.warp_via_ports(), vec![2080, 2085, 2090, 2081]);
    }

    /// A plan with nothing running offers only `—`, which is the direct request the modal defaults
    /// to. Nothing is invented to fill the row.
    #[test]
    fn an_idle_plan_offers_no_path() {
        let state = test_state();
        assert!(state.warp_via_ports().is_empty());
        assert_eq!(state.warp_via_selected(None), None);
    }

    /// The selection is a port, and a port that stopped is not a path any more: the reopened modal
    /// reads it as `—` rather than sending the registration through a dead listener.
    #[test]
    fn a_selection_whose_listener_stopped_reads_as_direct() {
        let mut state = test_state();
        state
            .runtime
            .applied
            .connections
            .push(connection("127.0.0.1:2080", true));
        assert_eq!(state.warp_via_selected(Some(2080)), Some(2080));
        assert_eq!(state.warp_via_selected(Some(9999)), None);
        state.runtime.applied.connections.clear();
        assert_eq!(state.warp_via_selected(Some(2080)), None);
    }
}

#[cfg(test)]
mod runtime_truth_tests {
    use super::*;

    #[test]
    fn applied_running_without_observed_ready_is_not_active() {
        let mut runtime = RuntimeSnapshot::default();
        runtime.applied.slots.primary = RuntimeStatus::Running;
        assert!(!runtime_slot_ready(&runtime, RuntimeSlot::Primary));

        runtime.observed.slots.push(neko_domain::ObservedSlot {
            slot: RuntimeSlot::Primary,
            pid: Some(42),
            ready: false,
        });
        assert!(!runtime_slot_ready(&runtime, RuntimeSlot::Primary));
        runtime.observed.slots[0].ready = true;
        assert!(runtime_slot_ready(&runtime, RuntimeSlot::Primary));
    }

    /// An AUX channel can be up while no Primary role is held, and that state must be visible: the
    /// header's sixth colour is decided on this predicate, and before it existed the screen said
    /// "nothing is running" while a listener was answering.
    #[test]
    fn an_aux_channel_without_a_primary_reads_as_aux_only() {
        let mut state = test_state();
        state.runtime.applied.slots.aux = RuntimeStatus::Running;
        state
            .runtime
            .observed
            .slots
            .push(neko_domain::ObservedSlot {
                slot: RuntimeSlot::Aux,
                pid: Some(7),
                ready: true,
            });
        assert!(state.aux_only_active());
        assert!(!state.primary_active());

        // The moment a Primary is observed ready, the predicate yields to it: the two states are
        // exclusive by construction, and the header picks SOCKS over AUX.
        state.runtime.applied.slots.primary = RuntimeStatus::Running;
        state
            .runtime
            .observed
            .slots
            .push(neko_domain::ObservedSlot {
                slot: RuntimeSlot::Primary,
                pid: Some(8),
                ready: true,
            });
        state.runtime.applied.connections.push(AppliedConnection {
            server_id: ServerId::new(),
            socks_addr: "127.0.0.1:2080".parse().expect("a literal address"),
            primary: true,
            share_lan: false,
        });
        assert!(state.primary_active());
        assert!(!state.aux_only_active());
    }

    #[test]
    fn the_owner_decides_the_base_port_not_the_local_default() {
        // The TUI reads the base off the bootstrap's `InfoSnapshot`, so a daemon on a moved block is
        // reported faithfully instead of being pinned to 2080 by a local constant.
        let mut bootstrap = neko_domain::BootstrapSnapshot {
            info: test_state().status.info.clone(),
            status: test_state().status.clone(),
            groups: Vec::new(),
            profiles: Vec::new(),
            subscriptions: Vec::new(),
            catalog: None,
            log_tail: Vec::new(),
            layer: None,
        };
        bootstrap.info.base_port = 3055;
        let state = UiState::from_bootstrap(bootstrap);
        assert_eq!(state.base_port, 3055);
        assert_eq!(
            neko_domain::ports::aux_port(state.base_port, 1),
            Some(3056),
            "the first AUX follows the owner's base"
        );
    }

    #[test]
    fn traffic_history_keeps_committed_seconds_immutable() {
        let mut history = TrafficHistory::new();
        assert!(history.push(
            neko_domain::TrafficScope::Primary,
            TrafficPoint {
                at_ms: 1_250,
                up_bps: 10,
                down_bps: 20,
            },
        ));
        assert!(!history.push(
            neko_domain::TrafficScope::Primary,
            TrafficPoint {
                at_ms: 1_900,
                up_bps: 30,
                down_bps: 40,
            },
        ));
        assert!(!history.push(
            neko_domain::TrafficScope::Primary,
            TrafficPoint {
                at_ms: 900,
                up_bps: 999,
                down_bps: 999,
            },
        ));
        assert_eq!(history.primary.len(), 1);
        let committed = history.primary.back().expect("traffic point");
        assert_eq!(committed.at_ms, 1_000);
        assert_eq!((committed.up_bps, committed.down_bps), (10, 20));

        assert!(history.push(
            neko_domain::TrafficScope::Primary,
            TrafficPoint {
                at_ms: 2_010,
                up_bps: 50,
                down_bps: 60,
            },
        ));
        assert_eq!(history.primary.len(), 2);
    }

    #[test]
    fn traffic_history_is_bounded_to_handbook_limit() {
        let mut history = TrafficHistory::new();
        for second in 1..=TRAFFIC_HISTORY_LIMIT + 25 {
            assert!(history.push(
                neko_domain::TrafficScope::Primary,
                TrafficPoint {
                    at_ms: i64::try_from(second).expect("second") * 1_000,
                    up_bps: u64::try_from(second).expect("rate"),
                    down_bps: 0,
                },
            ));
        }
        assert_eq!(history.primary.len(), TRAFFIC_HISTORY_LIMIT);
        assert_eq!(history.primary.front().expect("oldest retained").up_bps, 26);
        assert_eq!(
            history.primary.back().expect("newest retained").up_bps,
            u64::try_from(TRAFFIC_HISTORY_LIMIT + 25).expect("rate")
        );
    }

    #[test]
    fn traffic_history_keeps_primary_and_all_independent() {
        let mut history = TrafficHistory::new();
        history.push(
            neko_domain::TrafficScope::Primary,
            TrafficPoint {
                at_ms: 5_000,
                up_bps: 100,
                down_bps: 200,
            },
        );
        history.push(
            neko_domain::TrafficScope::All,
            TrafficPoint {
                at_ms: 5_000,
                up_bps: 300,
                down_bps: 500,
            },
        );
        assert_eq!(
            history.active(GraphMode::Primary).back().unwrap().up_bps,
            100
        );
        assert_eq!(history.active(GraphMode::All).back().unwrap().up_bps, 300);
    }
}

/// The raw tier's "holds the packet path" predicate, which is deliberately wider than the header's.
///
/// The property under test is a *width*, so each case is written as a pair: the state where the
/// narrow predicate is still false and the wide one is already true. Those are the states the user
/// acts in — a plane coming up or going down — and `zapret_toggle_stops` decides "stop" from the wide
/// one for exactly that reason: a tier in `Starting` must be told to stop rather than armed again.
///
/// The TUN half of this module was deleted with the exclusion itself (ADR-0048). The predicates are
/// no longer a gate between two planes; only the raw tier's half survives, and only as the question
/// `z` asks about its own tier.
#[cfg(test)]
mod raw_tier_held_tests {
    use super::*;
    use neko_domain::{ZapretEngineSnapshot, ZapretEngineStatus};

    fn engine(status: ZapretEngineStatus) -> ZapretEngineSnapshot {
        ZapretEngineSnapshot {
            status,
            ..ZapretEngineSnapshot::default()
        }
    }

    /// A plane that is up but not yet *observed* ready: applied, unhealth-checked.
    fn applied(slot: fn(&mut neko_domain::SlotStates) -> &mut RuntimeStatus) -> RuntimeSnapshot {
        let mut runtime = RuntimeSnapshot::default();
        *slot(&mut runtime.applied.slots) = RuntimeStatus::Running;
        runtime
    }

    #[test]
    fn a_raw_tier_between_two_states_holds_the_path_and_a_dead_one_does_not() {
        let mut state = test_state();
        assert!(!state.zapret_plane_held(), "idle: nothing is steering");

        // `Starting`/`Stopping` have the packet filter loaded for part of the window, so `z` must
        // not arm on top of them. `Failed` and `Idle` are the honest negatives: the question is not
        // "does the engine exist" but "does it have the path".
        for status in [
            ZapretEngineStatus::Starting,
            ZapretEngineStatus::Running,
            ZapretEngineStatus::Stopping,
        ] {
            state.zapret = engine(status);
            assert!(state.zapret_plane_held(), "{status:?} holds the path");
        }
        for status in [ZapretEngineStatus::Idle, ZapretEngineStatus::Failed] {
            state.zapret = engine(status);
            assert!(!state.zapret_plane_held(), "{status:?} does not");
        }
    }

    #[test]
    fn a_running_slot_alone_is_enough_for_the_raw_tier() {
        let mut state = test_state();
        // The engine snapshot can be idle while this process's own runtime reports the slot up —
        // the two are written at different moments, and `z` must not be blind to either.
        state.runtime = applied(|slots| &mut slots.zapret);
        state.zapret = engine(ZapretEngineStatus::Idle);
        assert!(state.zapret_plane_held());
    }

    #[test]
    fn a_degraded_engine_keeps_its_hold() {
        // `Running` *with* an error is upstream's degraded case: alive, holding the path, and not
        // desynchronising. It must not read as "there is nothing to stop".
        let mut state = test_state();
        state.zapret = ZapretEngineSnapshot {
            status: ZapretEngineStatus::Running,
            last_error: Some("the daemon is up but its datapath is not active".to_owned()),
            ..ZapretEngineSnapshot::default()
        };
        assert!(state.zapret_plane_held());
    }
}

/// The armed tier: the state the container placement made possible, and the one `z`-on produces.
///
/// The property under test is a **split between two predicates**, and each half is the bug the other
/// half would hide. Deciding "is the tier on" on [`UiState::zapret_active`] alone makes the virtual
/// group vanish the instant the user arms it — taking the strategies with it, because the group is
/// the only route to them. The header's question is a third one again, and it splits once more: an
/// armed tier and a steering tier are both "on" but only one of them is carrying traffic, which is
/// the difference between the control's blue and its purple (ADR-0048).
#[cfg(test)]
mod armed_tier_tests {
    use super::*;
    use neko_control::{ZapretExitRow, ZapretExitStatus};
    use neko_domain::{ZapretEngineSnapshot, ZapretEngineStatus};

    /// A state whose raw tier is armed: on, verified, and steering nothing.
    fn armed(mut state: UiState) -> UiState {
        state.zapret = ZapretEngineSnapshot {
            status: ZapretEngineStatus::Armed,
            ..ZapretEngineSnapshot::default()
        };
        state
    }

    /// A TUN connection up — both halves of `tun_active()`: the primary slot running with a
    /// connection marked primary, and the TUN slot observed ready. A slot counts as ready only when
    /// it is both `applied` and `observed` (see `runtime_slot_ready`), so both are set.
    fn tun_up() -> RuntimeSnapshot {
        let mut runtime = RuntimeSnapshot::default();
        runtime.applied.slots.primary = RuntimeStatus::Running;
        runtime.applied.slots.tun = RuntimeStatus::Running;
        runtime.applied.connections.push(AppliedConnection {
            server_id: ServerId::new(),
            socks_addr: "127.0.0.1:2080".parse().expect("a literal address"),
            primary: true,
            share_lan: false,
        });
        for slot in [RuntimeSlot::Primary, RuntimeSlot::Tun] {
            runtime.observed.slots.push(neko_domain::ObservedSlot {
                slot,
                pid: Some(42),
                ready: true,
            });
        }
        runtime
    }

    /// `ADR-0169`: a TUN riding an AUX channel is **up** with no Primary at all.
    ///
    /// This is the state `tun_active` used to refuse — it required `primary_active()` — and the
    /// refusal was right until the TUN could exit through an AUX channel. The predicate now asks
    /// "is the plane up *and* is the thing it dials up", which for an AUX TUN is the channel, not
    /// the Primary.
    #[test]
    fn an_aux_tun_is_active_without_a_primary() {
        let mut state = test_state();
        let server = ServerId::new();
        let mut runtime = RuntimeSnapshot::default();
        runtime.applied.slots.tun = RuntimeStatus::Running;
        runtime.applied.slots.aux = RuntimeStatus::Running;
        runtime.applied.connections.push(AppliedConnection {
            server_id: server,
            socks_addr: "127.0.0.1:2083".parse().expect("a literal address"),
            primary: false,
            share_lan: false,
        });
        runtime.observed.slots.push(neko_domain::ObservedSlot {
            slot: RuntimeSlot::Tun,
            pid: Some(7),
            ready: true,
        });
        runtime.desired = Some(neko_domain::DesiredRuntime {
            generation: 1,
            profile_id: ProfileId::new(),
            socks_enabled: true,
            tun_enabled: true,
            tun_aux_port: Some(2083),
            connections: vec![neko_domain::RuntimeConnection {
                group_id: GroupId::new(),
                server_id: server,
                profile_id: ProfileId::new(),
                socks_port: Some(2083),
                primary: false,
                share_lan: false,
                parent_port: None,
            }],
            chain: None,
        });
        state.runtime = runtime;

        assert!(!state.primary_active(), "the premise: no Primary role");
        assert!(state.tun_active(), "an AUX TUN is a live plane");
        assert_eq!(state.tun_aux_target(), Some(2083));
        assert_eq!(
            state.tun_carrier().map(|connection| connection.server_id),
            Some(server),
            "the `m` window must be able to name the channel"
        );
    }

    /// The Primary half is unchanged: a Primary TUN still reports the Primary as its carrier.
    #[test]
    fn a_primary_tun_still_names_the_primary() {
        let mut state = test_state();
        let runtime = tun_up();
        let primary = runtime.applied.connections[0].server_id;
        state.runtime = runtime;

        assert!(state.tun_active());
        assert_eq!(state.tun_aux_target(), None);
        assert_eq!(
            state.tun_carrier().map(|connection| connection.server_id),
            Some(primary)
        );
    }

    /// An armed tier is **on** for the group and the toggle, and **off** for the header's "is
    /// anything steering" question, the toggle's stop predicate and the quit path.
    #[test]
    fn an_armed_tier_shows_the_group_without_holding_the_path() {
        let state = armed(test_state());

        // On: the tier is enabled, so the virtual entry is in the navigation order — with no real
        // group at all, which is the whole point of it being a view rather than a row.
        assert!(state.zapret_enabled());
        assert!(state.zapret_entry_present());
        assert_eq!(
            state.group_count(),
            1,
            "the virtual entry, and no real group"
        );

        // Off: nothing is steering, so the header does not claim traffic, `z` arms rather than
        // stops, and a quit has no plane of this process's own to tear down.
        assert!(!state.zapret_active());
        assert!(!state.zapret_plane_held());
        assert!(!state.zapret_strategy_steering());
        assert!(!state.runtime_owns_live_plane());
    }

    /// Hiding a live tier is a session fact, not an off switch (`ADR-0252`).
    ///
    /// The reported defect was the opposite reading: `w` put a live WARP group away and nothing
    /// said the connections were still up, so the group became unfindable. The virtual entry has
    /// the same two operations, and the flag must leave every liveness answer untouched.
    #[test]
    fn hiding_a_live_tier_keeps_it_on_and_leaves_the_walk() {
        let mut state = armed(test_state());
        state.set_zapret_hidden(true);

        assert!(
            !state.zapret_entry_present(),
            "the entry is out of the walk"
        );
        assert_eq!(state.group_count(), 0, "and the bar agrees");
        assert!(
            state.zapret_enabled() && !state.zapret_active(),
            "hiding is not stopping: the tier is still armed"
        );
        assert_eq!(state.zapret_control(), ZapretControl::Armed);

        // A refresh in the same session must not undo the hide, exactly like `warp_hidden`.
        state.reconcile_zapret_view();
        assert!(state.zapret_hidden);

        // The tier leaving the order on its own releases the hide, so the next arm shows the entry.
        state.zapret = ZapretEngineSnapshot::default();
        state.reconcile_zapret_view();
        assert!(!state.zapret_hidden);
        assert!(!state.zapret_entry_present());
    }

    /// `ADR-0160`: a failed start is a **result**, not an off switch. The engine watch publishes
    /// `Failed` when the last attempt failed, and the virtual group must stay in the walk — the
    /// reported defect was the group vanishing as if `z` had been pressed, taking the rows the user
    /// needed to retry with it. The narrower predicates keep the key honest: `zapret_enabled` is
    /// false and the group's own `z` handler still arms rather than stops, so `z` retries.
    #[test]
    fn a_failed_start_keeps_the_group_without_claiming_the_tier_is_on() {
        let mut state = armed(test_state());
        state.zapret = ZapretEngineSnapshot {
            status: ZapretEngineStatus::Failed,
            last_error: Some("the exit started and stopped".to_owned()),
            ..ZapretEngineSnapshot::default()
        };
        assert!(
            !state.zapret_enabled(),
            "a failed start did not leave a tier to stop"
        );
        assert!(
            state.zapret_entry_present(),
            "but the only route to the strategies must not disappear"
        );
        assert_eq!(state.group_count(), 1);
        assert_eq!(state.zapret_control(), ZapretControl::Off);
        state.zapret_view = true;
        assert_eq!(
            state.current_group_ref(),
            Some(GroupRef::Zapret),
            "the view the failure came from stays current, so the user can retry in place"
        );

        // `Starting`/`Stopping` are not on either, but the group does not blink through a transition.
        for status in [ZapretEngineStatus::Starting, ZapretEngineStatus::Stopping] {
            state.zapret.status = status;
            assert!(
                state.zapret_entry_present(),
                "{status:?}: a transition is not `Idle`"
            );
        }
        state.zapret.status = ZapretEngineStatus::Idle;
        assert!(
            !state.zapret_entry_present(),
            "an idle tier has no group: that is the one state `z`-off produces"
        );
    }

    /// A TUN connection and an armed raw tier, up at the same time.
    ///
    /// This is the coexistence the container placement made possible, and it is the state the user
    /// reported as "the strategies disappeared from the virtual group": before this iteration `t`
    /// stopped the raw tier on its way up, so the virtual group left the navigation order and took
    /// the strategies with it. The two planes are independent now, and the property under test is
    /// that **nothing about TUN changes any of the tier's answers**.
    #[test]
    fn a_tun_connection_and_an_armed_tier_coexist() {
        let mut state = armed(test_state());
        state.runtime = tun_up();
        assert!(state.tun_active(), "the premise: TUN really is up");

        assert!(state.zapret_enabled());
        assert!(
            state.zapret_entry_present(),
            "the virtual group survives TUN coming up"
        );
        assert_eq!(
            state.group_count(),
            1,
            "the virtual entry, and no real group"
        );

        // On but steering nothing: the header paints blue rather than purple, and `z` would arm
        // rather than stop. A tier that TUN had switched off could not answer either way.
        assert_eq!(state.zapret_control(), ZapretControl::Armed);
        assert!(!state.zapret_strategy_steering());
        assert!(!state.zapret_plane_held());
    }

    /// Entering the armed view makes the virtual entry the *current* one — the state a user is in
    /// immediately after `z`, which is the moment they are about to pick a strategy.
    #[test]
    fn the_armed_entry_is_the_current_one_once_the_view_is_entered() {
        let mut state = armed(test_state());
        assert_eq!(state.current_group_ref(), None, "nothing is selected yet");
        state.zapret_view = true;
        assert_eq!(state.current_group_ref(), Some(GroupRef::Zapret));
    }

    /// The `m` window's lookup: a strategy is found by the exit that **names** it, and only when
    /// that exit publishes a port.
    ///
    /// The port-less and strategy-less rows are the two halves that are easy to get wrong. A
    /// container carrying no port label is a real state (`ZapretExitRow::host_port` is an `Option`
    /// for exactly this), and reporting it as a reachable port would send the user to a socket
    /// nothing is listening on; a row with a port but no strategy belongs to no row in the table, so
    /// no strategy may match it.
    #[test]
    fn a_strategy_is_located_by_the_exit_that_names_it() {
        let row = |strategy: Option<&str>, port: Option<u16>| {
            let number = port.unwrap_or(0);
            ZapretExitRow {
                name: format!("nekotui-zapret-exit-{number}"),
                host_port: port,
                strategy: strategy.map(str::to_owned),
                engine: Some(neko_control::EngineFamily::Nfqws1),
                share_lan: false,
                running: port.is_some(),
                probe: false,
                state: "Up 2 minutes".to_owned(),
                lan_endpoint: None,
                lan_error: None,
            }
        };
        let mut state = test_state();
        assert_eq!(
            state.zapret_exit_port("general", neko_control::EngineFamily::Nfqws1),
            None,
            "nothing has been read yet, which is not the same as an empty list"
        );

        state.zapret_exits = Some(ZapretExitStatus {
            runtime: Some("docker".to_owned()),
            daemon: true,
            image: "nekotui-zapret-exit".to_owned(),
            image_present: true,
            exits: vec![
                row(Some("general"), Some(2081)),
                row(Some("alt9"), None),
                row(None, Some(2083)),
            ],
            guidance: None,
        });

        assert_eq!(
            state.zapret_exit_port("general", neko_control::EngineFamily::Nfqws1),
            Some(2081)
        );
        assert_eq!(
            state.zapret_exit_port("alt9", neko_control::EngineFamily::Nfqws1),
            None,
            "an exit with no port label names no reachable port"
        );
        assert_eq!(
            state.zapret_exit_port("nothing", neko_control::EngineFamily::Nfqws1),
            None
        );
    }

    /// An exit list that reports `exits`, with the router either able to serve or not.
    fn exits(ready: bool, rows: Vec<ZapretExitRow>) -> ZapretExitStatus {
        ZapretExitStatus {
            runtime: ready.then(|| "docker".to_owned()),
            daemon: ready,
            image: "nekotui-zapret-exit".to_owned(),
            image_present: ready,
            exits: rows,
            guidance: (!ready).then(|| "install a container runtime".to_owned()),
        }
    }

    fn exit_row(strategy: Option<&str>, port: Option<u16>, running: bool) -> ZapretExitRow {
        ZapretExitRow {
            name: format!("nekotui-zapret-exit-{}", port.unwrap_or(0)),
            host_port: port,
            strategy: strategy.map(str::to_owned),
            engine: Some(neko_control::EngineFamily::Nfqws1),
            share_lan: false,
            running,
            probe: false,
            state: if running {
                "Up 2 minutes".to_owned()
            } else {
                "Exited (0)".to_owned()
            },
            lan_endpoint: None,
            lan_error: None,
        }
    }

    /// A **running probe** exit: the instrument a measurement starts, which is not a channel.
    ///
    /// Built by flipping the one field [`exit_row`] leaves at `false`, so a test that compares the
    /// two is comparing nothing else.
    fn probe_row(strategy: &str, port: u16) -> ZapretExitRow {
        ZapretExitRow {
            probe: true,
            ..exit_row(Some(strategy), Some(port), true)
        }
    }

    /// A measurement's instrument claims nothing the user did not establish.
    ///
    /// This is the report that opened the fix. A sweep's exit is a `Running` container running a
    /// strategy and publishing a port — identical to a channel in every field a reader could
    /// otherwise check — so the `C` column drew `-` on a strategy that was merely *being measured*,
    /// the row was painted green, and the header went purple over a tier that was steering nothing.
    /// The role label is the only thing that distinguishes the two containers, and these five readers
    /// are every place it has to be honoured.
    #[test]
    fn a_probe_exit_claims_nothing_the_user_did_not_establish() {
        let mut state = armed(test_state());
        state.zapret_exits = Some(exits(true, vec![probe_row("general", 2081)]));
        assert_eq!(
            state.zapret_exit_marker("general", neko_control::EngineFamily::Nfqws1),
            " "
        );
        assert!(!state.zapret_exit_connected("general", neko_control::EngineFamily::Nfqws1));
        assert!(!state.zapret_exit_shared("general", neko_control::EngineFamily::Nfqws1));
        assert_eq!(
            state.zapret_exit_port("general", neko_control::EngineFamily::Nfqws1),
            None
        );
        assert!(
            !state.zapret_strategy_steering(),
            "a measurement must not be reported as traffic"
        );
        assert_eq!(state.zapret_control(), ZapretControl::Armed);

        // The same container carrying the user's role is a channel, in every one of those readers.
        // Without this half the test would pass for a predicate that had simply stopped working.
        state.zapret_exits = Some(exits(
            true,
            vec![exit_row(Some("general"), Some(2081), true)],
        ));
        assert_eq!(
            state.zapret_exit_marker("general", neko_control::EngineFamily::Nfqws1),
            "-"
        );
        assert!(state.zapret_exit_connected("general", neko_control::EngineFamily::Nfqws1));
        assert_eq!(
            state.zapret_exit_port("general", neko_control::EngineFamily::Nfqws1),
            Some(2081)
        );
        assert!(state.zapret_strategy_steering());
        assert_eq!(state.zapret_control(), ZapretControl::Active);
    }

    /// `ADR-0086`/`ADR-0088`: one strategy name, two engines, two containers — and the `C` column
    /// answers for the row the user is on.
    ///
    /// `general ALT11 [flowseal]` is a real pair: the imported `z1` corpus and the vendored `z2` pack
    /// both publish it, deliberately. A lookup by name alone would report the `z2` channel on the
    /// `z1` row — a green row and a port for a strategy that has no exit at all.
    #[test]
    fn a_same_named_exit_on_the_other_engine_is_not_this_rows_channel() {
        let mut state = armed(test_state());
        let mut z2 = exit_row(Some("general ALT11 [flowseal]"), Some(2082), true);
        z2.engine = Some(neko_control::EngineFamily::Nfqws2);
        let mut z1 = exit_row(Some("general ALT11 [flowseal]"), Some(2081), true);
        z1.engine = Some(neko_control::EngineFamily::Nfqws1);
        state.zapret_exits = Some(exits(true, vec![z2, z1]));

        assert_eq!(
            state.zapret_exit_marker(
                "general ALT11 [flowseal]",
                neko_control::EngineFamily::Nfqws1
            ),
            "-"
        );
        assert_eq!(
            state.zapret_exit_port(
                "general ALT11 [flowseal]",
                neko_control::EngineFamily::Nfqws1
            ),
            Some(2081),
            "the z1 row reads the z1 container, not whichever was listed first"
        );
        assert_eq!(
            state.zapret_exit_port(
                "general ALT11 [flowseal]",
                neko_control::EngineFamily::Nfqws2
            ),
            Some(2082)
        );
    }

    /// A container with no engine label is not matched to either engine's row.
    ///
    /// It was started by a build before the label existed, so its engine is unknown — and a reader
    /// that treated unknown as "the one I meant" is the defect this pair of tests exists to keep out.
    #[test]
    fn an_exit_with_no_engine_label_matches_no_row() {
        let mut state = armed(test_state());
        let mut unlabelled = exit_row(Some("general"), Some(2081), true);
        unlabelled.engine = None;
        state.zapret_exits = Some(exits(true, vec![unlabelled]));

        for engine in [
            neko_control::EngineFamily::Nfqws1,
            neko_control::EngineFamily::Nfqws2,
        ] {
            assert_eq!(state.zapret_exit_port("general", engine), None);
            assert_eq!(state.zapret_exit_marker("general", engine), " ");
            assert!(!state.zapret_exit_connected("general", engine));
        }
    }

    /// The header's four states, which is the whole of what the `z` control's colour means.
    ///
    /// The case that motivated the split is the last one: a tier whose **engine row still says
    /// `Running`** while every exit has been stopped. The row is a last write rather than a live
    /// report — `exit_down` does not rewrite it — so a colour derived from it would stay purple over
    /// a tier that is steering nothing, which is exactly the claim this control exists to stop
    /// telling. The live exit list is what the header reads instead.
    #[test]
    fn the_zapret_control_separates_the_tier_from_the_traffic() {
        let mut state = test_state();
        assert_eq!(
            state.zapret_control(),
            ZapretControl::Off,
            "the tier is off"
        );

        // Armed, and the router has not been asked yet: blue. Availability that is unknown must not
        // paint a red alarm — the check is what turns it red.
        state.zapret = armed(test_state()).zapret;
        assert_eq!(state.zapret_control(), ZapretControl::Armed);

        // The router answered "no". Red, and it outranks the other two on-states: a router that has
        // gone away takes any running exit with it, so this is the fact the user has to act on.
        state.zapret_exits = Some(exits(false, Vec::new()));
        assert_eq!(state.zapret_control(), ZapretControl::Lost);

        // The router is back and still nothing is steering: blue again, not purple.
        state.zapret_exits = Some(exits(true, Vec::new()));
        assert_eq!(state.zapret_control(), ZapretControl::Armed);

        // One exit up and publishing: purple.
        state.zapret_exits = Some(exits(
            true,
            vec![exit_row(Some("general"), Some(2081), true)],
        ));
        assert_eq!(state.zapret_control(), ZapretControl::Active);

        // A container that exists but is not running is not a channel, so it is not traffic: blue.
        state.zapret_exits = Some(exits(true, vec![exit_row(Some("general"), None, false)]));
        assert_eq!(state.zapret_control(), ZapretControl::Armed);

        // The reported lie: the engine row still says `Running` with a strategy id, and no exit is
        // serving it. The tier is on, so the group stays — but the control is blue, not purple.
        state.zapret = ZapretEngineSnapshot {
            status: ZapretEngineStatus::Running,
            active_strategy_id: Some(neko_domain::ZapretStrategyId::new()),
            ..ZapretEngineSnapshot::default()
        };
        state.zapret_exits = Some(exits(true, Vec::new()));
        assert!(state.zapret_enabled(), "the tier is still on");
        assert!(
            state.zapret_active(),
            "the stale row is what `active` reads"
        );
        assert_eq!(
            state.zapret_control(),
            ZapretControl::Armed,
            "and the header must not repeat the row's claim"
        );
    }

    /// One failed probe is not a verdict, and three are.
    ///
    /// This is the reported defect, in the smallest form that has one: the `m` window printed the
    /// install recipes for a couple of seconds on a machine whose container router never moved. Every
    /// step below is one probe of that machine.
    #[test]
    fn one_failed_probe_is_not_a_verdict_and_three_are() {
        let mut state = armed(test_state());
        assert_eq!(
            state.zapret_router_available(),
            None,
            "a session that has not asked claims nothing"
        );
        assert_eq!(state.zapret_control(), ZapretControl::Armed);

        // The first refusal. Nothing is adopted and nothing is claimed: the screen does not move.
        let verdict = state.record_router_probe(RouterProbe::Answered(exits(false, Vec::new())));
        assert_eq!(verdict, RouterVerdict::InDoubt { strikes: 1 });
        assert!(
            state.zapret_exits.is_none(),
            "an uncorroborated refusal is not adopted, so the window keeps whatever it had"
        );
        assert_eq!(state.zapret_router_available(), None);
        assert_eq!(
            state.zapret_control(),
            ZapretControl::Armed,
            "one bad reading must not paint a red alarm"
        );

        // The second. Still nothing.
        let verdict = state.record_router_probe(RouterProbe::Answered(exits(false, Vec::new())));
        assert_eq!(verdict, RouterVerdict::InDoubt { strikes: 2 });
        assert_eq!(state.zapret_control(), ZapretControl::Armed);

        // The third is the verdict, and the transition is what raises the warning.
        let verdict = state.record_router_probe(RouterProbe::Answered(exits(false, Vec::new())));
        assert_eq!(
            verdict,
            RouterVerdict::Unavailable {
                strikes: ROUTER_UNAVAILABLE_STRIKES
            }
        );
        assert!(verdict.turned_unavailable());
        assert_eq!(state.zapret_router_available(), Some(false));
        assert_eq!(state.zapret_control(), ZapretControl::Lost);

        // A fourth is the state, not the transition: a warning must not re-raise itself every cadence.
        let verdict = state.record_router_probe(RouterProbe::Answered(exits(false, Vec::new())));
        assert!(
            !verdict.turned_unavailable(),
            "only the strike that crosses the threshold is a transition"
        );
        assert_eq!(state.zapret_control(), ZapretControl::Lost);
    }

    /// A probe that came back healthy clears the count, so a router that flaps is reported as serving.
    ///
    /// The count is "consecutive" in the strict sense, and this is why: the machine the report came
    /// from was never down, so the only way an unrelated pair of failures could ever add up to a
    /// verdict is if the count survived good news.
    #[test]
    fn a_healthy_probe_clears_the_count() {
        let mut state = armed(test_state());
        state.record_router_probe(RouterProbe::Answered(exits(false, Vec::new())));
        state.record_router_probe(RouterProbe::Answered(exits(false, Vec::new())));
        assert_eq!(state.zapret_router_strikes, 2);

        let verdict = state.record_router_probe(RouterProbe::Answered(exits(true, Vec::new())));
        assert_eq!(verdict, RouterVerdict::Ready);
        assert_eq!(state.zapret_router_strikes, 0);
        assert_eq!(state.zapret_router_available(), Some(true));
        assert_eq!(state.zapret_control(), ZapretControl::Armed);

        // And the count really did restart: one more refusal is a doubt again, not a verdict.
        let verdict = state.record_router_probe(RouterProbe::Answered(exits(false, Vec::new())));
        assert_eq!(verdict, RouterVerdict::InDoubt { strikes: 1 });
        assert_eq!(state.zapret_control(), ZapretControl::Armed);
    }

    /// A silence counts like a refusal, and the list it could not read stays on screen.
    ///
    /// The two halves are the ones a `bool` could not carry. A timeout has no facts to adopt, so the
    /// last corroborated list survives it — which is what makes the `m` window's rows a *last report*
    /// rather than a live one — and it still has to be able to conclude, because a wedged daemon that
    /// never answers is exactly the router a user cannot start a strategy with.
    #[test]
    fn a_silence_counts_like_a_refusal_and_keeps_the_last_list() {
        let mut state = armed(test_state());
        state.record_router_probe(RouterProbe::Answered(exits(
            true,
            vec![exit_row(Some("general"), Some(2081), true)],
        )));
        assert_eq!(
            state.zapret_exit_port("general", neko_control::EngineFamily::Nfqws1),
            Some(2081)
        );

        for strike in 1..ROUTER_UNAVAILABLE_STRIKES {
            let verdict = state.record_router_probe(RouterProbe::Silent);
            assert_eq!(verdict, RouterVerdict::InDoubt { strikes: strike });
            assert_eq!(
                state.zapret_exit_port("general", neko_control::EngineFamily::Nfqws1),
                Some(2081),
                "a read that did not happen cannot delete a row"
            );
            assert_eq!(state.zapret_control(), ZapretControl::Active);
        }

        let verdict = state.record_router_probe(RouterProbe::Silent);
        assert!(verdict.turned_unavailable());
        assert_eq!(
            state.zapret_exit_port("general", neko_control::EngineFamily::Nfqws1),
            Some(2081),
            "even the verdict keeps the last report — the window labels it rather than erasing it"
        );
        assert_eq!(state.zapret_router_available(), Some(false));
        assert_eq!(state.zapret_control(), ZapretControl::Lost);
    }
}

/// A `UiState` with nothing in it: no groups, no catalog, no runtime, embedded backend.
///
/// Test-only, and shared with this crate's other test modules — the virtual-group work needs a state
/// to navigate, and building a `BootstrapSnapshot` by hand in every file would be four copies of the
/// same nine-field literal.
#[cfg(test)]
pub(crate) fn test_state() -> UiState {
    use neko_domain::{BackendMode, InfoSnapshot, InstanceId, StatusSnapshot};
    let info = InfoSnapshot {
        api_major: 1,
        api_minor: 0,
        app_version: "test".to_owned(),
        instance_id: InstanceId::new(),
        capabilities: Vec::new(),
        sing_box_version: None,
        xray_version: None,
        base_port: neko_domain::ports::DEFAULT_BASE_PORT,
        mode: BackendMode::Embedded,
        effects_enabled: false,
    };
    let status = StatusSnapshot {
        info: info.clone(),
        current_group_id: None,
        current_group_revision: None,
        current_group_server_count: 0,
        active_profile_id: None,
        routing_off: false,
        selected_primary_server_id: None,
        runtime: RuntimeSnapshot::default(),
        system_proxy: neko_domain::SystemProxySnapshot::default(),
        dns: neko_domain::DnsSnapshot::default(),
        warp_unwanted_colos: Vec::new(),
        operations: Vec::new(),
        health_errors: Vec::new(),
    };
    UiState::from_bootstrap(neko_domain::BootstrapSnapshot {
        info,
        status,
        groups: Vec::new(),
        profiles: Vec::new(),
        subscriptions: Vec::new(),
        catalog: None,
        log_tail: Vec::new(),
        layer: None,
    })
}

/// A zapret catalog holding one group of strategies, `active` naming the one marked as running.
#[cfg(test)]
pub(crate) fn test_zapret_catalog(names: &[(&str, bool)]) -> neko_control::ZapretCatalog {
    use neko_domain::{CapabilityTier, PlatformMask, ZapretStrategyId, ZapretStrategySummary};
    neko_control::ZapretCatalog {
        groups: vec![neko_control::ZapretGroup {
            id: neko_domain::GroupId::new(),
            name: "zapret".to_owned(),
            strategies: names
                .iter()
                .map(|(name, active)| ZapretStrategySummary {
                    id: ZapretStrategyId::new(),
                    group_id: neko_domain::GroupId::new(),
                    name: (*name).to_owned(),
                    tier: CapabilityTier::RawRequired,
                    platforms: PlatformMask::ALL,
                    active: *active,
                    engine: neko_domain::EngineFamily::Nfqws1,
                    last_test: None,
                    last_test_at_ms: None,
                    last_test_degree: None,
                    update_rev: 0,
                })
                .collect(),
        }],
    }
}

#[cfg(test)]
mod group_sort_tests {
    use super::*;
    use neko_domain::GroupKind;

    /// A group with a name and a size, in the order the database returns it.
    fn group(name: &str, server_count: u32) -> GroupSummary {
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
            warp_label: false,
            last_test_at_ms: None,
            last_test_kind: None,
            subscription_valid: None,
            last_opened_at_ms: None,
        }
    }

    /// The names the walk order visits, which is what every surface that numbers the list reads.
    fn names(state: &UiState) -> Vec<String> {
        state
            .group_order()
            .into_iter()
            .map(|index| state.groups[index].name.clone())
            .collect()
    }

    /// Deliberately not alphabetical and deliberately not in size order, so a mode that does nothing
    /// cannot pass: `Zeta`/`alpha` also pins the case-insensitive comparison, and `Default` sits in
    /// the middle so the pin is visible wherever it is applied.
    fn state() -> UiState {
        let mut state = test_state();
        state.groups = vec![
            group("Zeta", 3),
            group("alpha", 10),
            group("Default", 1),
            group("beta", 3),
        ];
        state.status.current_group_id = Some(state.groups[2].id);
        state
    }

    /// The cycle is a ring, and it visits each mode once: a sort control that cannot be turned off
    /// leaves the user with a list they cannot get back to their own arrangement.
    #[test]
    fn the_sort_cycles_through_every_mode_and_comes_home() {
        let mut sort = GroupSort::Original;
        let mut seen = vec![sort];
        for _ in 0..4 {
            sort = sort.cycle();
            seen.push(sort);
        }
        assert_eq!(
            seen,
            vec![
                GroupSort::Original,
                GroupSort::NameAsc,
                GroupSort::NameDesc,
                GroupSort::ServersAsc,
                GroupSort::ServersDesc,
            ],
            "ascending before descending for each key, so one press flips the direction"
        );
        assert_eq!(sort.cycle(), GroupSort::Original, "and the ring closes");
        assert!(!GroupSort::Original.is_sorted());
        for mode in seen.into_iter().skip(1) {
            assert!(mode.is_sorted(), "{mode:?} reorders the list");
        }
    }

    /// `Original` is the database's order, untouched — which is what makes clearing the sort restore
    /// the arrangement the user dragged into place rather than an approximation of it.
    #[test]
    fn the_original_order_is_the_database_order_exactly() {
        let state = state();
        assert_eq!(state.group_sort, GroupSort::Original);
        assert_eq!(state.group_order(), vec![0, 1, 2, 3]);
        assert_eq!(
            names(&state),
            ["Zeta", "alpha", "Default", "beta"],
            "including a `Default` that is not first: nothing is pinned here"
        );
    }

    /// Sorting by name is case-insensitive, so `Zeta` does not sort above `alpha`.
    #[test]
    fn name_sorting_is_case_insensitive_and_pins_the_default_group() {
        let mut state = state();
        state.group_sort = GroupSort::NameAsc;
        assert_eq!(
            names(&state),
            ["Default", "alpha", "beta", "Zeta"],
            "`Default` first whatever the sort, then A→Z ignoring case"
        );

        state.group_sort = GroupSort::NameDesc;
        assert_eq!(names(&state), ["Default", "Zeta", "beta", "alpha"]);
    }

    /// Size sorting is stable, so two groups with the same count keep the database's relative order —
    /// without that, every keystroke would reshuffle them and the cursor would appear to wander.
    #[test]
    fn server_count_sorting_is_stable_and_pins_the_default_group() {
        let mut state = state();
        state.group_sort = GroupSort::ServersAsc;
        assert_eq!(
            names(&state),
            ["Default", "Zeta", "beta", "alpha"],
            "1, then the two 3s in database order, then 10"
        );

        state.group_sort = GroupSort::ServersDesc;
        assert_eq!(names(&state), ["Default", "alpha", "Zeta", "beta"]);
    }

    /// The navigation walks the sorted order, and the two directions still agree about it. This is
    /// the property that makes the sort a *view*: `[`/`]`, the modal's cursor and `group_ref_at` all
    /// read one permutation, so a sorted list cannot be one the navigation disagrees with.
    #[test]
    fn navigation_follows_the_sorted_order() {
        let mut state = state();
        state.group_sort = GroupSort::NameAsc;
        assert_eq!(
            state.group_ref_at(0),
            Some(GroupRef::Real(2)),
            "`Default` is the pinned first row, whatever index it has in `groups`"
        );
        assert_eq!(state.group_ref_at(1), Some(GroupRef::Real(1)), "alpha");
        assert_eq!(state.group_ref_at(3), Some(GroupRef::Real(0)), "Zeta");
        assert_eq!(state.group_ref_at(4), None, "past the end");
        for position in 0..state.group_count() {
            let reference = state.group_ref_at(position).expect("in range");
            assert_eq!(
                state.group_ref_position(reference),
                Some(position),
                "the inverse holds at {position}"
            );
        }

        // The group bar's numerator is a position in this order, not an index in `groups`: the
        // current group is `Default`, which is index 2 in the database and position 1 here.
        assert_eq!(state.current_group_number(), Some(1));
    }

    /// The virtual entry is first in *every* mode, because it is not a row in `groups` at all — the
    /// sort permutes the stored half and the entry is placed ahead of position 0.
    #[test]
    fn the_virtual_entry_stays_first_in_every_sort_mode() {
        let mut state = state();
        state.zapret.status = ZapretEngineStatus::Armed;
        state.group_sort = GroupSort::ServersDesc;
        assert_eq!(state.group_ref_at(0), Some(GroupRef::Zapret));
        assert_eq!(
            state.group_ref_at(1),
            Some(GroupRef::Real(2)),
            "position 1 is the first *stored* row — the pinned `Default`, at index 2 in `groups`"
        );
        assert_eq!(state.group_ref_at(2), Some(GroupRef::Real(1)), "then alpha");
        assert_eq!(
            state.group_ref_at(4),
            Some(GroupRef::Real(3)),
            "then the last 3-server group"
        );
        assert_eq!(state.group_count(), 5, "four stored groups plus the entry");
        // `ADR-0114`: the bar numbers the **whole** walk, so with the tier up the current group —
        // `Default`, the first stored row — is 2 of 5 and not 1 of 4: position 1 is `Zapret`, and
        // `[` from here lands on it. The pair is `group_count()`, never `groups.len()`.
        assert_eq!(
            state.current_group_number(),
            Some(2),
            "the virtual entry occupies position 1 while it is present"
        );
    }

    /// The maintainer's own arithmetic, in the two shapes it takes (`ADR-0114`).
    ///
    /// `zapret 1/94 · warp 2/94 · default 3/94` with the tier armed, and `warp 1/93 · default 2/93`
    /// with it down. Written out rather than folded into the assertions above because the numbers a
    /// reader sees on a real machine — ninety-odd subscription groups — are too large to eyeball, and
    /// because the second shape is the one that has to survive the tier going down: a bar that kept
    /// the virtual entry in the denominator after it left the walk would read `1/94` where `]` can
    /// only reach 93.
    #[test]
    fn the_bar_numbers_the_whole_walk_in_both_shapes() {
        // A name sort, with the labelled group inserted as the first stored row just as
        // `group_order()` pins it. This models the maintainer's exact sequence: virtual Zapret, the
        // WARP group, Default, other groups. The label is what pins it (`ADR-0117`), so the fixture
        // sets that rather than relying on the name.
        let mut state = state();
        let warp = GroupSummary {
            id: GroupId::new(),
            name: "WARP".to_owned(),
            kind: GroupKind::Manual,
            revision: 0,
            server_count: 3,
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
        };
        let warp_id = warp.id;
        state.groups.push(warp);
        state.group_sort = GroupSort::NameAsc;
        state.zapret.status = ZapretEngineStatus::Armed;

        // `Zapret 1/6 · WARP 2/6 · Default 3/6`: one virtual entry plus five stored groups.
        state.status.current_group_id = Some(warp_id);
        assert_eq!(
            state.current_group_number(),
            Some(2),
            "WARP follows virtual Zapret"
        );
        assert_eq!(state.group_count(), 6);
        state.status.current_group_id = Some(state.groups[2].id);
        assert_eq!(
            state.current_group_number(),
            Some(3),
            "Default is the third walk entry"
        );

        // Without the tier the same walk loses exactly its virtual first entry:
        // `WARP 1/5 · Default 2/5`.
        state.zapret.status = ZapretEngineStatus::Idle;
        state.status.current_group_id = Some(warp_id);
        assert_eq!(state.current_group_number(), Some(1));
        assert_eq!(state.group_count(), 5);
        state.status.current_group_id = Some(state.groups[2].id);
        assert_eq!(state.current_group_number(), Some(2));
    }
}

#[cfg(test)]
mod group_partition_tests {
    use super::*;
    use neko_domain::GroupKind;

    fn group(name: &str, kind: GroupKind) -> GroupSummary {
        GroupSummary {
            id: GroupId::new(),
            name: name.to_owned(),
            kind,
            revision: 0,
            server_count: 0,
            zapret_strategy_count: 0,
            traffic_up_total: 0,
            traffic_down_total: 0,
            last_update_at_ms: None,
            last_error: None,
            warp_label: false,
            last_test_at_ms: None,
            last_test_kind: None,
            subscription_valid: None,
            last_opened_at_ms: None,
        }
    }

    /// `set_groups` is the funnel every assignment goes through, so the partition the
    /// `zapret-ctr-setup` import creates never becomes a row of the list the user manages.
    ///
    /// This is the state-level half of the same rule the `G` modal asserts: the modal can only render
    /// what is in `groups`, and `groups` cannot hold a partition. Keeping the rule here rather than at
    /// render time is what lets every surface — the modal's rows, `[`/`]`, the bar's `i/n` — read one
    /// vector and still agree about what a group is.
    #[test]
    fn a_storage_partition_never_enters_the_group_list() {
        let mut state = test_state();
        state.set_groups(vec![
            group("Default", GroupKind::Manual),
            group("zapret", GroupKind::Zapret),
            group("Sub", GroupKind::Subscription),
        ]);

        assert_eq!(
            state
                .groups
                .iter()
                .map(|group| group.name.as_str())
                .collect::<Vec<_>>(),
            vec!["Default", "Sub"],
            "the virtual Zapret entry is the only zapret thing a user sees"
        );
    }

    /// The bootstrap goes through the same funnel — a struct literal is the one place a filter is
    /// easy to forget, and it is the *first* list the modal ever renders.
    #[test]
    fn the_bootstrap_carries_no_storage_partition() {
        let seed = test_state();
        let built = UiState::from_bootstrap(neko_domain::BootstrapSnapshot {
            info: seed.status.info.clone(),
            status: seed.status.clone(),
            groups: vec![
                group("Default", GroupKind::Manual),
                group("zapret", GroupKind::Zapret),
            ],
            profiles: Vec::new(),
            subscriptions: Vec::new(),
            catalog: None,
            log_tail: Vec::new(),
            layer: None,
        });

        assert_eq!(
            built.groups.len(),
            1,
            "the partition is filtered on the way in"
        );
        assert_eq!(built.groups[0].name, "Default");
    }

    /// The funnel re-derives what names a group, so a list that changes cannot leave the traffic
    /// header showing a raw `group_id` where it used to show a name.
    ///
    /// This is the same rule as the filter, one layer down: `TrafficConnectionMeta::group_label` is a
    /// *lookup* into `groups` that silently falls back to the id when it misses, and a fallback is
    /// exactly the kind of failure nobody notices — it renders, it is just wrong.
    #[test]
    fn replacing_the_list_renames_the_traffic_connection() {
        let mut state = test_state();
        let id = GroupId::new();
        state.traffic_connection = Some(TrafficConnectionMeta {
            server_id: ServerId::new(),
            group_id: id,
            endpoint: "edge.example.com:443".to_owned(),
            country: None,
            city: None,
            group_label: id.to_string(),
        });

        let mut work = group("Work", GroupKind::Manual);
        work.id = id;
        state.set_groups(vec![work]);

        assert_eq!(
            state
                .traffic_connection
                .as_ref()
                .expect("the connection survives")
                .group_label,
            "Work",
            "the header names the group, not its id"
        );

        // And a partition never becomes a label, because it never reaches the list the lookup reads.
        state.set_groups(vec![group("zapret", GroupKind::Zapret)]);
        assert_eq!(
            state
                .traffic_connection
                .as_ref()
                .expect("the connection survives")
                .group_label,
            id.to_string(),
            "with the group gone the header falls back, rather than naming the storage partition"
        );
    }
}

#[cfg(test)]
mod group_view_tests {
    use super::*;
    use neko_domain::GroupKind;

    fn with_groups(count: usize) -> UiState {
        let mut state = test_state();
        state.groups = (0..count)
            .map(|index| GroupSummary {
                id: GroupId::new(),
                name: format!("g{index}"),
                kind: GroupKind::Manual,
                revision: 0,
                server_count: 0,
                zapret_strategy_count: 0,
                traffic_up_total: 0,
                traffic_down_total: 0,
                last_update_at_ms: None,
                last_error: None,
                warp_label: false,
                last_test_at_ms: None,
                last_test_kind: None,
                subscription_valid: None,
                last_opened_at_ms: None,
            })
            .collect();
        state.status.current_group_id = state.groups.first().map(|group| group.id);
        state
    }

    /// A state whose raw tier is live, which is what puts the virtual entry in the order.
    fn live(mut state: UiState) -> UiState {
        state.zapret.status = ZapretEngineStatus::Running;
        state
    }

    /// The navigation order is `[Zapret] + groups` while the plane is live, and the two directions
    /// agree about it.
    #[test]
    fn the_navigation_order_is_virtual_first_then_every_real_group() {
        let state = live(with_groups(3));
        assert_eq!(
            state.group_count(),
            4,
            "one virtual entry plus three real ones"
        );
        assert_eq!(state.group_ref_at(0), Some(GroupRef::Zapret));
        assert_eq!(state.group_ref_at(1), Some(GroupRef::Real(0)));
        assert_eq!(state.group_ref_at(3), Some(GroupRef::Real(2)));
        assert_eq!(state.group_ref_at(4), None, "past the end");
        for position in 0..state.group_count() {
            let reference = state.group_ref_at(position).expect("in range");
            assert_eq!(state.group_ref_position(reference), Some(position));
        }
    }

    /// With the plane down the virtual entry is *not* in the order — §4's rule, restored by
    /// ADR-0037 — and every real group keeps its own position.
    #[test]
    fn the_virtual_entry_is_absent_while_the_plane_is_down() {
        let state = with_groups(3);
        assert!(!state.zapret_entry_present());
        assert_eq!(state.group_count(), 3, "three real groups, no virtual one");
        assert_eq!(state.group_ref_at(0), Some(GroupRef::Real(0)));
        assert_eq!(state.group_ref_at(2), Some(GroupRef::Real(2)));
        assert_eq!(state.group_ref_at(3), None, "past the end");
        for position in 0..state.group_count() {
            let reference = state.group_ref_at(position).expect("in range");
            assert_eq!(state.group_ref_position(reference), Some(position));
        }
    }

    /// The virtual entry exists whether or not any real group does — that is the whole point of it
    /// being a view rather than a row.
    #[test]
    fn the_virtual_entry_survives_a_catalog_with_no_groups() {
        let state = live(with_groups(0));
        assert_eq!(state.group_count(), 1);
        assert_eq!(state.group_ref_at(0), Some(GroupRef::Zapret));
        assert_eq!(state.group_ref_at(1), None);
        assert_eq!(state.current_group_ref(), None, "nothing is selected yet");
    }

    /// The current entry follows the view flag, not `current_group_id` — and only while the entry is
    /// actually in the order, so the bar can never name a group that is not there.
    #[test]
    fn the_current_entry_reports_the_view_before_the_persisted_group() {
        let mut state = live(with_groups(2));
        assert_eq!(state.current_group_ref(), Some(GroupRef::Real(0)));
        state.zapret_view = true;
        assert_eq!(state.current_group_ref(), Some(GroupRef::Zapret));
        assert_eq!(state.group_ref_position(GroupRef::Zapret), Some(0));

        state.zapret.status = ZapretEngineStatus::Idle;
        assert_eq!(
            state.current_group_ref(),
            Some(GroupRef::Real(0)),
            "the view flag alone does not name an entry that is not in the order"
        );
    }

    /// `z`-off leaves the view, and leaving it is the whole of the focus handoff: the view never
    /// touched `current_group_id`, so the bar and the table return to the real group that was
    /// already selected.
    #[test]
    fn stopping_the_plane_leaves_the_view_and_keeps_the_persisted_group() {
        let mut state = live(with_groups(2));
        let selected = state.status.current_group_id;
        state.zapret_view = true;

        state.zapret.status = ZapretEngineStatus::Idle;
        assert!(state.reconcile_zapret_view(), "the view was left");
        assert!(!state.zapret_view);
        assert_eq!(state.status.current_group_id, selected);
        assert_eq!(state.current_group_ref(), Some(GroupRef::Real(0)));
        assert!(
            !state.reconcile_zapret_view(),
            "a second pass changes nothing"
        );
    }

    /// The marker's authority is the engine, not the catalog's persisted row: a catalog that still
    /// says `active` while the plane is down must not name a running strategy.
    #[test]
    fn the_running_strategy_comes_from_the_engine_not_the_catalog() {
        let mut state = test_state();
        state.zapret_catalog = test_zapret_catalog(&[("first", true)]);
        let id = state.zapret_strategies()[0].id;
        assert_eq!(
            state.zapret_running_strategy(),
            None,
            "the catalog's `active` flag is not proof that anything runs"
        );

        state.zapret.status = ZapretEngineStatus::Running;
        state.zapret.active_strategy_id = Some(id);
        assert_eq!(state.zapret_running_strategy(), Some(id));

        state.zapret.status = ZapretEngineStatus::Idle;
        assert_eq!(state.zapret_running_strategy(), None);
    }

    /// The toggle's strategy comes from the view's cursor while the view is current, and from the
    /// persisted choice outside it.
    #[test]
    fn the_toggle_selector_follows_the_cursor_only_inside_the_view() {
        let mut state = live(test_state());
        state.zapret_catalog = test_zapret_catalog(&[("first", true), ("second", false)]);
        let ids: Vec<String> = state
            .zapret_strategies()
            .iter()
            .map(|strategy| strategy.id.to_string())
            .collect();
        assert_eq!(
            state.active_zapret_selector().as_deref(),
            Some(ids[0].as_str()),
            "outside the view the row the engine reports as active is the only answer"
        );

        state.zapret_view = true;
        state.zapret_cursor = Some(state.zapret_strategies()[1].id);
        assert_eq!(
            state.active_zapret_selector().as_deref(),
            Some(ids[1].as_str()),
            "inside the view the cursor wins"
        );

        // A cursor left pointing at a strategy that has since been imported over is ignored rather
        // than handed to the engine as a selector.
        state.zapret_cursor = Some(neko_domain::ZapretStrategyId::new());
        assert_eq!(
            state.active_zapret_selector().as_deref(),
            Some(ids[0].as_str()),
            "a stale cursor falls back to the row the engine reports"
        );

        state.zapret_view = false;
        state.zapret_cursor = Some(state.zapret_strategies()[1].id);
        assert_eq!(
            state.active_zapret_selector().as_deref(),
            Some(ids[0].as_str()),
            "outside the view the cursor is not a selection"
        );
    }

    /// `z`-on no longer resurrects a strategy the user did not just name.
    ///
    /// This is a reversal of ADR-0040's remembering half, and the reason is the container exit: an
    /// exit is a per-strategy traffic path, so a plane that picks a strategy on the user's behalf
    /// picks a path on their behalf. The remembered rung was the worst case, because it re-armed the
    /// previous session's choice at the moment the user was least likely to be thinking about it —
    /// and the first-row fallback was worse still, since it is not a choice at all.
    #[test]
    fn the_toggle_no_longer_resurrects_a_strategy_nobody_named() {
        let mut state = test_state();
        // Neither row is `active`: this is the state `disable` leaves behind, which is exactly when
        // the removed rungs used to supply an answer.
        state.zapret_catalog = test_zapret_catalog(&[("first", false), ("second", false)]);
        let ids: Vec<neko_domain::ZapretStrategyId> = state
            .zapret_strategies()
            .iter()
            .map(|strategy| strategy.id)
            .collect();

        assert_eq!(
            state.active_zapret_selector(),
            None,
            "nothing named and nothing active: no strategy is activated by default"
        );

        state.zapret.last_strategy_id = Some(ids[1]);
        assert_eq!(
            state.active_zapret_selector(),
            None,
            "the remembered strategy is no longer a rung, even when it still exists"
        );

        // Naming one — which is what moving the cursor in the view does — is the whole mechanism.
        state.zapret_view = true;
        state.zapret_cursor = Some(ids[1]);
        assert_eq!(
            state.active_zapret_selector().as_deref(),
            Some(ids[1].to_string().as_str()),
            "an explicit selection is still honoured"
        );
    }

    /// An empty catalog is a legitimate state the toggle reports instead of guessing.
    #[test]
    fn an_empty_catalog_has_no_selector() {
        let mut state = live(test_state());
        state.zapret_view = true;
        assert_eq!(state.active_zapret_selector(), None);
        assert_eq!(state.zapret_cursor_pos(), None);
    }

    /// A row in the `m` window reads the local port out of the exit list, by strategy name.
    ///
    /// Three things are pinned here, and each is a way the row could lie. The name is what matches,
    /// because that is what an exit carries in its label. A row with no published port is not a port
    /// — `host_port` is optional in the carrier's own record, and returning `0` or the container's
    /// internal 1080 would print a number an application cannot reach. And "not read yet" is not
    /// "none": a session that never opened the window must not claim a strategy is off.
    #[test]
    fn a_strategy_is_located_by_the_exit_that_names_it() {
        let mut state = test_state();
        assert_eq!(
            state.zapret_exit_port("alt9", neko_control::EngineFamily::Nfqws1),
            None,
            "nothing has been read, so nothing is claimed"
        );

        state.zapret_exits = Some(neko_control::ZapretExitStatus {
            runtime: Some("docker".into()),
            daemon: true,
            image: "nekotui-zapret-exit:latest".into(),
            image_present: true,
            exits: vec![
                neko_control::ZapretExitRow {
                    name: "nekotui-zapret-exit-2081".into(),
                    host_port: Some(2081),
                    strategy: Some("alt9".into()),
                    engine: Some(neko_control::EngineFamily::Nfqws1),
                    share_lan: false,
                    running: true,
                    probe: false,
                    state: "running".into(),
                    lan_endpoint: None,
                    lan_error: None,
                },
                // A container whose port label is missing: it exists, but it names no port, so it
                // must not answer the question.
                neko_control::ZapretExitRow {
                    name: "nekotui-zapret-exit-2082".into(),
                    host_port: None,
                    strategy: Some("alt11".into()),
                    engine: Some(neko_control::EngineFamily::Nfqws1),
                    share_lan: false,
                    running: false,
                    probe: false,
                    state: "exited".into(),
                    lan_endpoint: None,
                    lan_error: None,
                },
                // A running probe on a third port. It has a strategy name and a published port and
                // is the *only* row that would otherwise answer for `alt12`, so the reader must skip
                // it rather than hand the `m` window a port that stops existing in a few seconds.
                neko_control::ZapretExitRow {
                    name: "nekotui-zapret-exit-2083".into(),
                    host_port: Some(2083),
                    strategy: Some("alt12".into()),
                    engine: Some(neko_control::EngineFamily::Nfqws1),
                    share_lan: false,
                    running: true,
                    probe: true,
                    state: "running".into(),
                    lan_endpoint: None,
                    lan_error: None,
                },
            ],
            guidance: None,
        });

        assert_eq!(
            state.zapret_exit_port("alt9", neko_control::EngineFamily::Nfqws1),
            Some(2081)
        );
        assert_eq!(
            state.zapret_exit_port("alt11", neko_control::EngineFamily::Nfqws1),
            None,
            "a row with no published port cannot be reached by an application"
        );
        assert_eq!(
            state.zapret_exit_port("alt12", neko_control::EngineFamily::Nfqws1),
            None,
            "a probe's port is not a port the user can be pointed at"
        );
        assert_eq!(
            state.zapret_exit_port("never-imported", neko_control::EngineFamily::Nfqws1),
            None
        );
    }

    /// A sweep observation writes the verdict and the numbers in one go, and an observation that
    /// arrives after a newer one is dropped rather than allowed to move the row backwards.
    #[test]
    fn a_strategy_patch_writes_the_verdict_and_the_degree_together() {
        let mut state = test_state();
        state.zapret_catalog = test_zapret_catalog(&[("first", false)]);
        let id = state.zapret_strategies()[0].id;
        let degree = ZapretTestDegree {
            answered: 7,
            total: 9,
            clear_groups: vec!["Discord".to_owned()],
            partial_groups: vec!["YouTube".to_owned()],
        };

        assert!(state.apply_zapret_strategy_patch(
            &id,
            4,
            Some(TestOutcome::Unreachable),
            Some(degree.clone())
        ));
        let row = state.zapret_strategies()[0];
        assert_eq!(row.last_test, Some(TestOutcome::Unreachable));
        assert_eq!(
            row.last_test_degree.as_ref().map(ZapretTestDegree::ratio),
            Some("7/9".to_owned()),
            "the numbers land with the verdict, not on a later refresh"
        );
        // Both group lists are part of the degree, so both have to arrive with it. A patch that
        // carried only the clear list would leave the row showing `D` where the observation said
        // `D+y`, which is the same disagreement between numbers and badge this test exists for.
        let degree = row.last_test_degree.clone().expect("the degree landed");
        assert_eq!(degree.clear_groups, vec!["Discord".to_owned()]);
        assert_eq!(degree.partial_groups, vec!["YouTube".to_owned()]);
        assert_eq!(row.update_rev, 4);

        // An older observation, still in flight while a newer one landed, must not undo it.
        assert!(!state.apply_zapret_strategy_patch(&id, 3, Some(TestOutcome::Reachable), None));
        let row = state.zapret_strategies()[0];
        assert_eq!(row.last_test, Some(TestOutcome::Unreachable));
        assert_eq!(row.update_rev, 4);

        // A row that is not in the catalog at all is not a change the caller must repaint for.
        assert!(!state.apply_zapret_strategy_patch(
            &neko_domain::ZapretStrategyId::new(),
            9,
            None,
            None
        ));
    }

    /// A patch carrying the row's **own** revision is accepted — the mechanism the sweep's in-flight
    /// announcement is built on.
    ///
    /// The guard exists to drop a patch older than the row it lands on, and it is `>=` rather than
    /// `>`: the announcement is a statement about what this process is doing rather than an
    /// observation, so it carries no new revision, and a guard tightened to `>` would pass every
    /// other case in this module while silently killing `testing…`. The degree has to go with it —
    /// the previous run's numbers beside `testing…` is the disagreement the degree exists to remove.
    #[test]
    fn an_announcement_at_the_rows_own_revision_is_accepted_and_clears_the_numbers() {
        let mut state = test_state();
        state.zapret_catalog = test_zapret_catalog(&[("first", false)]);
        let id = state.zapret_strategies()[0].id;
        assert!(state.apply_zapret_strategy_patch(
            &id,
            4,
            Some(TestOutcome::Unreachable),
            Some(ZapretTestDegree {
                answered: 7,
                total: 9,
                clear_groups: Vec::new(),
                partial_groups: Vec::new(),
            })
        ));

        assert!(
            state.apply_zapret_strategy_patch(&id, 4, Some(TestOutcome::Testing), None),
            "the announcement carries the row's current revision, so it must be applied"
        );
        let row = state.zapret_strategies()[0];
        assert_eq!(row.last_test, Some(TestOutcome::Testing));
        assert!(
            row.last_test_degree.is_none(),
            "the previous numbers are gone"
        );
        assert_eq!(row.update_rev, 4, "and the revision did not move");

        // The step's own patch then replaces it, on the bumped revision.
        assert!(state.apply_zapret_strategy_patch(&id, 5, Some(TestOutcome::Reachable), None));
        assert_eq!(
            state.zapret_strategies()[0].last_test,
            Some(TestOutcome::Reachable)
        );
    }
}

/// The in-flight row is TUI-local state, not a store row (`ADR-0197`).
#[cfg(test)]
mod zapret_in_flight_tests {
    use super::*;

    /// A catalog read while a probe is running does not carry `testing…` — the store never writes
    /// that verdict — so a plain assignment used to make the status vanish mid-step.
    #[test]
    fn an_in_flight_row_survives_a_full_catalog_replacement() {
        let mut state = test_state();
        state.zapret_catalog = test_zapret_catalog(&[("first", false), ("second", false)]);
        let id = state.zapret_strategies()[0].id;
        assert!(state.apply_zapret_strategy_patch(&id, 4, Some(TestOutcome::Testing), None));
        assert_eq!(state.zapret_in_flight, Some(id));

        // A replacement whose rows carry their previous verdicts and the *same* revision.
        let mut fresh = test_zapret_catalog(&[("first", false), ("second", false)]);
        fresh.groups[0].strategies[0].id = id;
        fresh.groups[0].strategies[0].last_test = Some(TestOutcome::Unreachable);
        fresh.groups[0].strategies[0].update_rev = 4;
        state.replace_zapret_catalog(fresh);

        assert_eq!(
            state.zapret_strategies()[0].last_test,
            Some(TestOutcome::Testing),
            "the overlay is re-applied after the catalog is replaced"
        );
        assert!(
            state.zapret_strategies()[0].last_test_degree.is_none(),
            "and the previous run's numbers are still gone"
        );
        assert_eq!(
            state.zapret_strategies()[0].update_rev,
            4,
            "no revision was invented for a value the store never wrote"
        );
        assert_eq!(
            state.zapret_strategies()[1].last_test,
            None,
            "only the row actually in flight is marked"
        );
        assert_eq!(state.zapret_in_flight, Some(id));

        // The step's patch arrives on the bumped revision and replaces the announcement.
        assert!(state.apply_zapret_strategy_patch(&id, 5, Some(TestOutcome::Reachable), None));
        assert_eq!(state.zapret_in_flight, None);
        assert_eq!(
            state.zapret_strategies()[0].last_test,
            Some(TestOutcome::Reachable)
        );
    }

    /// A finished or cancelled sweep has no step patch coming, so the operation's end must clear
    /// the marker. A replacement of the row the sweep never reported must not resurrect it.
    #[test]
    fn a_finished_sweep_clears_the_in_flight_row() {
        let mut state = test_state();
        state.zapret_catalog = test_zapret_catalog(&[("first", false)]);
        let id = state.zapret_strategies()[0].id;
        assert!(state.apply_zapret_strategy_patch(&id, 2, Some(TestOutcome::Testing), None));

        state.clear_zapret_in_flight();
        let mut fresh = test_zapret_catalog(&[("first", false)]);
        fresh.groups[0].strategies[0].id = id;
        fresh.groups[0].strategies[0].update_rev = 2;
        state.replace_zapret_catalog(fresh);

        assert_eq!(state.zapret_strategies()[0].last_test, None);
    }

    /// A catalog that no longer holds the announced row ends the in-flight state instead of
    /// keeping a marker no step patch could ever clear.
    #[test]
    fn a_replacement_that_removes_the_row_ends_the_in_flight_state() {
        let mut state = test_state();
        state.zapret_catalog = test_zapret_catalog(&[("first", false)]);
        let id = state.zapret_strategies()[0].id;
        assert!(state.apply_zapret_strategy_patch(&id, 2, Some(TestOutcome::Testing), None));

        state.replace_zapret_catalog(neko_control::ZapretCatalog::default());
        assert_eq!(state.zapret_in_flight, None);
    }
}

/// The WARP group's place in the navigation order, and the one thing that moves it: the hide
/// (`ADR-0106`, `ADR-0117`).
///
/// Gated with the feature the label test is behind (`ADR-0084`): without it `is_warp_group` answers
/// `false` for every group, so `warp_hidden` cannot change the order and every assertion here would
/// be about a state that cannot occur.
///
/// # The identity is the label, and the fixture proves it
///
/// The group used to be found by its **name**, and these fixtures used to write
/// `neko_domain::warp::WARP_GROUP_NAME` into the row. They no longer do: the labelled group is given
/// a name no rule mentions, so a test that passed because of the name would now fail. That is the
/// whole of `ADR-0117`'s identity change, and a fixture that kept the name would have hidden it.
#[cfg(all(test, feature = "warp"))]
mod warp_group_tests {
    use super::*;
    use neko_domain::GroupKind;

    /// `count` groups, the `warp_at`-th of them **labelled** — under a name nothing matches.
    fn with_groups(count: usize, warp_at: Option<usize>) -> UiState {
        let mut state = test_state();
        state.groups = (0..count)
            .map(|index| GroupSummary {
                id: GroupId::new(),
                // Deliberately not `WARP`: the label is the identity, so a fixture that named the
                // group the way the product does would pass even if the code matched on the name.
                name: format!("g{index}"),
                kind: GroupKind::Manual,
                revision: 0,
                server_count: 0,
                zapret_strategy_count: 0,
                traffic_up_total: 0,
                traffic_down_total: 0,
                last_update_at_ms: None,
                last_error: None,
                warp_label: warp_at == Some(index),
                last_test_at_ms: None,
                last_test_kind: None,
                subscription_valid: None,
                last_opened_at_ms: None,
            })
            .collect();
        state.status.current_group_id = state.groups.first().map(|group| group.id);
        state
    }

    /// A state whose raw tier is live, which is what puts the *virtual* entry in the order.
    fn live(mut state: UiState) -> UiState {
        state.zapret.status = ZapretEngineStatus::Running;
        state
    }

    /// Every position in the walk resolves to an entry and back to the same position.
    ///
    /// Called after every mutation rather than written into one test, because it is the property the
    /// filter is most likely to break: dropping a row from the middle of the order is exactly the
    /// change that makes a hand-written offset disagree with itself.
    fn inverses_hold(state: &UiState) {
        for position in 0..state.group_count() {
            let reference = state
                .group_ref_at(position)
                .unwrap_or_else(|| panic!("position {position} is in range but has no entry"));
            assert_eq!(
                state.group_ref_position(reference),
                Some(position),
                "the two directions disagree at {position}"
            );
        }
    }

    /// The labelled group is pinned to the **front of the stored half** (`ADR-0117`): it sits beside
    /// the virtual `Zapret` entry and ahead of `Default`, whatever its index in the catalogue is and
    /// whatever the sort says.
    ///
    /// `with_groups(3, Some(1))` puts the labelled row in the **middle** of the catalogue on purpose:
    /// an implementation that happened to return the database order would pass a test that put it
    /// first.
    #[test]
    fn the_warp_group_is_pinned_to_the_front_of_the_walk() {
        let state = with_groups(3, Some(1));
        assert_eq!(
            state.group_count(),
            3,
            "three real groups, no virtual entry"
        );
        assert_eq!(
            state.group_ref_at(0),
            Some(GroupRef::Real(1)),
            "the labelled group is the first row of the walk, not its catalogue index"
        );
        assert_eq!(state.group_ref_at(1), Some(GroupRef::Real(0)));
        assert_eq!(state.group_ref_at(2), Some(GroupRef::Real(2)));
        assert_eq!(state.group_ref_at(3), None, "past the end");
        inverses_hold(&state);
    }

    /// The pin is not a sort, so `Original` — the order until the user asks for something else — keeps
    /// it. This is the test that fails if the pin is moved inside the `is_sorted()` branch, which is
    /// the natural-looking place for it and the wrong one: the default state of the interface is
    /// exactly the state a pin inside that branch would not apply to.
    #[test]
    fn the_pin_survives_the_unsorted_order() {
        let state = with_groups(3, Some(2));
        assert_eq!(
            state.group_sort,
            GroupSort::Original,
            "the fixture must be in the state this test is about"
        );
        assert_eq!(state.group_ref_at(0), Some(GroupRef::Real(2)));
    }

    /// The hide is a filter on the walk: the row leaves the order and everything after it moves up
    /// by one, which is the case a renderer-side filter would get wrong for the arrow keys.
    #[test]
    fn hiding_the_warp_group_closes_the_order_behind_it() {
        let mut state = with_groups(3, Some(1));
        state.set_warp_hidden(true);

        assert_eq!(state.group_count(), 2, "the hidden group left the walk");
        assert_eq!(state.group_ref_at(0), Some(GroupRef::Real(0)));
        assert_eq!(
            state.group_ref_at(1),
            Some(GroupRef::Real(2)),
            "the group after the hidden one took its place"
        );
        assert_eq!(state.group_ref_at(2), None);
        inverses_hold(&state);
    }

    /// A hidden group has no position, so a stale reference cannot resolve to a row the bar does not
    /// list — the same guard the `Zapret` entry has for a plane that went down.
    #[test]
    fn a_hidden_group_has_no_position() {
        let mut state = with_groups(3, Some(1));
        assert_eq!(
            state.group_ref_position(GroupRef::Real(1)),
            Some(0),
            "pinned to the front of the walk"
        );
        state.set_warp_hidden(true);
        assert_eq!(
            state.group_ref_position(GroupRef::Real(1)),
            None,
            "the walk does not hold it, so it has no place in it"
        );
        assert_eq!(
            state.group_ref_position(GroupRef::Real(2)),
            Some(1),
            "and the row that moved up answers with its new position"
        );
    }

    /// `w` again is the way back, and the order is the one it was: the filter is a `bool`, not a
    /// deletion, so nothing about the group has to be rebuilt.
    #[test]
    fn showing_it_again_puts_it_back_where_it_was() {
        let mut state = with_groups(3, Some(1));
        state.set_warp_hidden(true);
        state.set_warp_hidden(false);
        assert_eq!(state.group_count(), 3);
        assert_eq!(state.group_ref_at(0), Some(GroupRef::Real(1)));
        assert_eq!(state.group_ref_position(GroupRef::Real(1)), Some(0));
        inverses_hold(&state);
    }

    /// A hide is the **session's** own (`ADR-0106`), so the backend re-reading the catalogue must not
    /// undo it.
    ///
    /// The refresh here is the ordinary `set_groups` a `CatalogInvalidated` drives. There is nothing
    /// else it could be any more: the flag used to be re-derived from a WARP snapshot, and the
    /// snapshot is gone with the subsystem (`ADR-0117`) — so this test now pins the weaker, and
    /// sufficient, property that a *new list of groups* leaves the flag alone.
    #[test]
    fn the_hide_survives_a_catalogue_refresh() {
        let mut state = with_groups(3, Some(1));
        state.set_warp_hidden(true);

        let refreshed: Vec<GroupSummary> = (0..3)
            .map(|index| GroupSummary {
                id: GroupId::new(),
                name: format!("g{index}"),
                kind: GroupKind::Manual,
                revision: 1,
                server_count: 2,
                zapret_strategy_count: 0,
                traffic_up_total: 0,
                traffic_down_total: 0,
                last_update_at_ms: None,
                last_error: None,
                warp_label: index == 1,
                last_test_at_ms: None,
                last_test_kind: None,
                subscription_valid: None,
                last_opened_at_ms: None,
            })
            .collect();
        state.set_groups(refreshed);

        assert!(state.warp_hidden, "a refresh is not a reason to reappear");
        assert_eq!(state.group_count(), 2);
    }

    /// Standing on a group the walk does not hold leaves the bar with no current entry rather than
    /// pointing at whatever row happens to share the index.
    ///
    /// This is the state `w` steps out of in the same keypress (`hide_warp_group` reads the position
    /// *before* it moves the flag, because afterwards the same index names a different group), and it
    /// is reachable anyway — a group delete from another window, a bootstrap that arrives with the
    /// flag already set. The guard is what makes all of those harmless.
    #[test]
    fn standing_on_a_hidden_group_leaves_the_bar_without_a_current_entry() {
        let mut state = with_groups(3, Some(1));
        state.status.current_group_id = Some(state.groups[1].id);
        assert_eq!(state.current_group_ref(), Some(GroupRef::Real(1)));

        state.set_warp_hidden(true);
        assert_eq!(
            state.current_group_ref(),
            None,
            "the current group is not in the walk"
        );
        assert_eq!(state.current_group_position(), None);
    }

    /// The virtual `Zapret` entry still offsets the stored half, with a hidden group in between: the
    /// two rules compose, and this is the arithmetic that composes them.
    #[test]
    fn the_zapret_entry_still_offsets_the_stored_half() {
        let mut state = live(with_groups(3, Some(1)));
        assert_eq!(state.group_count(), 4, "one virtual entry plus three real");
        assert_eq!(state.group_ref_at(0), Some(GroupRef::Zapret));
        assert_eq!(
            state.group_ref_at(1),
            Some(GroupRef::Real(1)),
            "the labelled group is the first stored row, right after the virtual entry"
        );
        assert_eq!(state.group_ref_at(3), Some(GroupRef::Real(2)));
        inverses_hold(&state);

        state.set_warp_hidden(true);
        assert_eq!(state.group_count(), 3, "zapret plus the two visible");
        assert_eq!(state.group_ref_at(0), Some(GroupRef::Zapret));
        assert_eq!(state.group_ref_at(1), Some(GroupRef::Real(0)));
        assert_eq!(state.group_ref_at(2), Some(GroupRef::Real(2)));
        assert_eq!(state.group_ref_position(GroupRef::Real(1)), None);
        inverses_hold(&state);
    }

    /// Hiding is the labelled group's own privilege: a flag set on a catalogue with no such group
    /// changes nothing, which is what keeps the feature from being a general "hide a group" the
    /// interface does not offer.
    #[test]
    fn a_group_that_is_not_warp_is_never_filtered() {
        let mut state = with_groups(3, None);
        state.set_warp_hidden(true);
        assert_eq!(state.group_count(), 3);
        assert_eq!(state.group_ref_at(1), Some(GroupRef::Real(1)));
        inverses_hold(&state);
    }

    /// The **label** is the identity, and nothing else is.
    ///
    /// A group the user named `WARP` is an ordinary group: the old name test would have pinned it,
    /// hidden it and given it the acquire modal, and a user who happened to type that word has no way
    /// of knowing why. The two halves are asserted together because either one alone is satisfiable
    /// by accident — a predicate that always answered `true` passes the first line, and one that
    /// always answered `false` passes the second.
    #[test]
    fn the_label_is_the_identity_and_the_name_is_not() {
        let mut named_warp = with_groups(2, None);
        named_warp.groups[0].name = "WARP".to_owned();
        assert!(
            !is_warp_group(&named_warp.groups[0]),
            "a group merely called WARP is an ordinary group"
        );
        assert!(
            is_warp_group(&with_groups(2, Some(1)).groups[1]),
            "and the labelled one is the WARP group whatever it is called"
        );
    }

    /// `in_warp_group` reads the **selection**: it is true exactly when the group the table is
    /// showing is the labelled one, and the `Zapret` view is not a group.
    #[test]
    fn in_warp_group_reads_the_selection() {
        let mut state = with_groups(2, Some(1));
        assert!(
            !state.in_warp_group(),
            "the first group is not the labelled one"
        );
        state.status.current_group_id = Some(state.groups[1].id);
        assert!(state.in_warp_group());

        // The `Zapret` view draws a different table, so the group behind it is not what the keys act
        // on — and `a`/`p` must not be routed to WARP while a strategy row is under the cursor.
        state.zapret_view = true;
        assert!(!state.in_warp_group());
    }

    /// The header control tracks the hide, which is still the one thing about the **session** it
    /// answers: `w` is what moves it and the group's row stays in `groups` while it is set.
    #[test]
    fn the_header_control_tracks_the_hide() {
        let mut state = with_groups(2, Some(1));
        assert_eq!(state.warp_control(), WarpControl::Shown);

        state.set_warp_hidden(true);
        assert_eq!(
            state.warp_control(),
            WarpControl::Hidden,
            "a hide with nothing connected is the off state"
        );
    }

    /// A row, as the daemon would have sent one — built here rather than shared because what these
    /// tests vary is the `group_id`, which is the whole of the question being asked.
    fn summary(id: ServerId, group: GroupId) -> ServerSummary {
        use std::sync::Arc;
        ServerSummary {
            id,
            group_id: group,
            protocol: neko_domain::ProtocolKind::Wg,
            required_backend: neko_domain::RequiredBackend::SingBox,
            address: Arc::from("198.51.100.9"),
            port: 8443,
            name: Arc::from("a-warp-node"),
            geo_country_code: None,
            geo_city: None,
            test_status: neko_domain::TestStatus::Unknown,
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

    /// Apply `id` as a connection: in `applied.connections`, with its slot `Running` **and** observed
    /// ready, and named by the session's memory so a later group switch cannot unname it.
    ///
    /// Both halves of readiness, because [`UiState::effective_connection`] is what the colour reads
    /// and it demands both — a slot that is applied but not answering is not carrying traffic.
    fn connect(state: &mut UiState, id: ServerId, group: GroupId, primary: bool) {
        state
            .runtime
            .applied
            .connections
            .push(neko_domain::AppliedConnection {
                server_id: id,
                socks_addr: "127.0.0.1:2080".parse().expect("a literal address"),
                primary,
                share_lan: false,
            });
        let slot = if primary {
            RuntimeSlot::Primary
        } else {
            RuntimeSlot::Aux
        };
        if primary {
            state.runtime.applied.slots.primary = RuntimeStatus::Running;
        } else {
            state.runtime.applied.slots.aux = RuntimeStatus::Running;
        }
        state
            .runtime
            .observed
            .slots
            .push(neko_domain::ObservedSlot {
                slot,
                pid: Some(4242),
                ready: true,
            });
        state.remember_endpoint(&summary(id, group));
    }

    /// A connected node of the group lights the control, and one of another group does not.
    ///
    /// The two halves are one test because either alone is satisfiable by accident: a predicate that
    /// answered `true` for every applied connection passes the first line, and one that answered
    /// `false` for all of them passes the second.
    #[test]
    fn only_a_node_of_the_warp_group_lights_the_control() {
        let mut state = with_groups(2, Some(1));
        let warp_group = state.groups[1].id;
        let other_group = state.groups[0].id;

        connect(&mut state, ServerId::new(), other_group, true);
        assert_eq!(
            state.warp_control(),
            WarpControl::Shown,
            "a Primary from another group leaves WARP idle"
        );

        connect(&mut state, ServerId::new(), warp_group, false);
        assert_eq!(
            state.warp_control(),
            WarpControl::Active,
            "one node of the group is enough"
        );
    }

    /// An **AUX** node of the group lights it, which is the chain case: in a chain the AUX channels
    /// are applied connections too, and a WARP node going through a Primary is still a WARP node that
    /// is connected. "Chain or not chain, the colour means the same thing" is the requirement.
    #[test]
    fn an_aux_node_of_the_group_lights_the_control() {
        let mut state = with_groups(2, Some(1));
        let warp_group = state.groups[1].id;
        connect(&mut state, ServerId::new(), warp_group, false);
        assert_eq!(state.warp_control(), WarpControl::Active);
        assert!(
            state.warp_node_connected(),
            "the predicate the button colours on"
        );
    }

    /// A slot that is applied but not observed ready does not light it.
    ///
    /// `applied.connections` alone is intent plus a bind; the observation is what says traffic can
    /// actually flow. Colouring on the first would paint the button purple over a channel the runtime
    /// is still bringing up, which is the claim `ADR-0037` forbids.
    #[test]
    fn a_channel_that_is_not_ready_does_not_light_the_control() {
        let mut state = with_groups(2, Some(1));
        let warp_group = state.groups[1].id;
        connect(&mut state, ServerId::new(), warp_group, true);
        state.runtime.observed.slots.clear();
        assert!(!state.warp_node_connected());
        assert_eq!(state.warp_control(), WarpControl::Shown);
    }

    /// A connected node outranks hiding the group (`ADR-0147`).
    ///
    /// `w` takes the group out of the walk; it disconnects nothing. Muting the control there would
    /// say "WARP is not in use" over a live channel, which is a stronger lie than showing purple for
    /// a group the user has put away — and it is the same ordering the zapret tier uses, where the
    /// traffic fact is the one that wins.
    #[test]
    fn a_connected_node_outranks_hiding_the_group() {
        let mut state = with_groups(2, Some(1));
        let warp_group = state.groups[1].id;
        state.set_warp_hidden(true);
        assert_eq!(state.warp_control(), WarpControl::Hidden);

        connect(&mut state, ServerId::new(), warp_group, true);
        assert_eq!(
            state.warp_control(),
            WarpControl::Active,
            "traffic does not stop being traffic because the group is off screen"
        );
        assert!(
            state.warp_control().is_shown(),
            "and it is never the off state"
        );
    }

    /// Without a labelled group there is nothing to light: the answer to "is one of its nodes
    /// connected" is `false`, not an error and not a purple button over a group that does not exist.
    #[test]
    fn a_catalogue_without_a_warp_group_never_lights_the_control() {
        let mut state = with_groups(2, None);
        let only_group = state.groups[0].id;
        connect(&mut state, ServerId::new(), only_group, true);
        assert!(!state.warp_node_connected());
        assert_eq!(state.warp_control(), WarpControl::Shown);
    }

    /// A node the session cannot name does not light it either.
    ///
    /// The honest direction of failure: [`UiState::server_group`] reads the catalogue and the session's
    /// memory, and a server restored from a snapshot whose group was never opened is in neither until
    /// the runtime resolver's one read. The control then says "not connected", which is what it said
    /// before `ADR-0147` and never a fabricated purple.
    #[test]
    fn a_node_the_session_cannot_name_does_not_light_the_control() {
        let mut state = with_groups(2, Some(1));
        let warp_group = state.groups[1].id;
        let id = ServerId::new();
        state
            .runtime
            .applied
            .connections
            .push(neko_domain::AppliedConnection {
                server_id: id,
                socks_addr: "127.0.0.1:2080".parse().expect("a literal address"),
                primary: true,
                share_lan: false,
            });
        state.runtime.applied.slots.primary = RuntimeStatus::Running;
        state
            .runtime
            .observed
            .slots
            .push(neko_domain::ObservedSlot {
                slot: RuntimeSlot::Primary,
                pid: Some(4242),
                ready: true,
            });
        assert!(
            !state.seen_labels.contains_key(&id),
            "the fixture leaves the server unnamed"
        );
        assert!(!state.warp_node_connected());

        // Once the resolver's read lands, the same state lights it — the memory is what closes the
        // gap, not a second guess about which group an unknown server might belong to.
        state.remember_endpoint(&summary(id, warp_group));
        assert!(state.warp_node_connected());
    }
}

/// The endpoint cache the chain map reads (`UiState::server_endpoint`).
///
/// The report this exists for: a chain whose Primary is a **WARP** node showed `unknown` in the `m`
/// window's chain map while the user was looking at a subscription group. The cause is structural —
/// [`UiCatalog`] holds one group's rows and a WARP node lives in a group of its own (`ADR-0112`) — so
/// the fix is a session memory of what has been seen, filled from every catalogue the TUI installs.
#[cfg(test)]
mod endpoint_cache_tests {
    use super::*;
    use std::sync::Arc;

    fn row(id: ServerId, group: GroupId, address: &str, port: u16) -> ServerSummary {
        ServerSummary {
            id,
            group_id: group,
            protocol: neko_domain::ProtocolKind::Wg,
            required_backend: neko_domain::RequiredBackend::SingBox,
            address: Arc::from(address),
            port,
            name: Arc::from("node"),
            geo_country_code: None,
            geo_city: None,
            test_status: neko_domain::TestStatus::Unknown,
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

    /// A catalogue install is also the live overlay's boundary: switching groups or reloading the
    /// current one must not leave a claim from the previous snapshot, and the snapshot carries the
    /// current sessions (`ADR-0219`).
    #[test]
    fn a_catalog_install_replaces_the_live_overlay() {
        let mut state = test_state();
        let group = GroupId::new();
        let id = ServerId::new();
        let live = ServerLive {
            server_id: id,
            via: "wg:162.159.195.200:5956".into(),
            colo: Some("DME".into()),
        };
        state.install_catalog(
            1,
            vec![row(id, group, "162.159.192.10", 2408)],
            ServerSort::Original,
            None,
            vec![live.clone()],
        );
        assert_eq!(state.live.get(&id), Some(&live));

        state.install_catalog(
            2,
            vec![row(id, group, "162.159.192.10", 2408)],
            ServerSort::Original,
            None,
            Vec::new(),
        );
        assert!(
            state.live.is_empty(),
            "a snapshot without sessions clears the overlay"
        );
    }

    /// A WARP-group Primary stays resolvable after the user goes back to a subscription group. This
    /// is the report, end to end: the row was loaded once, the catalogue moved on, and the map still
    /// needs the address.
    #[test]
    fn an_endpoint_survives_the_group_it_was_loaded_from() {
        let mut state = test_state();
        let warp_group = GroupId::new();
        let warp_node = ServerId::new();
        state.install_catalog(
            1,
            vec![row(warp_node, warp_group, "198.51.100.9", 8443)],
            ServerSort::Original,
            None,
            Vec::new(),
        );
        assert_eq!(
            state.server_endpoint(warp_node),
            Some(("198.51.100.9".to_owned(), 8443))
        );

        // The user switches to a subscription group: the catalogue no longer holds the WARP node...
        let other = ServerId::new();
        state.install_catalog(
            2,
            vec![row(other, GroupId::new(), "203.0.113.5", 443)],
            ServerSort::Original,
            None,
            Vec::new(),
        );
        assert!(state.catalog.row(warp_node).is_none(), "the row is gone");
        // ...and the map still resolves it, which is the whole point.
        assert_eq!(
            state.server_endpoint(warp_node),
            Some(("198.51.100.9".to_owned(), 8443))
        );
    }

    /// A server this session has never loaded is `unknown`, not fabricated. The cache is strictly an
    /// improvement: it can only ever answer more than the catalogue did.
    #[test]
    fn a_server_never_loaded_is_still_unknown() {
        let state = test_state();
        assert_eq!(state.server_endpoint(ServerId::new()), None);
    }

    fn group(id: GroupId, name: &str) -> GroupSummary {
        GroupSummary {
            id,
            name: name.to_owned(),
            kind: neko_domain::GroupKind::Manual,
            revision: 0,
            server_count: 0,
            zapret_strategy_count: 0,
            traffic_up_total: 0,
            traffic_down_total: 0,
            last_update_at_ms: None,
            last_error: None,
            warp_label: false,
            last_test_at_ms: None,
            last_test_kind: None,
            subscription_valid: None,
            last_opened_at_ms: None,
        }
    }

    /// A **restored** plan names servers this session has never opened, and resolving them is what
    /// makes the `m` window legible. This is the maintainer's report: after `f` the window showed
    /// `AUX 127.0.0.1:2081` with nothing after it, and `unknown` in the chain map, on a connection
    /// that was carrying traffic correctly.
    ///
    /// [`UiState::unresolved_runtime_servers`] is the load-bearing half — nothing is read unless it
    /// says so — and it is asserted on **both** sides of the round trip, and for the chain's Primary
    /// and hops as well as for the applied connections. The asymmetry in the report is the reason:
    /// the Primary resolved and the AUX did not, because `traffic_connection` names the Primary and
    /// nothing named the AUX.
    #[test]
    fn a_restored_plan_names_the_servers_it_could_not_before() {
        let mut state = test_state();
        let primary = ServerId::new();
        let aux = ServerId::new();
        state.runtime.applied.connections = vec![
            AppliedConnection {
                server_id: primary,
                socks_addr: "127.0.0.1:2080".parse().expect("a literal address"),
                primary: true,
                share_lan: false,
            },
            AppliedConnection {
                server_id: aux,
                socks_addr: "127.0.0.1:2081".parse().expect("a literal address"),
                primary: false,
                share_lan: false,
            },
        ];
        state.runtime.chain = neko_domain::ChainSnapshot {
            intent: true,
            applied: true,
            primary: Some(primary),
            members: vec![neko_domain::ChainMember {
                server: aux,
                port: 2081,
            }],
            mega: Vec::new(),
        };
        assert_eq!(
            state.unresolved_runtime_servers(),
            vec![primary, aux],
            "nothing on hand can name either server"
        );

        // What `app::resolve_runtime_servers` does with the rows it read back: one call each, and the
        // server is one read rather than two even though it is both a connection and a chain hop.
        state.remember_endpoint(&row(primary, GroupId::new(), "198.51.100.9", 8443));
        state.remember_endpoint(&row(aux, GroupId::new(), "203.0.113.5", 443));

        assert!(
            state.unresolved_runtime_servers().is_empty(),
            "the plan is legible now"
        );
        assert_eq!(
            state.server_endpoint(aux),
            Some(("203.0.113.5".to_owned(), 443)),
            "the chain map's half"
        );
    }

    /// One resolved row fills **both** memories, which is why they are written in one place.
    ///
    /// The chain map asks for `host:port` and the `m` window's slot row asks for a label, so a
    /// resolver that filled one and forgot the other would leave the same server half-named — the
    /// reported defect's exact shape, one section lower down.
    #[test]
    fn one_resolved_row_fills_both_memories() {
        let mut state = test_state();
        let id = GroupId::new();
        let node = ServerId::new();
        state.groups = vec![group(id, "  All Config Premium  ")];
        state.remember_endpoint(&row(node, id, "198.51.100.9", 8443));

        assert_eq!(
            state.server_endpoint(node),
            Some(("198.51.100.9".to_owned(), 8443)),
            "the chain map's half"
        );
        let meta = state
            .seen_labels
            .get(&node)
            .expect("the slot row's half is filled by the same call");
        assert_eq!(meta.endpoint, "198.51.100.9");
        assert_eq!(
            meta.group_label, "All Config Premium",
            "the group is trimmed, as the graph header prints it"
        );
    }

    /// A group this session cannot name falls back to its id — in one place, for every surface.
    ///
    /// The header, the slot rows and the runtime-server memory all spell a group through
    /// [`UiState::group_label`], so the fallback is asserted once rather than three times: a group the
    /// session does not hold, and a group whose name is blank, must both read as something a user can
    /// still match against `groups`.
    #[test]
    fn a_group_that_cannot_be_named_falls_back_to_its_id() {
        let mut state = test_state();
        let absent = GroupId::new();
        assert_eq!(state.group_label(absent), absent.to_string());

        let blank = GroupId::new();
        state.groups = vec![group(blank, "   ")];
        assert_eq!(state.group_label(blank), blank.to_string());

        let named = GroupId::new();
        state.groups.push(group(named, " Named "));
        assert_eq!(state.group_label(named), "Named");
    }

    /// The live catalogue wins over the cache, so an edited address is not shadowed by a stale one.
    #[test]
    fn the_live_catalogue_wins_over_the_cache() {
        let mut state = test_state();
        let id = ServerId::new();
        let group = GroupId::new();
        state.install_catalog(
            1,
            vec![row(id, group, "198.51.100.9", 8443)],
            ServerSort::Original,
            None,
            Vec::new(),
        );
        // The same row comes back with a new address, as an edit would produce.
        state.install_catalog(
            2,
            vec![row(id, group, "203.0.113.77", 443)],
            ServerSort::Original,
            None,
            Vec::new(),
        );
        assert_eq!(
            state.server_endpoint(id),
            Some(("203.0.113.77".to_owned(), 443))
        );
    }
}

/// The Share modal's computed stage and URI (`nekotui-lan-share-implementation-handbook-v1.md` §6.5,
/// `D-06`, `D-09`, `D-22`).
///
/// Every assertion here is about a *computation*, which is the point of `D-06`: the modal stores no
/// stage, so the only way it can be wrong is for these functions to be wrong, and these functions are
/// pure.
#[cfg(test)]
mod share_stage_tests {
    use super::*;

    /// A runtime with one connection, applied and shared or not.
    fn applied_with(id: ServerId, share_lan: bool) -> AppliedRuntime {
        AppliedRuntime {
            generation: 3,
            connections: vec![AppliedConnection {
                server_id: id,
                // The wildcard, because that is what the coordinator binds for a LAN-shared listener:
                // the address half of the URI never comes from here (`D-22`).
                socks_addr: "0.0.0.0:2081".parse().expect("a literal address"),
                primary: true,
                share_lan,
            }],
            ..AppliedRuntime::default()
        }
    }

    /// A selection whose connection is shared in `applied` is Ready.
    #[test]
    fn a_shared_connection_is_ready() {
        let id = ServerId::new();
        let share = ShareState {
            selected: Some(id),
            ..ShareState::default()
        };
        assert_eq!(
            share_stage(&share, &applied_with(id, true), None),
            ShareStage::Ready
        );
    }

    /// A selection whose connection is **not** shared stays on Pick, however recently it was made.
    ///
    /// This is `R-01` as a test: the modal may not report a state the runtime is not in, and after a
    /// refused enable `applied` is exactly what it was before the keypress (`F-3`).
    #[test]
    fn a_selected_but_unshared_connection_is_not_ready() {
        let id = ServerId::new();
        let share = ShareState {
            selected: Some(id),
            ..ShareState::default()
        };
        assert_eq!(
            share_stage(&share, &applied_with(id, false), None),
            ShareStage::Pick
        );
    }

    /// Nothing selected is Pick, and so is a selection the runtime does not hold at all.
    #[test]
    fn nothing_selected_or_a_vanished_connection_is_pick() {
        let id = ServerId::new();
        let other = ServerId::new();
        assert_eq!(
            share_stage(&ShareState::default(), &applied_with(id, true), None),
            ShareStage::Pick
        );
        let stale = ShareState {
            selected: Some(other),
            ..ShareState::default()
        };
        assert_eq!(
            share_stage(&stale, &applied_with(id, true), None),
            ShareStage::Pick,
            "a connection that has gone is not shared, whatever the modal remembers"
        );
    }

    /// A pending Share move is Enabling, and it carries the direction the user asked for.
    ///
    /// The direction is what makes the one screen say "Enabling…" or "Disabling…", and it is read from
    /// the *request*, not from `applied` — while the move is in flight `applied` is still the old
    /// answer, which is exactly why the pending slot is asked first.
    #[test]
    fn a_pending_share_move_is_enabling_and_names_its_direction() {
        let id = ServerId::new();
        let share = ShareState {
            selected: Some(id),
            ..ShareState::default()
        };
        assert_eq!(
            share_stage(
                &share,
                &applied_with(id, false),
                Some(&ConnectOrigin::Share { enabled: true })
            ),
            ShareStage::Enabling { enabled: true }
        );
        assert_eq!(
            share_stage(
                &share,
                &applied_with(id, true),
                Some(&ConnectOrigin::Share { enabled: false })
            ),
            ShareStage::Enabling { enabled: false },
            "a disable is in flight, so the old `applied` does not make it Ready"
        );
    }

    /// A move started by a **key** does not put the Share modal into Enabling.
    ///
    /// The origin exists precisely to tell the two apart (`D-07`): a user who pressed `_` on the main
    /// screen while the modal happened to be open is not waiting on the modal's behalf.
    #[test]
    fn a_key_move_does_not_put_the_modal_into_enabling() {
        let id = ServerId::new();
        let share = ShareState {
            selected: Some(id),
            ..ShareState::default()
        };
        assert_eq!(
            share_stage(&share, &applied_with(id, true), Some(&ConnectOrigin::Key)),
            ShareStage::Ready
        );
    }

    /// The URI is the canonical string, with the port from `applied` and the address from the modal.
    ///
    /// Both halves are asserted at once because that is the whole point of the function: the address
    /// can only come from the sampled interface (never `0.0.0.0`, which is what `applied` holds) and
    /// the port can only come from `applied` (never a hardcoded 2080, which `NEKOTUI_BASE_PORT` can
    /// move — `D-22`).
    #[test]
    fn the_uri_takes_the_address_from_the_sample_and_the_port_from_applied() {
        let id = ServerId::new();
        let mut state = test_state();
        state.runtime.applied = applied_with(id, true);
        let share = ShareState {
            selected: Some(id),
            addresses: vec![neko_platform::net::LanInterface {
                name: "en0".to_owned(),
                address: "192.168.3.2".parse().expect("a literal address"),
                prefix_len: 24,
            }],
            ..ShareState::default()
        };
        assert_eq!(
            state.share_uri_for(&share).as_deref(),
            Some("socks://@192.168.3.2:2081#neko-2-2081"),
            "the wildcard `applied` binds on must never reach the URI"
        );
    }

    /// The name in the URI is generated from the address and the port, never stored (`ADR-0146`).
    ///
    /// Asserted here as well as in `neko-domain` because the two halves of the string come from two
    /// different objects in this crate: a name built from the *wildcard* `applied` binds on, or from
    /// a port that is not the one after the colon, would be a label pointing at another channel.
    #[test]
    fn the_name_in_the_uri_is_the_one_the_address_and_port_produce() {
        let id = ServerId::new();
        let mut state = test_state();
        state.runtime.applied = applied_with(id, true);
        let share = ShareState {
            selected: Some(id),
            addresses: vec![neko_platform::net::LanInterface {
                name: "en0".to_owned(),
                address: "192.168.3.2".parse().expect("a literal address"),
                prefix_len: 24,
            }],
            ..ShareState::default()
        };
        let uri = state.share_uri_for(&share).expect("a URI is built");
        let (head, name) = uri.split_once('#').expect("the URI carries a name");
        assert_eq!(
            name,
            neko_domain::lan::share_name("192.168.3.2".parse().expect("literal"), 2081)
        );
        assert!(head.ends_with(":2081"), "{head} ends with the applied port");
    }

    /// `Tab` walks the sampled list, and a URI with no address or no selection is `None`.
    #[test]
    fn the_uri_is_none_without_an_address_or_a_selection() {
        let id = ServerId::new();
        let mut state = test_state();
        state.runtime.applied = applied_with(id, true);
        let no_address = ShareState {
            selected: Some(id),
            ..ShareState::default()
        };
        assert_eq!(state.share_uri_for(&no_address), None);

        let with_address = ShareState {
            addresses: vec![neko_platform::net::LanInterface {
                name: "en0".to_owned(),
                address: "192.168.3.2".parse().expect("a literal address"),
                prefix_len: 24,
            }],
            ..ShareState::default()
        };
        assert_eq!(state.share_uri_for(&with_address), None, "nothing selected");
        assert_eq!(
            with_address.current_address().map(|i| i.name.as_str()),
            Some("en0")
        );
    }

    /// The Share modal is offered only when the owner announces the capability (`D-17`).
    #[test]
    fn the_share_capability_gates_the_feature() {
        let mut state = test_state();
        assert!(!state.lan_share_capable(), "a daemon of the older build");
        state
            .status
            .info
            .capabilities
            .push(neko_domain::CAP_LAN_SHARE.to_owned());
        assert!(state.lan_share_capable());
    }
}

/// The undesirable-colo policy, and the order it produces (`ADR-0217`).
///
/// Both are read by two surfaces — the acquire panel and the main table — so pinning them here is
/// what keeps "red" and "sorted below" one rule rather than two copies that can disagree.
#[cfg(test)]
mod warp_colo_tests {
    use super::test_state;
    use neko_domain::WarpEndpointSummary;

    fn endpoint(address: &str, colo: Option<&str>, latency: Option<u32>) -> WarpEndpointSummary {
        WarpEndpointSummary {
            address: address.to_owned(),
            port: 2408,
            colo: colo.map(str::to_owned),
            latency_ms: latency,
            measured_at_ms: 0,
        }
    }

    /// Every non-idle state is "in flight", including the one that only waits for a cancel to land:
    /// a second `Esc` must not close the panel while sidecars are still being stopped.
    #[test]
    fn a_cancelling_scan_is_still_in_flight() {
        assert!(!super::WarpBusy::Idle.in_flight());
        assert!(super::WarpBusy::CreatingDevice.in_flight());
        assert!(super::WarpBusy::Accepting.in_flight());
        assert!(
            super::WarpBusy::Scanning {
                scanned: 0,
                budget: 20,
                started: std::time::Instant::now()
            }
            .in_flight()
        );
        assert!(super::WarpBusy::Cancelling.in_flight());
    }

    #[test]
    fn the_list_is_case_insensitive_and_an_empty_code_is_never_unwanted() {
        let mut state = test_state();
        state.status.warp_unwanted_colos = vec!["DME".to_owned(), "waw".to_owned()];
        assert!(state.colo_is_unwanted("dme"));
        assert!(state.colo_is_unwanted("DME"));
        assert!(
            state.colo_is_unwanted(" Waw "),
            "the config is hand-written"
        );
        assert!(!state.colo_is_unwanted("ARN"));
        assert!(!state.colo_is_unwanted(""));
    }

    /// Desirable colos come first **however low** the undesirable ping is, and the order inside each
    /// class is ping then address. A new row is placed by the same comparator, so an appended scan
    /// result lands where it belongs.
    #[test]
    fn undesirable_colos_sort_below_every_desirable_one() {
        let mut state = test_state();
        state.status.warp_unwanted_colos = vec!["DME".to_owned()];
        let rows = vec![
            endpoint("3.3.3.3", Some("DME"), Some(5)),
            endpoint("2.2.2.2", Some("ARN"), Some(90)),
            endpoint("1.1.1.1", None, Some(20)),
            endpoint("4.4.4.4", Some("WAW"), Some(40)),
        ];
        let sorted = state.sorted_warp_endpoints(&rows);
        assert_eq!(
            sorted
                .iter()
                .map(|row| row.address.as_str())
                .collect::<Vec<_>>(),
            ["1.1.1.1", "4.4.4.4", "2.2.2.2", "3.3.3.3"]
        );
    }
}

/// The third-level row's channel port (`ADR-0243`).
///
/// `shift+t` and `shift+o` take a **port** and hand it to the TUN and the system proxy, which do not
/// care which level owns it. The property worth pinning is that a third-level listener is not
/// filtered out of that lookup: excluding it would make the two keys silently do nothing on exactly
/// the row a user just created.
#[cfg(test)]
mod mega_channel_tests {
    use super::*;
    use crate::state::test_state;

    #[test]
    fn a_third_level_row_offers_its_port_to_tun_and_system_proxy() {
        let mut state = test_state();
        let exit = ServerId::new();
        state.runtime.applied.connections = vec![AppliedConnection {
            server_id: exit,
            socks_addr: "127.0.0.1:3081".parse().expect("a loopback address"),
            primary: false,
            share_lan: false,
        }];
        assert_eq!(state.aux_channel_port(exit), Some(3081));
        assert_eq!(state.aux_channel_port(ServerId::new()), None);
    }
}

/// Readiness of a third-level row is its **own** chain, not the aggregate (`ADR-0243`).
///
/// `Slots.mega` answers "are all planned chains up" in one word, and `Degraded` is the truth for a
/// set with one failure. Reading it per row would blank the sibling that did start — the one fact
/// the user needs after a partial failure.
#[cfg(test)]
mod mega_readiness_tests {
    use super::*;
    use crate::state::test_state;

    #[test]
    fn a_healthy_third_level_survives_a_failed_sibling() {
        let mut state = test_state();
        let primary = ServerId::new();
        let aux = ServerId::new();
        let healthy = ServerId::new();
        let failed = ServerId::new();
        let connection =
            |server_id: ServerId, port: u16, parent: Option<u16>| neko_domain::RuntimeConnection {
                group_id: neko_domain::GroupId::new(),
                server_id,
                profile_id: neko_domain::ProfileId::new(),
                socks_port: Some(port),
                primary: false,
                share_lan: false,
                parent_port: parent,
            };
        state.runtime.desired = Some(neko_domain::DesiredRuntime {
            generation: 2,
            profile_id: neko_domain::ProfileId::new(),
            socks_enabled: true,
            tun_enabled: false,
            tun_aux_port: None,
            connections: vec![
                neko_domain::RuntimeConnection {
                    primary: true,
                    parent_port: None,
                    ..connection(primary, 2080, None)
                },
                connection(aux, 2081, None),
                connection(healthy, 3081, Some(2081)),
                connection(failed, 3082, Some(2081)),
            ],
            chain: Some(neko_domain::ChainSession {
                port: 20_417,
                password: neko_domain::SecretString::new("session-secret"),
                generation: 2,
            }),
        });
        let applied = |server_id: ServerId, port: u16| AppliedConnection {
            server_id,
            socks_addr: format!("127.0.0.1:{port}")
                .parse()
                .expect("a loopback address"),
            primary: false,
            share_lan: false,
        };
        state.runtime.applied.connections = vec![
            AppliedConnection {
                primary: true,
                ..applied(primary, 2080)
            },
            applied(aux, 2081),
            applied(healthy, 3081),
            applied(failed, 3082),
        ];
        // One chain started, one did not: the aggregate is `Degraded`.
        state.runtime.applied.slots.mega = neko_domain::RuntimeStatus::Degraded;
        state.runtime.chain = neko_domain::ChainSnapshot {
            intent: true,
            applied: true,
            primary: Some(primary),
            members: vec![neko_domain::ChainMember {
                server: aux,
                port: 2081,
            }],
            mega: vec![neko_domain::ChainMegaMember {
                parent: aux,
                parent_port: 2081,
                server: healthy,
                port: 3081,
            }],
        };

        assert!(
            state.effective_connection(healthy).is_some(),
            "the chain that started is connected"
        );
        assert!(
            state.effective_connection(failed).is_none(),
            "the chain that did not start is not"
        );
        assert_eq!(state.mega_connection_count(), 1);
    }
}

/// The mode follows its **channel**, not its node — and leaves when the channel does (`ADR-0243`).
#[cfg(test)]
mod mega_reconcile_tests {
    use super::*;
    use crate::state::test_state;

    fn connection(
        server_id: ServerId,
        port: u16,
        parent: Option<u16>,
    ) -> neko_domain::RuntimeConnection {
        neko_domain::RuntimeConnection {
            group_id: neko_domain::GroupId::new(),
            server_id,
            profile_id: neko_domain::ProfileId::new(),
            socks_port: Some(port),
            primary: false,
            share_lan: false,
            parent_port: parent,
        }
    }

    /// A state with an applied chain, `aux` on `2082`, and the mode armed on that port.
    fn armed(aux: ServerId) -> UiState {
        let mut state = test_state();
        state.base_port = 2080;
        state.runtime.chain = neko_domain::ChainSnapshot {
            intent: true,
            applied: true,
            primary: Some(ServerId::new()),
            members: vec![neko_domain::ChainMember {
                server: aux,
                port: 2082,
            }],
            mega: Vec::new(),
        };
        state.runtime.desired = Some(neko_domain::DesiredRuntime {
            generation: 2,
            profile_id: neko_domain::ProfileId::new(),
            socks_enabled: true,
            tun_enabled: false,
            tun_aux_port: None,
            connections: vec![connection(aux, 2082, None)],
            chain: Some(neko_domain::ChainSession {
                port: 20_417,
                password: neko_domain::SecretString::new("session-secret"),
                generation: 2,
            }),
        });
        state.mega_control = Some(MegaControl { parent_port: 2082 });
        state
    }

    /// The gesture the mode exists to survive: another node takes the channel, the port stays, and
    /// the mode stays armed on it.
    #[test]
    fn replacing_the_node_keeps_the_mode_on_the_same_channel() {
        let aux = ServerId::new();
        let mut state = armed(aux);
        let plan = state.runtime.desired.as_mut().expect("a plan");
        plan.connections[0].server_id = ServerId::new();
        assert!(!state.reconcile_mega_control());
        assert_eq!(state.mega_control, Some(MegaControl { parent_port: 2082 }));
    }

    /// The channel leaving the plan — chain off, the AUX disconnected, a restore that dropped it —
    /// ends the mode with a footer flash that says the arming is off **and** why (`ADR-0246`).
    #[test]
    fn a_channel_leaving_the_plan_ends_the_mode_and_says_why() {
        let aux = ServerId::new();
        let mut state = armed(aux);
        state
            .runtime
            .desired
            .as_mut()
            .expect("a plan")
            .connections
            .clear();
        assert!(state.reconcile_mega_control());
        assert_eq!(state.mega_control, None);
        let notice = state.flash.clone().expect("a notice");
        assert!(notice.contains("third-level chain arming off"), "{notice}");
        assert!(notice.contains("no longer connected"), "{notice}");
        assert!(notice.contains("shift+m"), "{notice}");
    }

    /// A window raised off the local path — the `m` window, the help screen, a manager — does **not**
    /// end the mode (`ADR-0246`). Arming once survives the windows a session opens and closes.
    #[test]
    fn a_window_opened_from_the_backend_path_keeps_the_mode_armed() {
        let aux = ServerId::new();
        let mut state = armed(aux);
        state.modal = Some(ModalState::Help { scroll: 0 });
        assert!(!state.reconcile_mega_control());
        assert_eq!(state.mega_control, Some(MegaControl { parent_port: 2082 }));
    }

    /// The `Zapret` view maps the numbers to strategies, so the mode cannot mean anything there. It
    /// ends, and the flash names both the fact and the way back (`ADR-0246`).
    #[test]
    fn the_zapret_view_ends_the_mode_and_says_why() {
        let aux = ServerId::new();
        let mut state = armed(aux);
        state.zapret_view = true;
        assert!(state.reconcile_mega_control());
        assert_eq!(state.mega_control, None);
        let notice = state.flash.clone().expect("a notice");
        assert!(notice.contains("third-level chain arming off"), "{notice}");
        assert!(notice.contains("zapret view"), "{notice}");
        assert!(notice.contains("shift+m"), "{notice}");
    }
}

/// The router's port list and the red-name check (`ADR-0247`).
#[cfg(test)]
mod router_port_tests {
    use super::*;
    use std::net::SocketAddr;

    fn applied(port: u16, primary: bool) -> neko_domain::AppliedConnection {
        neko_domain::AppliedConnection {
            server_id: ServerId::new(),
            socks_addr: SocketAddr::from(([127, 0, 0, 1], port)),
            primary,
            share_lan: false,
        }
    }

    fn desired(port: u16) -> neko_domain::RuntimeConnection {
        neko_domain::RuntimeConnection {
            group_id: GroupId::new(),
            server_id: ServerId::new(),
            profile_id: ProfileId::new(),
            socks_port: Some(port),
            primary: false,
            share_lan: false,
            parent_port: None,
        }
    }

    fn router(ports: Vec<u16>) -> Profile {
        Profile {
            id: ProfileId::new(),
            name: "router".into(),
            selected_group_id: None,
            selected_server_id: None,
            ports,
            active: true,
        }
    }

    /// The candidates are the base plus every planned and applied channel, sorted and unique.
    #[test]
    fn the_candidates_are_the_plan_and_the_base() {
        let mut state = test_state();
        state.base_port = 2080;
        state.runtime.desired = Some(neko_domain::DesiredRuntime {
            generation: 1,
            profile_id: ProfileId::new(),
            socks_enabled: true,
            tun_enabled: false,
            tun_aux_port: None,
            connections: vec![desired(2081)],
            chain: None,
        });
        state.runtime.applied.status = RuntimeStatus::Running;
        state.runtime.applied.connections = vec![applied(2080, true), applied(2081, false)];
        assert_eq!(state.router_candidate_ports(), vec![2080, 2081]);
    }

    /// A shuffle target that nothing is listening on is named; a stopped runtime judges nothing.
    #[test]
    fn a_missing_target_is_named_only_while_the_runtime_is_up() {
        let mut state = test_state();
        let profile = router(vec![2080]);
        state.runtime.applied.status = RuntimeStatus::Running;
        state.runtime.applied.connections = vec![applied(2080, true), applied(2081, false)];
        state.profile_rules.insert(
            profile.id,
            vec![
                neko_domain::SplitRule {
                    id: RuleId::new(),
                    profile_id: profile.id,
                    value: "yandex.ru".into(),
                    negate: false,
                    enabled: true,
                    sort_order: 0,
                    target_port: 2082,
                },
                neko_domain::SplitRule {
                    id: RuleId::new(),
                    profile_id: profile.id,
                    value: "self.ru".into(),
                    negate: false,
                    enabled: true,
                    sort_order: 1,
                    target_port: 2080,
                },
            ],
        );
        assert_eq!(
            state.router_missing_ports(&profile),
            vec![2082],
            "a self-target is inert, not missing"
        );

        state.runtime.applied.status = RuntimeStatus::Stopped;
        assert!(
            state.router_missing_ports(&profile).is_empty(),
            "a stopped runtime has no missing target: it has no runtime"
        );
    }
}
