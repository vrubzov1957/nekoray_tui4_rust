use crate::{
    action::Action,
    state::{FocusPanel, GraphMode, ModalState, ServerSort, UiState},
};
use neko_domain::SourceKind;

pub fn reduce_local(state: &mut UiState, action: Action, viewport_rows: usize) {
    if state.modal.is_some() {
        if action == Action::Help {
            state.modal = Some(ModalState::Help);
        }
        return;
    }
    match action {
        Action::Help => state.modal = Some(ModalState::Help),
        Action::SwitchPanel => {
            state.focus = if state.focus == FocusPanel::Servers {
                FocusPanel::Log
            } else {
                FocusPanel::Servers
            }
        }
        Action::Up if state.focus == FocusPanel::Log => {
            state.log_scroll = state.log_scroll.saturating_add(1);
            state.log_follow = false;
        }
        Action::Down if state.focus == FocusPanel::Log => {
            state.log_scroll = state.log_scroll.saturating_sub(1);
            if state.log_scroll == 0 {
                state.log_follow = true;
            }
        }
        Action::PageUp if state.focus == FocusPanel::Log => {
            state.log_scroll = state.log_scroll.saturating_add(viewport_rows);
            state.log_follow = false;
        }
        Action::PageDown if state.focus == FocusPanel::Log => {
            state.log_scroll = state.log_scroll.saturating_sub(viewport_rows);
            if state.log_scroll == 0 {
                state.log_follow = true;
            }
        }
        Action::End if state.focus == FocusPanel::Log => {
            state.log_scroll = 0;
            state.log_follow = true;
        }
        Action::Up => move_cursor(state, -1, viewport_rows),
        Action::Down => move_cursor(state, 1, viewport_rows),
        Action::PageUp => move_cursor(state, -(viewport_rows as isize), viewport_rows),
        Action::PageDown => move_cursor(state, viewport_rows as isize, viewport_rows),
        Action::Home => set_pos(state, 0, viewport_rows),
        Action::End => {
            if !state.catalog.projection.is_empty() {
                set_pos(state, state.catalog.projection.len() - 1, viewport_rows);
            }
        }
        Action::Graph => {
            state.graph = match state.graph {
                GraphMode::Off => GraphMode::Primary,
                GraphMode::Primary => GraphMode::All,
                GraphMode::All => GraphMode::Off,
            }
        }
        Action::Sort(n) => {
            state.sort = match n {
                1 => ServerSort::Name,
                2 => ServerSort::Latency,
                3 => ServerSort::Speed,
                4 => ServerSort::Traffic,
                _ => ServerSort::Original,
            };
            state.catalog.rebuild_projection(state.sort);
            if let Some(pos) = state.catalog.cursor_pos(state.cursor_id) {
                ensure_visible(state, pos, viewport_rows);
            }
        }
        Action::AddServers => {
            state.modal = Some(ModalState::AddServers {
                input: String::new(),
                source_kind: SourceKind::Manual,
                title: "Add servers · URI / config / URL / file path".into(),
            })
        }
        Action::ImportJson => {
            state.modal = Some(ModalState::AddServers {
                input: String::new(),
                source_kind: SourceKind::Manual,
                title: "Import JSON / config / URL / file path".into(),
            })
        }
        Action::Delete => {
            if state.cursor_id.is_some() {
                state.modal = Some(ModalState::ConfirmDelete);
            }
        }
        Action::NewGroup => {
            state.modal = Some(ModalState::NewGroup {
                name: String::new(),
                subscription: false,
                url: String::new(),
                field: 0,
            })
        }
        Action::GroupManager => {
            state.modal = Some(ModalState::GroupManager {
                index: state.current_group_index().unwrap_or(0),
            })
        }
        Action::ProfileManager => {
            let index = state.profiles.iter().position(|p| p.active).unwrap_or(0);
            state.modal = Some(ModalState::ProfileManager { index });
        }
        _ => {}
    }
}

fn move_cursor(s: &mut UiState, delta: isize, rows: usize) {
    let len = s.catalog.projection.len();
    if len == 0 {
        return;
    }
    let cur = s.catalog.cursor_pos(s.cursor_id).unwrap_or(0);
    let next = cur.saturating_add_signed(delta).min(len - 1);
    set_pos(s, next, rows);
}
fn set_pos(s: &mut UiState, pos: usize, rows: usize) {
    s.cursor_id = s.catalog.row_by_projection(pos).map(|r| r.id);
    ensure_visible(s, pos, rows);
}
fn ensure_visible(s: &mut UiState, pos: usize, rows: usize) {
    if pos < s.viewport_start {
        s.viewport_start = pos;
    } else if rows > 0 && pos >= s.viewport_start + rows {
        s.viewport_start = pos + 1 - rows;
    }
}
