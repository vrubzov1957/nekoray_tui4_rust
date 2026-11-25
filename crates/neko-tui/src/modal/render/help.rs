//! The help screen: every binding in its context, scrolled by the window height.
//!
//! One family of `ModalState` arms, moved out of `modal::render` in iteration 100 (analysis stage
//! 2d). Shared geometry and helpers come from the parent module; the body of each arm is unchanged.

use super::super::{
    Constraint, HotkeyContext, Layout, Line, Margin, Modifier, Paragraph, Span, Style, Wrap,
    bindings, theme, wrapped_line_count,
};
use crate::state::{ModalState, UiState};
use ratatui::{Frame, layout::Rect, widgets::Block};

pub(crate) fn render(
    frame: &mut Frame,
    _state: &UiState,
    modal: &ModalState,
    area: Rect,
    block: Block,
    clamped_scroll: &mut Option<u16>,
) {
    match modal {
        ModalState::Help { scroll } => {
            let mut lines = Vec::new();
            for context in [
                HotkeyContext::Global,
                HotkeyContext::Servers,
                HotkeyContext::Runtime,
                HotkeyContext::Groups,
                HotkeyContext::Shuffle,
                HotkeyContext::Modal,
            ] {
                lines.push(Line::from(Span::styled(
                    format!(" {} ", context.title()),
                    Style::default()
                        .fg(theme::PURPLE)
                        .add_modifier(Modifier::BOLD),
                )));
                for b in bindings().filter(|b| b.context == context) {
                    lines.push(Line::from(vec![
                        Span::styled(
                            format!("{:>12}", b.key),
                            Style::default()
                                .fg(theme::BLUE)
                                .add_modifier(Modifier::BOLD),
                        ),
                        Span::raw("  "),
                        Span::raw(b.label),
                    ]));
                }
            }
            // The list is taller than the window, so it scrolls — and the hint that says so is a
            // **pinned footer**, the shape `GroupManager` and the `m` window already use. Folding it
            // into the scrolling text would let it ride off the bottom edge, which is the failure the
            // other two fixed.
            let hint = "\n ↑↓ / jk scroll · PgUp/PgDn page · Home/End · Esc close";
            let inner = area.inner(Margin {
                horizontal: 1,
                vertical: 1,
            });
            if inner.width == 0 || inner.height == 0 {
                return;
            }
            let footer_height =
                wrapped_line_count(hint, inner.width).min(inner.height.saturating_sub(1).max(1));
            let chunks = Layout::vertical([Constraint::Min(1), Constraint::Length(footer_height)])
                .split(inner);
            let view = chunks[0];
            // Measured the way the paragraph draws: one wrapped row per logical line, so a key row
            // whose label pushes it past the width counts as the two rows it occupies. A total that
            // ignored wrapping would stop the scroll a few rows short of the last context.
            let total = lines
                .iter()
                .map(|line| {
                    let text: String = line
                        .spans
                        .iter()
                        .map(|span| span.content.as_ref())
                        .collect();
                    wrapped_line_count(&text, view.width)
                })
                .fold(0u16, u16::saturating_add);
            // Clamped here and written back after the match, for the reason the `m` window's offset
            // is: the draw is the only place that knows the view height, and `End` stores a sentinel
            // rather than a maximum.
            let offset = (*scroll).min(total.saturating_sub(view.height));
            *clamped_scroll = Some(offset);
            frame.render_widget(block.title(" Help / hotkeys "), area);
            frame.render_widget(
                Paragraph::new(lines)
                    .wrap(Wrap { trim: false })
                    .scroll((offset, 0)),
                view,
            );
            frame.render_widget(Paragraph::new(hint).wrap(Wrap { trim: false }), chunks[1]);
        }
        _ => {}
    }
}
