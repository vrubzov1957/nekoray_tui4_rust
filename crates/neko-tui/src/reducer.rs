use crate::{
    action::Action,
    layout::NavigationRows,
    state::{FocusPanel, GraphMode, ModalState, ServerSort, UiState},
};
use neko_domain::SourceKind;

pub fn reduce_local(state: &mut UiState, action: Action, rows: NavigationRows) {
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
            move_log(state, 1, rows.log);
        }
        Action::Down if state.focus == FocusPanel::Log => {
            move_log(state, -1, rows.log);
        }
        Action::PageUp if state.focus == FocusPanel::Log => {
            move_log(state, row_delta(rows.log), rows.log);
        }
        Action::PageDown if state.focus == FocusPanel::Log => {
            move_log(state, -row_delta(rows.log), rows.log);
        }
        Action::Home if state.focus == FocusPanel::Log => {
            state.log_scroll = max_log_scroll(state.logs.len(), rows.log);
            state.log_follow = state.log_scroll == 0;
            if state.log_follow {
                state.log_unseen_lines = 0;
            }
        }
        Action::End if state.focus == FocusPanel::Log => {
            state.log_scroll = 0;
            state.log_follow = true;
            state.log_unseen_lines = 0;
        }
        Action::Up => move_cursor(state, -1, rows.servers),
        Action::Down => move_cursor(state, 1, rows.servers),
        Action::PageUp => move_cursor(state, -row_delta(rows.servers), rows.servers),
        Action::PageDown => move_cursor(state, row_delta(rows.servers), rows.servers),
        Action::Home => set_pos(state, 0, rows.servers),
        Action::End => {
            if !state.catalog.projection.is_empty() {
                set_pos(state, state.catalog.projection.len() - 1, rows.servers);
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
                ensure_visible(state, pos, rows.servers);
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
    let next = wrap_index(cur, len, delta);
    set_pos(s, next, rows);
}

fn row_delta(rows: usize) -> isize {
    isize::try_from(rows).unwrap_or(isize::MAX)
}

fn move_log(s: &mut UiState, delta: isize, rows: usize) {
    let max = max_log_scroll(s.logs.len(), rows);
    if max == 0 {
        s.log_scroll = 0;
        s.log_follow = true;
        s.log_unseen_lines = 0;
        return;
    }
    let current = s.log_scroll.min(max);
    s.log_scroll = wrap_index(current, max + 1, delta);
    s.log_follow = s.log_scroll == 0;
    if s.log_follow {
        s.log_unseen_lines = 0;
    }
}

pub(crate) fn max_log_scroll(total: usize, rows: usize) -> usize {
    total.saturating_sub(rows.max(1).min(total))
}

fn wrap_index(current: usize, len: usize, delta: isize) -> usize {
    if len <= 1 {
        return 0;
    }
    let current = current.min(len - 1);
    let step = delta.unsigned_abs() % len;
    if step == 0 {
        return current;
    }
    if delta.is_negative() {
        if step <= current {
            current - step
        } else {
            len - (step - current)
        }
    } else {
        let remaining = len - current;
        if step >= remaining {
            step - remaining
        } else {
            current + step
        }
    }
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wrapped_index_cycles_both_directions() {
        assert_eq!(wrap_index(0, 10, -1), 9);
        assert_eq!(wrap_index(9, 10, 1), 0);
        assert_eq!(wrap_index(2, 10, -5), 7);
        assert_eq!(wrap_index(8, 10, 5), 3);
    }

    #[test]
    fn log_scroll_bound_matches_visible_window() {
        assert_eq!(max_log_scroll(100, 18), 82);
        assert_eq!(max_log_scroll(10, 18), 0);
        assert_eq!(max_log_scroll(0, 18), 0);
    }
}
