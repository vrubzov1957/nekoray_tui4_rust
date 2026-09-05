use crate::{state::UiState, theme};
use ratatui::{
    layout::{Constraint, Rect},
    style::{Modifier, Style},
    text::{Line, Span},
    widgets::{Cell, Row, Table},
};
use std::ops::Range;

pub(crate) fn visible_projection_range(
    total: usize,
    viewport_start: usize,
    area_height: u16,
) -> Range<usize> {
    let available = usize::from(area_height.saturating_sub(2));
    let start = viewport_start.min(total);
    let end = start.saturating_add(available).min(total);
    start..end
}

pub fn server_table<'a>(state: &'a UiState, area: Rect) -> (Table<'a>, usize) {
    let visible = visible_projection_range(
        state.catalog.projection.len(),
        state.viewport_start,
        area.height,
    );
    let mut rows = Vec::with_capacity(visible.len());
    for projected in visible {
        let Some(s) = state.catalog.row_by_projection(projected) else {
            continue;
        };
        let cursor = state.cursor_id == Some(s.id);
        let selected = state.selected_id == Some(s.id);
        // A persisted/applied plan is not proof of a live connection. Mark a row connected only
        // when the matching runtime plane is also observed ready.
        let applied = state.effective_connection(s.id);
        let marker = if applied.is_some_and(|c| c.share_lan) {
            "="
        } else if applied.is_some_and(|c| c.primary) {
            "*"
        } else if applied.is_some() {
            "-"
        } else {
            " "
        };
        let cursor_mark = if cursor { ">" } else { " " };
        let selected_mark = if selected { "+" } else { " " };
        let proto_style = match s.protocol {
            neko_domain::ProtocolKind::Hysteria2 => Style::default().fg(theme::CYAN),
            neko_domain::ProtocolKind::Shadowsocks => Style::default().fg(theme::PEACH),
            neko_domain::ProtocolKind::Vless => Style::default().fg(theme::BLUE),
            neko_domain::ProtocolKind::Vmess => Style::default().fg(theme::PURPLE),
            _ => Style::default().fg(theme::YELLOW),
        };
        let result = match (s.test_status, s.latency_ms, s.speed_down_mbps) {
            (neko_domain::TestStatus::Running, _, _) => "testing…".into(),
            (neko_domain::TestStatus::Available, Some(ms), Some(sp)) => format!("{ms}ms ↓{sp:.1}"),
            (neko_domain::TestStatus::Available, Some(ms), _) => format!("{ms}ms"),
            (neko_domain::TestStatus::Unavailable, _, _) => "unavailable".into(),
            (neko_domain::TestStatus::Error, _, _) => "error".into(),
            _ => String::new(),
        };
        let traffic = if s.traffic_up_total + s.traffic_down_total > 0 {
            format!(
                "↑{} ↓{}",
                human_bytes(s.traffic_up_total),
                human_bytes(s.traffic_down_total)
            )
        } else {
            String::new()
        };
        let style = if cursor {
            Style::default().bg(theme::SELECTION).fg(theme::TEXT)
        } else if applied.is_some() {
            Style::default().fg(theme::GREEN)
        } else {
            Style::default().fg(theme::TEXT)
        };
        rows.push(
            Row::new(vec![
                Cell::from(cursor_mark),
                Cell::from(selected_mark),
                Cell::from(marker),
                Cell::from(format!("{:>4}", projected + 1)),
                Cell::from(Line::from(Span::styled(
                    s.protocol.to_string(),
                    proto_style,
                ))),
                Cell::from(format!("{}:{}", s.address, s.port)),
                Cell::from(s.name.to_string()),
                Cell::from(result),
                Cell::from(traffic),
            ])
            .style(style),
        );
    }
    let formatted = rows.len();
    let widths = responsive_widths(area.width);
    let header = Row::new(vec![
        "",
        "s",
        "c",
        "#",
        "proto",
        "address",
        "name",
        "test result",
        "traffic",
    ])
    .style(
        Style::default()
            .fg(theme::MUTED)
            .add_modifier(Modifier::BOLD),
    );
    (
        Table::new(rows, widths).header(header).column_spacing(1),
        formatted,
    )
}
fn responsive_widths(width: u16) -> Vec<Constraint> {
    if width < 78 {
        vec![
            Constraint::Length(1),
            Constraint::Length(0),
            Constraint::Length(1),
            Constraint::Length(4),
            Constraint::Length(6),
            Constraint::Length(16),
            Constraint::Min(6),
            Constraint::Length(0),
            Constraint::Length(0),
        ]
    } else if width < 96 {
        vec![
            Constraint::Length(1),
            Constraint::Length(1),
            Constraint::Length(1),
            Constraint::Length(4),
            Constraint::Length(6),
            Constraint::Length(18),
            Constraint::Min(6),
            Constraint::Length(12),
            Constraint::Length(0),
        ]
    } else if width < 120 {
        vec![
            Constraint::Length(1),
            Constraint::Length(1),
            Constraint::Length(1),
            Constraint::Length(4),
            Constraint::Length(8),
            Constraint::Length(20),
            Constraint::Min(8),
            Constraint::Length(14),
            Constraint::Length(12),
        ]
    } else {
        vec![
            Constraint::Length(1),
            Constraint::Length(1),
            Constraint::Length(1),
            Constraint::Length(4),
            Constraint::Length(8),
            Constraint::Length(24),
            Constraint::Min(12),
            Constraint::Length(18),
            Constraint::Length(18),
        ]
    }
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

#[cfg(test)]
mod tests {
    use super::visible_projection_range;

    #[test]
    fn virtual_rows_are_bounded_by_viewport_not_catalog() {
        let at_10k = visible_projection_range(10_000, 5_000, 82);
        let at_100k = visible_projection_range(100_000, 50_000, 82);
        assert_eq!(at_10k.len(), 80);
        assert_eq!(at_100k.len(), 80);
        assert_eq!(at_100k.start, 50_000);
    }

    #[test]
    fn virtual_rows_clip_at_end() {
        let range = visible_projection_range(100_000, 99_975, 82);
        assert_eq!(range, 99_975..100_000);
    }
}
