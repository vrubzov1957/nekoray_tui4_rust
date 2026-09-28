use neko_domain::{
    AppliedConnection, BackendMode, GroupId, GroupSummary, Profile, ProfileId, ProfileMode,
    PublicLogEntry, RuleAction, RuleId, RuleKind, RuntimeFlowSummary, RuntimeSlot, RuntimeSnapshot,
    RuntimeStatus, ServerId, ServerSummary, ServiceSnapshot, SourceKind, SplitRule, StatusSnapshot,
    Subscription, SystemProxyStatus, TrafficPoint, ZapretEngineSnapshot, ZapretEngineStatus,
    ZapretStrategySummary,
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
            GraphMode::All => &self.all,
            GraphMode::Off => &self.all,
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
    },
    BackendTransition {
        target: BackendMode,
        uninstall_service: bool,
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
            sort: ServerSort::Original,
            selected_id: b.status.selected_primary_server_id,
            runtime: b.status.runtime,
            zapret: ZapretEngineSnapshot::default(),
            zapret_catalog: neko_control::ZapretCatalog::default(),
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
    #[must_use]
    pub fn zapret_active(&self) -> bool {
        // Both sources are consulted because they answer different questions: the observed slot is
        // "the runtime is steering traffic" and the snapshot is "the engine says it is running". A
        // daemon left live by a previous session shows up in the snapshot before the runtime slot
        // catches up, and the toggle must see it either way.
        runtime_slot_ready(&self.runtime, RuntimeSlot::Zapret)
            || self.zapret.status == ZapretEngineStatus::Running
    }

    /// The strategy the `z` toggle would activate: the persisted active one, else the first.
    ///
    /// `None` means the catalog is empty — a legitimate state (nothing imported yet) that the
    /// toggle reports rather than guessing at.
    #[must_use]
    pub fn active_zapret_selector(&self) -> Option<String> {
        let strategies = self.zapret_catalog.strategies();
        strategies
            .iter()
            .find(|strategy| strategy.active)
            .or_else(|| strategies.first())
            .map(|strategy: &&ZapretStrategySummary| strategy.id.to_string())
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
