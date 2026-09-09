use crate::{
    action::{Action, BINDINGS},
    effects, layout, modal,
    state::{FlashSeverity, FocusPanel, GraphMode, UiState},
    table, theme, traffic,
};
use neko_domain::{OperationKind, OperationState};
use ratatui::{
    Frame,
    layout::{Constraint, Direction, Layout, Rect},
    style::{Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Borders, Clear, Paragraph},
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

    let visible_start = state
        .catalog
        .cursor_pos(state.cursor_id)
        .map_or(0, |position| position + 1);
    let (header, header_bg) = header_line(
        chunks[0].width,
        visible_start,
        state.catalog.projection.len(),
        state,
    );
    frame.render_widget(
        Paragraph::new(header).style(Style::default().bg(header_bg).fg(theme::HEADER_TEXT)),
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
        state,
        &[
            Action::AddServers,
            Action::Paste,
            Action::Details,
            Action::Latency,
            Action::Speed,
            Action::Dedupe,
            Action::DropUnavailable,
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
    visible_start: usize,
    total: usize,
    state: &UiState,
) -> (Line<'static>, ratatui::style::Color) {
    // Effective header state follows the Go reference and handbook §15.7. Persisted/applied
    // intent alone never paints the UI as connected: a plane must also be observed ready.
    let (state_marker, state_label, accent, background) = if state.tun_active() {
        ("●", "TUN", theme::RED, theme::HEADER_TUN_SURFACE)
    } else if state.system_proxy_active() {
        ("●", "SYSTEM", theme::BLUE, theme::HEADER_SYSTEM_SURFACE)
    } else if state.primary_active() {
        ("●", "SOCKS", theme::GREEN, theme::HEADER_SOCKS_SURFACE)
    } else if state.selected_id.is_some() {
        (
            "◆",
            "SERVER SELECTED",
            theme::BLUE,
            theme::HEADER_IDLE_SURFACE,
        )
    } else {
        (
            "○",
            "RUNTIME OFF",
            theme::HEADER_MUTED,
            theme::HEADER_IDLE_SURFACE,
        )
    };
    let primary = state
        .primary_connection()
        .map(|connection| connection.socks_addr.to_string())
        .unwrap_or_else(|| "-".into());
    let aux = state
        .runtime
        .applied
        .connections
        .iter()
        .filter(|connection| {
            !connection.primary && state.effective_connection(connection.server_id).is_some()
        })
        .count();
    let connection_count = state.effective_connection_count();
    let detail = if state.primary_active() {
        format!("  {primary} | {connection_count} SOCKS ({aux} AUX)")
    } else if state.selected_id.is_some() {
        "  runtime off".to_owned()
    } else {
        String::new()
    };
    let mut left = format!(
        " 🐱 NekoTUI — Proxy Servers  {state_marker} {state_label}{detail} | {visible_start}/{total} srv  [{:?}]",
        state.mode,
    );
    let mut runtime_buttons = vec![
        (
            "o",
            "System SOCKS".to_owned(),
            state.system_proxy_active(),
            theme::BLUE,
        ),
        ("t", "TUN".to_owned(), state.tun_active(), theme::RED),
        (
            "d",
            if state.service.installed {
                "Service: [installed]".to_owned()
            } else {
                "Service: [not installed]".to_owned()
            },
            state.service.installed,
            theme::GREEN,
        ),
    ];
    if state.service.installed {
        runtime_buttons.push((
            "b",
            match state.mode {
                neko_domain::BackendMode::Embedded => "Engine: Temporary".to_owned(),
                neko_domain::BackendMode::Daemon => "Engine: Background".to_owned(),
            },
            true,
            if state.mode == neko_domain::BackendMode::Daemon {
                theme::GREEN
            } else {
                theme::BLUE
            },
        ));
    }
    let mut right = String::new();
    for (key, label, _, _) in &runtime_buttons {
        right.push_str(&format!("┤{key}├ {label} "));
    }
    let budget = usize::from(width);
    let right_width = unicode_width::UnicodeWidthStr::width(right.as_str());
    // The service/engine controls are state, not decoration. Prefer truncating the descriptive
    // left side over making the right-side virtual buttons disappear on ordinary 120–160 col
    // terminals. Extremely narrow terminals still fall back to the global minimum-size guard.
    let show_right = right_width < budget;
    if show_right {
        let max_left = budget.saturating_sub(right_width.saturating_add(1));
        if unicode_width::UnicodeWidthStr::width(left.as_str()) > max_left {
            left = truncate(&left, max_left);
        }
    }
    let left_width = unicode_width::UnicodeWidthStr::width(left.as_str());
    let pad = if show_right {
        budget.saturating_sub(left_width + right_width)
    } else {
        budget.saturating_sub(left_width)
    };
    let mut spans = vec![Span::styled(
        left,
        Style::default()
            .bg(background)
            .fg(accent)
            .add_modifier(Modifier::BOLD),
    )];
    spans.push(Span::styled(
        " ".repeat(pad),
        Style::default().bg(background).fg(theme::HEADER_TEXT),
    ));
    if show_right {
        for (key, label, active, active_color) in runtime_buttons {
            let key_style = Style::default()
                .bg(background)
                .fg(if active {
                    active_color
                } else {
                    theme::HEADER_MUTED
                })
                .add_modifier(Modifier::BOLD);
            let label_style = Style::default().bg(background).fg(if active {
                active_color
            } else {
                theme::HEADER_TEXT
            });
            spans.push(Span::styled(format!("┤{key}├"), key_style));
            spans.push(Span::styled(format!(" {label} "), label_style));
        }
    }
    (Line::from(spans), background)
}

fn group_bar_line(width: u16, mut left: String, subscription: bool) -> Line<'static> {
    let mut actions = vec![
        ("[", "prev"),
        ("]", "next"),
        ("G", "groups"),
        ("P", "profiles"),
        ("N", "new"),
        ("R", "refresh all"),
        ("?", "help"),
    ];
    if subscription {
        actions.insert(2, ("U", "refresh"));
    }
    let budget = usize::from(width);
    if unicode_width::UnicodeWidthStr::width(left.as_str()) > budget {
        left = truncate(&left, budget);
    }
    let left_width = unicode_width::UnicodeWidthStr::width(left.as_str());

    // Handbook §15.8: collapse low-priority right-side hints one by one instead of making the
    // whole action strip disappear. The left group/profile/source state remains authoritative.
    while actions.len() > 2 {
        let right_width = actions
            .iter()
            .map(|(key, label)| {
                unicode_width::UnicodeWidthStr::width(format!("┤{key}├ {label} ").as_str())
            })
            .sum::<usize>();
        if left_width.saturating_add(right_width).saturating_add(1) <= budget {
            break;
        }
        actions.pop();
    }

    let right_width = actions
        .iter()
        .map(|(key, label)| {
            unicode_width::UnicodeWidthStr::width(format!("┤{key}├ {label} ").as_str())
        })
        .sum::<usize>();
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
    let title = if state.log_follow {
        format!(" 📋 Log  {} lines · follow ", state.logs.len())
    } else if state.log_unseen_lines > 0 {
        format!(
            " 📋 Log  {} lines · PAUSED +{} · End: follow ",
            state.logs.len(),
            state.log_unseen_lines
        )
    } else {
        format!(
            " 📋 Log  {} lines · PAUSED · End: follow ",
            state.logs.len()
        )
    };
    let block = Block::default()
        .borders(Borders::ALL)
        .border_style(Style::default().fg(if state.focus == FocusPanel::Log {
            theme::BLUE
        } else {
            theme::BORDER
        }))
        .title(title);
    let inner = block.inner(area);
    frame.render_widget(block, area);

    // The log keeps its full geometry regardless of graph mode. The graph is a bounded overlay in
    // the upper-right corner, matching the Go reference without forcing log reflow on every traffic
    // sample or when the user toggles telemetry.
    let height = usize::from(inner.height);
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
        .map(|entry| {
            let (marker, color, bold) = match entry.level {
                neko_domain::LogLevel::Critical => ("✗", theme::RED, true),
                neko_domain::LogLevel::Error => ("✗", theme::RED, false),
                neko_domain::LogLevel::Warn => ("!", theme::YELLOW, false),
                neko_domain::LogLevel::Event => ("▶", theme::BLUE, false),
                neko_domain::LogLevel::Success => ("✓", theme::GREEN, false),
                neko_domain::LogLevel::Subscription => ("↻", theme::CYAN, false),
                neko_domain::LogLevel::Debug => ("·", theme::MUTED, false),
                neko_domain::LogLevel::Info => ("·", theme::TEXT, false),
            };
            let mut message_style = Style::default().fg(color);
            if bold {
                message_style = message_style.add_modifier(Modifier::BOLD);
            }
            Line::from(vec![
                Span::styled(
                    format!("{} ", format_log_clock(entry.at_ms)),
                    Style::default().fg(theme::MUTED),
                ),
                Span::styled(format!("{marker} "), Style::default().fg(color)),
                Span::styled(entry.message.as_str(), message_style),
            ])
        })
        .collect::<Vec<_>>();
    // Intentionally no Wrap: one event occupies exactly one viewport row, matching the Go TUI.
    // Ratatui clips long lines to the panel width instead of corrupting vertical scroll geometry.
    frame.render_widget(Paragraph::new(lines), inner);

    let graph_visible = state.effective_connection_count() > 0 && state.graph != GraphMode::Off;
    if graph_visible && inner.width >= 72 && inner.height >= 4 {
        // Match the reference chart density: up to 48 braille cells, two committed one-second
        // samples per cell. The extra cell is only the left divider, not part of the timeline.
        let graph_content_width = (inner.width / 3).clamp(18, 48);
        let graph_width = graph_content_width.saturating_add(1).min(inner.width);
        let graph_rect = Rect {
            x: inner.right().saturating_sub(graph_width),
            y: inner.y,
            width: graph_width,
            height: inner.height.min(4),
        };
        let has_aux = state.runtime.applied.connections.iter().any(|connection| {
            !connection.primary && state.effective_connection(connection.server_id).is_some()
        });
        let connection = state
            .traffic_connection
            .as_ref()
            .map(|meta| traffic::ConnectionLabel {
                endpoint: &meta.endpoint,
                country: meta.country.as_deref(),
                city: meta.city.as_deref(),
                group: Some(meta.group_label.as_str()),
            });
        let graph_lines = traffic::render_lines(
            &state.traffic,
            state.graph,
            usize::from(graph_content_width),
            has_aux,
            connection,
            Style::default().fg(theme::PEACH),
            Style::default().fg(theme::PURPLE),
        );
        frame.render_widget(Clear, graph_rect);
        frame.render_widget(
            Paragraph::new(graph_lines)
                .style(Style::default().bg(theme::MANTLE))
                .block(
                    Block::default()
                        .borders(Borders::LEFT)
                        .border_style(Style::default().fg(theme::BORDER))
                        .style(Style::default().bg(theme::MANTLE)),
                ),
            graph_rect,
        );
    } else if graph_visible && inner.width >= 30 {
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
            frame.render_widget(Clear, rect);
            frame.render_widget(
                Paragraph::new(text).style(Style::default().bg(theme::MANTLE).fg(theme::PURPLE)),
                rect,
            );
        }
    }
}

fn format_log_clock(at_ms: i64) -> String {
    let day_ms = 86_400_000i64;
    let seconds = at_ms.rem_euclid(day_ms) / 1000;
    format!(
        "{:02}:{:02}:{:02}",
        seconds / 3600,
        (seconds / 60) % 60,
        seconds % 60
    )
}

fn render_footer(frame: &mut Frame, state: &UiState, area: Rect) {
    let mut active_tests = state
        .status
        .operations
        .iter()
        .rev()
        .filter(|operation| {
            matches!(
                operation.state,
                OperationState::Pending | OperationState::Running
            ) && matches!(
                operation.kind,
                OperationKind::LatencyTest | OperationKind::SpeedTest
            )
        })
        .take(2)
        .peekable();

    if active_tests.peek().is_some() {
        let mut spans = Vec::new();
        let mut used = 0usize;
        let budget = usize::from(area.width);
        for operation in active_tests {
            let kind = match operation.kind {
                OperationKind::LatencyTest => "latency",
                OperationKind::SpeedTest => "speed",
                _ => "test",
            };
            let total = operation
                .total
                .map_or_else(|| "?".to_owned(), |value| value.to_string());
            let progress = operation.test_progress.unwrap_or_default();
            let prefix = format!(" {kind} {}/{total} · ", operation.completed);
            let light = format!("light {}", progress.reachable);
            let full = format!(" · full {}", progress.available);
            let suffix = "  ";
            let item_width = unicode_width::UnicodeWidthStr::width(prefix.as_str())
                + unicode_width::UnicodeWidthStr::width(light.as_str())
                + unicode_width::UnicodeWidthStr::width(full.as_str())
                + suffix.len();
            if used.saturating_add(item_width) > budget {
                break;
            }
            spans.push(Span::styled(
                prefix,
                Style::default().bg(theme::MANTLE).fg(theme::TEXT),
            ));
            spans.push(Span::styled(
                light,
                Style::default()
                    .bg(theme::MANTLE)
                    .fg(theme::BLUE)
                    .add_modifier(Modifier::BOLD),
            ));
            spans.push(Span::styled(
                full,
                Style::default()
                    .bg(theme::MANTLE)
                    .fg(theme::GREEN)
                    .add_modifier(Modifier::BOLD),
            ));
            spans.push(Span::raw(suffix));
            used = used.saturating_add(item_width);
        }
        frame.render_widget(
            Paragraph::new(Line::from(spans)).style(Style::default().bg(theme::MANTLE)),
            area,
        );
        return;
    }

    if let Some(msg) = &state.flash {
        let color = match state.flash_severity {
            FlashSeverity::Neutral => theme::MUTED,
            FlashSeverity::Success => theme::GREEN,
            FlashSeverity::Error => theme::RED,
        };
        frame.render_widget(
            Paragraph::new(Line::from(vec![Span::styled(
                format!(" {msg}"),
                Style::default().bg(theme::MANTLE).fg(color),
            )]))
            .style(Style::default().bg(theme::MANTLE)),
            area,
        );
        return;
    }

    let mut spans = Vec::new();
    let mut used = 0usize;
    let budget = usize::from(area.width);
    let version = format!(
        " sing-box {} · xray {} ",
        state
            .status
            .info
            .sing_box_version
            .as_deref()
            .unwrap_or("unresolved"),
        state
            .status
            .info
            .xray_version
            .as_deref()
            .unwrap_or("unresolved")
    );
    let version_width = unicode_width::UnicodeWidthStr::width(version.as_str());
    let left_budget = budget.saturating_sub(version_width.saturating_add(1));
    for binding in BINDINGS.iter().filter(|b| b.footer) {
        let key = format!("┤{}├", binding.key);
        let label = format!(" {}  ", binding.label);
        let width = unicode_width::UnicodeWidthStr::width(key.as_str())
            + unicode_width::UnicodeWidthStr::width(label.as_str());
        if used.saturating_add(width) > left_budget {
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
    if version_width <= budget {
        spans.push(Span::styled(
            " ".repeat(budget.saturating_sub(used + version_width)),
            Style::default().bg(theme::MANTLE),
        ));
        spans.push(Span::styled(
            version,
            Style::default().bg(theme::MANTLE).fg(theme::MUTED),
        ));
    }
    frame.render_widget(
        Paragraph::new(Line::from(spans)).style(Style::default().bg(theme::MANTLE)),
        area,
    );
}

fn button_line_from_registry(width: u16, state: &UiState, actions: &[Action]) -> Line<'static> {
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
        let active = test_operation_active(state, *action);
        let key_style = if active {
            Style::default()
                .bg(theme::BLUE)
                .fg(theme::BASE)
                .add_modifier(Modifier::BOLD)
        } else {
            Style::default()
                .bg(theme::SURFACE)
                .fg(theme::BLUE)
                .add_modifier(Modifier::BOLD)
        };
        let label_style = if active {
            Style::default()
                .bg(theme::SURFACE)
                .fg(theme::BLUE)
                .add_modifier(Modifier::BOLD)
        } else {
            Style::default().bg(theme::BASE).fg(theme::TEXT)
        };
        spans.push(Span::styled(key, key_style));
        spans.push(Span::styled(label, label_style));
        used = used.saturating_add(item_width);
    }
    Line::from(spans)
}
fn test_operation_active(state: &UiState, action: Action) -> bool {
    let current_group_scope = state
        .status
        .current_group_id
        .map(|id| format!("group:{id}"));
    state.status.operations.iter().any(|operation| {
        if !matches!(
            operation.state,
            OperationState::Pending | OperationState::Running
        ) {
            return false;
        }
        match action {
            Action::Latency => {
                operation.kind == OperationKind::LatencyTest
                    && operation.scope.as_deref() == current_group_scope.as_deref()
            }
            Action::LatencyAll => {
                operation.kind == OperationKind::LatencyTest
                    && operation.scope.as_deref() == Some("all-groups")
            }
            Action::Speed => {
                operation.kind == OperationKind::SpeedTest
                    && operation.scope.as_deref() == current_group_scope.as_deref()
            }
            Action::SpeedAll => {
                operation.kind == OperationKind::SpeedTest
                    && operation.scope.as_deref() == Some("all-groups")
            }
            _ => false,
        }
    })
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
    if max == 0 {
        return String::new();
    }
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
