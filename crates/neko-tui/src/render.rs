use crate::{
    action::BINDINGS,
    layout, modal,
    state::{FocusPanel, GraphMode, UiState},
    table, theme,
};
use ratatui::{
    Frame,
    layout::{Constraint, Direction, Layout},
    style::{Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Borders, Paragraph, Wrap},
};

pub fn draw(frame: &mut Frame, state: &mut UiState) {
    let area = frame.area();
    frame.render_widget(
        Block::default().style(Style::default().bg(theme::BASE)),
        area,
    );
    if area.width < 80 || area.height < 24 {
        frame.render_widget(
            Paragraph::new(format!(
                "Terminal too small: {}x{}. Need at least 80x24. q quits, ? help.",
                area.width, area.height
            ))
            .style(Style::default().fg(theme::YELLOW))
            .block(Block::default().borders(Borders::ALL).title(" NekoTUI ")),
            area,
        );
        modal::render(frame, state);
        return;
    }
    let lay = layout::split(area);
    render_server_panel(frame, state, lay.server);
    render_log(frame, state, lay.log);
    render_footer(frame, state, lay.footer);
    modal::render(frame, state)
}
fn render_server_panel(frame: &mut Frame, state: &mut UiState, area: ratatui::layout::Rect) {
    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(1),
            Constraint::Length(1),
            Constraint::Length(1),
            Constraint::Min(5),
        ])
        .split(area);
    let running = !state.runtime.applied.connections.is_empty();
    let primary = state
        .runtime
        .applied
        .connections
        .iter()
        .find(|c| c.primary)
        .map(|c| c.socks_addr.to_string())
        .unwrap_or_else(|| "-".into());
    let title_style = if running {
        Style::default()
            .bg(theme::SURFACE)
            .fg(theme::GREEN)
            .add_modifier(Modifier::BOLD)
    } else {
        Style::default()
            .bg(theme::SURFACE)
            .fg(theme::PURPLE)
            .add_modifier(Modifier::BOLD)
    };
    frame.render_widget(
        Paragraph::new(Line::from(vec![
            Span::styled(" 🐱 NekoTUI — Proxy Servers ", title_style),
            Span::styled(
                if running {
                    " ● SOCKS ON  "
                } else {
                    " ○ IDLE  "
                },
                title_style,
            ),
            Span::styled(
                format!(
                    "{primary} | {} SOCKS | {} server(s)",
                    state.runtime.applied.connections.len(),
                    state.catalog.projection.len()
                ),
                title_style,
            ),
        ]))
        .style(title_style),
        chunks[0],
    );
    let group = state
        .current_group_index()
        .and_then(|i| state.groups.get(i));
    let group_text = group
        .map(|g| {
            format!(
                "G:{}  {}/{} · {} srv · P:{} · ↑{} ↓{}",
                g.name,
                state.current_group_index().unwrap_or(0) + 1,
                state.groups.len(),
                g.server_count,
                state
                    .profiles
                    .iter()
                    .find(|p| p.active)
                    .map_or("-", |p| p.name.as_str()),
                g.traffic_up_total,
                g.traffic_down_total
            )
        })
        .unwrap_or_else(|| "G:-".into());
    frame.render_widget(
        Paragraph::new(group_text).style(Style::default().bg(theme::MANTLE).fg(theme::TEXT)),
        chunks[1],
    );
    let toolbar = " [a] Add   [p] Paste   [e] Details   [l/L] Latency   [s/S] Speed   [x] Duplicates   [U] Refresh ";
    frame.render_widget(
        Paragraph::new(toolbar).style(Style::default().bg(theme::SURFACE).fg(theme::TEXT)),
        chunks[2],
    );
    let (table_widget, visible) = table::server_table(state, chunks[3]);
    state.rows_formatted_this_frame = visible.min(
        state
            .catalog
            .projection
            .len()
            .saturating_sub(state.viewport_start),
    );
    frame.render_widget(
        table_widget.block(
            Block::default()
                .borders(Borders::LEFT | Borders::RIGHT | Borders::BOTTOM)
                .border_style(Style::default().fg(if state.focus == FocusPanel::Servers {
                    theme::BLUE
                } else {
                    theme::BORDER
                })),
        ),
        chunks[3],
    );
}
fn render_log(frame: &mut Frame, state: &UiState, area: ratatui::layout::Rect) {
    let block = Block::default()
        .borders(Borders::ALL)
        .border_style(Style::default().fg(if state.focus == FocusPanel::Log {
            theme::BLUE
        } else {
            theme::BORDER
        }))
        .title(format!(" Log  {} lines ", state.logs.len()));
    let inner = block.inner(area);
    frame.render_widget(block, area);
    let graph_width = if state.graph != GraphMode::Off && inner.width > 90 {
        36
    } else {
        0
    };
    let chunks =
        Layout::horizontal([Constraint::Min(20), Constraint::Length(graph_width)]).split(inner);
    let height = usize::from(chunks[0].height);
    let start = state.logs.len().saturating_sub(height + state.log_scroll);
    let lines = state
        .logs
        .iter()
        .skip(start)
        .take(height)
        .map(|e| {
            let color = match e.level {
                neko_domain::LogLevel::Error | neko_domain::LogLevel::Critical => theme::RED,
                neko_domain::LogLevel::Warn => theme::YELLOW,
                neko_domain::LogLevel::Success => theme::GREEN,
                neko_domain::LogLevel::Subscription => theme::CYAN,
                _ => theme::MUTED,
            };
            Line::from(vec![
                Span::styled(format!("{:>6} ", e.seq), Style::default().fg(theme::MUTED)),
                Span::styled(&e.message, Style::default().fg(color)),
            ])
        })
        .collect::<Vec<_>>();
    frame.render_widget(Paragraph::new(lines).wrap(Wrap { trim: false }), chunks[0]);
    if graph_width > 0 {
        let title = match state.graph {
            GraphMode::Primary => " Primary traffic ",
            GraphMode::All => " All traffic ",
            GraphMode::Off => "",
        };
        let graph_lines = vec![
            Line::from("↑ 0 KB/s  ···············"),
            Line::from("              · ·  · ·"),
            Line::from("↓ 0 KB/s  ···············"),
        ];
        frame.render_widget(
            Paragraph::new(graph_lines)
                .style(Style::default().fg(theme::PURPLE))
                .block(Block::default().borders(Borders::LEFT).title(title)),
            chunks[1],
        );
    }
}
fn render_footer(frame: &mut Frame, state: &UiState, area: ratatui::layout::Rect) {
    let mut spans = Vec::new();
    for b in BINDINGS.iter().take(8) {
        spans.push(Span::styled(
            format!(" {} ", b.key),
            Style::default()
                .bg(theme::SURFACE)
                .fg(theme::BLUE)
                .add_modifier(Modifier::BOLD),
        ));
        spans.push(Span::styled(
            format!("{} ", b.label),
            Style::default().bg(theme::MANTLE).fg(theme::TEXT),
        ));
    }
    if let Some(msg) = &state.flash {
        spans.clear();
        spans.push(Span::styled(
            format!(" {msg}"),
            Style::default().bg(theme::MANTLE).fg(theme::YELLOW),
        ));
    }
    frame.render_widget(
        Paragraph::new(Line::from(spans)).style(Style::default().bg(theme::MANTLE)),
        area,
    )
}
