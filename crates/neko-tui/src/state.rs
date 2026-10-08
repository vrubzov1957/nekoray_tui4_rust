use neko_domain::{
    AppliedConnection, BackendMode, GroupId, GroupSummary, Profile, ProfileId, ProfileMode,
    PublicLogEntry, RuleAction, RuleId, RuleKind, RuntimeFlowSummary, RuntimeSlot, RuntimeSnapshot,
    RuntimeStatus, ServerId, ServerSummary, ServiceSnapshot, SourceKind, SplitRule, StatusSnapshot,
    Subscription, SystemProxyStatus, TestOutcome, TrafficPoint, ZapretEngineSnapshot,
    ZapretEngineStatus, ZapretStrategySummary, ZapretTestDegree,
};
use std::{
    cmp::Ordering,
    collections::{HashMap, VecDeque},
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
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GroupRef {
    /// The virtual `Zapret` group: strategies, not servers.
    Zapret,
    /// The virtual `WARP` group: Cloudflare profiles, not servers (`ADR-0100`, `ADR-0104`).
    ///
    /// A second virtual entry rather than a real group for the same reason `Zapret` is one: the
    /// catalogue is a table of its own (`warp_profiles`), a profile is not a `servers` row, and the
    /// view has to be able to show rows no `GroupSummary` backs. The order is
    /// `[Zapret?, Warp?] + groups`, derived from the two presence predicates and never stored.
    Warp,
    /// A real group, by index into [`UiState::groups`].
    Real(usize),
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GraphMode {
    Off,
    Primary,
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

/// What the header's `Warp` control says, which decides its colour (`ADR-0104`).
///
/// Three states, and the first is the one that makes this control different from `Zapret`'s: a WARP
/// catalogue is a table that always exists, so "is the group shown" is not a fact about a process —
/// it is the user's own answer, given with `w`. `Shown` and `Up` then separate the group being
/// visible from the emergency channel actually carrying traffic, which is the same distinction
/// [`ZapretControl::Armed`] and [`ZapretControl::Active`] draw one subsystem over: a lit control must
/// not claim the tunnel is up when the last probe did not say `on|plus`.
///
/// Gated with the subsystem (`ADR-0084`): the enum is only ever constructed by
/// [`UiState::warp_control`], which reads the `warp` snapshot, so an ungated `Warp` variant would be
/// a control the default build could not produce.
#[cfg(feature = "warp")]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WarpControl {
    /// The group is not part of the navigation order. The control keeps its inactive colour.
    Hidden,
    /// The group is shown and no tunnel is up. Blue, like an armed tier: usable and waiting.
    Shown,
    /// The group is shown and the phase is `Up` — process alive **and** the last probe answered
    /// `on|plus`. Purple, the "lit" colour.
    Up,
}

#[cfg(feature = "warp")]
impl WarpControl {
    /// Whether the group is part of the navigation order — what the header's `active` flag means.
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
    pub all: VecDeque<TrafficPoint>,
}
impl TrafficHistory {
    #[must_use]
    pub fn new() -> Self {
        Self {
            primary: VecDeque::with_capacity(TRAFFIC_HISTORY_LIMIT),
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
    pub fn row_mut(&mut self, id: ServerId) -> Option<&mut ServerSummary> {
        let idx = *self.by_id.get(&id)?;
        self.summaries.get_mut(idx)
    }
}

#[derive(Debug, Clone)]
pub enum ModalState {
    Help,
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
    GroupManager {
        index: usize,
        error: Option<String>,
    },
    ProfileManager {
        index: usize,
    },
    ProfileEdit {
        profile_id: Option<ProfileId>,
        name: String,
        mode: ProfileMode,
        final_outbound: RuleAction,
        field: u8,
    },
    SplitRules {
        profile_id: ProfileId,
        profile_name: String,
        rules: Vec<SplitRule>,
        index: usize,
    },
    SplitRuleEdit {
        profile_id: ProfileId,
        rule_id: Option<RuleId>,
        action: RuleAction,
        kind: RuleKind,
        value: String,
        enabled: bool,
        field: u8,
    },
    Connections {
        flows: Vec<RuntimeFlowSummary>,
        error: Option<String>,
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
    },
    /// The `W` window (handbook §14.4).
    ///
    /// A read-only report in this iteration: the phase, the account, the transport table and the
    /// first reason the channel is unavailable. The `s`/`t`/`u`/`d`/`x` actions inside it are the
    /// next slice; the window exists now so the `w` key has a place to explain itself when it
    /// refuses, which is the moment a user needs it most.
    ///
    /// Gated with the subsystem (`ADR-0084`): a modal variant no key can open and no arm can render
    /// is dead state, and `ModalState` is matched exhaustively in `modal/mod.rs`.
    #[cfg(feature = "warp")]
    Warp {
        body: String,
    },
    /// The `a` modal inside the `WARP` group (`ADR-0104`): where a profile is generated or imported.
    ///
    /// One modal rather than two, because the first question a user has is *where the profile comes
    /// from*, and the two answers share everything after it. The `source` and `field` are small
    /// `u8`s rather than enums for the reason the group modal counts positions: they are a selected
    /// row and a tab index, the keys move them, and an enum would only add a second name for a number.
    ///
    /// Gated with the subsystem (`ADR-0084`): the two arms name [`WarpTunnelKind`], which does not
    /// exist without the feature.
    #[cfg(feature = "warp")]
    WarpAdd {
        /// Which arm is selected: 0 generates a profile here, 1 imports a file.
        source: u8,
        /// The transport a **generated** profile registers as. The import arm reads the transport from
        /// the file, so this is ignored there — kept rather than reset so switching arms and back does
        /// not lose the choice.
        transport: neko_domain::warp::WarpTunnelKind,
        /// The path the import arm reads. A path on the **service's** host: the daemon reads the file,
        /// not the client.
        path: String,
        /// The **row the cursor is on**: 0 = source, 1 = transport, 2 = path, 3 = create.
        ///
        /// It used to mean "the field the keys act on" and it now means "the row the cursor is on",
        /// because those stopped being the same question: `Up`/`Down` move the cursor and
        /// `Left`/`Right` change the value **on the row it is on**, so the two are separate axes. The
        /// last row is an *action* rather than a value, which is why it is named here and not a fourth
        /// setting — a cursor list whose bottom row is what the user came to do is what makes `Enter`
        /// mean "do it" without a modifier.
        field: u8,
        /// The last refusal, shown **inside** the modal rather than as a notice: the modal stays open
        /// so the user can correct the thing that was refused, and a notice would have dismissed it.
        ///
        /// A refusal from a *deferred* create reopens the modal with this filled in — the render
        /// thread owns the state and the task that failed must not write it (see `PendingWarp`).
        error: Option<String>,
    },
    /// `d` inside the `WARP` group (`ADR-0104`): remove the profile under the cursor.
    ///
    /// A confirmation rather than an immediate removal, because the row is a **secrets file** and the
    /// removal is not recoverable by re-adding — a new profile registers a new key. The backend
    /// refuses two of these by itself (the legacy `account.json` profile, and the active one), and
    /// those refusals arrive as a notice after the fact; the modal exists for the third case, which
    /// nothing else would catch.
    ///
    /// Gated with the subsystem (`ADR-0084`).
    #[cfg(feature = "warp")]
    WarpRemoveConfirm {
        id: String,
        name: String,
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
    QuitRuntime,
    Error {
        message: String,
    },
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
    pub subscriptions: Vec<Subscription>,
    pub catalog: UiCatalog,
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
    /// Whether the virtual `WARP` group is part of the navigation order (`ADR-0104`).
    ///
    /// **Derived, not stored** (`ADR-0106`): it is the answer to "is there a group here", which the
    /// catalogue and the session's own hide settle between them — see [`Self::warp_presence`]. The
    /// only reason it is a field rather than a computed call is that four `cfg`-free order functions
    /// read it ([`Self::group_count`], [`Self::group_ref_at`], [`Self::group_ref_position`] and
    /// [`Self::current_group_ref`]) and a computed predicate would have forced a `cfg` on every one of
    /// them. `reconcile_warp_presence` is what keeps the field equal to the derivation, and it runs
    /// every tick.
    ///
    /// Deliberately **not** gated with the subsystem, for the reason above: a build without the feature
    /// simply never sets it, and `GroupRef::Warp` is unreachable there rather than absent.
    pub warp_group_shown: bool,
    /// Whether the user put the group away **in this session** (`ADR-0106`).
    ///
    /// The other half of the derivation, and the half that has to be remembered rather than computed:
    /// "there is a catalogue" is a fact about the machine, but "I do not want to see it right now" is
    /// a fact about this session and nothing else can answer it. It starts `false`, so a restart shows
    /// the group again — which is the fix for the reported "it was on, we restarted, it was off": the
    /// group is there after a restart because it **has profiles**, not because a bit was saved.
    ///
    /// Gated with the subsystem (`ADR-0084`) and unlike [`Self::warp_group_shown`], because nothing
    /// `cfg`-free reads it: the derivation is the only reader and it is gated itself.
    #[cfg(feature = "warp")]
    pub warp_group_hidden: bool,
    /// Whether the main table is showing the **virtual** `WARP` group instead of a real group.
    ///
    /// TUI-local for the same reason [`Self::zapret_view`] is: the group is a view over the catalogue
    /// in [`Self::warp`], not a row in `groups`, so `status.current_group_id` is left exactly as it
    /// was and leaving the view restores the server catalog with no API call.
    pub warp_view: bool,
    /// The cursor inside the `WARP` view, as the profile it is on.
    ///
    /// The profile's **id** rather than a position, unlike the zapret cursor: the catalogue is
    /// re-read after every mutation, so a position would silently point at a different profile the
    /// moment one was added or removed. A separate field from [`Self::cursor_id`] for the reason
    /// [`Self::zapret_cursor`] is separate — the two describe different tables.
    pub warp_cursor: Option<String>,
    /// The window into the `WARP` view's rows — [`Self::viewport_start`]'s counterpart.
    pub warp_viewport_start: usize,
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
    /// subsystem whose *observable* state is what the `DoT/DoH` button may paint (ADR-0037/0052). It is a
    /// separate field from `status.system_proxy` for the same reason the two are separate snapshots in
    /// the backend — a resolver and a proxy are orthogonal, and one must never be read as evidence
    /// about the other.
    ///
    /// Never written by the TUI itself: every value here arrives in an
    /// [`neko_domain::Event::DnsStateChanged`], so the button cannot claim a state this process only
    /// *asked* for.
    pub dns: neko_domain::DnsSnapshot,
    /// The WARP emergency channel's snapshot (handbook §14.2, §6.2).
    ///
    /// Like `dns`, every value here arrives in an event or a deliberate read, never from a press: a
    /// `w` that only *asked* for a tunnel must not paint `Up`. The snapshot cannot hold a secret
    /// (rule §22.11), so it is safe to keep in the interface state.
    ///
    /// Gated with the subsystem (`ADR-0084`), field and default together: with the feature off there
    /// is no `Event::WarpStateChanged` to fill it and no header indicator to read it.
    #[cfg(feature = "warp")]
    pub warp: neko_domain::warp::WarpSnapshot,
    /// The zapret catalog, loaded lazily. Needed to pick a strategy for the `z` toggle, because that
    /// button has no selection of its own until the virtual group exists (§4.2).
    pub zapret_catalog: neko_control::ZapretCatalog,
    /// The container exits, or `None` before anything has asked for them.
    ///
    /// `Option` rather than an empty list, because "we have not looked" and "there are none" are
    /// different claims and the `m` window must not make the second one out of the first: a machine
    /// with a stopped container daemon would otherwise show "no exits" as though it had checked.
    /// Fetched when the `m` window opens and on `r` rather than on its one-second tick, because
    /// listing containers spawns the runtime's CLI and the list changes only when the user acts.
    pub zapret_exits: Option<neko_control::ZapretExitStatus>,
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
    #[must_use]
    pub fn from_bootstrap(b: neko_domain::BootstrapSnapshot) -> Self {
        let mut catalog = UiCatalog::empty();
        let mut cursor = None;
        if let Some(c) = b.catalog {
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
            subscriptions: b.subscriptions,
            catalog,
            focus: FocusPanel::Servers,
            cursor_id: cursor,
            viewport_start: 0,
            zapret_view: false,
            zapret_cursor: None,
            zapret_viewport_start: 0,
            // The group's presence is **derived** from the catalogue (`ADR-0106`), so it starts absent
            // and the first `reconcile_warp_presence` — which runs before the first frame — puts it
            // back the moment the catalogue arrives. A machine that has profiles therefore sees the
            // group again after a restart, which is the reported defect; a machine that has none sees
            // nothing, which is right.
            warp_group_shown: false,
            #[cfg(feature = "warp")]
            warp_group_hidden: false,
            warp_view: false,
            warp_cursor: None,
            warp_viewport_start: 0,
            sort: ServerSort::Original,
            group_sort: GroupSort::Original,
            selected_id: b.status.selected_primary_server_id,
            runtime: b.status.runtime,
            zapret: ZapretEngineSnapshot::default(),
            dns: neko_domain::DnsSnapshot::default(),
            #[cfg(feature = "warp")]
            warp: neko_domain::warp::WarpSnapshot::default(),
            zapret_catalog: neko_control::ZapretCatalog::default(),
            zapret_exits: None,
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
        if state.effective_connection_count() > 0 {
            state.graph = GraphMode::Primary;
        }
        state.set_groups(b.groups);
        state.sync_traffic_connection_from_catalog();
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
    /// [`Self::group_sort`].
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
    /// # Stability is load-bearing
    ///
    /// `sort_by` is stable, so rows that compare equal keep the database's order. Without that, two
    /// groups with the same server count would shuffle on every keystroke — and `Original` returns
    /// the identity permutation untouched, which is what makes clearing the sort restore the order
    /// the user arranged by hand.
    #[must_use]
    pub fn group_order(&self) -> Vec<usize> {
        let mut order: Vec<usize> = (0..self.groups.len()).collect();
        if !self.group_sort.is_sorted() {
            return order;
        }
        // Partition first, then sort only the tail: `Default` is pinned, and pinning it by sorting it
        // into place would need a key no other row can have.
        let (mut pinned, mut rest): (Vec<usize>, Vec<usize>) =
            order.drain(..).partition(|&index| {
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
        pinned.extend(rest);
        pinned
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

    /// The 1-based position of the current **stored** group in the walk order, or `None` when the
    /// virtual entry is current or nothing is selected.
    ///
    /// The group bar's `i/n` reads this rather than [`Self::current_group_index`], and it has to:
    /// `]` steps through the sorted order, so a bar numbering the database's order would count
    /// `3/40` and then `37/40` on the next press. The two numbers must come from the same walk.
    ///
    /// It is counted over the *stored* groups only, which is what keeps the denominator honest: the
    /// virtual entry is named `Z` in the bar rather than numbered, so numbering a real group with the
    /// offset folded in would print `2/1` on a machine with one group and the tier armed.
    #[must_use]
    pub fn current_stored_group_position(&self) -> Option<usize> {
        let index = self.current_group_index()?;
        let position = self.group_order().iter().position(|&row| row == index)?;
        Some(position.saturating_add(1))
    }

    /// Whether the virtual `Zapret` entry is part of the navigation order.
    ///
    /// The entry is present exactly while the raw tier is **on**, which is §4's own rule ("`z`
    /// enables … a virtual group appear", "`z` again … the virtual group disappears") and the one
    /// the user asked for. ADR-0036 made it unconditional to keep `i/n` from moving under the
    /// reader; ADR-0037 reverses that, and the movement is bounded by the fact that the only thing
    /// which changes this flag is an explicit plane transition.
    ///
    /// It reads [`Self::zapret_enabled`] rather than [`Self::zapret_active`] because "on" now includes
    /// an armed-but-idle tier, and the group is the only route to the strategies: deciding this on
    /// "steering" would hide the group the instant the user armed it.
    #[must_use]
    pub fn zapret_entry_present(&self) -> bool {
        self.zapret_enabled()
    }

    /// Whether the virtual `WARP` entry is part of the navigation order (`ADR-0104`).
    ///
    /// Ungated, unlike everything else in the subsystem, and that is what keeps the three order
    /// functions below free of `cfg`: the flag is a `bool` this module owns, a build without the
    /// feature can never set it, and `GroupRef::Warp` is therefore unreachable there rather than
    /// absent. The alternative — a `cfg`-gated predicate — would have forced a `cfg` on
    /// [`Self::group_count`], [`Self::group_ref_at`] and [`Self::group_ref_position`], and those are
    /// the functions every navigation path goes through.
    #[must_use]
    pub fn warp_entry_present(&self) -> bool {
        self.warp_group_shown
    }

    /// One entry of the main table's navigation order — the virtual groups first, then every real
    /// group.
    ///
    /// The order is *derived* rather than stored, so a virtual member cannot drift out of sync with
    /// `groups`, and each is a `GroupRef` rather than a `GroupSummary` because a fabricated summary
    /// would claim a `GroupId` that no `groups` row backs — exactly the collision §4.2 exists to
    /// prevent.
    ///
    /// `Zapret` is first and `WARP` second when both are present, which is the order `ADR-0100`
    /// fixed: the raw tier is the older subsystem and the one that sits closest to the traffic.
    #[must_use]
    pub fn group_count(&self) -> usize {
        self.groups
            .len()
            .saturating_add(usize::from(self.zapret_entry_present()))
            .saturating_add(usize::from(self.warp_entry_present()))
    }

    /// Which entry the group bar is on, if any.
    ///
    /// `None` only when no real group is selected *and* neither virtual view is current — the state
    /// a fresh install is in, where the bar says "no groups".
    ///
    /// The virtual halves are checked in walk order and each is checked **against its own presence
    /// predicate**, so a view left set by a group that has since left the order cannot report itself
    /// as current: `reconcile_*_view` clears it, and this guard means the bar is right even in the
    /// frame before that runs.
    #[must_use]
    pub fn current_group_ref(&self) -> Option<GroupRef> {
        if self.zapret_view && self.zapret_entry_present() {
            return Some(GroupRef::Zapret);
        }
        if self.warp_view && self.warp_entry_present() {
            return Some(GroupRef::Warp);
        }
        self.current_group_index().map(GroupRef::Real)
    }

    /// The entry at a position in that order, the virtual ones first when they are present.
    ///
    /// The stored half goes through [`Self::group_order`], so a position means the row the user is
    /// looking at rather than the row the database happens to hold there: `[`/`]`, the `G` modal's
    /// cursor and the group bar all walk this one function, which is what keeps a sorted view from
    /// being a view the navigation disagrees with.
    ///
    /// The two virtual slots are **consecutive and conditional**, so the offset applied to the stored
    /// half is their sum rather than either one: with both shown, position 0 is `Zapret`, position 1
    /// is `WARP` and position 2 is the first real group, and the same code has to answer correctly
    /// when only one, or neither, is present.
    #[must_use]
    pub fn group_ref_at(&self, position: usize) -> Option<GroupRef> {
        let zapret = usize::from(self.zapret_entry_present());
        let warp = usize::from(self.warp_entry_present());
        if zapret == 1 && position == 0 {
            return Some(GroupRef::Zapret);
        }
        if warp == 1 && position == zapret {
            return Some(GroupRef::Warp);
        }
        let index = self
            .group_order()
            .get(position.saturating_sub(zapret.saturating_add(warp)))
            .copied()?;
        Some(GroupRef::Real(index))
    }

    /// The position of an entry in that order — the inverse of [`Self::group_ref_at`].
    ///
    /// `None` for an entry that is not in the order, which is why the two virtual arms test their own
    /// presence rather than returning a constant: with `WARP` shown and `Zapret` not, a `Zapret` that
    /// answered `Some(0)` would claim the slot `WARP` occupies, and the inverse property the
    /// navigation depends on would be false in exactly the configuration this iteration added.
    ///
    /// It is also `None` for a stored group the order does not hold, which cannot happen while
    /// `group_order` is a permutation of `groups` — but the callers would rather skip a step than move
    /// the cursor to row 0 on a group they cannot find.
    #[must_use]
    pub fn group_ref_position(&self, reference: GroupRef) -> Option<usize> {
        let zapret = usize::from(self.zapret_entry_present());
        let warp = usize::from(self.warp_entry_present());
        match reference {
            GroupRef::Zapret => self.zapret_entry_present().then_some(0),
            GroupRef::Warp => self.warp_entry_present().then_some(zapret),
            GroupRef::Real(index) => self
                .group_order()
                .iter()
                .position(|&row| row == index)
                .map(|position| position.saturating_add(zapret.saturating_add(warp))),
        }
    }

    /// Leave the virtual `Zapret` view when the entry has left the order.
    ///
    /// Called after anything that can change the plane's liveness. Leaving the view is all that is
    /// needed to hand focus to its neighbour: the view never touched `status.current_group_id`, so
    /// the bar and the table return to the real group that was already selected. Returns whether
    /// anything changed, so the caller can repaint only when it did.
    pub fn reconcile_zapret_view(&mut self) -> bool {
        if self.zapret_view && !self.zapret_entry_present() {
            self.zapret_view = false;
            return true;
        }
        false
    }

    /// Leave the virtual `WARP` view when the group has been hidden (`ADR-0104`).
    ///
    /// The same shape as [`Self::reconcile_zapret_view`], and the same reason: `w` is what hides the
    /// group, and the view must not survive it. Leaving is all that is needed — the view never
    /// touched `status.current_group_id`, so the table returns to whatever real group was selected.
    pub fn reconcile_warp_view(&mut self) -> bool {
        if self.warp_view && !self.warp_entry_present() {
            self.warp_view = false;
            return true;
        }
        false
    }

    /// Whether the catalogue and the session's own hide agree that the group is present (`ADR-0106`).
    ///
    /// Two facts, and both are needed: the group is a view **over a catalogue**, so an empty catalogue
    /// has nothing to draw and a group row leading to an empty table would be a promise the interface
    /// cannot keep; and it is a *hideable* group, so a user who put it away must not have it come back
    /// the next time the catalogue is re-read.
    ///
    /// This is the rule that replaced "the group starts hidden and `w` is the only writer". That rule
    /// made the group's presence a session fact with no relation to its content, which is why it was
    /// lost on restart; deriving it makes the presence follow the content, and the content survives
    /// because it is in the database. Nothing is persisted for this — the *reason* it comes back is
    /// that there are profiles to show.
    #[cfg(feature = "warp")]
    #[must_use]
    pub fn warp_presence(&self) -> bool {
        !self.warp_group_hidden && !self.warp.profiles.is_empty()
    }

    /// Re-derive the group's presence, returning whether it changed.
    ///
    /// Called every tick beside [`Self::reconcile_warp_view`], which is the point: the catalogue
    /// arrives from three directions (the startup read, the backend's own events, and the keypress
    /// reads) and one convergence point is what keeps the field equal to the derivation no matter
    /// which of them moved.
    #[cfg(feature = "warp")]
    pub fn reconcile_warp_presence(&mut self) -> bool {
        let wanted = self.warp_presence();
        if self.warp_group_shown == wanted {
            return false;
        }
        self.warp_group_shown = wanted;
        true
    }

    /// Record the session's own hide, and re-derive the presence from it (`ADR-0106`).
    ///
    /// One setter for the one field `w` owns, so the field cannot be written without the derivation
    /// following it — which is what `set_warp_view` needs: the frame after the keypress has to show
    /// the group, not the frame after the next reconcile.
    #[cfg(feature = "warp")]
    pub fn set_warp_group_hidden(&mut self, hidden: bool) {
        self.warp_group_hidden = hidden;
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
        true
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
            connection.server_id == server_id
                && runtime_slot_ready(
                    &self.runtime,
                    if connection.primary {
                        RuntimeSlot::Primary
                    } else {
                        RuntimeSlot::Aux
                    },
                )
        })
    }

    #[must_use]
    pub fn effective_connection_count(&self) -> usize {
        self.runtime
            .applied
            .connections
            .iter()
            .filter(|connection| {
                runtime_slot_ready(
                    &self.runtime,
                    if connection.primary {
                        RuntimeSlot::Primary
                    } else {
                        RuntimeSlot::Aux
                    },
                )
            })
            .count()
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

    #[must_use]
    pub fn tun_active(&self) -> bool {
        self.primary_active() && runtime_slot_ready(&self.runtime, RuntimeSlot::Tun)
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
        self.zapret_active() || self.zapret.status == ZapretEngineStatus::Armed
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
    #[must_use]
    pub fn zapret_exit_marker(
        &self,
        strategy: &str,
        engine: neko_control::EngineFamily,
    ) -> &'static str {
        match self.zapret_exit_row(strategy, engine) {
            Some(row) if row.is_connected_channel() && row.share_lan => "=",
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
    /// The predicate the `DoT/DoH` button paints lilac on, and deliberately stricter than
    /// [`neko_domain::DnsState::is_engaged`]: the button claims what the *machine* is doing, so a
    /// `Degraded` snapshot — applied, but the canary no longer passing — must not light it the way a
    /// healthy `On` does.
    #[must_use]
    pub fn dns_on(&self) -> bool {
        self.dns.state == neko_domain::DnsState::On
    }

    /// Record the WARP subsystem's observed state.
    ///
    /// The one way `warp` changes, and it takes the backend's snapshot verbatim for the same reason
    /// [`Self::set_dns`] does: a TUI that adjusted it would be inventing the state it paints.
    ///
    /// Gated with the field it writes, and the three methods below with it (`ADR-0084`). They are one
    /// unit: a setter with nothing to set, or a marker with no field to read, would be the three
    /// compile errors the `cfg` prevents.
    #[cfg(feature = "warp")]
    pub fn set_warp(&mut self, snapshot: neko_domain::warp::WarpSnapshot) {
        self.warp = snapshot;
    }

    /// Whether the emergency channel is carrying traffic.
    ///
    /// `Up` — not "a sidecar process exists". Rule §22.18 makes `Up` mean the process is alive **and**
    /// the last probe was `On|Plus`, so this predicate cannot report a tunnel that carries nothing.
    #[cfg(feature = "warp")]
    #[must_use]
    pub fn warp_on(&self) -> bool {
        self.warp.phase == neko_domain::warp::WarpPhase::Up
    }

    /// The header marker for the WARP indicator (handbook §14.2).
    ///
    /// The shape of the fact, not a colour: the marker is what tells a reader at a glance whether the
    /// channel is absent, idle, coming up, up, or down, and the render decides the colour.
    #[cfg(feature = "warp")]
    #[must_use]
    pub fn warp_marker(&self) -> char {
        match self.warp.phase {
            neko_domain::warp::WarpPhase::Absent => '·',
            neko_domain::warp::WarpPhase::Idle => '○',
            neko_domain::warp::WarpPhase::Starting => '…',
            neko_domain::warp::WarpPhase::Up => '●',
            neko_domain::warp::WarpPhase::Failed => '✗',
        }
    }

    /// The profile catalogue as the view reads it (`ADR-0100`).
    ///
    /// Read from the snapshot rather than from a second fetch: the view is a projection of what the
    /// backend last published, and a view that fetched on every repaint would be a second source of
    /// truth for the same rows. The one place that re-reads is the `w` key, which asks for a fresh
    /// snapshot before showing the group.
    #[cfg(feature = "warp")]
    #[must_use]
    pub fn warp_profiles(&self) -> &[neko_domain::warp::WarpProfileSummary] {
        &self.warp.profiles
    }

    /// Where the `WARP` view's cursor is, by position.
    #[cfg(feature = "warp")]
    #[must_use]
    pub fn warp_cursor_pos(&self) -> Option<usize> {
        let cursor = self.warp_cursor.as_deref()?;
        self.warp
            .profiles
            .iter()
            .position(|profile| profile.id == cursor)
    }

    /// The profile at a position in the catalogue.
    #[cfg(feature = "warp")]
    #[must_use]
    pub fn warp_row_at(&self, position: usize) -> Option<&neko_domain::warp::WarpProfileSummary> {
        self.warp.profiles.get(position)
    }

    /// The profile under the cursor, if the cursor is on one.
    ///
    /// One accessor rather than a `warp_cursor_pos()` then `warp_row_at()` at every call site: the
    /// two-step form has to answer "what if the cursor names a profile that is gone", and the answer
    /// is `None` here instead of at four different places.
    #[cfg(feature = "warp")]
    #[must_use]
    pub fn warp_selected(&self) -> Option<&neko_domain::warp::WarpProfileSummary> {
        self.warp_row_at(self.warp_cursor_pos()?)
    }

    /// Whether this profile is the one `warp up` would start.
    #[cfg(feature = "warp")]
    #[must_use]
    pub fn warp_profile_is_active(&self, id: &str) -> bool {
        self.warp.active_profile_id.as_deref() == Some(id)
    }

    /// What the header's `Warp` control says, and therefore what colour it takes (`ADR-0104`).
    #[cfg(feature = "warp")]
    #[must_use]
    pub fn warp_control(&self) -> WarpControl {
        if !self.warp_entry_present() {
            return WarpControl::Hidden;
        }
        if self.warp_on() {
            WarpControl::Up
        } else {
            WarpControl::Shown
        }
    }

    /// Put the `WARP` view's cursor on a row, without disturbing the server cursor.
    ///
    /// The active profile is where it starts: it is the one `Enter` would act on and the one a reader
    /// opens the group looking for. Falling back to the first row — rather than to `None` — is what
    /// makes `Enter` work on a group that has never had a profile chosen.
    ///
    /// A method rather than a free function so that [`Self::reconcile_warp_cursor`] and the two
    /// callers that open or empty the view all place the cursor by the same rule; two copies would be
    /// two answers to "where should it be" the first time one of them changed.
    #[cfg(feature = "warp")]
    pub fn place_warp_cursor(&mut self) {
        if self.warp_selected().is_some() {
            return;
        }
        // The active profile first — but only while it is **still in the catalogue**. It is an id
        // too, and a removal elsewhere can leave it naming a row that is gone; picking it then would
        // put the cursor straight back onto nothing, which is the state this method exists to leave.
        // The first row is the floor: a group whose only profiles are gone keeps a `None` cursor, and
        // every key that needs one says so rather than acting on a row that is not there.
        self.warp_cursor = self
            .warp
            .active_profile_id
            .clone()
            .filter(|id| self.warp.profiles.iter().any(|profile| &profile.id == id))
            .or_else(|| self.warp.profiles.first().map(|profile| profile.id.clone()));
    }

    /// Re-place the `WARP` cursor when it names a profile that is gone (`ADR-0104`).
    ///
    /// The cursor is an **id**, so a removal that did not come from this interface — the CLI, another
    /// TUI, a snapshot that arrived after the catalogue shrank — leaves it pointing at a row that no
    /// longer exists. The table would then draw with no highlight and `Enter` would report "nothing
    /// under the cursor" while rows are plainly on screen, which reads as a broken group rather than
    /// as a stale pointer. Returns whether anything changed, so the caller repaints only when it did.
    ///
    /// Gated with the catalogue it reads (`ADR-0084`).
    #[cfg(feature = "warp")]
    pub fn reconcile_warp_cursor(&mut self) -> bool {
        if self.warp_cursor.is_none() || self.warp_selected().is_some() {
            return false;
        }
        self.place_warp_cursor();
        true
    }

    /// Replace the runtime snapshot while keeping graph activation tied to observed-ready
    /// connections. User-selected Off is preserved while a runtime stays active; a fresh
    /// inactive -> active transition defaults to the Primary graph, matching the reference UI.
    pub fn replace_runtime(&mut self, runtime: RuntimeSnapshot) {
        let was_active = self.effective_connection_count() > 0;
        self.runtime = runtime;
        let now_active = self.effective_connection_count() > 0;
        if !now_active {
            self.graph = GraphMode::Off;
        } else if !was_active {
            self.graph = GraphMode::Primary;
        }
        self.sync_traffic_connection_from_catalog();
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
        let group_label = self
            .groups
            .iter()
            .find(|group| group.id == summary.group_id)
            .map(|group| group.name.trim())
            .filter(|name| !name.is_empty())
            .map_or_else(|| summary.group_id.to_string(), str::to_owned);
        let endpoint = if summary.address.trim().is_empty() {
            summary.name.trim().to_owned()
        } else {
            summary.address.trim().to_owned()
        };
        self.traffic_connection = Some(TrafficConnectionMeta {
            server_id: summary.id,
            group_id: summary.group_id,
            endpoint,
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
        });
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
        let Some(meta) = self.traffic_connection.as_mut() else {
            return false;
        };
        let next = self
            .groups
            .iter()
            .find(|group| group.id == meta.group_id)
            .map(|group| group.name.trim())
            .filter(|name| !name.is_empty())
            .map_or_else(|| meta.group_id.to_string(), str::to_owned);
        if meta.group_label == next {
            return false;
        }
        meta.group_label = next;
        true
    }

    #[must_use]
    pub fn traffic_sample_visible(&self, scope: neko_domain::TrafficScope) -> bool {
        if self.effective_connection_count() == 0 {
            return false;
        }
        matches!(
            (self.graph, scope),
            (GraphMode::Primary, neko_domain::TrafficScope::Primary)
                | (GraphMode::All, neko_domain::TrafficScope::All)
        )
    }
}

pub(crate) fn runtime_slot_ready(runtime: &RuntimeSnapshot, slot: RuntimeSlot) -> bool {
    let applied = match slot {
        RuntimeSlot::Primary => runtime.applied.slots.primary,
        RuntimeSlot::Tun => runtime.applied.slots.tun,
        RuntimeSlot::Aux => runtime.applied.slots.aux,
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
        selected_primary_server_id: None,
        runtime: RuntimeSnapshot::default(),
        system_proxy: neko_domain::SystemProxySnapshot::default(),
        dns: neko_domain::DnsSnapshot::default(),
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

/// A `WARP` snapshot holding one catalogue row per pair, with the **first** one active.
///
/// The same shape [`test_zapret_catalog`] has, and for the same reason: the group's tests live in
/// three modules (`state`, `reducer`, `table`) and all of them need rows to walk. Three private
/// builders would be three places for the "the first row is the chosen one" convention to drift, and
/// a fixture that disagreed with the others would make one module's green mean nothing about the rest.
#[cfg(all(test, feature = "warp"))]
pub(crate) fn test_warp_snapshot(rows: &[(&str, &str)]) -> neko_domain::warp::WarpSnapshot {
    use neko_domain::warp::{
        WarpEngineKind, WarpProfileSource, WarpProfileSummary, WarpSnapshot, WarpTunnelKind,
    };
    let profiles = rows
        .iter()
        .map(|(id, name)| WarpProfileSummary {
            id: (*id).to_owned(),
            name: (*name).to_owned(),
            source: WarpProfileSource::Generated,
            tunnel: WarpTunnelKind::WireGuard,
            engine: WarpEngineKind::Xray,
            endpoint: Some("162.159.192.8:2408".to_owned()),
            decoy: Some("quic".to_owned()),
            has_client_id: true,
            third_party_key: false,
            created_at_ms: 0,
            last_ok_at: None,
            last_ok_variant: None,
            verdict: None,
        })
        .collect();
    WarpSnapshot {
        profiles,
        active_profile_id: rows.first().map(|(id, _)| (*id).to_owned()),
        ..WarpSnapshot::default()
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
        assert_eq!(state.current_stored_group_position(), Some(1));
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
        // The bar's numerator counts *stored* groups only, so a real group is numbered 1..4 and not
        // 2..5 — the virtual entry is named `Z` there rather than numbered.
        assert_eq!(state.current_stored_group_position(), Some(1));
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

/// The `WARP` group's place in the navigation order, and the view that opens on it (`ADR-0104`).
///
/// Gated with the feature the whole group is behind (`ADR-0084`): without it `warp_group_shown` can
/// never be set, so every assertion here would be about an order that cannot occur.
#[cfg(all(test, feature = "warp"))]
mod warp_group_tests {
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
            })
            .collect();
        state.status.current_group_id = state.groups.first().map(|group| group.id);
        state
    }

    /// A state whose raw tier is live, which is what puts the *first* virtual entry in the order.
    fn live(mut state: UiState) -> UiState {
        state.zapret.status = ZapretEngineStatus::Running;
        state
    }

    /// Install a catalogue and make its first row the active profile.
    fn catalogue(state: &mut UiState, rows: &[(&str, &str)]) {
        state.set_warp(test_warp_snapshot(rows));
    }

    /// The group is in the order exactly when `w` put it there.
    fn shown(mut state: UiState) -> UiState {
        state.warp_group_shown = true;
        state
    }

    /// The order is `[Zapret?, Warp?] + groups`, and the two directions agree about it. The WARP
    /// entry sits **second**, so that turning the raw tier off moves it by one rather than making it
    /// jump a place — the property a reader notices first if the order is built the other way round.
    #[test]
    fn the_two_virtual_entries_precede_every_real_group() {
        let state = shown(live(with_groups(3)));
        assert_eq!(
            state.group_count(),
            5,
            "two virtual entries plus three real"
        );
        assert_eq!(state.group_ref_at(0), Some(GroupRef::Zapret));
        assert_eq!(state.group_ref_at(1), Some(GroupRef::Warp));
        assert_eq!(state.group_ref_at(2), Some(GroupRef::Real(0)));
        assert_eq!(state.group_ref_at(4), Some(GroupRef::Real(2)));
        assert_eq!(state.group_ref_at(5), None, "past the end");
        for position in 0..state.group_count() {
            let reference = state.group_ref_at(position).expect("in range");
            assert_eq!(
                state.group_ref_position(reference),
                Some(position),
                "the two directions are inverses at {position}"
            );
        }
    }

    /// The WARP entry keeps its own position when the raw tier leaves the order: it moves from 1 to
    /// 0, and every real group moves with it. This is the case that a hand-written offset gets wrong.
    #[test]
    fn the_warp_entry_survives_the_plane_going_down() {
        let state = shown(with_groups(3));
        assert!(!state.zapret_entry_present());
        assert_eq!(state.group_count(), 4, "one virtual entry plus three real");
        assert_eq!(state.group_ref_at(0), Some(GroupRef::Warp));
        assert_eq!(state.group_ref_at(1), Some(GroupRef::Real(0)));
        assert_eq!(state.group_ref_at(3), Some(GroupRef::Real(2)));
        assert_eq!(state.group_ref_at(4), None);
        for position in 0..state.group_count() {
            let reference = state.group_ref_at(position).expect("in range");
            assert_eq!(state.group_ref_position(reference), Some(position));
        }
    }

    /// Hidden is the default, and it is what makes the group a thing `w` *reveals* rather than a
    /// permanent row: with neither flag set the order is the server catalogue and nothing else. This
    /// is the half of `ADR-0100` decision 1 that `ADR-0104` amends.
    #[test]
    fn a_group_that_was_never_shown_is_not_in_the_order() {
        let state = with_groups(3);
        assert!(!state.warp_entry_present());
        assert_eq!(state.group_count(), 3);
        assert_eq!(state.group_ref_at(0), Some(GroupRef::Real(0)));
        assert_eq!(state.group_ref_at(3), None);
        assert_eq!(
            state.group_ref_position(GroupRef::Warp),
            None,
            "a hidden entry has no position, so a stale cursor cannot resolve to one"
        );
    }

    /// `ADR-0106` from the order's side: a **catalogue** is what puts the entry in the walk order, and
    /// the inverses hold for a group that arrived that way.
    ///
    /// This is the property the `shown()` helper above cannot test, because it writes the very field
    /// the derivation is supposed to write — it asserts the order functions, not the rule that feeds
    /// them. What is checked here is the rule: the presence follows the content, in both directions,
    /// and the order closes up behind it when the last profile goes.
    #[test]
    fn a_catalogue_is_what_puts_the_entry_in_the_order() {
        let mut state = live(with_groups(3));
        assert!(!state.warp_entry_present(), "no profiles yet");

        catalogue(&mut state, &[("a", "one")]);
        assert!(state.reconcile_warp_presence());
        assert!(state.warp_entry_present(), "the catalogue put it there");
        assert_eq!(
            state.group_count(),
            5,
            "two virtual entries plus three real"
        );
        for position in 0..state.group_count() {
            let reference = state.group_ref_at(position).expect("in range");
            assert_eq!(
                state.group_ref_position(reference),
                Some(position),
                "the two directions are inverses at {position}"
            );
        }

        catalogue(&mut state, &[]);
        assert!(state.reconcile_warp_presence());
        assert!(
            !state.warp_entry_present(),
            "and the last profile took it away"
        );
        assert_eq!(state.group_count(), 4, "zapret plus three real");
        assert_eq!(state.group_ref_at(0), Some(GroupRef::Zapret));
        assert_eq!(state.group_ref_at(1), Some(GroupRef::Real(0)));
    }

    /// `current_group_ref` reports the view *before* the persisted group, which is what lets the
    /// group bar and `[`/`]` agree about where the user is without an API call.
    #[test]
    fn the_current_entry_reports_the_view_before_the_persisted_group() {
        let mut state = shown(with_groups(2));
        assert_eq!(
            state.current_group_ref(),
            Some(GroupRef::Real(0)),
            "the view is closed, so the persisted group is what is current"
        );
        state.warp_view = true;
        assert_eq!(state.current_group_ref(), Some(GroupRef::Warp));
        state.warp_view = false;
        assert_eq!(
            state.current_group_ref(),
            Some(GroupRef::Real(0)),
            "closing the view restores the persisted group with no round trip"
        );
    }

    /// The view cannot outlive the group it is a view of. This is the invariant `w`'s toggle relies
    /// on: `set_warp_view(false)` clears both flags, and the reconcile is the belt to that braces —
    /// it is what keeps a future caller that clears only one of them from drawing a table under a
    /// header the bar no longer lists.
    #[test]
    fn the_view_is_closed_when_the_group_is_hidden() {
        let mut state = shown(with_groups(2));
        state.warp_view = true;
        state.warp_group_shown = false;
        assert!(state.reconcile_warp_view(), "it changed something");
        assert!(!state.warp_view, "so the server table comes back");
        assert!(
            !state.reconcile_warp_view(),
            "and a second call is a no-op, so the caller does not repaint forever"
        );
    }

    /// The cursor is an **id**, so a profile removed elsewhere leaves it pointing at nothing. The
    /// reconcile re-places it — and leaves it alone when it is still valid, which is the half that
    /// keeps a repaint from silently moving the user's cursor.
    #[test]
    fn a_stale_cursor_is_re_placed_and_a_live_one_is_left_alone() {
        let mut state = shown(with_groups(2));
        catalogue(&mut state, &[("a", "WARP (WireGuard)"), ("b", "imported")]);
        state.warp_cursor = Some("a".to_owned());
        assert!(
            !state.reconcile_warp_cursor(),
            "the cursor names a profile that is there, so nothing moved"
        );
        assert_eq!(state.warp_cursor.as_deref(), Some("a"));

        // The profile went away — the CLI, another TUI, or the `d` key's own confirmation. Note that
        // `active_profile_id` still names it, which is the case that makes the "prefer the active
        // profile" rule need its own check: without it the cursor would be re-placed straight back
        // onto the id that just vanished.
        state.warp.profiles.retain(|profile| profile.id != "a");
        assert!(state.reconcile_warp_cursor());
        assert_eq!(
            state.warp_cursor.as_deref(),
            Some("b"),
            "it falls back to the first row that is left, not to the stale active id"
        );
    }

    /// Placing the cursor prefers the **active** profile, because that is the row `Enter` acts on and
    /// the one a reader opens the group looking for. With nothing chosen it falls back to the first
    /// row, so that `Enter` works on a group that has never had a profile selected.
    #[test]
    fn the_cursor_prefers_the_active_profile_and_falls_back_to_the_first() {
        let mut state = shown(with_groups(2));
        catalogue(&mut state, &[("a", "one"), ("b", "two")]);
        state.warp.active_profile_id = Some("b".to_owned());
        state.place_warp_cursor();
        assert_eq!(state.warp_cursor.as_deref(), Some("b"));

        state.warp.active_profile_id = None;
        state.warp_cursor = None;
        state.place_warp_cursor();
        assert_eq!(
            state.warp_cursor.as_deref(),
            Some("a"),
            "no choice made yet, so the first row is the one Enter acts on"
        );
    }

    /// The header control has three states and the group's presence picks two of them: hidden when
    /// `w` has never revealed it, `Shown` while the group is there and the tunnel is down, `Up` while
    /// it is carrying traffic. A control that lit up on a hidden group would be a lie about a row the
    /// bar does not list.
    #[test]
    fn the_header_control_tracks_the_group_and_the_tunnel() {
        let mut state = with_groups(2);
        catalogue(&mut state, &[("a", "one")]);
        assert_eq!(state.warp_control(), WarpControl::Hidden);

        state.warp_group_shown = true;
        assert_eq!(state.warp_control(), WarpControl::Shown);

        state.warp.phase = neko_domain::warp::WarpPhase::Up;
        assert_eq!(state.warp_control(), WarpControl::Up);
    }
}
