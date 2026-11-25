//! The profile modals and the split-rule editor.
//!
//! One family of `ModalState` arms, moved out of `modal::render` in iteration 100 (analysis stage
//! 2d). Shared geometry and helpers come from the parent module; the body of each arm is unchanged.

use super::super::{
    Constraint, Layout, Line, Margin, Modifier, Paragraph, Span, Style, Text, Wrap, channel_of,
    fill_row, group_list_offset, profile_manager_rows, theme, wrapped_line_count,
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
        ModalState::ProfileManager {
            index,
            scroll,
            error,
        } => {
            let rows = profile_manager_rows(state, *index);
            let error_line = error
                .as_deref()
                .map_or(String::new(), |value| format!("\n! {value}"));
            let hint = format!(
                " * active · ↑↓ select · Enter apply · N new · e edit · D delete · Esc close{error_line}"
            );
            let inner = area.inner(Margin {
                horizontal: 1,
                vertical: 1,
            });
            if inner.width == 0 || inner.height == 0 {
                return;
            }
            let footer = format!("\n{hint}");
            let footer_height =
                wrapped_line_count(&footer, inner.width).min(inner.height.saturating_sub(2).max(1));
            let chunks = Layout::vertical([
                Constraint::Length(1),
                Constraint::Min(1),
                Constraint::Length(footer_height),
            ])
            .split(inner);
            frame.render_widget(block.title(" Router shuffling "), area);
            frame.render_widget(
                Paragraph::new(Line::from(Span::styled(
                    format!("   #  {:<22} {:<9} {}", "router", "inbound", "rules"),
                    Style::default().fg(theme::MUTED),
                ))),
                chunks[0],
            );
            let list = chunks[1];
            let line_counts: Vec<u16> = rows
                .iter()
                .map(|row| wrapped_line_count(row, list.width))
                .collect();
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
            let lines: Vec<Line> = rows.iter().map(|row| row.line(list.width)).collect();
            frame.render_widget(
                Paragraph::new(Text::from(lines))
                    .wrap(Wrap { trim: false })
                    .scroll((offset, 0)),
                list,
            );
            frame.render_widget(Paragraph::new(footer).wrap(Wrap { trim: false }), chunks[2]);
        }
        ModalState::ProfileEdit {
            profile_id,
            name,
            candidates,
            served,
            ports_index,
            rules,
            rules_index,
            section,
            field,
            scroll: _scroll,
            error,
        } => {
            let title = if profile_id.is_some() {
                " Router shuffling · settings "
            } else {
                " Router shuffling · new "
            };
            frame.render_widget(block.title(title), area);
            let inner = area.inner(Margin {
                horizontal: 1,
                vertical: 1,
            });
            if inner.width == 0 || inner.height == 0 {
                return;
            }
            let width = usize::from(inner.width);
            let live = state.listening_ports();
            let muted = Style::default().fg(theme::MUTED);
            let plain = Style::default().fg(theme::TEXT);
            let invert = Style::default()
                .bg(theme::SELECTION)
                .fg(theme::TEXT)
                .add_modifier(Modifier::BOLD);
            // Full-width rows, the WARP panel's cursor (`ADR-0217`): a `>` marker next to a value
            // says nothing about which row the arrows are about to change. The background is the
            // cursor.
            let row = |text: String, focused: bool, base: Style| {
                Line::from(Span::styled(
                    fill_row(text, width),
                    if focused {
                        invert
                    } else if *section == 0 {
                        base
                    } else {
                        muted
                    },
                ))
            };
            let footer = match *section {
                1 => " ↑↓ port · Space/Enter in/out · Esc back · Ctrl+Enter/F2 save".to_owned(),
                2 => {
                    " ↑↓ rule · Space on/off · a add · Enter edit · d delete · J/K order · Esc back"
                        .to_owned()
                }
                _ => " ↑↓ row · Enter open · Ctrl+Enter/F2 save · Esc back".to_owned(),
            };
            let footer = match error {
                Some(value) => format!("! {value}\n{footer}"),
                None => footer,
            };
            let footer_height = wrapped_line_count(&footer, inner.width).clamp(1, 4);
            let ports_visible = candidates.len().clamp(1, 6);
            let chunks = Layout::vertical([
                Constraint::Length(5),
                Constraint::Length(u16::try_from(ports_visible + 1).unwrap_or(7)),
                Constraint::Min(4),
                Constraint::Length(footer_height),
            ])
            .split(inner);

            // The form. `Inbound ports` and `Shuffle rules` are **doors**, drawn as rows of the same
            // cursor: `Enter` on one enters that table, and `Esc` there comes back to the same row
            // (`ADR-0247`). There is no mode and no default target: the whole router is this pair.
            let general = Text::from(vec![
                row(
                    format!(" Name           [ {name:<44} ]"),
                    *section == 0 && *field == 0,
                    plain,
                ),
                Line::from(""),
                row(
                    format!(
                        " Inbound ports  {} of {} · Enter to choose   rules apply to traffic arriving here",
                        served.len(),
                        candidates.len()
                    ),
                    *section == 0 && *field == 1,
                    if served.is_empty() {
                        Style::default().fg(theme::YELLOW)
                    } else {
                        plain
                    },
                ),
                row(
                    format!(
                        " Shuffle rules  {} rule{} · Enter to edit   match a domain, leave through another port",
                        rules.len(),
                        if rules.len() == 1 { "" } else { "s" }
                    ),
                    *section == 0 && *field == 2,
                    plain,
                ),
                row(
                    " Save           Ctrl+Enter / F2".to_owned(),
                    *section == 0 && *field == 3,
                    muted,
                ),
            ]);
            frame.render_widget(Paragraph::new(general), chunks[0]);

            // The inbound ports. A port the plan no longer offers is still listed (it is in
            // `served`), so a router that outlived a channel can be repaired rather than silently
            // losing a port.
            let ports_title = if *section == 1 {
                " Inbound ports · Space in/out · Esc back"
            } else {
                " Inbound ports"
            };
            let port_offset = ports_index
                .saturating_sub(ports_visible.saturating_sub(1))
                .min(candidates.len().saturating_sub(ports_visible));
            let mut port_lines = vec![Line::from(Span::styled(format!(" {ports_title}"), muted))];
            if candidates.is_empty() {
                port_lines.push(Line::from(Span::styled(
                    "   (no channels in the plan)",
                    muted,
                )));
            } else {
                for (position, port) in candidates
                    .iter()
                    .enumerate()
                    .skip(port_offset)
                    .take(ports_visible)
                {
                    let on = served.contains(port);
                    let focused = *section == 1 && position == *ports_index;
                    let channel = channel_of(state, *port).map_or_else(
                        || "not connected".to_owned(),
                        |(role, name)| format!("{role} · {name}"),
                    );
                    let listening = if live.contains(port) {
                        "listening"
                    } else {
                        "offline"
                    };
                    port_lines.push(Line::from(Span::styled(
                        fill_row(
                            format!(
                                "   [{}] :{port}  {channel:<34} {listening}",
                                if on { "x" } else { " " }
                            ),
                            width,
                        ),
                        if focused {
                            invert
                        } else if on {
                            Style::default().fg(theme::GREEN)
                        } else {
                            muted
                        },
                    )));
                }
            }
            frame.render_widget(Paragraph::new(port_lines), chunks[1]);

            // The shuffle table is always visible, in both sections: the user must be able to read
            // the rules while choosing ports (`ADR-0247`). Order is priority, and there is no
            // fallback row: a flow no rule matches keeps the channel it dialled.
            let table_title = " Shuffle rules · first match wins";
            let mut rule_lines = vec![
                Line::from(Span::styled(format!(" {table_title}"), muted)),
                Line::from(Span::styled(
                    format!(
                        "   #  {:<4} {:<28} → {:<7} on",
                        "match", "domain pattern", "target"
                    ),
                    muted,
                )),
            ];
            let visible = usize::from(chunks[2].height.saturating_sub(3)).max(1);
            let offset = rules_index
                .saturating_sub(visible.saturating_sub(1))
                .min(rules.len().saturating_sub(visible));
            *clamped_scroll = Some(u16::try_from(offset).unwrap_or(0));
            if rules.is_empty() {
                rule_lines.push(Line::from(Span::styled(
                    "   (no rules — every port keeps its own channel)",
                    muted,
                )));
            } else {
                for (position, rule) in rules.iter().enumerate().skip(offset).take(visible) {
                    let focused = *section == 2 && position == *rules_index;
                    // A target on an inbound port is a normal rule: it moves the **other**
                    // inbounds and keeps its own listener unchanged (`ADR-0247`). Only a port
                    // nothing listens on is marked.
                    let missing =
                        rule.enabled && !live.is_empty() && !live.contains(&rule.target_port);
                    let text = format!(
                        "   {:>2} {:<4} {:<28} → :{:<6} {}{}",
                        position + 1,
                        if rule.negate { "not" } else { "has" },
                        rule.value,
                        rule.target_port,
                        if rule.enabled { "x" } else { " " },
                        if missing { "  ! missing" } else { "" },
                    );
                    let style = if focused {
                        invert
                    } else if missing {
                        Style::default().fg(theme::RED)
                    } else if rule.enabled {
                        plain
                    } else {
                        muted
                    };
                    rule_lines.push(Line::from(Span::styled(
                        if focused { fill_row(text, width) } else { text },
                        style,
                    )));
                }
            }
            rule_lines.push(Line::from(Span::styled(
                "   no match → the port that was dialled keeps its own channel",
                muted,
            )));
            frame.render_widget(Paragraph::new(rule_lines), chunks[2]);
            frame.render_widget(Paragraph::new(footer).wrap(Wrap { trim: false }), chunks[3]);
        }
        ModalState::SplitRuleEdit {
            rule_id,
            value,
            negate,
            target_port,
            enabled,
            allowed,
            field,
            ..
        } => {
            let title = if rule_id.is_some() {
                " Shuffle rule · edit "
            } else {
                " Shuffle rule · new "
            };
            let field_style = |index: u8| {
                if *field == index {
                    Style::default()
                        .fg(theme::BLUE)
                        .add_modifier(Modifier::BOLD)
                } else {
                    Style::default().fg(theme::TEXT)
                }
            };
            let marker = |index: u8| if *field == index { ">" } else { " " };
            let target = if *target_port == 0 {
                "(no channel)".to_owned()
            } else {
                format!(":{}", target_port)
            };
            let mut lines = vec![Line::from(vec![
                Span::styled(format!("{} Condition  ", marker(0)), field_style(0)),
                Span::styled(
                    if *negate { "not" } else { "has" },
                    Style::default().fg(if *negate { theme::YELLOW } else { theme::GREEN }),
                ),
                Span::styled("  ←/→ · has / not", Style::default().fg(theme::MUTED)),
            ])];
            // `not` is the catch-all of the table: it matches every domain the earlier rules left
            // alone, so it belongs at the bottom (`ADR-0247`). Said only when it is chosen — the
            // `has` line stays one line wide.
            if *negate {
                lines.push(Line::from(Span::styled(
                    "    `not` matches every other domain — keep it last",
                    Style::default().fg(theme::MUTED),
                )));
            }
            lines.extend([
                Line::from(vec![
                    Span::styled(format!("{} Domain     ", marker(1)), field_style(1)),
                    Span::styled(value.clone(), Style::default().fg(theme::TEXT)),
                ]),
                Line::from(Span::styled(
                    "    yandex.ru · .yandex.ru · *.yandex.ru · ru · .ru · *.ru",
                    Style::default().fg(theme::MUTED),
                )),
                Line::from(vec![
                    Span::styled(format!("{} Target     ", marker(2)), field_style(2)),
                    Span::styled(target, Style::default().fg(theme::TEXT)),
                    Span::styled(
                        if allowed.is_empty() {
                            "  no channel in the plan — add one first"
                        } else {
                            "  ←/→ · any active channel"
                        },
                        Style::default().fg(if allowed.is_empty() {
                            theme::RED
                        } else {
                            theme::MUTED
                        }),
                    ),
                ]),
            ]);
            lines.push(Line::from(Span::styled(
                "    an inbound target moves the other inbounds; its own listener keeps its channel",
                Style::default().fg(theme::MUTED),
            )));
            lines.extend([
                Line::from(vec![
                    Span::styled(format!("{} Enabled    ", marker(3)), field_style(3)),
                    Span::styled(
                        if *enabled { "yes" } else { "no" },
                        Style::default().fg(if *enabled { theme::GREEN } else { theme::MUTED }),
                    ),
                    Span::styled("  Space", Style::default().fg(theme::MUTED)),
                ]),
                Line::from(""),
                Line::from(Span::styled(
                    " Tab field · ↑↓ field · Enter save · Esc back to settings",
                    Style::default().fg(theme::MUTED),
                )),
            ]);
            frame.render_widget(
                Paragraph::new(Text::from(lines)).block(block.title(title)),
                area,
            );
        }
        _ => {}
    }
}
