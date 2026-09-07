use neko_domain::{
    AppliedConnection, BackendMode, GroupId, GroupSummary, Profile, ProfileId, ProfileMode,
    PublicLogEntry, RuleAction, RuleId, RuleKind, RuntimeFlowSummary, RuntimeSlot, RuntimeSnapshot,
    RuntimeStatus, ServerId, ServerSummary, ServiceSnapshot, SourceKind, SplitRule, StatusSnapshot,
    Subscription, SystemProxyStatus, TrafficPoint,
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

#[derive(Debug, Clone)]
pub struct TrafficHistory {
    pub primary: VecDeque<TrafficPoint>,
    pub all: VecDeque<TrafficPoint>,
}
impl TrafficHistory {
    pub fn new() -> Self {
        Self {
            primary: VecDeque::with_capacity(TRAFFIC_HISTORY_LIMIT),
            all: VecDeque::with_capacity(TRAFFIC_HISTORY_LIMIT),
        }
    }
    pub fn push(&mut self, scope: neko_domain::TrafficScope, point: TrafficPoint) {
        let ring = match scope {
            neko_domain::TrafficScope::Primary => &mut self.primary,
            neko_domain::TrafficScope::All => &mut self.all,
        };
        if ring.back().is_some_and(|last| last.at_ms == point.at_ms) {
            ring.pop_back();
        }
        ring.push_back(point);
        while ring.len() > TRAFFIC_HISTORY_LIMIT {
            ring.pop_front();
        }
    }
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
        if let Some(id) = old_cursor {
            if self.projection_pos.contains_key(&id) {
                return Some(id);
            }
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
    pub fn cursor_pos(&self, id: Option<ServerId>) -> Option<usize> {
        id.and_then(|value| self.projection_pos.get(&value).copied())
    }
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
    },
    EditGroup {
        group_id: GroupId,
        revision: u64,
        name: String,
        subscription: bool,
        url: String,
        field: u8,
    },
    GroupManager {
        index: usize,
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
    pub logs: Vec<PublicLogEntry>,
    pub log_scroll: usize,
    pub log_follow: bool,
    pub log_unseen_lines: usize,
    pub graph: GraphMode,
    pub traffic: TrafficHistory,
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
    pub fn from_bootstrap(b: neko_domain::BootstrapSnapshot) -> Self {
        let mut catalog = UiCatalog::empty();
        let mut cursor = None;
        if let Some(c) = b.catalog {
            cursor = c.rows.first().map(|r| r.id);
            cursor = catalog.replace(c.revision, c.rows, ServerSort::Original, cursor);
        }
        Self {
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
            logs: b.log_tail,
            log_scroll: 0,
            log_follow: true,
            log_unseen_lines: 0,
            graph: GraphMode::Off,
            traffic: TrafficHistory::new(),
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
        }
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
    pub fn current_group_index(&self) -> Option<usize> {
        let id = self.status.current_group_id?;
        self.groups.iter().position(|g| g.id == id)
    }
    pub fn cursor_row(&self) -> Option<&ServerSummary> {
        let pos = self.catalog.cursor_pos(self.cursor_id)?;
        self.catalog.row_by_projection(pos)
    }
    pub fn current_subscription(&self) -> Option<&Subscription> {
        let group = self.status.current_group_id?;
        self.subscriptions.iter().find(|s| s.group_id == group)
    }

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

    pub fn primary_active(&self) -> bool {
        self.primary_connection().is_some()
    }

    pub fn tun_active(&self) -> bool {
        self.primary_active() && runtime_slot_ready(&self.runtime, RuntimeSlot::Tun)
    }

    pub fn system_proxy_active(&self) -> bool {
        self.primary_active() && self.status.system_proxy.status == SystemProxyStatus::Enabled
    }
}

pub(crate) fn runtime_slot_ready(runtime: &RuntimeSnapshot, slot: RuntimeSlot) -> bool {
    let applied = match slot {
        RuntimeSlot::Primary => runtime.applied.slots.primary,
        RuntimeSlot::Tun => runtime.applied.slots.tun,
        RuntimeSlot::Aux => runtime.applied.slots.aux,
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
}
