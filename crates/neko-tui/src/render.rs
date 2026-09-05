use crate::{
    action::{Action, BINDINGS},
    effects, layout, modal,
    state::{FocusPanel, GraphMode, UiState},
    table, theme, traffic,
};
use ratatui::{
    Frame,
    layout::{Constraint, Direction, Layout, Rect},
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
    if state.effects_enabled {
        effects::render(frame, area, state.effects_tick);
    }
    modal::render(frame, state);
}

fn render_server_panel(frame: &mut Frame, state: &mut UiState, area: Rect) {
    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(1),
            Constraint::Length(1),
            Constraint::Length(1),
            Constraint::Min(5),
        ])
        .split(area);

    let tun = state.runtime.applied.slots.tun == neko_domain::RuntimeStatus::Running;
    let socks = !state.runtime.applied.connections.is_empty();
    let sys_proxy = state.status.system_proxy.status == neko_domain::SystemProxyStatus::Enabled;
    let (state_label, accent) = if tun {
        ("TUN", theme::PURPLE)
    } else if sys_proxy {
        ("SYSTEM", theme::PEACH)
    } else if socks {
        ("SOCKS", theme::GREEN)
    } else {
        ("IDLE", theme::MUTED)
    };
    let primary = state
        .runtime
        .applied
        .connections
        .iter()
        .find(|c| c.primary)
        .map(|c| c.socks_addr.to_string())
        .unwrap_or_else(|| "-".into());
    let aux = state
        .runtime
        .applied
        .connections
        .iter()
        .filter(|c| !c.primary)
        .count();
    let visible_start = state
        .catalog
        .cursor_pos(state.cursor_id)
        .map_or(0, |p| p + 1);
    frame.render_widget(
        Paragraph::new(header_line(
            chunks[0].width,
            state_label,
            accent,
            &primary,
            aux,
            visible_start,
            state.catalog.projection.len(),
            state,
        ))
        .style(Style::default().bg(theme::SURFACE)),
        chunks[0],
    );

    let group_text = state
        .current_group_index()
        .and_then(|i| state.groups.get(i))
        .map(|g| {
            let profile = state
                .profiles
                .iter()
                .find(|p| p.active)
                .map_or("-", |p| p.name.as_str());
            let source = state
                .current_subscription()
                .map_or("manual".to_owned(), |s| {
                    if let Some(err) = &s.last_error {
                        format!("sub:ERR {}", truncate(err, 20))
                    } else {
                        "subscription".into()
                    }
                });
            format!(
                " G:{}  {}/{} · {} srv · P:{} · {} · ↑{} ↓{} ",
                g.name,
                state.current_group_index().unwrap_or(0) + 1,
                state.groups.len(),
                g.server_count,
                profile,
                source,
                human_bytes(g.traffic_up_total),
                human_bytes(g.traffic_down_total)
            )
        })
        .unwrap_or_else(|| " G:- · no groups ".into());
    frame.render_widget(
        Paragraph::new(group_bar_line(
            chunks[1].width,
            group_text,
            state.current_subscription().is_some(),
        ))
        .style(Style::default().bg(theme::MANTLE).fg(theme::TEXT)),
        chunks[1],
    );

    let toolbar = button_line_from_registry(
        chunks[2].width,
        &[
            Action::AddServers,
            Action::Paste,
            Action::Edit,
            Action::Latency,
            Action::Speed,
            Action::Dedupe,
            Action::DropUnavailable,
            Action::RefreshSubscription,
            Action::GroupManager,
            Action::ProfileManager,
            Action::SystemProxy,
            Action::Tun,
            Action::Service,
        ],
    );
    frame.render_widget(
        Paragraph::new(toolbar).style(Style::default().bg(theme::BASE)),
        chunks[2],
    );

    let (table_widget, formatted) = table::server_table(state, chunks[3]);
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
    state.rows_formatted_this_frame = formatted;
}

fn header_line(
    width: u16,
    state_label: &str,
    accent: ratatui::style::Color,
    primary: &str,
    aux: usize,
    visible_start: usize,
    total: usize,
    state: &UiState,
) -> Line<'static> {
    let left = format!(
        " 🐱 NekoTUI — Proxy Servers  ● {state_label}  {primary} | {} SOCKS ({aux} AUX) | {visible_start}/{total} srv  [{:?}]",
        state.runtime.applied.connections.len(),
        state.mode,
    );
    let runtime_buttons = [
        (
            "o",
            "System SOCKS",
            state.status.system_proxy.status == neko_domain::SystemProxyStatus::Enabled,
        ),
        (
            "t",
            "TUN",
            state.runtime.applied.slots.tun == neko_domain::RuntimeStatus::Running,
        ),
        ("d", "Service", state.service.running),
    ];
    let mut right = String::new();
    for (key, label, _) in runtime_buttons {
        right.push_str(&format!("┤{key}├ {label} "));
    }
    let budget = usize::from(width);
    let left_width = unicode_width::UnicodeWidthStr::width(left.as_str());
    let right_width = unicode_width::UnicodeWidthStr::width(right.as_str());
    let show_right = left_width.saturating_add(right_width).saturating_add(1) <= budget;
    let pad = if show_right {
        budget.saturating_sub(left_width + right_width)
    } else {
        0
    };
    let mut spans = vec![Span::styled(
        left,
        Style::default()
            .bg(theme::SURFACE)
            .fg(accent)
            .add_modifier(Modifier::BOLD),
    )];
    if show_right {
        spans.push(Span::raw(" ".repeat(pad)));
        for (key, label, active) in runtime_buttons {
            let key_style = Style::default()
                .bg(theme::MANTLE)
                .fg(if active { theme::GREEN } else { theme::BLUE })
                .add_modifier(Modifier::BOLD);
            let label_style = Style::default().bg(theme::SURFACE).fg(if active {
                theme::GREEN
            } else {
                theme::TEXT
            });
            spans.push(Span::styled(format!("┤{key}├"), key_style));
            spans.push(Span::styled(format!(" {label} "), label_style));
        }
    }
    Line::from(spans)
}

fn group_bar_line(width: u16, left: String, subscription: bool) -> Line<'static> {
    let mut actions = vec![
        ("[", "prev"),
        ("]", "next"),
        ("G", "groups"),
        ("P", "profiles"),
        ("?", "help"),
    ];
    if subscription {
        actions.insert(2, ("U", "refresh"));
    }
    let right = actions
        .iter()
        .map(|(key, label)| format!("┤{key}├ {label} "))
        .collect::<String>();
    let budget = usize::from(width);
    let left_width = unicode_width::UnicodeWidthStr::width(left.as_str());
    let right_width = unicode_width::UnicodeWidthStr::width(right.as_str());
    let show_right = left_width.saturating_add(right_width).saturating_add(1) <= budget;
    let pad = if show_right {
        budget.saturating_sub(left_width + right_width)
    } else {
        0
    };
    let mut spans = vec![Span::styled(
        left,
        Style::default().bg(theme::MANTLE).fg(theme::TEXT),
    )];
    if show_right {
        spans.push(Span::raw(" ".repeat(pad)));
        for (key, label) in actions {
            spans.push(Span::styled(
                format!("┤{key}├"),
                Style::default()
                    .bg(theme::SURFACE)
                    .fg(theme::BLUE)
                    .add_modifier(Modifier::BOLD),
            ));
            spans.push(Span::styled(
                format!(" {label} "),
                Style::default().bg(theme::MANTLE).fg(theme::MUTED),
            ));
        }
    }
    Line::from(spans)
}

fn render_log(frame: &mut Frame, state: &UiState, area: Rect) {
    let follow = if state.log_follow { "follow" } else { "paused" };
    let block = Block::default()
        .borders(Borders::ALL)
        .border_style(Style::default().fg(if state.focus == FocusPanel::Log {
            theme::BLUE
        } else {
            theme::BORDER
        }))
        .title(format!(" Log  {} lines · {follow} ", state.logs.len()));
    let inner = block.inner(area);
    frame.render_widget(block, area);

    let graph_width = if state.graph != GraphMode::Off && inner.width >= 72 {
        (inner.width / 3).clamp(24, 44)
    } else {
        0
    };
    let chunks =
        Layout::horizontal([Constraint::Min(20), Constraint::Length(graph_width)]).split(inner);
    let height = usize::from(chunks[0].height);
    let log_scroll = state
        .log_scroll
        .min(crate::reducer::max_log_scroll(state.logs.len(), height));
    let end = state
        .logs
        .len()
        .saturating_sub(log_scroll)
        .min(state.logs.len());
    let start = end.saturating_sub(height);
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
                neko_domain::LogLevel::Event => theme::BLUE,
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
        let graph_inner_width = usize::from(chunks[1].width.saturating_sub(2));
        let graph_lines = traffic::render_lines(
            &state.traffic,
            state.graph,
            graph_inner_width,
            Style::default().fg(theme::PEACH),
            Style::default().fg(theme::PURPLE),
        );
        let title = match state.graph {
            GraphMode::Primary => " Traffic · Primary ",
            GraphMode::All => " Traffic · All ",
            GraphMode::Off => " Traffic ",
        };
        frame.render_widget(
            Paragraph::new(graph_lines).block(
                Block::default()
                    .borders(Borders::LEFT)
                    .border_style(Style::default().fg(theme::BORDER))
                    .title(title),
            ),
            chunks[1],
        );
    } else if state.graph != GraphMode::Off && inner.width >= 30 {
        let points = state.traffic.active(state.graph);
        if let Some(last) = points.back() {
            let text = format!(
                " ↑{} ↓{} ",
                traffic::format_rate(last.up_bps as f64),
                traffic::format_rate(last.down_bps as f64)
            );
            let width = u16::try_from(text.chars().count())
                .unwrap_or(0)
                .min(inner.width);
            let rect = Rect {
                x: inner.right().saturating_sub(width),
                y: inner.y,
                width,
                height: 1,
            };
            frame.render_widget(
                Paragraph::new(text).style(Style::default().fg(theme::PURPLE)),
                rect,
            );
        }
    }
}

fn render_footer(frame: &mut Frame, state: &UiState, area: Rect) {
    let mut spans = Vec::new();
    let mut used = 0usize;
    let budget = usize::from(area.width);
    for binding in BINDINGS.iter().filter(|b| b.footer) {
        let key = format!("┤{}├", binding.key);
        let label = format!(" {}  ", binding.label);
        let width = unicode_width::UnicodeWidthStr::width(key.as_str())
            + unicode_width::UnicodeWidthStr::width(label.as_str());
        if used.saturating_add(width) > budget {
            break;
        }
        spans.push(Span::styled(
            key,
            Style::default()
                .bg(theme::SURFACE)
                .fg(theme::BLUE)
                .add_modifier(Modifier::BOLD),
        ));
        spans.push(Span::styled(
            label,
            Style::default().bg(theme::MANTLE).fg(theme::TEXT),
        ));
        used = used.saturating_add(width);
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
    );
}

fn button_line_from_registry(width: u16, actions: &[Action]) -> Line<'static> {
    let mut spans = Vec::new();
    let mut used = 0usize;
    let budget = usize::from(width);
    for action in actions {
        let Some(binding) = BINDINGS.iter().find(|b| b.action == *action) else {
            continue;
        };
        let key = format!("┤{}├", binding.key);
        let label = format!(" {}  ", binding.label);
        let item_width = unicode_width::UnicodeWidthStr::width(key.as_str())
            + unicode_width::UnicodeWidthStr::width(label.as_str());
        if used.saturating_add(item_width) > budget {
            break;
        }
        spans.push(Span::styled(
            key,
            Style::default()
                .bg(theme::SURFACE)
                .fg(theme::BLUE)
                .add_modifier(Modifier::BOLD),
        ));
        spans.push(Span::styled(
            label,
            Style::default().bg(theme::BASE).fg(theme::TEXT),
        ));
        used = used.saturating_add(item_width);
    }
    Line::from(spans)
}
fn human_bytes(v: u64) -> String {
    if v >= 1_073_741_824 {
        format!("{:.1}G", v as f64 / 1_073_741_824.0)
    } else if v >= 1_048_576 {
        format!("{:.1}M", v as f64 / 1_048_576.0)
    } else if v >= 1024 {
        format!("{:.1}K", v as f64 / 1024.0)
    } else {
        format!("{v}B")
    }
}
fn truncate(value: &str, max: usize) -> String {
    if value.chars().count() <= max {
        value.into()
    } else {
        value
            .chars()
            .take(max.saturating_sub(1))
            .collect::<String>()
            + "…"
    }
}
