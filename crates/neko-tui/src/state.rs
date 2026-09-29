use neko_domain::{
    AppliedConnection, BackendMode, GroupId, GroupSummary, Profile, ProfileId, ProfileMode,
    PublicLogEntry, RuleAction, RuleId, RuleKind, RuntimeFlowSummary, RuntimeSlot, RuntimeSnapshot,
    RuntimeStatus, ServerId, ServerSummary, ServiceSnapshot, SourceKind, SplitRule, StatusSnapshot,
    Subscription, SystemProxyStatus, TestOutcome, TrafficPoint, ZapretEngineSnapshot,
    ZapretEngineStatus, ZapretStrategySummary, ZapretTestDegree,
};
use std::{
    collections::{HashMap, VecDeque},
    time::{Duration, Instant},
};

pub const TRAFFIC_HISTORY_LIMIT: usize = 600;
pub const FOOTER_EVENT_TTL: Duration = Duration::from_secs(10);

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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FlashSeverity {
    Neutral,
    Success,
    Error,
}

/// What the header's `Zapret` control says about the raw tier, which decides its colour.
///
/// Three states rather than the `bool` it used to be, because the container placement separated
/// "on" from "serving". Before ADR-0044 the tier *was* one host process, so "enabled" and "an engine
/// is running" were the same fact and a lit control told the truth. Now the tier can be enabled while
/// the container router it needs has gone away — the user quit Docker between two sessions, or its
/// daemon stopped — and that is a state the user has to act on: the strategies are listed and none of
/// them can start. Painting it the same purple as a working tier would be the claim ADR-0037 forbids.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ZapretControl {
    /// The tier is off. The control keeps its ordinary inactive colour.
    Off,
    /// The tier is on and the container router is available — or its availability is not yet known
    /// this session, in which case purple is the honest default rather than a red that would cry wolf.
    On,
    /// The tier is on but the container router is **known** unavailable. Red, because a lit control
    /// that cannot do anything is the failure the user reported.
    Lost,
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
    ConfigImportConfirm {
        source: String,
        json: String,
        bytes: usize,
    },
    TunAuthorization {
        message: String,
    },
    /// The confirmation shown before switching between the zapret raw tier and the TUN plane.
    ///
    /// Both planes steer packets and cannot run together (§1 п.11), so the switch is destructive
    /// to the other plane: confirm means "stop the other one and start this one", `Esc` means
    /// "do nothing". `enable_zapret` names which plane the user asked for.
    PlaneSwitch {
        enable_zapret: bool,
        /// The exit's published port, carried from the keystroke that raised the modal.
        ///
        /// Carried rather than re-derived on confirm because the cursor can move while a modal is
        /// up, and `shift+<n>` names a slot: re-deriving the selector from the cursor is correct
        /// (the modal is about the row the user was on, and the row is what the cursor holds), but
        /// the *slot* is not in the cursor at all, so it would be lost.
        port: Option<u16>,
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
    pub status: StatusSnapshot,
    pub service: ServiceSnapshot,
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
    pub sort: ServerSort,
    pub selected_id: Option<ServerId>,
    pub runtime: RuntimeSnapshot,
    /// The zapret engine's own last report. Kept beside `runtime` because the button's lit state is
    /// `runtime.applied.slots.zapret`, which a `zapret_engine` refresh augments with the strategy id
    /// and last error.
    pub zapret: ZapretEngineSnapshot,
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
            status: b.status.clone(),
            service: ServiceSnapshot::default(),
            groups: b.groups,
            profiles: b.profiles,
            subscriptions: b.subscriptions,
            catalog,
            focus: FocusPanel::Servers,
            cursor_id: cursor,
            viewport_start: 0,
            zapret_view: false,
            zapret_cursor: None,
            zapret_viewport_start: 0,
            sort: ServerSort::Original,
            selected_id: b.status.selected_primary_server_id,
            runtime: b.status.runtime,
            zapret: ZapretEngineSnapshot::default(),
            zapret_catalog: neko_control::ZapretCatalog::default(),
            zapret_exits: None,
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
        state.sync_traffic_connection_from_catalog();
        state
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

    /// One entry of the main table's navigation order — the virtual `Zapret` group first, when the
    /// raw tier is live, then every real group.
    ///
    /// The order is *derived* rather than stored, so the virtual member cannot drift out of sync
    /// with `groups`, and it is a `GroupRef` rather than a `GroupSummary` because a fabricated
    /// summary would claim a `GroupId` that no `groups` row backs — exactly the collision §4.2 exists
    /// to prevent.
    #[must_use]
    pub fn group_count(&self) -> usize {
        self.groups
            .len()
            .saturating_add(usize::from(self.zapret_entry_present()))
    }

    /// Which entry the group bar is on, if any.
    ///
    /// `None` only when no real group is selected *and* the virtual view is not current — the state
    /// a fresh install is in, where the bar says "no groups".
    #[must_use]
    pub fn current_group_ref(&self) -> Option<GroupRef> {
        if self.zapret_view && self.zapret_entry_present() {
            return Some(GroupRef::Zapret);
        }
        self.current_group_index().map(GroupRef::Real)
    }

    /// The entry at a position in that order, the virtual one first when it is present.
    #[must_use]
    pub fn group_ref_at(&self, position: usize) -> Option<GroupRef> {
        let offset = usize::from(self.zapret_entry_present());
        if offset == 1 && position == 0 {
            return Some(GroupRef::Zapret);
        }
        let index = position.saturating_sub(offset);
        self.groups.get(index).map(|_| GroupRef::Real(index))
    }

    /// The position of an entry in that order — the inverse of [`Self::group_ref_at`].
    #[must_use]
    pub fn group_ref_position(&self, reference: GroupRef) -> usize {
        match reference {
            GroupRef::Zapret => 0,
            GroupRef::Real(index) => index.saturating_add(usize::from(self.zapret_entry_present())),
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

    /// Whether the **TUN plane** holds the packet path — the predicate the TUN ⇄ raw-tier exclusion
    /// is decided on, as opposed to the one the header paints.
    ///
    /// Deliberately wider than [`Self::tun_active`], which answers a different question ("is TUN
    /// steering *this session's* traffic") and therefore requires a ready primary connection **and**
    /// an *observed-ready* TUN slot. The exclusion asks which plane holds the packet path, and a
    /// plane that is starting, stopping or degraded still holds it. The backend refuses coexistence
    /// on the coordinator's *held* slot rather than on a health observation, so a TUI that decided
    /// from `tun_active()` skipped the confirmation modal for the whole transition window — which
    /// is exactly the window a user acts in — and the modal was then missing precisely where
    /// ADR-0034 requires it. `desired` is consulted as well because it flips the moment the toggle
    /// is issued, before any apply has reported back.
    #[must_use]
    pub fn tun_plane_held(&self) -> bool {
        self.runtime.applied.slots.tun == RuntimeStatus::Running
            || self
                .runtime
                .desired
                .as_ref()
                .is_some_and(|desired| desired.tun_enabled)
    }

    /// Whether the **raw tier** holds the packet path — the other half of the same exclusion.
    ///
    /// Wider than [`Self::zapret_active`] in one direction and narrower in another. Wider: an engine
    /// in `Starting` or `Stopping` is between two states with its packet filter loaded for part of
    /// the window, so it counts as holding the path; `Idle` and `Failed` do not, because nothing is
    /// steering then — "the engine exists" is not the question. The engine's own snapshot is
    /// consulted alongside the applied slot for the reason [`Self::zapret_active`] gives: a daemon
    /// left live by a previous process is invisible in this process's slots.
    ///
    /// [`ZapretEngineStatus::Armed`] is deliberately **absent** from the set. An armed tier has no
    /// packet filter loaded anywhere — that is what arming means — so it holds nothing, and counting
    /// it here would refuse TUN on a machine where the two cannot actually collide. The conflict
    /// appears when an exit starts, and that is the path that raises the confirmation.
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
    /// # Matching is by name, and that is a real limit
    ///
    /// An exit carries its strategy's **name** in a container label, because a name is what a human
    /// reads in `docker ps`, so two strategies sharing a name are indistinguishable here. The catalog
    /// reports duplicates through `ZapretCatalog::duplicated_names` for exactly this reason, and
    /// `resolve` refuses an ambiguous selector — but a lookup that has already been handed one row
    /// cannot recover the distinction, so this returns the first match and the ambiguity stays
    /// visible in the catalog rather than being hidden here.
    #[must_use]
    pub fn zapret_exit_port(&self, strategy: &str) -> Option<u16> {
        self.zapret_exits
            .as_ref()?
            .exits
            .iter()
            .find(|row| row.strategy.as_deref() == Some(strategy) && row.host_port.is_some())
            .and_then(|row| row.host_port)
    }

    /// The exit row a strategy's name matches, when the list has been read.
    ///
    /// The same name-matching limit [`Self::zapret_exit_port`] documents, and the same reason: an
    /// exit carries its strategy's **name** in a container label. Split out so the `C` column and the
    /// LAN state read one lookup rather than two copies of the same `find`.
    #[must_use]
    pub fn zapret_exit_row(&self, strategy: &str) -> Option<&neko_control::ZapretExitRow> {
        self.zapret_exits
            .as_ref()?
            .exits
            .iter()
            .find(|row| row.strategy.as_deref() == Some(strategy))
    }

    /// Whether `strategy` is connected as an AUX channel right now.
    ///
    /// "Connected" means an exit is *running* and publishing a port: a stopped container the runtime
    /// still lists is not a channel anything can reach, and a row with no port label names no
    /// listener. The distinction matters because the marker is the only per-row statement the table
    /// makes about the machine, and drawing it from "a container exists" is the claim ADR-0037's rule
    /// is about.
    #[must_use]
    pub fn zapret_exit_connected(&self, strategy: &str) -> bool {
        self.zapret_exit_row(strategy)
            .is_some_and(|row| row.running && row.host_port.is_some())
    }

    /// The `C` column's marker for `strategy`: `=` shared to the LAN, `-` connected, blank otherwise.
    ///
    /// The server table's convention, applied to strategies: `-` is an AUX channel that only this
    /// machine can reach, `=` is the same channel opened to the network. A strategy has no `*` state
    /// because it can never be the Primary (ADR-0042 decision 1).
    #[must_use]
    pub fn zapret_exit_marker(&self, strategy: &str) -> &'static str {
        match self.zapret_exit_row(strategy) {
            Some(row) if row.running && row.host_port.is_some() && row.share_lan => "=",
            Some(row) if row.running && row.host_port.is_some() => "-",
            _ => " ",
        }
    }

    /// Whether `strategy` is connected *and* shared to the LAN — `shift+-`'s current state.
    #[must_use]
    pub fn zapret_exit_shared(&self, strategy: &str) -> bool {
        self.zapret_exit_row(strategy)
            .is_some_and(|row| row.running && row.host_port.is_some() && row.share_lan)
    }

    /// Whether the container-router subsystem can serve, as far as the last check knows.
    ///
    /// `None` means "not checked yet this session", which is deliberately distinct from `Some(false)`:
    /// a session that has not asked must not paint the raw tier's control red (task 5), and a session
    /// that asked and got a refusal must. The sources are the same readiness the arming path verifies,
    /// so the control and the arming refusal cannot disagree.
    #[must_use]
    pub fn zapret_router_available(&self) -> Option<bool> {
        self.zapret_exits
            .as_ref()
            .map(neko_control::ZapretExitStatus::ready)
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

    /// What the header's `Zapret` control should say, and therefore what colour it is.
    ///
    /// `Off` when the tier is off; `Lost` only when it is on *and* the last check found the container
    /// router unable to serve. Availability that has never been checked is `On`, deliberately: a
    /// session that has not asked must not paint a false alarm, and the check is what turns it red
    /// (see `enter_zapret_view`'s asynchronous probe, and the periodic one behind it).
    #[must_use]
    pub fn zapret_control(&self) -> ZapretControl {
        if !self.zapret_enabled() {
            return ZapretControl::Off;
        }
        if self.zapret_router_available() == Some(false) {
            return ZapretControl::Lost;
        }
        ZapretControl::On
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

/// The exclusion's two predicates, which are deliberately not the header's.
///
/// The property under test is a *width*, so each case is written as a pair: the state where the
/// narrow predicate is still false and the wide one is already true. Those are the states the user
/// acts in — a plane coming up or going down — and a decision made from the narrow one skips the
/// confirmation modal there, which is what let TUN and the raw tier swap without being asked
/// (ADR-0034 decision 2, ADR-0039 decision 1).
#[cfg(test)]
mod plane_exclusion_tests {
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
    fn a_tun_plane_that_is_not_yet_observed_still_holds_the_path() {
        let mut state = test_state();
        state.runtime = applied(|slots| &mut slots.tun);
        // No primary connection, so the header's predicate has nothing to paint — and it is
        // exactly this disagreement that used to skip the modal.
        assert!(!state.tun_active(), "the header has nothing to paint yet");
        assert!(state.tun_plane_held(), "but the plane has the path");
    }

    #[test]
    fn a_tun_plane_that_was_only_requested_already_counts_as_held() {
        let mut state = test_state();
        assert!(!state.tun_plane_held());
        // The toggle flips `desired` before any apply has reported back. Reading only `applied`
        // would call this "off" for the whole round trip and let the raw tier start on top of it.
        state.runtime.desired = Some(neko_domain::DesiredRuntime {
            generation: 1,
            profile_id: ProfileId::new(),
            socks_enabled: true,
            tun_enabled: true,
            connections: Vec::new(),
        });
        assert!(state.tun_plane_held());
    }

    #[test]
    fn a_raw_tier_between_two_states_holds_the_path_and_a_dead_one_does_not() {
        let mut state = test_state();
        assert!(!state.zapret_plane_held(), "idle: nothing is steering");

        // `Starting`/`Stopping` have the packet filter loaded for part of the window, so a TUN
        // start must not slip through them. `Failed` and `Idle` are the honest negatives: the
        // question is not "does the engine exist" but "does it have the path".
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
        // the two are written at different moments, and the exclusion must not be blind to either.
        state.runtime = applied(|slots| &mut slots.zapret);
        state.zapret = engine(ZapretEngineStatus::Idle);
        assert!(state.zapret_plane_held());
    }

    #[test]
    fn a_degraded_engine_keeps_its_hold() {
        // `Running` *with* an error is upstream's degraded case: alive, holding the path, and not
        // desynchronising. It must not read as "free to start TUN over".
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
/// the only route to them. Deciding the plane exclusion on the wide predicate instead would refuse
/// TUN on a machine where the two cannot collide, since an armed tier has no packet filter anywhere.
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

    /// An armed tier is **on** for the group and the toggle, and **off** for the header, the
    /// exclusion and the quit path.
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

        // Off: nothing is steering, so the header paints nothing, the TUN exclusion is not raised,
        // and a quit has no plane of this process's own to tear down. Counting an armed tier as
        // "holding the path" would refuse TUN where the two cannot collide.
        assert!(!state.zapret_active());
        assert!(!state.zapret_plane_held());
        assert!(!state.runtime_owns_live_plane());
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
                share_lan: false,
                running: port.is_some(),
                state: "Up 2 minutes".to_owned(),
            }
        };
        let mut state = test_state();
        assert_eq!(
            state.zapret_exit_port("general"),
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

        assert_eq!(state.zapret_exit_port("general"), Some(2081));
        assert_eq!(
            state.zapret_exit_port("alt9"),
            None,
            "an exit with no port label names no reachable port"
        );
        assert_eq!(state.zapret_exit_port("nothing"), None);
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
            assert_eq!(state.group_ref_position(reference), position);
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
            assert_eq!(state.group_ref_position(reference), position);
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
        assert_eq!(state.group_ref_position(GroupRef::Zapret), 0);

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
            state.zapret_exit_port("alt9"),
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
                    share_lan: false,
                    running: true,
                    state: "running".into(),
                },
                // A container whose port label is missing: it exists, but it names no port, so it
                // must not answer the question.
                neko_control::ZapretExitRow {
                    name: "nekotui-zapret-exit-2082".into(),
                    host_port: None,
                    strategy: Some("alt11".into()),
                    share_lan: false,
                    running: false,
                    state: "exited".into(),
                },
            ],
            guidance: None,
        });

        assert_eq!(state.zapret_exit_port("alt9"), Some(2081));
        assert_eq!(
            state.zapret_exit_port("alt11"),
            None,
            "a row with no published port cannot be reached by an application"
        );
        assert_eq!(state.zapret_exit_port("never-imported"), None);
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
}
