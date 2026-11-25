//! The group modals: create, edit, delete, close and the group manager.
//!
//! One family of `ModalState` arms, moved out of `modal::render` in iteration 100 (analysis stage
//! 2d). Shared geometry and helpers come from the parent module; the body of each arm is unchanged.

use super::super::{
    Constraint, Layout, Line, Margin, Paragraph, Text, Wrap, group_list_offset, group_manager_rows,
    wrapped_line_count,
};
use crate::state::{ModalState, UiState};
use ratatui::{Frame, layout::Rect, widgets::Block};

pub(crate) fn render(
    frame: &mut Frame,
    state: &UiState,
    modal: &ModalState,
    area: Rect,
    block: Block,
    clamped_scroll: &mut Option<u16>,
) {
    match modal {
        ModalState::NewGroup {
            name,
            subscription,
            url,
            field,
            error,
            manager_index,
            ..
        } => {
            let active = match *field {
                0 => "name",
                1 => "kind",
                _ => "url",
            };
            let error_line = error
                .as_deref()
                .map_or(String::new(), |value| format!("\n\nError: {value}"));
            let back = if manager_index.is_some() {
                "back to groups"
            } else {
                "cancel"
            };
            frame.render_widget(
                Paragraph::new(format!(
                    "{} Name: {name}\n{} Kind: {}\n{} URL: {}{}\n\nField: {active} · Tab/Shift+Tab switches · ←/→/Space toggles kind · Ctrl+Enter/F2 saves · Esc {back}{error_line}",
                    if *field == 0 { ">" } else { " " },
                    if *field == 1 { ">" } else { " " },
                    if *subscription { "subscription" } else { "manual" },
                    if *field == 2 { ">" } else { " " },
                    if *subscription { url.as_str() } else { "(disabled for manual group)" },
                    if *subscription && url.trim().is_empty() { "  [required]" } else { "" },
                ))
                .block(block.title(" New group "))
                .wrap(Wrap { trim: false }),
                area,
            );
        }
        ModalState::EditGroup {
            name,
            subscription,
            url,
            field,
            error,
            manager_index,
            ..
        } => {
            let active = match *field {
                0 => "name",
                1 => "kind",
                _ => "url",
            };
            let error_line = error
                .as_deref()
                .map_or(String::new(), |value| format!("\n\nError: {value}"));
            let back = if manager_index.is_some() {
                "back to groups"
            } else {
                "cancel"
            };
            frame.render_widget(
                Paragraph::new(format!(
                    "{} Name: {name}\n{} Kind: {}\n{} URL: {}{}\n\nField: {active} · Tab/Shift+Tab switches · ←/→/Space toggles kind · Ctrl+Enter/F2 saves · Esc {back}{error_line}",
                    if *field == 0 { ">" } else { " " },
                    if *field == 1 { ">" } else { " " },
                    if *subscription { "subscription" } else { "manual" },
                    if *field == 2 { ">" } else { " " },
                    if *subscription { url.as_str() } else { "(disabled for manual group)" },
                    if *subscription && url.trim().is_empty() { "  [required]" } else { "" },
                ))
                .block(block.title(" Edit group "))
                .wrap(Wrap { trim: false }),
                area,
            );
        }
        ModalState::GroupDeleteConfirm { name, error, .. } => {
            let error_line = error
                .as_deref()
                .map_or(String::new(), |value| format!("\n\nError: {value}"));
            frame.render_widget(
                Paragraph::new(format!(
                    "Delete group '{name}'?\n\nThis keeps the store/runtime invariants: the last group and an actively used group cannot be removed.\n\nEnter confirms · Esc returns to group manager{error_line}"
                ))
                .block(block.title(" Delete group "))
                .wrap(Wrap { trim: false }),
                area,
            );
        }
        ModalState::GroupDeleteRefused { title, body, .. } => frame.render_widget(
            Paragraph::new(body.as_str())
                .block(block.title(title.clone()))
                .wrap(Wrap { trim: false }),
            area,
        ),
        ModalState::GroupClose {
            group_id,
            name,
            cursor,
        } => {
            // A live group can be closed or merely hidden, and the difference is the whole point of
            // the question (`ADR-0252`): closing disconnects, hiding only takes the row away. The
            // `zapret` arm names the key that brings each back, because the reported defect was a
            // hidden group nobody could find again.
            let subject = if group_id.is_some() {
                format!("group '{name}'")
            } else {
                "the zapret tier".to_owned()
            };
            let marker = |row: u8| if *cursor == row { ">" } else { " " };
            let close = if group_id.is_some() {
                "Close the group and disconnect its nodes (and anything chained through them)"
            } else {
                "Stop the zapret tier"
            };
            let hide = if group_id.is_some() {
                "Hide only — keep connections running, `w` brings the group back"
            } else {
                "Hide only — keep packets steered, `z` brings the entry back"
            };
            frame.render_widget(
                Paragraph::new(format!(
                    "{subject} is live.\n\n{marker0} 1. {close}\n{marker1} 2. {hide}\n{marker2} 3. Cancel\n\nUp/Down select · Enter confirms · Esc cancels",
                    subject = subject,
                    marker0 = marker(0),
                    close = close,
                    marker1 = marker(1),
                    hide = hide,
                    marker2 = marker(2),
                ))
                .block(block.title(" Close live group? "))
                .wrap(Wrap { trim: false }),
                area,
            );
        }
        ModalState::GroupManager {
            index,
            scroll,
            error,
        } => {
            let rows = group_manager_rows(state, *index);
            let error_line = error
                .as_deref()
                .map_or(String::new(), |value| format!("\n\nError: {value}"));
            let hint = format!(
                "* current · ↑↓ select (wraps) · s sort · Shift+↑↓ / KJ reorder · Enter switch · N new · e edit · D delete · r reload · Esc close{error_line}"
            );
            // The hotkey hint has to stay pinned to the bottom of the modal. Folding it into the
            // same scrolling paragraph let it ride along with the row list and disappear off the
            // bottom edge as soon as the cursor moved down a list taller than the viewport — the
            // regression this restores. Splitting the modal into a scrolling row area plus a
            // fixed footer keeps the hints visible wherever the (now wrapping) selection sits.
            let inner = area.inner(Margin {
                horizontal: 1,
                vertical: 1,
            });
            if inner.width == 0 || inner.height == 0 {
                return;
            }
            let footer = format!("\n{hint}");
            // Keep at least one row for the list so the footer never swallows the whole body.
            let footer_height =
                wrapped_line_count(&footer, inner.width).min(inner.height.saturating_sub(1).max(1));
            let chunks = Layout::vertical([Constraint::Min(1), Constraint::Length(footer_height)])
                .split(inner);
            let list = chunks[0];
            let line_counts: Vec<u16> = if rows.is_empty() {
                vec![wrapped_line_count("(no groups)", list.width)]
            } else {
                rows.iter()
                    .map(|row| wrapped_line_count(row, list.width))
                    .collect()
            };
            let cursor_start = line_counts
                .iter()
                .take(*index)
                .fold(0u16, |acc, &n| acc.saturating_add(n));
            let cursor_height = line_counts.get(*index).copied().unwrap_or(1);
            let total_lines = line_counts
                .iter()
                .fold(0u16, |acc, &n| acc.saturating_add(n));
            let offset = group_list_offset(
                *scroll,
                cursor_start,
                cursor_height,
                list.height,
                total_lines,
            );
            *clamped_scroll = Some(offset);
            // The active sort is in the *title* rather than only in the flash: the flash expires, and
            // a list that is visibly in an order the user did not arrange needs to keep saying so.
            // `added` is the name for `GroupSort::Original` — "the order they were added in", which
            // is what it is until a group is dragged.
            frame.render_widget(
                block.title(format!(" Groups · sort: {} ", state.group_sort.label())),
                area,
            );
            if rows.is_empty() {
                frame.render_widget(
                    Paragraph::new("(no groups)").wrap(Wrap { trim: false }),
                    list,
                );
            } else {
                // The selected row carries its own background (see `GroupRow::line`), so there is no
                // `>` glyph to draw and no separate highlight pass to disagree with the content.
                let lines: Vec<Line> = rows.iter().map(|row| row.line(list.width)).collect();
                frame.render_widget(
                    Paragraph::new(Text::from(lines))
                        .wrap(Wrap { trim: false })
                        .scroll((offset, 0)),
                    list,
                );
            }
            frame.render_widget(Paragraph::new(footer).wrap(Wrap { trim: false }), chunks[1]);
        }
        _ => {}
    }
}
