use crate::{
    action::Action,
    chain_view::ChainPrompt,
    layout::NavigationRows,
    state::{FocusPanel, GraphMode, ModalState, ServerSort, UiState},
};
use neko_domain::SourceKind;

pub fn reduce_local(state: &mut UiState, action: Action, rows: NavigationRows) {
    if state.modal.is_some() {
        if action == Action::Help {
            // Re-pressing `?` over the help screen leaves it where it is. The key means "show me the
            // keys", and jumping back to the top while the user is reading the bottom of a list that
            // only just became scrollable is the one thing it must not do; opening it from anywhere
            // else starts at the top.
            if !matches!(state.modal, Some(ModalState::Help { .. })) {
                state.modal = Some(ModalState::Help { scroll: 0 });
            }
        }
        return;
    }
    match action {
        Action::Help => state.modal = Some(ModalState::Help { scroll: 0 }),
        // `Shift+C` opens a confirmation and touches nothing (`§5.4`: the modal remembers the
        // *intent*, not a prepared command). The body is composed here, from the snapshot the press
        // was made against, so the text cannot change under the cursor while the modal is open; the
        // generation the confirmation will quote is read from the same snapshot by the confirm
        // handler. Routed here rather than in `perform_action` because nothing here reads or writes
        // the backend — the transaction belongs to the confirm.
        Action::Chain => {
            // `UI-1`: a restore replaces the whole plan, so turning the chain on or off while one is
            // running would be applied against a plan the transaction is about to replace. This key
            // only opens a confirmation — it is a **local** action — which is exactly why the guard
            // has to be here rather than in the shared refusal the backend keys go through.
            if state.layer_restore_running() {
                state.set_notice("a snapshot restore is in progress…".to_owned());
                return;
            }
            // The protocol lookup is the catalogue's, and it is read here because this is the caller
            // that has the catalogue. The view-model takes **facts** (`R8`) and which row runs which
            // protocol is one; only M-2's conditional QUIC line reads it.
            let prompt = {
                let protocols =
                    |id: neko_domain::ServerId| state.catalog.row(id).map(|row| row.protocol);
                ChainPrompt::for_press(&state.runtime, &protocols)
            };
            state.modal = Some(ModalState::Chain(prompt));
        }
        // `shift+m` — arm or disarm the third-level management mode (`ADR-0243`). Local, because
        // arming changes nothing: it records the channel and paints the chip. The **number** is the
        // gesture, and it is routed in `perform_action` because it calls the backend.
        Action::MegaChainControl => {
            if state.mega_control.is_some() {
                state.mega_control = None;
                state.set_flash(
                    "mega-chain management off · press shift+m to arm it again".to_owned(),
                );
                return;
            }
            if !state.runtime.chain.intent {
                state.modal = Some(ModalState::MegaWarning {
                    title: " Chain mode is off ".to_owned(),
                    body: "Third-level chains run through an AUX channel of a chain, so the mode \
                           needs chain mode first.\n\nPress `shift+c` to turn chain mode on, connect \
                           the primary and an AUX channel, then press `shift+m` on that AUX row."
                        .to_owned(),
                    hint: " Enter / Esc  close ".to_owned(),
                });
                return;
            }
            if !state.runtime.chain.applied {
                state.modal = Some(ModalState::MegaWarning {
                    title: " Chain mode is not running yet ".to_owned(),
                    body: "Chain mode is on as a plan, but nothing is applied: a third-level chain \
                           enters through a live AUX channel, and there is none yet.\n\nConnect the \
                           primary and an AUX channel (Enter and `+`), then press `shift+m` on that \
                           AUX row."
                        .to_owned(),
                    hint: " Enter / Esc  close ".to_owned(),
                });
                return;
            }
            if state.zapret_view {
                state.modal = Some(mega_arm_warning(
                    " The Zapret view has no AUX channel ",
                    "A strategy is not a channel a third level can enter through.\n\nPress `]` \
                     back to a server group, put the cursor on the connected AUX row, then press \
                     `shift+m`.",
                ));
                return;
            }
            let Some(id) = state.cursor_id else {
                state.modal = Some(mega_arm_warning(
                    " No server under the cursor ",
                    "Arming the mode names the AUX channel it enters through, and there is no row \
                     under the cursor to read one from.\n\nMove the cursor onto the connected AUX \
                     row of the chain, then press `shift+m`.",
                ));
                return;
            };
            if state.mega_parent_port(id).is_some() {
                state.modal = Some(mega_arm_warning(
                    " A third-level exit is not a channel ",
                    "This row is a third-level exit, so it has no AUX channel of its own.\n\nPut \
                     the cursor on the AUX row the exit enters through and press `shift+m` there.",
                ));
                return;
            }
            // The Primary is a channel, but not one a third level may enter through: a child enters
            // a *second-level* channel, and `+` on the Primary is refused by the model as well. Saying
            // "no AUX channel" here would send the user to a key that will not help.
            if state
                .primary_connection()
                .is_some_and(|connection| connection.server_id == id)
            {
                state.modal = Some(mega_arm_warning(
                    " The primary is not a channel ",
                    "A third-level chain enters through a second-level AUX channel, and the primary \
                     is one level above it.\n\nPress `+` or `shift+<n>` on this row while it is the \
                     primary to make an AUX channel, then press `shift+m` on that AUX row.",
                ));
                return;
            }
            let Some(port) = state.aux_channel_port(id) else {
                state.modal = Some(mega_arm_warning(
                    " This server has no AUX channel ",
                    "Only a connected AUX channel can carry a third-level chain.\n\nPress `+` or \
                     `shift+<n>` on this row to connect it as an AUX channel, then press `shift+m` \
                     again.",
                ));
                return;
            };
            state.mega_control = Some(crate::state::MegaControl { parent_port: port });
        }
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
            state.graph = if state.socks_channel_count() == 0 {
                GraphMode::Off
            } else {
                match state.graph {
                    GraphMode::Off => GraphMode::Primary,
                    GraphMode::Primary => GraphMode::Aux,
                    GraphMode::Aux => GraphMode::Zapret,
                    GraphMode::Zapret => GraphMode::All,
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
            // Inside the `WARP` group the same key asks for a **tunnel**, not a server: the group's
            // rows are the profiles' sidecars, so a pasted URI has nowhere to go that `Enter` would
            // ever dial. Routed here rather than in `perform_action` because neither arm touches a
            // backend — both open a modal (`ADR-0104`, `ADR-0112` decision 1).
            if state.in_warp_group() {
                open_warp_add(state);
                return;
            }
            state.modal = Some(ModalState::AddServers {
                input: String::new(),
                source_kind: SourceKind::Manual,
                title: "Add servers · URI / config / URL / file path".into(),
            });
        }
        Action::Delete => {
            // The ordinary delete, in the `WARP` group too (`ADR-0112`). A WARP node **is** a
            // `servers` row, so `d` means here what it means anywhere: the row goes, the profile does
            // not. That is §11.3's shape rather than a hole — the next connect heals a row the user
            // deleted — and it is the honest reading of "identical to an ordinary group". Removing the
            // profile itself (which takes its secrets file with it) remains a separate CLI operation:
            // `d` in this ordinary row list means exactly what it means in every other group.
            if let Some(server_id) = state.cursor_id {
                state.modal = Some(ModalState::ConfirmDelete { server_id });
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
                scroll: 0,
                error: None,
            });
        }
        Action::ProfileManager => {
            // Position `0` is the virtual `Off` entry (`ADR-0247`), so the active router is one past
            // its position in the stored list; a parked router opens with the cursor on `Off`.
            let index = if state.routing_off() {
                0
            } else {
                state
                    .profiles
                    .iter()
                    .position(|profile| profile.active)
                    .map_or(0, |position| position + 1)
            };
            state.modal = Some(ModalState::ProfileManager {
                index,
                scroll: 0,
                error: None,
            });
        }
        _ => {}
    }
}

/// The modal a failed `shift+m` raises (`ADR-0246`).
///
/// A warning rather than a footer notice, because every refusal names a prerequisite — chain mode,
/// an AUX row, the way out of the `Zapret` view — and a one-second line is not where a sequence of
/// keys belongs. `Enter` and `Esc` both close it; nothing is to be confirmed.
fn mega_arm_warning(title: &str, body: &str) -> ModalState {
    ModalState::MegaWarning {
        title: title.to_owned(),
        body: body.to_owned(),
        hint: " Enter / Esc  close ".to_owned(),
    }
}

/// Open the `WARP` group's add modal (`ADR-0104`) on the arm `source` names: `0` generate, `1` import.
///
/// A free function rather than an inline literal at the two call sites (`a` in this file, `i` in
/// `app.rs`), because the two differ in exactly one field — a second literal would be a second place
/// for the default transport to drift out of step with this one.
///
/// The default transport is **`WireGuard`**, which is the measured one: iteration 35 established that
/// `WireGuard` through the bundled Xray engine tunnels here, and the MASQUE engine of that time did
/// not connect on this network at all (MASQUE now rides the same Xray sidecar, `ADR-0203`). A modal
/// that opened on an arm not measured on this network would be a default the user has to undo before
/// anything can succeed.
///
/// The rows start on the **device** row, which is the first question, and the terms are not a field
/// at all: the acceptance is the *action* — pressing create is what agrees to Cloudflare's rules, and
/// the modal says so in one line under the rows rather than asking for a tick that the user would
/// have to be told to give (handbook §11.4 is about *defaults*, and an explicit create is not one).
pub(crate) fn open_warp_add(state: &mut UiState) {
    let seed = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(1, |elapsed| elapsed.as_nanos() as u64);
    state.modal = Some(ModalState::WarpAdd {
        source: crate::state::AcquisitionSource::Warp,
        proton: Box::new(crate::state::ProtonPanel::new()),
        transport: neko_domain::WarpTunnelKind::WireGuard,
        via: None,
        field: 0,
        error: None,
        section: 0,
        devices: Vec::new(),
        device_index: 0,
        devices_loaded: false,
        endpoints: Vec::new(),
        endpoints_for: None,
        endpoint_index: 0,
        bottom_row: 0,
        picking: false,
        busy: crate::state::WarpBusy::Idle,
        seed,
        round: 0,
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
/// One function so every cursor rule counts the table the user is actually on. The `Zapret` view has
/// a cursor of its own; everything else — a server group and, since `ADR-0112`, the `WARP` group —
/// walks the ordinary projection, which is what "the group is an ordinary group" means for the keys.
fn cursor_pos(s: &UiState) -> usize {
    if s.zapret_view {
        s.zapret_cursor_pos().unwrap_or(0)
    } else {
        s.catalog.cursor_pos(s.cursor_id).unwrap_or(0)
    }
}

/// How many rows the main table is showing: the `Zapret` view's strategies, or the server projection.
///
/// The `WARP` group is not a third case any more (`ADR-0112`): its nodes are `servers` rows, so they
/// are in the projection like every other group's.
fn row_count(s: &UiState) -> usize {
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

    /// `g` walks five modes, and the cycle is available when the only live channel is a zapret
    /// exit — the case the old two-mode cycle could not express at all.
    #[test]
    fn the_graph_cycles_through_all_four_scopes_and_an_exit_alone_can_open_it() {
        use neko_control::{ZapretExitRow, ZapretExitStatus};
        let mut state = test_state();
        state.zapret_exits = Some(ZapretExitStatus {
            runtime: Some("docker".to_owned()),
            daemon: true,
            image: "nekotui-zapret-exit:latest".to_owned(),
            image_present: true,
            exits: vec![ZapretExitRow {
                name: "nekotui-zapret-exit-2081".to_owned(),
                host_port: Some(2081),
                strategy: Some("general".to_owned()),
                engine: None,
                share_lan: false,
                running: true,
                probe: false,
                state: "Up 1 minute".to_owned(),
                lan_endpoint: None,
                lan_error: None,
            }],
            guidance: None,
        });
        for expected in [
            GraphMode::Primary,
            GraphMode::Aux,
            GraphMode::Zapret,
            GraphMode::All,
            GraphMode::Off,
        ] {
            reduce_local(&mut state, Action::Graph, ROWS);
            assert_eq!(state.graph, expected);
        }
        // The same key on a session with nothing live stays off rather than naming an empty scope.
        let mut idle = test_state();
        reduce_local(&mut idle, Action::Graph, ROWS);
        assert_eq!(idle.graph, GraphMode::Off);
    }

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

/// The keys the labelled group answers differently (`ADR-0117`).
///
/// The module that used to live here held the group's *own* cursor, its own viewport and its own row
/// count to three properties, because the group was a second table. Since the pivot there is no second
/// table: the group's nodes are `servers` rows and the ordinary cursor machinery drives them, so those
/// three properties are the ordinary ones and are asserted by the `Zapret` tests above plus
/// `server_table`'s own. What is left to assert is the **routing** — which of the remaining
/// differences a key reaches — because that is the part no other test would catch.
#[cfg(test)]
mod warp_group_key_tests {
    use super::*;
    use crate::state::test_state;
    use neko_domain::{GroupId, GroupKind, GroupSummary};

    /// A group with a name and a **label**. The label is what makes a group the WARP one, so the
    /// fixtures set it rather than writing the product's name into the row: a test that matched on
    /// the name would pass here and fail on a machine whose user renamed the group.
    fn group(name: &str, warp_label: bool) -> GroupSummary {
        GroupSummary {
            id: GroupId::new(),
            name: name.to_owned(),
            kind: GroupKind::Manual,
            revision: 0,
            server_count: 1,
            zapret_strategy_count: 0,
            traffic_up_total: 0,
            traffic_down_total: 0,
            last_update_at_ms: None,
            last_error: None,
            warp_label,
            last_test_at_ms: None,
            last_test_kind: None,
            subscription_valid: None,
            last_opened_at_ms: None,
        }
    }

    /// A state standing on the group named `name`, with a cursor on a row so the delete arm has a
    /// subject.
    fn standing_on(name: &str, warp_label: bool) -> UiState {
        let mut state = test_state();
        let rows = vec![group(name, warp_label), group("Other", false)];
        let id = rows[0].id;
        state.set_groups(rows);
        state.status.current_group_id = Some(id);
        state.cursor_id = Some(neko_domain::ServerId::new());
        state
    }

    /// `D1`: the **same** `a` key asks for a tunnel inside the group and a server outside it. Both
    /// halves are asserted together, because "`a` opens the WARP modal" is trivially satisfiable by
    /// opening it everywhere — and that would break every ordinary group.
    #[test]
    fn the_add_key_asks_for_a_tunnel_only_inside_the_group() {
        let mut inside = standing_on("Anything at all", true);
        reduce_local(&mut inside, Action::AddServers, ROWS);
        assert!(
            matches!(inside.modal, Some(ModalState::WarpAdd { .. })),
            "inside the labelled group `a` is the tunnel modal"
        );

        let mut outside = standing_on("Other", false);
        reduce_local(&mut outside, Action::AddServers, ROWS);
        assert!(
            matches!(outside.modal, Some(ModalState::AddServers { .. })),
            "outside it `a` is the ordinary add"
        );
    }

    /// `d` is the **ordinary** delete in the labelled group too. A node there is a `servers` row, so
    /// it opens the ordinary server confirmation and never reaches through the row to delete its
    /// source credentials.
    #[test]
    fn the_delete_key_is_the_ordinary_one_inside_the_group() {
        let mut state = standing_on("Anything at all", true);
        reduce_local(&mut state, Action::Delete, ROWS);
        assert!(
            matches!(state.modal, Some(ModalState::ConfirmDelete { .. })),
            "the row's own confirmation, not the profile's"
        );
    }

    /// The acquire modal is deliberately unavailable outside the labelled group; only the ordinary `a`
    /// handler selection rule matters, not whether anything has been acquired yet.
    #[test]
    fn tunnel_creation_is_scoped_by_the_selected_group() {
        let state = standing_on("Other", false);
        assert!(!state.in_warp_group());
    }

    /// A group merely **called** `WARP` is an ordinary group (`ADR-0117`).
    ///
    /// The name was the identity until this iteration, and a user who typed that word got the
    /// acquire modal without asking for it. The two halves are asserted together because either one
    /// alone is satisfiable by accident.
    #[test]
    fn a_group_merely_called_warp_is_ordinary() {
        let mut named_warp = standing_on("WARP", false);
        assert!(!named_warp.in_warp_group());
        reduce_local(&mut named_warp, Action::AddServers, ROWS);
        assert!(
            matches!(named_warp.modal, Some(ModalState::AddServers { .. })),
            "`a` is the ordinary add in a group that merely shares the name"
        );

        let labelled = standing_on("Custom", true);
        assert!(labelled.in_warp_group());
    }

    const ROWS: NavigationRows = NavigationRows { servers: 5, log: 5 };
}

/// `Shift+C` raises the chain confirmation, from the snapshot it was pressed against (handbook §5.4).
///
/// The press is a **local** action: it reads the snapshot and opens a modal, and it neither calls the
/// backend nor prepares a command — the modal remembers the intent and the confirm handler sends it.
/// These three tests are the whole of that contract.
#[cfg(test)]
mod chain_key_tests {
    use super::*;
    use crate::state::test_state;
    use neko_domain::{ChainSnapshot, ServerId};

    const ROWS: NavigationRows = NavigationRows { servers: 5, log: 5 };

    #[test]
    fn the_chain_key_raises_a_prompt_built_from_the_snapshot() {
        let mut state = test_state();
        reduce_local(&mut state, Action::Chain, ROWS);
        match state.modal {
            Some(ModalState::Chain(prompt)) => {
                assert!(prompt.enable, "chain is off, so the press asks to enable");
                assert_eq!(prompt.title, " Enable chain mode? ");
            }
            other => panic!("expected a chain prompt, got {other:?}"),
        }
    }

    /// The prompt follows the state it was pressed against, so the same key asks the other way once
    /// the chain is applied — and the text cannot change under the cursor afterwards, because it was
    /// composed here rather than at render time.
    #[test]
    fn the_prompt_follows_the_state_it_was_pressed_against() {
        let mut state = test_state();
        state.runtime.chain = ChainSnapshot {
            intent: true,
            applied: true,
            primary: Some(ServerId::new()),
            members: Vec::new(),
            mega: Vec::new(),
        };
        reduce_local(&mut state, Action::Chain, ROWS);
        match state.modal {
            Some(ModalState::Chain(prompt)) => assert!(!prompt.enable, "an applied chain disables"),
            other => panic!("expected a chain prompt, got {other:?}"),
        }
    }

    /// A modal already open swallows the key, like every other local action (`reduce_local`'s first
    /// guard): `Shift+C` must not replace the modal the user is reading.
    #[test]
    fn the_key_does_not_replace_an_open_modal() {
        let mut state = test_state();
        state.modal = Some(ModalState::Help { scroll: 0 });
        reduce_local(&mut state, Action::Chain, ROWS);
        assert!(
            matches!(state.modal, Some(ModalState::Help { .. })),
            "the help screen survived: {:?}",
            state.modal
        );
    }
}

/// `shift+m` — the mega-chain management mode (`ADR-0243`).
///
/// The mode is local state: arming changes no runtime fact, so its whole contract is "which row may
/// arm it, and what takes it away". These tests are that contract.
#[cfg(test)]
mod mega_key_tests {
    use super::*;
    use crate::state::{MegaControl, test_state};
    use neko_domain::{
        AppliedConnection, ChainSession, ChainSnapshot, DesiredRuntime, ProfileId, SecretString,
        ServerId,
    };

    const ROWS: NavigationRows = NavigationRows { servers: 5, log: 5 };

    /// A state holding an applied chain with one AUX channel on `2082`, and the cursor on it.
    fn armed_state() -> (UiState, ServerId) {
        let mut state = test_state();
        state.base_port = 2080;
        let primary = ServerId::new();
        let aux = ServerId::new();
        state.runtime.chain = ChainSnapshot {
            intent: true,
            applied: true,
            primary: Some(primary),
            members: Vec::new(),
            mega: Vec::new(),
        };
        state.runtime.applied.connections = vec![AppliedConnection {
            server_id: aux,
            socks_addr: "127.0.0.1:2082".parse().expect("a loopback address"),
            primary: false,
            share_lan: false,
        }];
        state.runtime.desired = Some(DesiredRuntime {
            generation: 2,
            profile_id: ProfileId::new(),
            socks_enabled: true,
            tun_enabled: false,
            tun_aux_port: None,
            connections: vec![neko_domain::RuntimeConnection {
                group_id: neko_domain::GroupId::new(),
                server_id: aux,
                profile_id: ProfileId::new(),
                socks_port: Some(2082),
                primary: false,
                share_lan: false,
                parent_port: None,
            }],
            chain: Some(ChainSession {
                port: 20_417,
                password: SecretString::new("session-secret"),
                generation: 2,
            }),
        });
        state.cursor_id = Some(aux);
        (state, aux)
    }

    /// The key arms on a connected AUX channel, and a second press leaves it. The channel — not the
    /// server — is what the mode names, which is what lets the node be replaced under it.
    #[test]
    fn the_key_arms_on_a_connected_aux_and_a_second_press_disarms() {
        let (mut state, _aux) = armed_state();
        reduce_local(&mut state, Action::MegaChainControl, ROWS);
        assert_eq!(state.mega_control, Some(MegaControl { parent_port: 2082 }));
        assert!(state.modal.is_none(), "arming opens nothing");

        reduce_local(&mut state, Action::MegaChainControl, ROWS);
        assert_eq!(state.mega_control, None);
    }

    /// Without chain mode the key is a **warning**, and it names the key that fixes it. No mode is
    /// entered, because a third level without a chain is a direct listener (`R2`).
    #[test]
    fn without_chain_mode_the_key_names_shift_c_and_arms_nothing() {
        let (mut state, _aux) = armed_state();
        state.runtime.chain = ChainSnapshot::default();
        reduce_local(&mut state, Action::MegaChainControl, ROWS);
        assert_eq!(state.mega_control, None);
        match &state.modal {
            Some(ModalState::MegaWarning { body, .. }) => {
                assert!(body.contains("shift+c"), "{body}");
            }
            other => panic!("expected the chain-mode warning, got {other:?}"),
        }
    }

    /// A plan that is not applied is not a chain: the mode says the chain is not running yet rather
    /// than pretending there is an entry to dial.
    #[test]
    fn a_plan_without_a_running_chain_does_not_arm() {
        let (mut state, _aux) = armed_state();
        state.runtime.chain.applied = false;
        reduce_local(&mut state, Action::MegaChainControl, ROWS);
        assert_eq!(state.mega_control, None);
        assert!(matches!(state.modal, Some(ModalState::MegaWarning { .. })));
    }

    /// A row with no channel cannot be a parent: arming needs an AUX row, and the warning is a
    /// **modal** naming how to make one (`ADR-0246`) — not a footer line that is gone before the
    /// three-key prerequisite can be read.
    #[test]
    fn a_row_without_a_channel_raises_a_modal_warning() {
        let (mut state, _aux) = armed_state();
        state.cursor_id = Some(ServerId::new());
        reduce_local(&mut state, Action::MegaChainControl, ROWS);
        assert_eq!(state.mega_control, None);
        match &state.modal {
            Some(ModalState::MegaWarning { title, body, .. }) => {
                assert!(title.contains("no AUX channel"), "{title}");
                assert!(body.contains("shift+<n>"), "{body}");
            }
            other => panic!("expected the arming warning, got {other:?}"),
        }
    }

    /// The `Zapret` view is not a channel, and the warning says how to get back to one.
    #[test]
    fn the_zapret_view_raises_a_modal_warning() {
        let (mut state, _aux) = armed_state();
        state.zapret_view = true;
        reduce_local(&mut state, Action::MegaChainControl, ROWS);
        assert_eq!(state.mega_control, None);
        match &state.modal {
            Some(ModalState::MegaWarning { body, .. }) => {
                assert!(body.contains("`]`"), "{body}");
            }
            other => panic!("expected the arming warning, got {other:?}"),
        }
    }

    /// A window does **not** leave the mode (`ADR-0246`): opening the help or a manager keeps the
    /// channel armed, and it is still armed when the window closes.
    #[test]
    fn a_modal_opening_keeps_the_mode_armed() {
        let (mut state, _aux) = armed_state();
        reduce_local(&mut state, Action::MegaChainControl, ROWS);
        assert!(state.mega_control.is_some());
        reduce_local(&mut state, Action::Help, ROWS);
        assert!(state.modal.is_some());
        assert_eq!(state.mega_control, Some(MegaControl { parent_port: 2082 }));
        state.modal = None;
        reduce_local(&mut state, Action::Down, ROWS);
        assert_eq!(state.mega_control, Some(MegaControl { parent_port: 2082 }));
    }
}
