use neko_domain::{
    BackendMode, GroupSummary, Profile, PublicLogEntry, RuntimeSnapshot, ServerId, ServerSummary,
    StatusSnapshot,
};
use std::collections::HashMap;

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
            .map(|(i, r)| (r.id, i))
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
            ServerSort::Original => self.projection.sort_by_key(|&i| {
                (
                    self.summaries[i].sort_order,
                    self.summaries[i].id.to_string(),
                )
            }),
            ServerSort::Name => self.projection.sort_by(|&a, &b| {
                self.summaries[a]
                    .name
                    .to_lowercase()
                    .cmp(&self.summaries[b].name.to_lowercase())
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
        id.and_then(|v| self.projection_pos.get(&v).copied())
    }
    pub fn row_by_projection(&self, p: usize) -> Option<&ServerSummary> {
        let idx = *self.projection.get(p)?;
        self.summaries.get(idx)
    }
}

#[derive(Debug, Clone)]
pub enum ModalState {
    Help,
    AddServers {
        input: String,
    },
    ServerDetails {
        title: String,
        body: String,
    },
    ConfirmDelete,
    NewGroup {
        name: String,
        subscription: bool,
        url: String,
    },
    GroupManager,
    ProfileManager,
    Service,
    Connections,
    ImportPreview {
        token: String,
        valid: usize,
        invalid: usize,
        duplicates: usize,
    },
    Error {
        message: String,
    },
}
#[derive(Debug, Clone)]
pub struct UiState {
    pub mode: BackendMode,
    pub status: StatusSnapshot,
    pub groups: Vec<GroupSummary>,
    pub profiles: Vec<Profile>,
    pub catalog: UiCatalog,
    pub focus: FocusPanel,
    pub cursor_id: Option<ServerId>,
    pub viewport_start: usize,
    pub sort: ServerSort,
    pub selected_id: Option<ServerId>,
    pub runtime: RuntimeSnapshot,
    pub logs: Vec<PublicLogEntry>,
    pub log_scroll: usize,
    pub graph: GraphMode,
    pub modal: Option<ModalState>,
    pub flash: Option<String>,
    pub rows_formatted_this_frame: usize,
}
impl UiState {
    pub fn from_bootstrap(b: neko_domain::BootstrapSnapshot) -> Self {
        let mut catalog = UiCatalog::empty();
        let mut cursor = None;
        if let Some(c) = b.catalog {
            cursor = c.rows.first().map(|r| r.id);
            catalog.replace(c.revision, c.rows, ServerSort::Original, cursor);
        }
        Self {
            mode: b.info.mode,
            status: b.status.clone(),
            groups: b.groups,
            profiles: b.profiles,
            catalog,
            focus: FocusPanel::Servers,
            cursor_id: cursor,
            viewport_start: 0,
            sort: ServerSort::Original,
            selected_id: b.status.selected_primary_server_id,
            runtime: b.status.runtime,
            logs: b.log_tail,
            log_scroll: 0,
            graph: GraphMode::Off,
            modal: None,
            flash: None,
            rows_formatted_this_frame: 0,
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
}
