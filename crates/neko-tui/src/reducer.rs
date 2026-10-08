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
            let len = row_count(state);
            if len > 0 {
                set_pos(state, len - 1, rows.servers);
            }
        }
        Action::Graph => {
            state.graph = if state.effective_connection_count() == 0 {
                GraphMode::Off
            } else {
                match state.graph {
                    GraphMode::Off => GraphMode::Primary,
                    GraphMode::Primary => GraphMode::All,
                    GraphMode::All => GraphMode::Off,
                }
            };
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
                ensure_visible(&mut state.viewport_start, pos, rows.servers);
            }
        }
        Action::AddServers => {
            // Inside the `WARP` group the same key adds a **profile**, not a server: the group has no
            // server rows, and the modal the server arm opens would paste a URI into a catalogue that
            // has nowhere to put it. Routed here rather than in `perform_action` because neither arm
            // touches a backend — both open a modal (`ADR-0104`).
            #[cfg(feature = "warp")]
            if state.warp_view {
                open_warp_add(state, 0);
                return;
            }
            state.modal = Some(ModalState::AddServers {
                input: String::new(),
                source_kind: SourceKind::Manual,
                title: "Add servers · URI / config / URL / file path".into(),
            });
        }
        Action::Delete => {
            // `d` on a profile removes the row **and its secrets file**, which no re-add undoes — a
            // new profile registers a new key. The backend refuses two of these by itself (the legacy
            // `account.json` profile and the active one) and those come back as a notice; the modal is
            // for the third case, which nothing else would catch (`ADR-0104`).
            #[cfg(feature = "warp")]
            if state.warp_view {
                if let Some(profile) = state.warp_selected() {
                    state.modal = Some(ModalState::WarpRemoveConfirm {
                        id: profile.id.clone(),
                        name: profile.name.clone(),
                    });
                } else {
                    state.set_notice("no WARP profile under the cursor".to_owned());
                }
                return;
            }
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
                manager_index: None,
                error: None,
            });
        }
        Action::GroupManager => {
            // The modal's cursor is a position in the walk order, not a `groups` index: the sort
            // permutes the two, and the virtual entry shifts every position by one while it is
            // present. Opening on the index would put the cursor on a different group than the one
            // the table is showing, which is the first thing the user would press Enter on.
            state.modal = Some(ModalState::GroupManager {
                index: state.current_group_position().unwrap_or(0),
                error: None,
            });
        }
        Action::ProfileManager => {
            let index = state.profiles.iter().position(|p| p.active).unwrap_or(0);
            state.modal = Some(ModalState::ProfileManager { index });
        }
        _ => {}
    }
}

/// Open the `WARP` group's add modal (`ADR-0104`) on the arm `source` names: `0` generate, `1` import.
///
/// A free function rather than an inline literal at the two call sites (`a` in this file, `i` in
/// `app.rs`), because the two differ in exactly one field — a second literal would be a second place
/// for the default transport to drift out of step with this one.
///
/// The default transport is **`WireGuard`**, which is the measured one: iteration 35 established that
/// `WireGuard` through the bundled Xray engine tunnels here, and that MASQUE through `usque` does not
/// connect on this network at all. A modal that opened on the arm known not to work would be a
/// default the user has to undo before anything can succeed.
///
/// The rows start on the **source** row, which is the first question, and the terms are not a field
/// at all: the acceptance is the *action* — pressing create is what agrees to Cloudflare's rules, and
/// the modal says so in one line under the rows rather than asking for a tick that the user would
/// have to be told to give (handbook §11.4 is about *defaults*, and an explicit create is not one).
#[cfg(feature = "warp")]
pub(crate) fn open_warp_add(state: &mut UiState, source: u8) {
    state.modal = Some(ModalState::WarpAdd {
        source,
        transport: neko_domain::warp::WarpTunnelKind::WireGuard,
        path: String::new(),
        field: 0,
        error: None,
    });
}

fn move_cursor(s: &mut UiState, delta: isize, rows: usize) {
    let len = row_count(s);
    if len == 0 {
        return;
    }
    let next = wrap_index(cursor_pos(s), len, delta);
    set_pos(s, next, rows);
}

/// Where the cursor is, in the view the cursor is on.
///
/// A function rather than a chain of `if`s at the call site, because the `WARP` branch needs a
/// `cfg`-gated method and a `#[cfg]` cannot sit on one alternative of an `if`/`else` expression
/// (`ADR-0084`). The order matches [`row_count`]'s: `WARP`, then `Zapret`, then the server
/// projection.
fn cursor_pos(s: &UiState) -> usize {
    #[cfg(feature = "warp")]
    if s.warp_view {
        return s.warp_cursor_pos().unwrap_or(0);
    }
    if s.zapret_view {
        s.zapret_cursor_pos().unwrap_or(0)
    } else {
        s.catalog.cursor_pos(s.cursor_id).unwrap_or(0)
    }
}

/// How many rows the main table is showing: the `WARP` group's profiles, the `Zapret` view's
/// strategies, or the server projection. One function so every cursor rule below counts the table the
/// user is actually on — the three views have separate cursors and separate viewports, but one set of
/// key bindings.
///
/// The `WARP` branch is `cfg`-gated because `warp_profiles()` is: without the subsystem there is no
/// catalogue to count, and `warp_view` is a field that can never be set, so the branch is unreachable
/// there rather than merely unused.
fn row_count(s: &UiState) -> usize {
    #[cfg(feature = "warp")]
    if s.warp_view {
        return s.warp_profiles().len();
    }
    if s.zapret_view {
        s.zapret_strategies().len()
    } else {
        s.catalog.projection.len()
    }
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
    // The `WARP` cursor, and *its* viewport: the server cursor and its window are left alone so that
    // closing the group returns to exactly the row the user was on — the same property the `Zapret`
    // branch below has, and the reason the cursor is an id rather than a position (`ADR-0104`).
    #[cfg(feature = "warp")]
    if s.warp_view {
        s.warp_cursor = s.warp_row_at(pos).map(|profile| profile.id.clone());
        ensure_visible(&mut s.warp_viewport_start, pos, rows);
        return;
    }
    if s.zapret_view {
        // The strategy cursor, and *its* viewport: the server cursor and its window are left alone
        // so that leaving the view returns to exactly the row the user was on.
        s.zapret_cursor = s.zapret_row_at(pos).map(|strategy| strategy.id);
        ensure_visible(&mut s.zapret_viewport_start, pos, rows);
        return;
    }
    s.cursor_id = s.catalog.row_by_projection(pos).map(|r| r.id);
    ensure_visible(&mut s.viewport_start, pos, rows);
}
fn ensure_visible(viewport: &mut usize, pos: usize, rows: usize) {
    if pos < *viewport {
        *viewport = pos;
    } else if rows > 0 && pos >= *viewport + rows {
        *viewport = pos + 1 - rows;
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

#[cfg(test)]
mod zapret_view_cursor_tests {
    use super::*;
    use crate::state::{test_state, test_zapret_catalog};
    use neko_domain::ServerId;

    fn view_state() -> UiState {
        let mut state = test_state();
        state.zapret_catalog = test_zapret_catalog(&[("a", false), ("b", false), ("c", true)]);
        state.zapret_view = true;
        state.zapret_cursor = Some(state.zapret_strategies()[0].id);
        state.cursor_id = Some(ServerId::new());
        state
    }

    const ROWS: NavigationRows = NavigationRows { servers: 5, log: 5 };

    /// The two tables have two cursors: moving in the `Zapret` view must not move the server cursor
    /// that is parked underneath it, or leaving the view would silently change where the user was.
    #[test]
    fn the_view_moves_its_own_cursor_and_leaves_the_server_cursor_alone() {
        let mut state = view_state();
        let server_cursor = state.cursor_id;

        reduce_local(&mut state, Action::Down, ROWS);
        assert_eq!(state.zapret_cursor_pos(), Some(1));
        assert_eq!(state.cursor_id, server_cursor);

        reduce_local(&mut state, Action::Up, ROWS);
        assert_eq!(state.zapret_cursor_pos(), Some(0));

        reduce_local(&mut state, Action::Up, ROWS);
        assert_eq!(
            state.zapret_cursor_pos(),
            Some(2),
            "wraps, like the server table"
        );
        assert_eq!(state.cursor_id, server_cursor);
    }

    /// Home/End are bounded by the strategies, not by the server projection — which is empty here.
    #[test]
    fn home_and_end_are_bounded_by_the_strategies() {
        let mut state = view_state();
        reduce_local(&mut state, Action::End, ROWS);
        assert_eq!(state.zapret_cursor_pos(), Some(2));
        reduce_local(&mut state, Action::Home, ROWS);
        assert_eq!(state.zapret_cursor_pos(), Some(0));
        assert_eq!(state.zapret_viewport_start, 0);
    }

    /// Page keys count the same rows as the arrow keys.
    #[test]
    fn paging_counts_strategies() {
        let mut state = view_state();
        reduce_local(&mut state, Action::PageDown, ROWS);
        assert_eq!(state.zapret_cursor_pos(), Some(2));
        reduce_local(&mut state, Action::PageUp, ROWS);
        assert_eq!(state.zapret_cursor_pos(), Some(0));
    }

    /// The same bindings outside the view still drive the server table.
    #[test]
    fn the_server_table_keeps_its_own_cursor_outside_the_view() {
        let mut state = test_state();
        state.cursor_id = None;
        state.zapret_catalog = test_zapret_catalog(&[("a", false)]);
        reduce_local(&mut state, Action::Down, ROWS);
        assert_eq!(state.zapret_cursor_pos(), None, "no cursor is taken up");
        assert_eq!(state.zapret_viewport_start, 0);
    }

    /// A view with nothing in it must not panic or move anywhere: an empty catalog is the state a
    /// fresh install is in, and Enter then reports it rather than guessing.
    #[test]
    fn an_empty_view_has_nowhere_to_move() {
        let mut state = test_state();
        state.zapret_view = true;
        reduce_local(&mut state, Action::Down, ROWS);
        reduce_local(&mut state, Action::End, ROWS);
        assert_eq!(state.zapret_cursor, None);
    }
}

/// The `WARP` group's cursor (`ADR-0104`). The same three properties the `Zapret` view above is held
/// to, because it is the same machinery: a table of its own, a cursor of its own, a viewport of its
/// own, and one set of key bindings driving all of them.
#[cfg(all(test, feature = "warp"))]
mod warp_view_cursor_tests {
    use super::*;
    use crate::state::{test_state, test_warp_snapshot};
    use neko_domain::ServerId;

    fn view_state() -> UiState {
        let mut state = test_state();
        state.set_warp(test_warp_snapshot(&[
            ("a", "one"),
            ("b", "two"),
            ("c", "three"),
        ]));
        state.warp_group_shown = true;
        state.warp_view = true;
        state.warp_cursor = Some("a".to_owned());
        // A server cursor parked underneath, so that "the view moved its own" is observable rather
        // than assumed: without a value there, leaving the view would look the same either way.
        state.cursor_id = Some(ServerId::new());
        state
    }

    const ROWS: NavigationRows = NavigationRows { servers: 5, log: 5 };

    /// The two tables have two cursors: moving in the `WARP` group must not move the server cursor
    /// parked underneath it, or closing the group would silently change where the user was.
    #[test]
    fn the_view_moves_its_own_cursor_and_leaves_the_server_cursor_alone() {
        let mut state = view_state();
        let server_cursor = state.cursor_id;

        reduce_local(&mut state, Action::Down, ROWS);
        assert_eq!(state.warp_cursor.as_deref(), Some("b"));
        assert_eq!(state.cursor_id, server_cursor);

        reduce_local(&mut state, Action::Up, ROWS);
        assert_eq!(state.warp_cursor.as_deref(), Some("a"));

        reduce_local(&mut state, Action::Up, ROWS);
        assert_eq!(
            state.warp_cursor.as_deref(),
            Some("c"),
            "wraps, like the other two tables"
        );
        assert_eq!(state.cursor_id, server_cursor);
    }

    /// The row count is the **catalogue**, not the server projection. This is the assertion that
    /// catches the failure mode a shared counter has: `End` landing on the last server row instead of
    /// the last profile, which looks like a cursor that stopped short of the table's own bottom.
    #[test]
    fn home_and_end_are_bounded_by_the_profiles() {
        let mut state = view_state();
        reduce_local(&mut state, Action::End, ROWS);
        assert_eq!(state.warp_cursor.as_deref(), Some("c"));
        reduce_local(&mut state, Action::Home, ROWS);
        assert_eq!(state.warp_cursor.as_deref(), Some("a"));
        assert_eq!(state.warp_viewport_start, 0);
    }

    /// Page keys count the same rows as the arrow keys.
    #[test]
    fn paging_counts_profiles() {
        let mut state = view_state();
        reduce_local(&mut state, Action::PageDown, ROWS);
        assert_eq!(state.warp_cursor.as_deref(), Some("c"));
        reduce_local(&mut state, Action::PageUp, ROWS);
        assert_eq!(state.warp_cursor.as_deref(), Some("a"));
    }

    /// An empty catalogue must not panic or move anywhere: a machine that has never added a profile is
    /// the state a fresh install is in, and `Enter` then reports it rather than guessing.
    #[test]
    fn an_empty_group_has_nowhere_to_move() {
        let mut state = test_state();
        state.warp_group_shown = true;
        state.warp_view = true;
        reduce_local(&mut state, Action::Down, ROWS);
        reduce_local(&mut state, Action::End, ROWS);
        assert_eq!(state.warp_cursor, None);
    }

    /// Closing the group leaves the server table exactly where it was, which is the property that
    /// makes the group a *view*: no API call, no re-selection, and no visible jump.
    #[test]
    fn closing_the_group_returns_the_server_cursor_untouched() {
        let mut state = view_state();
        let server_cursor = state.cursor_id;
        reduce_local(&mut state, Action::Down, ROWS);
        state.warp_view = false;
        state.warp_group_shown = false;
        assert_eq!(state.cursor_id, server_cursor);
        assert_eq!(
            state.warp_cursor.as_deref(),
            Some("b"),
            "and the group's own cursor is kept, so reopening lands where it was left"
        );
    }
}
