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

#[must_use]
pub fn server_table(state: &UiState, area: Rect) -> (Table<'_>, usize) {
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
        let (result, result_style) = test_result_display(s);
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
                Cell::from(Line::from(Span::styled(protocol_badge(s), proto_style))),
                Cell::from(format!("{}:{}", s.address, s.port)),
                Cell::from(stable_table_display_name(
                    s.name.as_ref(),
                    s.geo_country_code.as_deref(),
                    s.geo_city.as_deref(),
                )),
                Cell::from(Line::from(Span::styled(result, result_style))),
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

/// The `Zapret` view's table: strategies, not servers.
///
/// A sibling of [`server_table`] rather than branches inside it, because the two rows are different
/// types with different columns. What they deliberately share is the *contract*: the same viewport
/// window, the same cursor/marker columns, and the same rule that the cursor row is the only one
/// painted with the selection colour — so a user who switches groups with `[`/`]` lands on a table
/// that behaves the way they already know.
#[must_use]
pub fn zapret_table(state: &UiState, area: Rect) -> (Table<'_>, usize) {
    let strategies = state.zapret_strategies();
    let visible =
        visible_projection_range(strategies.len(), state.zapret_viewport_start, area.height);
    let cursor = state.zapret_cursor_pos();
    let mut rows = Vec::with_capacity(visible.len());
    for position in visible {
        let Some(strategy) = strategies.get(position).copied() else {
            continue;
        };
        let on_cursor = cursor == Some(position);
        // `*` is the server table's "applied" marker, reused for "this is the strategy the engine
        // is running" — the one row that differs from the rest in a way the user acts on.
        //
        // The authority is the **engine**, not the catalog's `active` flag. That flag is written by
        // `ZapretService::enable`/`disable` and read back only on request, so after a toggle — or
        // after a crash — it can still name a strategy that is not steering. Drawing the star from
        // it is what made a stopped plane look enabled (ADR-0037 decision 3).
        let running = is_running_strategy(state, &strategy.id);
        let marker = if running { "*" } else { " " };
        let (test, test_style) = zapret_test_display(strategy);
        let style = if on_cursor {
            Style::default().bg(theme::SELECTION).fg(theme::TEXT)
        } else if running {
            Style::default().fg(theme::GREEN)
        } else {
            Style::default().fg(theme::TEXT)
        };
        rows.push(
            Row::new(vec![
                Cell::from(if on_cursor { ">" } else { " " }),
                Cell::from(marker),
                Cell::from(format!("{:>4}", position + 1)),
                Cell::from(strategy.name.clone()),
                Cell::from(platform_list(strategy.platforms)),
                Cell::from(tier_label(strategy.tier)),
                Cell::from(Line::from(Span::styled(test, test_style))),
            ])
            .style(style),
        );
    }
    let formatted = rows.len();
    let header = Row::new(vec!["", "s", "#", "strategy", "platforms", "tier", "test"]).style(
        Style::default()
            .fg(theme::MUTED)
            .add_modifier(Modifier::BOLD),
    );
    (
        Table::new(rows, zapret_widths(area.width))
            .header(header)
            .column_spacing(1),
        formatted,
    )
}

/// Whether a strategy row is the one the engine is running — the `*` marker and the green style.
///
/// Split out so the "the engine is the authority, not the catalog's `active` flag" rule is
/// unit-testable without a terminal: the table widget itself exposes nothing to assert on.
fn is_running_strategy(state: &UiState, id: &neko_domain::ZapretStrategyId) -> bool {
    state.zapret_running_strategy().as_ref() == Some(id)
}

/// Column widths for [`zapret_table`], responsive the same way [`responsive_widths`] is: the name is
/// the column that gets the leftover, and everything but the marks is dropped when narrow.
fn zapret_widths(width: u16) -> Vec<Constraint> {
    if width < 78 {
        vec![
            Constraint::Length(1),
            Constraint::Length(1),
            Constraint::Length(4),
            Constraint::Min(6),
            Constraint::Length(0),
            Constraint::Length(0),
            Constraint::Length(0),
        ]
    } else if width < 110 {
        vec![
            Constraint::Length(1),
            Constraint::Length(1),
            Constraint::Length(4),
            Constraint::Min(10),
            Constraint::Length(0),
            Constraint::Length(0),
            Constraint::Length(12),
        ]
    } else {
        vec![
            Constraint::Length(1),
            Constraint::Length(1),
            Constraint::Length(4),
            Constraint::Min(16),
            Constraint::Length(22),
            Constraint::Length(7),
            Constraint::Length(14),
        ]
    }
}

/// The platforms a strategy can run on, in the CLI's own vocabulary (`nekotui zapret status` prints
/// the same names) so the two surfaces can be compared line for line.
fn platform_list(platforms: neko_domain::PlatformMask) -> String {
    let mut names = Vec::new();
    for (bit, name) in [
        (neko_domain::PlatformMask::WINDOWS, "windows"),
        (neko_domain::PlatformMask::LINUX, "linux"),
        (neko_domain::PlatformMask::MACOS_DIVERT, "macos-divert"),
        (neko_domain::PlatformMask::MACOS_PROXY, "macos-proxy"),
    ] {
        if platforms.contains(bit) {
            names.push(name);
        }
    }
    if names.is_empty() {
        return "none".to_owned();
    }
    names.join(",")
}

/// What a capability tier means for the engine, in four characters.
fn tier_label(tier: neko_domain::CapabilityTier) -> &'static str {
    match tier {
        neko_domain::CapabilityTier::ProxyOnly => "proxy",
        neko_domain::CapabilityTier::RawSupported => "raw+",
        neko_domain::CapabilityTier::RawRequired => "raw",
    }
}

/// The last probe of a strategy, painted like the server table's result column.
/// The `test` cell of one strategy row: the degree (`x/y` endpoints answered) and a badge naming the
/// services that answered **in full**.
///
/// `x/y` alone cannot tell "7/9, all of YouTube missed" from "7/9, one endpoint of each of four
/// services missed": the first says YouTube is blocked, the second says the machine is flaky. The
/// badge is that distinction, and it is built from the runtime's own `clear_groups` rather than from a
/// second copy of the target list kept here — a group is named only when every one of its endpoints
/// answered, which is a fact the runtime computed while it still held the probe results.
///
/// The badge is initials (`D+Y+G+C`) because the column is fourteen cells wide and the service names
/// are not, and it keeps the order `clear_groups` arrived in — the target-set order — instead of
/// sorting, so the same observation renders identically on every repaint.
fn zapret_test_display(strategy: &neko_domain::ZapretStrategySummary) -> (String, Style) {
    let Some(outcome) = strategy.last_test else {
        return (String::new(), Style::default());
    };
    if outcome == neko_domain::TestOutcome::Testing {
        return ("testing…".into(), Style::default().fg(theme::YELLOW));
    }
    // A row whose degree is absent or empty has nothing to add to the verdict, so it renders exactly
    // as it did before the degree existed — including "untested", which is what `Unknown` means.
    let Some(degree) = strategy
        .last_test_degree
        .as_ref()
        .filter(|degree| !degree.is_empty())
    else {
        return test_outcome_display(Some(outcome));
    };
    let mut label = degree.ratio();
    if !degree.clear_groups.is_empty() {
        label.push(' ');
        label.push_str(&clear_group_badge(&degree.clear_groups));
    }
    // The colour follows the **verdict**, not the ratio. A strategy the engine calls unreachable while
    // some endpoints answered is still a strategy that does not work, and painting it green on the
    // strength of `7/9` would be the row arguing with its own verdict.
    let style = match outcome {
        neko_domain::TestOutcome::Reachable => Style::default().fg(theme::GREEN),
        neko_domain::TestOutcome::Unreachable | neko_domain::TestOutcome::Error => {
            Style::default().fg(theme::RED)
        }
        // `Unknown` next to numbers is a state the store cannot produce — the two columns are written
        // by one statement — but the cell must still render something rather than guess a verdict.
        neko_domain::TestOutcome::Unknown | neko_domain::TestOutcome::Testing => {
            Style::default().fg(theme::MUTED)
        }
    };
    (label, style)
}

/// The initials of the services that answered in full, in the order the runtime listed them.
fn clear_group_badge(groups: &[String]) -> String {
    let mut badge = String::new();
    for group in groups {
        // A group with no name has no initial; skipping it is better than emitting a separator with
        // nothing on either side of it.
        let Some(initial) = group.chars().next() else {
            continue;
        };
        if !badge.is_empty() {
            badge.push('+');
        }
        badge.push(initial.to_ascii_uppercase());
    }
    badge
}

fn test_outcome_display(outcome: Option<neko_domain::TestOutcome>) -> (String, Style) {
    match outcome {
        None => (String::new(), Style::default()),
        Some(neko_domain::TestOutcome::Testing) => {
            ("testing…".into(), Style::default().fg(theme::YELLOW))
        }
        Some(neko_domain::TestOutcome::Reachable) => {
            ("ok".into(), Style::default().fg(theme::GREEN))
        }
        Some(neko_domain::TestOutcome::Unreachable) => {
            ("unreachable".into(), Style::default().fg(theme::RED))
        }
        Some(neko_domain::TestOutcome::Error) => ("error".into(), Style::default().fg(theme::RED)),
        Some(neko_domain::TestOutcome::Unknown) => {
            ("untested".into(), Style::default().fg(theme::MUTED))
        }
    }
}

fn protocol_badge(server: &neko_domain::ServerSummary) -> String {
    let mut label = server.protocol.to_string();
    if server.required_backend == neko_domain::RequiredBackend::Xray {
        label.push('x');
    }
    label
}

fn test_result_display(server: &neko_domain::ServerSummary) -> (String, Style) {
    match (
        server.test_status,
        server.latency_ms,
        server.speed_down_mbps,
        server.speed_up_mbps,
    ) {
        (neko_domain::TestStatus::Running, _, _, _) => {
            ("testing…".into(), Style::default().fg(theme::YELLOW))
        }
        (neko_domain::TestStatus::Reachable, Some(ms), Some(down), Some(up)) => (
            format!("{ms}ms ↓{down:.1} ↑{up:.1}"),
            Style::default().fg(theme::BLUE),
        ),
        (neko_domain::TestStatus::Reachable, Some(ms), Some(down), _) => (
            format!("{ms}ms ↓{down:.1}"),
            Style::default().fg(theme::BLUE),
        ),
        (neko_domain::TestStatus::Reachable, Some(ms), _, _) => {
            (format!("{ms}ms"), Style::default().fg(theme::BLUE))
        }
        (neko_domain::TestStatus::Reachable, _, Some(down), Some(up)) => (
            format!("↓{down:.1} ↑{up:.1}"),
            Style::default().fg(theme::BLUE),
        ),
        (neko_domain::TestStatus::Reachable, _, Some(down), _) => {
            (format!("↓{down:.1}"), Style::default().fg(theme::BLUE))
        }
        (neko_domain::TestStatus::Reachable, _, _, _) => {
            ("reachable".into(), Style::default().fg(theme::BLUE))
        }
        (neko_domain::TestStatus::Available, Some(ms), Some(down), Some(up)) => (
            format!("{ms}ms ↓{down:.1} ↑{up:.1}"),
            Style::default().fg(theme::GREEN),
        ),
        (neko_domain::TestStatus::Available, Some(ms), Some(down), _) => (
            format!("{ms}ms ↓{down:.1}"),
            Style::default().fg(theme::GREEN),
        ),
        (neko_domain::TestStatus::Available, Some(ms), _, _) => {
            (format!("{ms}ms"), Style::default().fg(theme::GREEN))
        }
        (neko_domain::TestStatus::Available, _, Some(down), Some(up)) => (
            format!("↓{down:.1} ↑{up:.1}"),
            Style::default().fg(theme::GREEN),
        ),
        (neko_domain::TestStatus::Available, _, Some(down), _) => {
            (format!("↓{down:.1}"), Style::default().fg(theme::GREEN))
        }
        (neko_domain::TestStatus::Available, _, _, _) => {
            ("available".into(), Style::default().fg(theme::GREEN))
        }
        (neko_domain::TestStatus::Unavailable, _, _, _) => {
            ("unavailable".into(), Style::default().fg(theme::MUTED))
        }
        (neko_domain::TestStatus::Error, _, _, _) => {
            ("error".into(), Style::default().fg(theme::RED))
        }
        _ => (String::new(), Style::default().fg(theme::MUTED)),
    }
}

// Emoji presentation width is terminal-dependent even when unicode-width reports a stable
// value. Mirror the reference UI policy at render time as a compatibility guard for names
// already stored by earlier releases: country flags become ASCII [CC], unstable pictographs
// and RTL/bidi runs are removed.
fn stable_table_display_name(name: &str, country_code: Option<&str>, city: Option<&str>) -> String {
    let base = stable_table_name(name);
    let country = country_code
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_ascii_uppercase);
    let Some(country) = country else {
        return base;
    };
    let city = city.map(str::trim).filter(|value| !value.is_empty());
    let combined = match city {
        Some(city) => format!("{base} [{country}, {city}]"),
        None => format!("{base} [{country}]"),
    };
    stable_table_name(&combined)
}

fn stable_table_name(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut chars = input.chars().peekable();
    let mut space = false;
    while let Some(ch) = chars.next() {
        let cp = ch as u32;
        if matches!(cp, 0x1f1e6..=0x1f1ff) {
            if let Some(next) = chars
                .peek()
                .copied()
                .filter(|next| matches!(*next as u32, 0x1f1e6..=0x1f1ff))
            {
                let _ = chars.next();
                append_space(&mut out, &mut space);
                out.push('[');
                out.push(char::from_u32(u32::from(b'A') + cp - 0x1f1e6).unwrap_or('?'));
                out.push(char::from_u32(u32::from(b'A') + next as u32 - 0x1f1e6).unwrap_or('?'));
                out.push(']');
                space = true;
            } else {
                space = !out.is_empty();
            }
            continue;
        }
        let unstable = matches!(cp, 0x200d | 0xfe0e | 0xfe0f | 0xe0020..=0xe007f | 0x1f000..=0x1faff | 0x2600..=0x27bf);
        let rtl = matches!(cp, 0x0590..=0x08ff | 0xfb1d..=0xfdff | 0xfe70..=0xfeff | 0x200e..=0x200f | 0x202a..=0x202e | 0x2066..=0x2069);
        if unstable || rtl || ch.is_control() || ch.is_whitespace() {
            space = !out.is_empty();
            continue;
        }
        append_space(&mut out, &mut space);
        out.push(ch);
    }
    let mut value = out.split_whitespace().collect::<Vec<_>>().join(" ");
    while value.contains("| |") {
        value = value.replace("| |", "|");
    }
    let value = value.trim_matches(|ch: char| ch == ' ' || ch == '|').trim();
    if value.is_empty() {
        "-".into()
    } else {
        value.into()
    }
}

fn append_space(out: &mut String, space: &mut bool) {
    if *space && !out.is_empty() && !out.ends_with(' ') {
        out.push(' ');
    }
    *space = false;
}

fn responsive_widths(width: u16) -> Vec<Constraint> {
    if width < 78 {
        vec![
            Constraint::Length(1),
            Constraint::Length(0),
            Constraint::Length(1),
            Constraint::Length(4),
            Constraint::Length(7),
            Constraint::Length(15),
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
            Constraint::Length(7),
            Constraint::Length(17),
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
    use super::{
        protocol_badge, stable_table_display_name, stable_table_name, visible_projection_range,
    };
    use neko_domain::{
        GroupId, ProtocolKind, RequiredBackend, ServerId, ServerSummary, TestStatus,
    };
    use std::sync::Arc;

    #[test]
    fn virtual_rows_are_bounded_by_viewport_not_catalog() {
        let at_10k = visible_projection_range(10_000, 5_000, 82);
        let at_100k = visible_projection_range(100_000, 50_000, 82);
        assert_eq!(at_10k.len(), 80);
        assert_eq!(at_100k.len(), 80);
        assert_eq!(at_100k.start, 50_000);
    }

    #[test]
    fn stable_names_do_not_depend_on_emoji_width() {
        assert_eq!(
            stable_table_name("🇩🇪 Germany | 🌐 | [BL]"),
            "[DE] Germany | [BL]"
        );
        assert_eq!(
            stable_table_name("👨‍💻 Dev Server ⚡ fast"),
            "Dev Server fast"
        );
        assert_eq!(
            stable_table_name("🇸🇦 node مرحبا \u{202e}hidden"),
            "[SA] node hidden"
        );
        assert_eq!(stable_table_name("🌐⚡"), "-");
    }

    #[test]
    fn geo_suffix_is_rendered_without_mutating_the_stored_name() {
        assert_eq!(
            stable_table_display_name("GB SHADOWSOCKS", Some("nl"), Some("Amsterdam")),
            "GB SHADOWSOCKS [NL, Amsterdam]"
        );
        assert_eq!(
            stable_table_display_name("PL node", Some("pl"), None),
            "PL node [PL]"
        );
        assert_eq!(
            stable_table_display_name("plain", None, Some("ignored")),
            "plain"
        );
    }

    #[test]
    fn xray_backend_is_visible_in_protocol_badge() {
        let summary = ServerSummary {
            id: ServerId::new(),
            group_id: GroupId::new(),
            protocol: ProtocolKind::Vless,
            required_backend: RequiredBackend::Xray,
            address: Arc::from("example.com"),
            port: 443,
            name: Arc::from("xray-node"),
            geo_country_code: None,
            geo_city: None,
            test_status: TestStatus::Unknown,
            latency_ms: None,
            speed_down_mbps: None,
            speed_up_mbps: None,
            traffic_up_total: 0,
            traffic_down_total: 0,
            sort_order: 0,
            search_key: Arc::from("xray-node"),
            update_rev: 1,
        };
        assert_eq!(protocol_badge(&summary), "VLESSx");

        let mut sing_box = summary;
        sing_box.required_backend = RequiredBackend::SingBox;
        assert_eq!(protocol_badge(&sing_box), "VLESS");
    }

    #[test]
    fn virtual_rows_clip_at_end() {
        let range = visible_projection_range(100_000, 99_975, 82);
        assert_eq!(range, 99_975..100_000);
    }
}

#[cfg(test)]
mod zapret_table_tests {
    use super::{
        clear_group_badge, is_running_strategy, platform_list, test_outcome_display, tier_label,
        zapret_test_display, zapret_widths,
    };
    use crate::state::{test_state, test_zapret_catalog};
    use crate::theme;
    use neko_domain::{
        CapabilityTier, PlatformMask, TestOutcome, ZapretEngineStatus, ZapretTestDegree,
    };

    /// One strategy row, with the two probe fields the `test` cell reads.
    fn strategy(
        outcome: Option<TestOutcome>,
        degree: Option<ZapretTestDegree>,
    ) -> neko_domain::ZapretStrategySummary {
        neko_domain::ZapretStrategySummary {
            id: neko_domain::ZapretStrategyId::new(),
            group_id: neko_domain::GroupId::new(),
            name: "general-alt9".to_owned(),
            tier: CapabilityTier::RawRequired,
            platforms: PlatformMask::ALL,
            active: false,
            last_test: outcome,
            last_test_at_ms: outcome.map(|_| 1),
            last_test_degree: degree,
            update_rev: 1,
        }
    }

    /// The same words the CLI prints, so the two surfaces can be compared line for line.
    #[test]
    fn platform_lists_use_the_cli_vocabulary() {
        assert_eq!(
            platform_list(PlatformMask::ALL),
            "windows,linux,macos-divert,macos-proxy"
        );
        assert_eq!(platform_list(PlatformMask::LINUX), "linux");
        assert_eq!(platform_list(PlatformMask::NONE), "none");
    }

    #[test]
    fn tier_labels_say_what_the_engine_needs() {
        assert_eq!(tier_label(CapabilityTier::ProxyOnly), "proxy");
        assert_eq!(tier_label(CapabilityTier::RawSupported), "raw+");
        assert_eq!(tier_label(CapabilityTier::RawRequired), "raw");
    }

    /// A strategy that was never probed must not read as one that answered.
    #[test]
    fn an_untested_strategy_says_so() {
        assert_eq!(test_outcome_display(None).0, "");
        assert_eq!(
            test_outcome_display(Some(TestOutcome::Unknown)).0,
            "untested"
        );
        assert_eq!(test_outcome_display(Some(TestOutcome::Reachable)).0, "ok");
        assert_eq!(
            test_outcome_display(Some(TestOutcome::Unreachable)).0,
            "unreachable"
        );
    }

    /// On a narrow terminal the name survives and the columns after it go — the same rule the
    /// server table follows.
    #[test]
    fn the_name_survives_a_narrow_terminal() {
        let narrow = zapret_widths(60);
        assert_eq!(narrow.len(), 7);
        assert_eq!(narrow[0], ratatui::layout::Constraint::Length(1));
        assert_eq!(narrow[3], ratatui::layout::Constraint::Min(6));
        assert_eq!(narrow[4], ratatui::layout::Constraint::Length(0));
        let wide = zapret_widths(140);
        assert_eq!(wide[3], ratatui::layout::Constraint::Min(16));
    }

    /// The star follows the engine, not the catalog row. A catalog that still says `active` while
    /// nothing is running — the state after a toggle the TUI has not re-read — must mark nothing.
    #[test]
    fn the_star_marks_what_the_engine_runs_not_what_the_catalog_persisted() {
        let mut state = test_state();
        state.zapret_catalog = test_zapret_catalog(&[("first", true), ("second", false)]);
        let first = state.zapret_strategies()[0].id;
        let second = state.zapret_strategies()[1].id;

        assert!(
            !is_running_strategy(&state, &first),
            "the catalog's `active` flag is not proof that anything is steering"
        );

        state.zapret.status = ZapretEngineStatus::Running;
        state.zapret.active_strategy_id = Some(second);
        assert!(is_running_strategy(&state, &second));
        assert!(
            !is_running_strategy(&state, &first),
            "the strategy the catalog marked active is not the one running"
        );

        state.zapret.status = ZapretEngineStatus::Idle;
        assert!(!is_running_strategy(&state, &second));
    }

    /// The cell says how much of the endpoint set answered, and names only the services that came
    /// back whole.
    #[test]
    fn the_test_cell_shows_the_degree_and_the_services_that_answered_in_full() {
        let degree = ZapretTestDegree {
            answered: 7,
            total: 9,
            clear_groups: vec!["Discord".to_owned(), "Google".to_owned()],
        };
        let (label, style) =
            zapret_test_display(&strategy(Some(TestOutcome::Unreachable), Some(degree)));
        assert_eq!(label, "7/9 D+G");
        assert_eq!(
            style.fg,
            Some(theme::RED),
            "the verdict decides the colour, not the ratio"
        );

        // A service that lost one endpoint is not named at all: `D` alone means Discord answered in
        // full while the endpoint that missed belongs to something else.
        let youtube_cut = ZapretTestDegree {
            answered: 8,
            total: 9,
            clear_groups: vec!["Discord".to_owned()],
        };
        assert_eq!(
            zapret_test_display(&strategy(Some(TestOutcome::Unreachable), Some(youtube_cut))).0,
            "8/9 D"
        );

        // Everything answered: green, and every service is named.
        let clean = ZapretTestDegree {
            answered: 9,
            total: 9,
            clear_groups: vec![
                "Discord".to_owned(),
                "YouTube".to_owned(),
                "Google".to_owned(),
                "Cloudflare".to_owned(),
            ],
        };
        let (label, style) =
            zapret_test_display(&strategy(Some(TestOutcome::Reachable), Some(clean)));
        assert_eq!(label, "9/9 D+Y+G+C");
        assert_eq!(style.fg, Some(theme::GREEN));
    }

    /// A row the sweep has not reached renders exactly as it did before the degree existed — the
    /// verdict alone, and "untested" for a row nothing has ever probed.
    #[test]
    fn a_row_without_a_degree_falls_back_to_the_verdict() {
        assert_eq!(
            zapret_test_display(&strategy(Some(TestOutcome::Unknown), None)).0,
            "untested"
        );
        assert_eq!(
            zapret_test_display(&strategy(Some(TestOutcome::Unreachable), None)).0,
            "unreachable"
        );
        assert_eq!(zapret_test_display(&strategy(None, None)).0, "");
        // A zero-total degree is the same nothing, and must not render as `0/0`.
        assert_eq!(
            zapret_test_display(&strategy(
                Some(TestOutcome::Unknown),
                Some(ZapretTestDegree {
                    answered: 0,
                    total: 0,
                    clear_groups: Vec::new(),
                })
            ))
            .0,
            "untested"
        );
        // `Testing` short-circuits: a row being probed right now has no numbers to show yet.
        assert_eq!(
            zapret_test_display(&strategy(
                Some(TestOutcome::Testing),
                Some(ZapretTestDegree {
                    answered: 0,
                    total: 9,
                    clear_groups: Vec::new(),
                })
            ))
            .0,
            "testing…"
        );
    }

    /// The badge is initials, lower-cased names are folded up, and a nameless group contributes
    /// nothing rather than a stray separator.
    #[test]
    fn the_clear_badge_uses_initials_and_skips_a_nameless_group() {
        assert_eq!(clear_group_badge(&[]), "");
        assert_eq!(clear_group_badge(&["YouTube".to_owned()]), "Y");
        assert_eq!(
            clear_group_badge(&[String::new(), "discord".to_owned()]),
            "D"
        );
    }
}
