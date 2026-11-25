// Tests extracted from `crates/neko-tui/src/modal/mod.rs` (lines 3538-3760) without changes.
// `use super::...` in this file still names the same parent module as before.

use super::render;
use crate::state::{ModalState, UiState, test_state};
use ratatui::{Terminal, backend::TestBackend};

const WIDTH: u16 = 120;
const HEIGHT: u16 = 40;

/// A list of `count` groups named `row00`, `row01`, … so a drawn row identifies its position.
fn long_group_list(count: usize) -> UiState {
    let mut state = test_state();
    state.groups = (0..count)
        .map(|i| neko_domain::GroupSummary {
            id: neko_domain::GroupId::new(),
            name: format!("row{i:02}"),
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
        })
        .collect();
    state
}

fn set_cursor(state: &mut UiState, index: usize) {
    match &mut state.modal {
        Some(ModalState::GroupManager { index: cursor, .. }) => *cursor = index,
        other => panic!("the group manager is open: {other:?}"),
    }
}

fn stored_scroll(state: &UiState) -> u16 {
    match &state.modal {
        Some(ModalState::GroupManager { scroll, .. }) => *scroll,
        other => panic!("the group manager is open: {other:?}"),
    }
}

/// Draw the modal and answer the whole window as text; the draw also writes the clamped offset
/// back into the modal, which is what the next press operates on.
fn draw_group_manager(state: &mut UiState) -> String {
    let mut terminal = Terminal::new(TestBackend::new(WIDTH, HEIGHT)).expect("a test terminal");
    terminal
        .draw(|frame| render(frame, state, None))
        .expect("draw the modal");
    let buffer = terminal.backend().buffer();
    (0..HEIGHT)
        .map(|y| {
            (0..WIDTH)
                .map(|x| buffer.cell((x, y)).map_or(" ", |cell| cell.symbol()))
                .collect::<String>()
        })
        .collect::<Vec<_>>()
        .join("\n")
}

#[test]
fn the_selected_row_is_a_full_width_highlight_with_a_white_name_and_yellow_count() {
    let mut state = test_state();
    state.groups = vec![neko_domain::GroupSummary {
        id: neko_domain::GroupId::new(),
        name: "cursor-group".to_owned(),
        kind: neko_domain::GroupKind::Manual,
        revision: 0,
        server_count: 7,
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
    }];
    state.modal = Some(ModalState::GroupManager {
        index: 0,
        scroll: 0,
        error: None,
    });
    let mut terminal = Terminal::new(TestBackend::new(WIDTH, HEIGHT)).expect("a test terminal");
    terminal
        .draw(|frame| render(frame, &mut state, None))
        .expect("draw the modal");
    let buffer = terminal.backend().buffer();
    let row_text = |y: u16| {
        (0..WIDTH)
            .map(|x| buffer.cell((x, y)).map_or(" ", |cell| cell.symbol()))
            .collect::<String>()
    };
    let y = (0..HEIGHT)
        .find(|&y| row_text(y).contains("cursor-group"))
        .expect("the group row is drawn");
    let text = row_text(y);
    // `find` answers a byte offset; the border glyph `│` is multi-byte, so the terminal column
    // is the number of characters before the match, not the byte index.
    let column = |needle: &str| -> u16 {
        let byte = text.find(needle).unwrap_or_else(|| panic!("{needle}"));
        u16::try_from(text[..byte].chars().count()).expect("fits")
    };
    let name_x = column("cursor-group");
    let count_x = column("7 srv");
    let kind_x = column("Manual");

    assert_eq!(
        buffer.cell((name_x, y)).map(|cell| cell.fg),
        Some(crate::theme::TEXT),
        "the name is the one white value"
    );
    assert_eq!(
        buffer.cell((count_x, y)).map(|cell| cell.fg),
        Some(crate::theme::YELLOW),
        "the server count itself is yellow"
    );
    assert_eq!(
        buffer.cell((kind_x, y)).map(|cell| cell.fg),
        Some(crate::theme::MUTED),
        "the kind is muted"
    );

    // The selection starts just inside the left border and runs to just inside the right one.
    let left = u16::try_from(
        text[..text.find('│').expect("the left border")]
            .chars()
            .count(),
    )
    .expect("fits");
    let right = u16::try_from(
        text[..text.rfind('│').expect("the right border")]
            .chars()
            .count(),
    )
    .expect("fits");
    assert!(right > left);
    for x in left + 1..right {
        assert_eq!(
            buffer.cell((x, y)).map(|cell| cell.bg),
            Some(crate::theme::SELECTION),
            "cell {x} of the selected row is inside the highlight: {text}"
        );
    }
}

/// `↑` inside an already-scrolled `G` list moves the cursor, not the list.
///
/// The report: with the cursor at the bottom and the window scrolled, pressing `↑` scrolled the
/// whole list and left the highlight on the last line. The stored offset is what lets the
/// highlight walk up inside the window; the draw only follows it when it reaches an edge.
/// Wrapping is part of the same contract: a jump from the first row to the last lands on the
/// last page, and the presses after it move the cursor up through that page normally.
#[test]
fn the_group_list_window_follows_the_cursor_only_at_its_edges() {
    // 60 rows in a ~23-line view: `scroll: 20` is a legal window that leaves rows below it.
    let mut state = long_group_list(60);
    state.modal = Some(ModalState::GroupManager {
        index: 25,
        scroll: 20,
        error: None,
    });

    let bottom = draw_group_manager(&mut state);
    assert!(
        bottom.contains("row20"),
        "the stored window still starts at row20: {bottom}"
    );
    assert!(
        !bottom.contains("row19"),
        "the row above the window is folded away: {bottom}"
    );

    // One `↑` from the bottom: the highlight moves up a row, the window does not move.
    set_cursor(&mut state, 24);
    let one_up = draw_group_manager(&mut state);
    assert!(
        one_up.contains("row20"),
        "the window did not scroll under the cursor: {one_up}"
    );
    assert!(
        !one_up.contains("row19"),
        "no row entered from the top edge: {one_up}"
    );
    assert_eq!(stored_scroll(&state), 20, "the stored offset is unchanged");

    // The cursor reaches the top visible row; the next `↑` scrolls by exactly one line.
    set_cursor(&mut state, 19);
    let two_up = draw_group_manager(&mut state);
    assert!(
        two_up.contains("row19"),
        "the cursor brought its own row into view: {two_up}"
    );
    assert_eq!(
        stored_scroll(&state),
        19,
        "the offset followed the cursor at the top edge"
    );

    // Wrapping from the first row to the last lands on the last page, not on an empty window.
    set_cursor(&mut state, 0);
    draw_group_manager(&mut state);
    assert_eq!(stored_scroll(&state), 0, "the first page is at zero");
    set_cursor(&mut state, 59);
    let wrapped = draw_group_manager(&mut state);
    assert!(
        wrapped.contains("row59"),
        "the last group is visible after the wrap: {wrapped}"
    );
    assert!(
        !wrapped.contains("row00"),
        "a wrap to the last row shows the last page: {wrapped}"
    );
}
