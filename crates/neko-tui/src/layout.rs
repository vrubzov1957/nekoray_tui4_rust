use ratatui::layout::{Constraint, Layout, Rect};

#[derive(Debug, Clone, Copy)]
pub struct AppLayout {
    pub server: Rect,
    pub log: Rect,
    pub footer: Rect,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NavigationRows {
    pub servers: usize,
    pub log: usize,
}

#[must_use]
pub fn split(area: Rect) -> AppLayout {
    let footer_height = area.height.min(1);
    let available = area.height.saturating_sub(footer_height);
    let server_height = available / 2;
    let log_height = available.saturating_sub(server_height);
    let chunks = Layout::vertical([
        Constraint::Length(server_height),
        Constraint::Length(log_height),
        Constraint::Length(footer_height),
    ])
    .split(area);
    AppLayout {
        server: chunks[0],
        log: chunks[1],
        footer: chunks[2],
    }
}

#[must_use]
pub fn navigation_rows(area: Rect) -> NavigationRows {
    let layout = split(area);
    // Server pane reserves three one-line header/tool rows. The table itself has a top header
    // row plus bottom border, so its visible data-row budget is panel_height - 5.
    let servers = usize::from(layout.server.height.saturating_sub(5)).max(1);
    // Log pane uses a full border and no additional vertical chrome.
    let log = usize::from(layout.log.height.saturating_sub(2)).max(1);
    NavigationRows { servers, log }
}

#[must_use]
pub fn centered(percent_x: u16, percent_y: u16, area: Rect) -> Rect {
    let vertical = Layout::vertical([
        Constraint::Percentage((100 - percent_y) / 2),
        Constraint::Percentage(percent_y),
        Constraint::Percentage((100 - percent_y) / 2),
    ])
    .split(area);
    Layout::horizontal([
        Constraint::Percentage((100 - percent_x) / 2),
        Constraint::Percentage(percent_x),
        Constraint::Percentage((100 - percent_x) / 2),
    ])
    .split(vertical[1])[1]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wide_layout_splits_content_evenly_before_footer() {
        let layout = split(Rect::new(0, 0, 180, 40));
        assert_eq!(layout.server, Rect::new(0, 0, 180, 19));
        assert_eq!(layout.log, Rect::new(0, 19, 180, 20));
        assert_eq!(layout.footer, Rect::new(0, 39, 180, 1));
    }

    #[test]
    fn navigation_rows_match_rendered_content_areas() {
        assert_eq!(
            navigation_rows(Rect::new(0, 0, 180, 40)),
            NavigationRows {
                servers: 14,
                log: 18,
            }
        );
    }
}
