use crate::{state::UiState, theme};
use ratatui::{
    layout::{Constraint, Flex, Layout, Rect},
    style::{Color, Modifier, Style},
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

/// The width of every column the table is about to draw, computed the way [`Table`] computes it.
///
/// The table is rendered into `area` with a block whose left and right borders are drawn, so the
/// usable width is two cells narrower than the rectangle the constraints were chosen for. Asking
/// `Layout` rather than re-deriving the arithmetic is deliberate: `Min` columns and `Flex::Start`
/// are the widget's own rules, and a second implementation here would drift the moment one of them
/// changed — the symptom being a cell truncated one character too early or too late.
fn table_columns(widths: &[Constraint], area: Rect) -> Vec<u16> {
    if area.width <= 2 {
        return widths.iter().map(|_| 0).collect();
    }
    let columns = Layout::horizontal(widths.to_vec())
        .flex(Flex::Start)
        .spacing(1)
        .split(Rect::new(0, 0, area.width - 2, 1));
    columns.iter().map(|column| column.width).collect()
}

/// `text` fitted to `width` display cells, with the last visible cell replaced by `…`.
///
/// A `Table` clips a cell that is too wide by simply stopping at the edge, which reads as a value
/// that happens to end there: `birchbark.gerqix.online:` looks like a host whose name ends in a
/// colon. The ellipsis is the row saying "there is more" in the one cell the user is reading.
///
/// The width is in display cells, not chars, because a CJK or emoji name would otherwise be cut at
/// the wrong place. A cell that fits is returned untouched — the mark must never appear on a value
/// the user can read in full.
fn fit_cell(text: &str, width: u16) -> String {
    let width = usize::from(width);
    if width == 0 {
        return String::new();
    }
    if unicode_width::UnicodeWidthStr::width(text) <= width {
        return text.to_owned();
    }
    let mut out = String::new();
    let mut used = 0usize;
    for ch in text.chars() {
        let w = unicode_width::UnicodeWidthChar::width(ch).unwrap_or(0);
        if used + w > width - 1 {
            break;
        }
        out.push(ch);
        used += w;
    }
    out.push('…');
    out
}

#[must_use]
pub fn server_table(state: &UiState, area: Rect) -> (Table<'_>, usize) {
    // Two separate WARP-group extras: `colo` belongs to the group, the service-suite badge is a
    // compile-time mode that is off by default (`ADR-0223`). Keeping them apart is what lets the
    // useful column survive while the suite is compiled out.
    let in_warp = state.in_warp_group();
    let show_svc = in_warp && neko_domain::WARP_SERVICE_SUITE_ENABLED;
    let visible = visible_projection_range(
        state.catalog.projection.len(),
        state.viewport_start,
        area.height,
    );
    let widths = responsive_widths(area.width, in_warp, show_svc);
    let columns = table_columns(&widths, area);
    let address_width = columns.get(5).copied().unwrap_or(0);
    let name_width = columns.get(6).copied().unwrap_or(0);
    // The last two columns are always `test result` and `traffic`, whatever optional columns were
    // inserted before them. Reading them from the end is what keeps this correct when `svc`/`colo`
    // shift the indices (`ADR-0246`): the measurement cell is the one that carries `⇉`, and a clipped
    // cell that lost its arrow was the reported "the chain mark is never visible".
    let result_width = columns
        .len()
        .checked_sub(2)
        .and_then(|index| columns.get(index))
        .copied()
        .unwrap_or(0);
    let traffic_width = columns.last().copied().unwrap_or(0);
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
        // The role marks, and the third level gets its own (`ADR-0243`): `*` Primary, `-` AUX,
        // `^` a third-level exit. The role is read from the **plan**, because an applied connection
        // carries only `primary` — a child and an AUX channel are indistinguishable in the snapshot.
        // A row whose chain did not start has no `applied` connection and therefore no mark, which is
        // the same answer an unconnected row gets: the table marks listeners, not intentions.
        let mega = state.mega_parent_port(s.id).is_some();
        let marker = connection_marker(applied, mega);
        let cursor_mark = if cursor { ">" } else { " " };
        let selected_mark = if selected { "+" } else { " " };
        let proto_style = match s.protocol {
            neko_domain::ProtocolKind::Hysteria2 => Style::default().fg(theme::CYAN),
            neko_domain::ProtocolKind::Shadowsocks => Style::default().fg(theme::PEACH),
            neko_domain::ProtocolKind::Vless => Style::default().fg(theme::BLUE),
            neko_domain::ProtocolKind::Vmess => Style::default().fg(theme::PURPLE),
            // A `WGx`/`MASQUEx` node wears one colour for both transports (`ADR-0113`): the badge text is
            // the distinction, and the column reads this straight off `ProtocolKind` — the same match
            // that paints a VLESS row, with no branch anywhere about where the node came from.
            neko_domain::ProtocolKind::Wg
            | neko_domain::ProtocolKind::Awg
            | neko_domain::ProtocolKind::Masque => Style::default().fg(theme::BROWN),
            _ => Style::default().fg(theme::YELLOW),
        };
        let (result, result_style) = test_result_display(s);
        let result = fit_result_cell(s, result, result_width);
        // A WARP group's rows can carry a second measurement: what the row's **own tunnel** carried
        // on its last speed test (`ADR-0215`). It is compiled out by default (`ADR-0223`) and, even
        // when enabled, rendered only in that group — an ordinary node's `test result` is the whole
        // story, and a second empty column would be a column of blanks.
        let badge = show_svc.then(|| service_badge_display(s.test_degree.as_ref()));
        let traffic = if s.traffic_up_total + s.traffic_down_total > 0 {
            fit_cell(
                &format!(
                    "↑{} ↓{}",
                    human_bytes(s.traffic_up_total),
                    human_bytes(s.traffic_down_total)
                ),
                traffic_width,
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
        let mut cells = vec![
            Cell::from(cursor_mark),
            Cell::from(selected_mark),
            Cell::from(marker),
            Cell::from(format!("{:>5}", projected + 1)),
            Cell::from(Line::from(Span::styled(protocol_badge(s), proto_style))),
            Cell::from(fit_cell(
                &address_cell(s, state.live.get(&s.id)),
                address_width,
            )),
            Cell::from(fit_cell(
                &stable_table_display_name(
                    s.name.as_ref(),
                    s.geo_country_code.as_deref(),
                    s.geo_city.as_deref(),
                ),
                name_width,
            )),
        ];
        if let Some((badge, badge_style)) = badge {
            cells.push(Cell::from(Line::from(Span::styled(badge, badge_style))));
        }
        if in_warp {
            // A connected session outranks the row's last measurement: the cell is about **this**
            // tunnel, and the saved code can name a different edge (`ADR-0219`). Bold is the whole
            // "live" marker — the column is four cells wide and a second glyph would cost a code.
            let (shown, is_live) = session_colo(s.colo.as_deref(), state.live.get(&s.id));
            let unwanted = shown.is_some_and(|code| state.colo_is_unwanted(code));
            let (colo, colo_style) = colo_cell(shown, unwanted);
            let colo_style = if is_live {
                colo_style.add_modifier(Modifier::BOLD)
            } else {
                colo_style
            };
            cells.push(Cell::from(Line::from(Span::styled(colo, colo_style))));
        }
        cells.push(Cell::from(Line::from(Span::styled(result, result_style))));
        cells.push(Cell::from(traffic));
        rows.push(Row::new(cells).style(style));
    }
    let formatted = rows.len();
    let mut header_cells = vec!["", "s", "c", "#", "proto", "address", "name"];
    if show_svc {
        header_cells.push("svc");
    }
    if in_warp {
        header_cells.push("colo");
    }
    header_cells.push("test result");
    header_cells.push("traffic");
    let header = Row::new(header_cells).style(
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
    let widths = zapret_widths(area.width);
    let columns = table_columns(&widths, area);
    let name_width = columns.get(3).copied().unwrap_or(0);
    let mut rows = Vec::with_capacity(visible.len());
    for position in visible {
        let Some(strategy) = strategies.get(position).copied() else {
            continue;
        };
        let on_cursor = cursor == Some(position);
        // The `C` column is the server table's `c` column, for strategies: `-` is an AUX channel
        // this machine can reach, `=` is the same channel opened to the LAN. It is read from the
        // **exit list**, not from the engine snapshot or the catalog's `active` flag: several exits
        // can run at once (ADR-0042 decision 2), so per-strategy connectivity is a question only the
        // container list can answer, and the `*` this column replaced was a single value trying to
        // describe a plural world. A strategy has no `*` state at all — it can never be Primary.
        let marker = state.zapret_exit_marker(&strategy.name, strategy.engine);
        let connected = state.zapret_exit_connected(&strategy.name, strategy.engine);
        let (test, test_style) = zapret_test_display(strategy);
        let style = if on_cursor {
            Style::default().bg(theme::SELECTION).fg(theme::TEXT)
        } else if connected {
            Style::default().fg(theme::GREEN)
        } else {
            Style::default().fg(theme::TEXT)
        };
        rows.push(
            Row::new(vec![
                Cell::from(if on_cursor { ">" } else { " " }),
                Cell::from(marker),
                Cell::from(format!("{:>5}", position + 1)),
                Cell::from(fit_cell(&strategy_name_cell(strategy), name_width)),
                // No `platforms` column: since ADR-0044 the strategy runs in a Linux container on
                // **every** host, so the mask is no longer a fact about where this row can run — it
                // would be a column of constants, and a reader would infer a choice that no longer
                // exists.
                Cell::from(tier_label(strategy.tier)),
                Cell::from(Line::from(Span::styled(test, test_style))),
            ])
            .style(style),
        );
    }
    let formatted = rows.len();
    let header = Row::new(vec!["", "c", "#", "strategy", "tier", "test"]).style(
        Style::default()
            .fg(theme::MUTED)
            .add_modifier(Modifier::BOLD),
    );
    (
        Table::new(rows, widths).header(header).column_spacing(1),
        formatted,
    )
}

/// Column widths for [`zapret_table`], responsive the same way [`responsive_widths`] is: the name is
/// the column that gets the leftover, and everything but the marks is dropped when narrow.
///
/// Six columns, matching the header: cursor, `c`, `#`, strategy, tier, test. The `platforms` column is
/// gone (ADR-0044), which is what returns the width to the strategy name at every breakpoint.
fn zapret_widths(width: u16) -> Vec<Constraint> {
    if width < 78 {
        vec![
            Constraint::Length(1),
            Constraint::Length(1),
            Constraint::Length(5),
            Constraint::Min(6),
            Constraint::Length(0),
            Constraint::Length(0),
        ]
    } else if width < 110 {
        vec![
            Constraint::Length(1),
            Constraint::Length(1),
            Constraint::Length(5),
            Constraint::Min(10),
            Constraint::Length(0),
            Constraint::Length(12),
        ]
    } else {
        vec![
            Constraint::Length(1),
            Constraint::Length(1),
            Constraint::Length(5),
            Constraint::Min(16),
            Constraint::Length(7),
            Constraint::Length(14),
        ]
    }
}

/// The strategy column's cell: the engine badge, a space, then the name (handbook §14.3, Z2-4).
///
/// `1` for `nfqws`, `2` for `nfqws2`, in the same cell as the name rather than in a new column — the
/// table already has six (ADR-0044), and the engine is a property of the **strategy** (X2), so a
/// mixed list is exactly what this cell has to keep legible. A named function rather than an inline
/// `format!` so the badge is unit-tested without twenty `Row`s.
fn strategy_name_cell(strategy: &neko_domain::ZapretStrategySummary) -> String {
    format!("{} {}", strategy.engine.badge(), strategy.name)
}

/// What a capability tier means for the engine, in four characters.
fn tier_label(tier: neko_domain::CapabilityTier) -> &'static str {
    match tier {
        neko_domain::CapabilityTier::ProxyOnly => "proxy",
        neko_domain::CapabilityTier::RawSupported => "raw+",
        neko_domain::CapabilityTier::RawRequired => "raw",
    }
}

/// The `test` cell of one strategy row: the degree (`x/y` endpoints answered) and a badge naming what
/// each service did — whole, or only partly.
///
/// `x/y` alone cannot tell "7/9, all of YouTube missed" from "7/9, one endpoint of each of four
/// services missed": the first says YouTube is blocked, the second says the machine is flaky. The
/// badge is that distinction, and it is built from the runtime's own group lists rather than from a
/// second copy of the target list kept here — the runtime computed both while it still held the probe
/// results, and a renderer that re-derived them would be a second source of truth for a question the
/// report can already answer.
///
/// # Two cases, because the measurement has two
///
/// An **uppercase** initial (`D`) is a service every one of whose endpoints answered; a **lowercase**
/// one (`y`) is a service that answered some of them. A service that answered nothing appears in
/// neither, and its absence is the signal.
///
/// The lowercase case exists because a two-state badge lied by omission. Measured on 2026-10-07,
/// `YouTube` came back *partially* far more often than it came back not at all — one of its four
/// endpoints resolves to a single rotating address that is sometimes dead — and under a badge that
/// only knew "whole", that group simply disappeared, so a row read the same whether YouTube was
/// half-working or entirely cut.
///
/// The whole services are printed first and the partial ones after, rather than interleaved in
/// target-set order: the badge is a claim followed by its qualifier (`8/9 D+G+C y` reads "Discord,
/// Google and Cloudflare are whole; YouTube is not"), and separating the two is what makes the
/// qualifier visible. Each list keeps the order the runtime emitted it in, so the same observation
/// renders identically on every repaint either way.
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
    let badge = group_badge(&degree.clear_groups, &degree.partial_groups);
    if !badge.is_empty() {
        label.push(' ');
        label.push_str(&badge);
    }
    // The colour is a **gradient over the numbers**, not a verdict. A binary green/red on `9/9`
    // reported `8/9` and `0/9` identically, which is the wrong end of the scale: a strategy that
    // answers eight of nine is one tweak away from working, and one the user should reach for before
    // the grey ones. So `≤2` is grey (it does not work), a full house is green (it works), and
    // everything between is blue (it works partially — try it). The thresholds are on the observed
    // counts rather than a hard-coded 9, because the target set can grow and the rule is about the
    // proportion, not about the number nine. `partial_groups` is the third input: a `9/9` whose
    // second measurement lost a group keeps the number and loses the green, which is the row saying
    // "the probe got nine, the browser will not" — see `zapret_degree_color`.
    let style = Style::default().fg(zapret_degree_color(degree));
    (label, style)
}

/// The colour of a strategy's `x/y` cell, from the measurement behind it.
///
/// `≤2` answered is grey, a full house is green, and everything between is blue. The `total` guard
/// keeps a degenerate one- or two-endpoint set from painting everything green: a set that small has
/// no "partial" band to distinguish, so it follows the same rule as any other — only a full house is
/// green.
///
/// **Green reads `partial_groups` as well as the counts**, and that is the one place the tester's
/// second measurement reaches the colour. A strategy whose h1 pass answered every endpoint and whose
/// h2 pass lost one is `9/9` by the number and *not* whole by the measurement: the group it lost is in
/// `partial_groups`, so the badge beside the number already spells it lower-case — and a green cell
/// next to a lower-case letter would be the row arguing with itself. The number stays the h1 number on
/// purpose (it must be comparable with every previous run and with the database); the letter and the
/// colour are what say the extra measurement disagreed.
///
/// The rule only ever **demotes**. A group cannot be moved *into* `clear_groups` by the second pass,
/// because a strategy that missed an endpoint over h1 was never asked over h2 at all, so this can take
/// a row from green to blue and never from blue to green — which is why the scheme is still the
/// three-band gradient the user asked for and not a fourth colour.
fn zapret_degree_color(degree: &neko_domain::ZapretTestDegree) -> Color {
    let whole =
        degree.answered >= degree.total && degree.total > 2 && degree.partial_groups.is_empty();
    if degree.answered <= 2 {
        theme::MUTED
    } else if whole {
        theme::GREEN
    } else {
        theme::BLUE
    }
}

/// The initials of a strategy's services: uppercase for the ones that answered in full, lowercase for
/// the ones that answered only partly, in the order the runtime listed each.
///
/// The two runs are joined by `+` as if they were one list, so `D+G+C+y` reads as a single badge
/// rather than two, and the case is the whole distinction — see [`zapret_test_display`] for why the
/// split is drawn that way.
///
/// A group with no name has no initial, and skipping it is better than emitting a separator with
/// nothing on either side of it. That check is per-group rather than per-list because the empty name
/// would otherwise be the only thing that could produce an empty run.
fn group_badge(clear: &[String], partial: &[String]) -> String {
    let mut badge = String::new();
    for (groups, uppercase) in [(clear, true), (partial, false)] {
        for group in groups {
            let Some(initial) = group.chars().next() else {
                continue;
            };
            if !badge.is_empty() {
                badge.push('+');
            }
            badge.push(if uppercase {
                initial.to_ascii_uppercase()
            } else {
                initial.to_ascii_lowercase()
            });
        }
    }
    badge
}

/// The badge a WARP row shows in the narrow column: the services its own tunnel carried on the last
/// speed test, letters only (`D+Y+g+c`).
///
/// The counts belong to the main `test result` column, which already prints the speed verdict; this
/// cell answers one question and answers it in one glance. `0/9` is the one number that stays, because
/// a tunnel that answered **nothing** has no groups to initialise and an empty cell would read as
/// "never measured" — the distinction `ServerSummary::test_degree`'s `Option` exists to keep.
///
/// A row that has never been measured, or a node in the WARP group that is not a WARP node, renders
/// nothing: there is no observation to show, and a placeholder would be one.
fn service_badge_display(degree: Option<&neko_domain::ZapretTestDegree>) -> (String, Style) {
    let Some(degree) = degree else {
        return (String::new(), Style::default());
    };
    let style = Style::default().fg(zapret_degree_color(degree));
    let badge = group_badge(&degree.clear_groups, &degree.partial_groups);
    if badge.is_empty() && degree.total > 0 && degree.answered == 0 {
        return (degree.ratio(), style);
    }
    (badge, style)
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
        // `RED` like `unreachable` and `error`, and the same band is right: this one is worse, not
        // different in kind, and a third colour would be a second encoding of a distinction the word
        // already carries. What matters is that it is *not* the muted band `unusable` reads in — a
        // reader who saw the two side by side would take both for "not a result", and this one is the
        // loudest result the tester produces.
        Some(neko_domain::TestOutcome::Harmful) => {
            ("harmful".into(), Style::default().fg(theme::RED))
        }
        Some(neko_domain::TestOutcome::Error) => ("error".into(), Style::default().fg(theme::RED)),
        // Not `RED` like the two above: those say the network refused, and the reader's next move is
        // to try another strategy. This one says the strategy cannot be run on this machine at all,
        // so the move is to leave it alone — and it reads in the muted band because it is not a
        // result, it is the absence of one.
        Some(neko_domain::TestOutcome::Unusable) => {
            ("unusable".into(), Style::default().fg(theme::MUTED))
        }
        Some(neko_domain::TestOutcome::Unknown) => {
            ("untested".into(), Style::default().fg(theme::MUTED))
        }
    }
}

fn protocol_badge(server: &neko_domain::ServerSummary) -> String {
    let mut label = server.protocol.to_string();
    // The suffix names the **engine**, not the protocol (`ADR-0209`, `ADR-0213`): `x` for the Xray
    // sidecar, `lx` for the `sing-box-lx` build, nothing for stock sing-box. `AWG` + `lx` is the
    // badge the maintainer asked for.
    //
    // It is read from the **stored** backend, so the badge changes exactly when the stored value
    // does: a row migration 26 moved from Xray to lx reads `lx` from then on, and a row Xray can
    // still render keeps `x` even though the classifier would send a new import of the same URI to
    // lx. There is no second decision here, which is the point — the badge, the log and the running
    // process all read one stored field.
    //
    // WARP is not an ordinary protocol that this function badges from `required_backend`. `Wg` and
    // `Masque` are **WireGuard/MASQUE through the Xray sidecar**: their protocol labels are `WG` and
    // `MASQUE`, and the `x` is added by the same convention every Xray-backed node uses, even though
    // the stored backend is `SingBox` (the plan dials a loopback SOCKS bridge) (`ADR-0236`).
    if matches!(
        server.protocol,
        neko_domain::ProtocolKind::Wg | neko_domain::ProtocolKind::Masque
    ) {
        // `WG`/`MASQUE` is the protocol; `x` is the engine suffix, and the engine is Xray by
        // construction. The stored backend for a WARP row is `SingBox` (the plan dials a loopback
        // SOCKS bridge), so the suffix cannot be read from it without lying about where the node
        // runs.
        label.push('x');
    } else {
        match server.required_backend {
            neko_domain::RequiredBackend::SingBox => {}
            neko_domain::RequiredBackend::Xray => label.push('x'),
            neko_domain::RequiredBackend::SingBoxLx => label.push_str("lx"),
            // The protocol and the engine share the name, so a suffix would be noise (`ADR-0251`).
            neko_domain::RequiredBackend::Mieru => {}
        }
    }
    // And the last mark is the one the user needs before sending anything: `!` means the node has no
    // encryption layer at all (`ADR-0214`). It is a derived bit on the summary, not a spec read in
    // the render loop, so a list of 100k rows pays nothing for it. `VLESSlx!` is a valid final badge:
    // engine first, warning last.
    if server.unencrypted {
        label.push('!');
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

/// The `⇉` suffix a result cell carries when its last measurement ran through an applied chain
/// (`§7.4`'s last line, `CD-14`, `ADR-0133`).
///
/// A suffix rather than a colour, and the reason is what the column is for: a reader comparing two
/// rows needs to see *why* two numbers for the same node differ, and a colour would say "different"
/// without saying "chained" — the one word that explains it. `ADR-0037`'s rule is the same rule read
/// the other way: the mark must be nameable, not merely visible.
///
/// **The glyph has been through a few experiments.** Iteration 49 shipped `[C]` at the end;
/// iteration 88 tried a leading `↠` (three cells saved) and reverted it because the cell already
/// carries `↓`/`↑`. `⇶` was tried next and replaced by `⇉`: the paired heads read as two parallel
/// hops, they stay at the end out of the numbers, and Menlo/Hack/JetBrains Mono all carry the glyph
/// (unlike `⇶`, which JetBrains Mono lacks). Coverage is still narrower than `[C]` — if a terminal
/// shows a fallback box, revert to `[C]` rather than ship a tofu.
///
/// Applied to a **non-empty** result only. A row with no measurement has nothing to qualify, and a
/// bare mark on an otherwise blank cell would claim a measurement that never happened — the
/// "interface showing a state the runtime is not in" failure the whole chain track is about.
/// The role mark in the table's third column (`ADR-0243`).
///
/// `*` Primary, `-` AUX, `^` a third-level exit, `=` a LAN-shared channel, and a blank for a row that
/// is not serving. A **pure** function so the mark can be asserted without building a whole table:
/// the four roles are one decision, and the third level is the one that had to be added without
/// changing what the other three mean.
fn connection_marker(applied: Option<&neko_domain::AppliedConnection>, mega: bool) -> &'static str {
    match applied {
        Some(connection) if connection.share_lan => "=",
        Some(connection) if connection.primary => "*",
        Some(_) if mega => "^",
        Some(_) => "-",
        None => " ",
    }
}

#[cfg(test)]
fn chain_marker(server: &neko_domain::ServerSummary, result: String) -> String {
    if server.measured_via_chain && !result.is_empty() {
        format!("{result} ⇉")
    } else {
        result
    }
}

/// The `test result` cell, fitted so the chain mark survives the cut (`ADR-0246`).
///
/// A plain [`fit_cell`] over `result ⇉` lost the mark on every row long enough to need the cut — the
/// arrow sat in the cell the ellipsis replaced, so the one column that says "this measurement ran
/// through a chain" was invisible exactly where it mattered. The suffix is therefore reserved: the
/// measurement gets `width - 2` cells and the ` ⇉` is always printed, with an ellipsis when the
/// measurement itself was cut. A row that is not chained uses the ordinary fit.
fn fit_result_cell(server: &neko_domain::ServerSummary, result: String, width: u16) -> String {
    if !server.measured_via_chain || result.is_empty() {
        return fit_cell(&result, width);
    }
    if width < 2 {
        return fit_cell(&format!("{result} ⇉"), width);
    }
    format!("{} ⇉", fit_cell(&result, width - 2))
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

fn responsive_widths(width: u16, show_colo: bool, show_svc: bool) -> Vec<Constraint> {
    // The WARP group's extras are inserted between `name` and `test result`, so their constraints go
    // at index 7 (and 8 when both are present). Every other breakpoint keeps exactly the widths it
    // had: these are WARP-group columns, not a re-layout of the table. `colo` is independent of the
    // compile-time service suite (`ADR-0223`), so the two flags are separate.
    let (mut widths, badge_width) = if width < 78 {
        (
            vec![
                Constraint::Length(1),
                Constraint::Length(0),
                Constraint::Length(1),
                Constraint::Length(5),
                Constraint::Length(9),
                Constraint::Length(15),
                Constraint::Min(6),
                Constraint::Length(0),
                Constraint::Length(0),
            ],
            7,
        )
    } else if width < 96 {
        (
            vec![
                Constraint::Length(1),
                Constraint::Length(1),
                Constraint::Length(1),
                Constraint::Length(5),
                Constraint::Length(9),
                Constraint::Length(17),
                Constraint::Min(6),
                Constraint::Length(12),
                Constraint::Length(0),
            ],
            7,
        )
    } else if width < 120 {
        (
            vec![
                Constraint::Length(1),
                Constraint::Length(1),
                Constraint::Length(1),
                Constraint::Length(5),
                Constraint::Length(9),
                Constraint::Length(20),
                Constraint::Min(8),
                Constraint::Length(14),
                Constraint::Length(12),
            ],
            7,
        )
    } else {
        (
            vec![
                Constraint::Length(1),
                Constraint::Length(1),
                Constraint::Length(1),
                Constraint::Length(5),
                Constraint::Length(9),
                Constraint::Length(24),
                Constraint::Min(12),
                Constraint::Length(18),
                Constraint::Length(18),
            ],
            7,
        )
    };
    if show_svc {
        widths.insert(7, Constraint::Length(badge_width));
    }
    if show_colo {
        // `colo` is one short code (`ARN`, `DME`); `—` is "measured, no answer". It sits after
        // `svc` when that column is compiled in, otherwise in the slot `svc` would have taken
        // (`ADR-0217`, `ADR-0223`).
        widths.insert(if show_svc { 8 } else { 7 }, Constraint::Length(4));
    }
    widths
}

/// The `colo` cell and its colour.
///
/// A code the configuration calls undesirable is painted red and nothing else: it is a working
/// endpoint the laboratory saw carry YouTube in another window, and the row must not claim otherwise
/// (`ADR-0217`). The style is empty for a wanted code so the row's own colour (cursor, applied)
/// shows through.
fn colo_cell(colo: Option<&str>, unwanted: bool) -> (String, Style) {
    let code = colo.unwrap_or("—").to_owned();
    let style = if unwanted {
        Style::default().fg(theme::RED)
    } else {
        Style::default()
    };
    (code, style)
}
/// Which colo the cell shows, and whether it came from the live session.
///
/// The live answer wins whenever the admission trace gave one; a session whose trace omitted `colo`
/// does not erase the persisted measurement, because "not answered now" is not "never measured"
/// (`ADR-0219`).
fn session_colo<'a>(
    measured: Option<&'a str>,
    live: Option<&'a neko_domain::ServerLive>,
) -> (Option<&'a str>, bool) {
    match live.and_then(|entry| entry.colo.as_deref()) {
        Some(code) => (Some(code), true),
        None => (measured, false),
    }
}

/// The address cell: the saved endpoint, or the one the live session actually dialled.
///
/// A WireGuard sidecar can fall back past the saved endpoint (`attempts_for`), and a row that kept
/// showing only the saved value made the user compare a table against a tunnel that was on another
/// address. The live value wins while the session exists, with a trailing `~` only when it **differs**
/// from the saved one: an unchanged address stays byte-for-byte what it was, and the marker never
/// appears on a row without a session. MASQUE (`h2`/`h3`) has no address in its label because it is
/// pinned to the row's own endpoint, so the saved value is already the answer.
fn address_cell(
    summary: &neko_domain::ServerSummary,
    live: Option<&neko_domain::ServerLive>,
) -> String {
    if let Some((host, port)) = live.and_then(neko_domain::ServerLive::wireguard_endpoint)
        && (host != summary.address.as_ref() || port != summary.port)
    {
        return format!("{host}:{port}~");
    }
    format!("{}:{}", summary.address, summary.port)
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
mod tests;

#[cfg(test)]
mod zapret_table_tests;

/// The table's role marks (`ADR-0243`).
///
/// Four states and one blank, and the property worth pinning is that adding the third level did not
/// change what the other three mean: a LAN channel is still `=`, and it wins over the role because it
/// is the more specific claim a row can make.
#[cfg(test)]
mod role_mark_tests {
    use super::connection_marker;
    use neko_domain::AppliedConnection;

    fn connection(primary: bool, share_lan: bool) -> AppliedConnection {
        AppliedConnection {
            server_id: neko_domain::ServerId::new(),
            socks_addr: "127.0.0.1:2081".parse().expect("a loopback address"),
            primary,
            share_lan,
        }
    }

    #[test]
    fn each_role_has_its_own_mark_and_the_third_level_is_a_caret() {
        assert_eq!(connection_marker(None, false), " ");
        let primary = connection(true, false);
        assert_eq!(connection_marker(Some(&primary), false), "*");
        let aux = connection(false, false);
        assert_eq!(connection_marker(Some(&aux), false), "-");
        assert_eq!(connection_marker(Some(&aux), true), "^");
        let lan = connection(false, true);
        assert_eq!(connection_marker(Some(&lan), true), "=");
    }
}

/// A clipped cell says it is clipped, on the **rendered** row (iteration 93, item 1).
///
/// The first version of the table let ratatui stop at the edge, and a host that ended in `:` read as
/// a complete value. The property is therefore a pixel fact — which display column the `…` lands in,
/// and whether the full value is gone — so it is asserted on a `TestBackend` buffer. The widths come
/// from `responsive_widths`, the same vector the real table uses, at one width on each side of a
/// breakpoint.
#[cfg(test)]
mod cell_fit_tests {
    use super::{fit_cell, responsive_widths, server_table, table_columns};
    use crate::state::{ServerSort, UiState, test_state};
    use neko_domain::{
        GroupId, ProtocolKind, RequiredBackend, ServerId, ServerSummary, TestStatus,
    };
    use ratatui::{
        Terminal,
        backend::TestBackend,
        layout::Rect,
        widgets::{Block, Borders},
    };
    use std::sync::Arc;

    fn state_with(address: &str, name: &str) -> UiState {
        state_with_row(ServerSummary {
            id: ServerId::new(),
            group_id: GroupId::new(),
            protocol: ProtocolKind::Vless,
            required_backend: RequiredBackend::SingBox,
            address: Arc::from(address),
            port: 443,
            name: Arc::from(name),
            geo_country_code: None,
            geo_city: None,
            test_status: TestStatus::Unknown,
            latency_ms: None,
            speed_down_mbps: None,
            speed_up_mbps: None,
            traffic_up_total: 0,
            traffic_down_total: 0,
            sort_order: 0,
            search_key: Arc::from("key"),
            update_rev: 1,
            measured_via_chain: false,
            unencrypted: false,
            test_degree: None,
            colo: None,
        })
    }

    fn state_with_row(row: ServerSummary) -> UiState {
        let mut state = test_state();
        state.install_catalog(1, vec![row], ServerSort::Original, None, Vec::new());
        state
    }

    fn draw(state: &UiState, width: u16) -> Vec<String> {
        let area = Rect::new(0, 0, width, 6);
        let (table, _) = server_table(state, area);
        let mut terminal = Terminal::new(TestBackend::new(width, 6)).expect("a test terminal");
        terminal
            .draw(|frame| {
                frame.render_widget(
                    table.block(
                        Block::default().borders(Borders::LEFT | Borders::RIGHT | Borders::BOTTOM),
                    ),
                    area,
                );
            })
            .expect("draw the table");
        let buffer = terminal.backend().buffer();
        (0..6)
            .map(|y| {
                (0..width)
                    .map(|x| buffer.cell((x, y)).map_or(" ", |cell| cell.symbol()))
                    .collect::<String>()
            })
            .collect()
    }

    #[test]
    fn a_value_that_fits_is_untouched() {
        assert_eq!(fit_cell("edge.example.net:443", 24), "edge.example.net:443");
        assert_eq!(fit_cell("short", 5), "short");
        // Exactly the width is a fit, not a truncation.
        assert_eq!(fit_cell("exact", 5), "exact");
        assert_eq!(fit_cell("anything", 0), "");
    }

    #[test]
    fn a_value_that_does_not_fit_uses_its_last_cell_for_the_ellipsis() {
        let fitted = fit_cell("very-long-subdomain.example-provider.net:443", 15);
        assert!(fitted.ends_with('…'), "{fitted}");
        assert_eq!(unicode_width::UnicodeWidthStr::width(fitted.as_str()), 15);
        assert!(!fitted.contains("443"), "the cut value is gone: {fitted}");
    }

    #[test]
    fn the_fit_counts_display_cells_not_chars() {
        // Four CJK glyphs are eight cells wide; a sixth would not fit before the ellipsis.
        let fitted = fit_cell("日本語のサーバー", 7);
        assert!(fitted.ends_with('…'), "{fitted}");
        assert_eq!(unicode_width::UnicodeWidthStr::width(fitted.as_str()), 7);
    }

    /// The column widths the renderer truncates against are the widths the widget lays out.
    #[test]
    fn the_computed_columns_fill_the_inner_width_without_overflow() {
        for width in [40u16, 70, 77, 78, 95, 96, 119, 120, 200] {
            let widths = responsive_widths(width, false, false);
            let columns = table_columns(&widths, Rect::new(0, 0, width, 20));
            let used: u16 = columns.iter().sum::<u16>();
            let gaps = u16::try_from(columns.len() - 1).unwrap();
            assert_eq!(
                used + gaps,
                width - 2,
                "width {width}: columns {columns:?} plus spacing must fit the inner area"
            );
        }
    }

    #[test]
    fn a_long_address_ends_in_an_ellipsis_on_a_narrow_row() {
        let state = state_with("very-long-subdomain.example-provider.net", "node");
        let screen = draw(&state, 70);
        let row = screen
            .iter()
            .find(|line| line.contains("very-long-subd"))
            .unwrap_or_else(|| panic!("the row is on screen: {screen:#?}"));
        assert!(row.contains('…'), "the clipped address says so: {row}");
    }

    /// The tester's report is a cell like any other, and the `⇉` chain mark is why this one is special
    /// (`ADR-0246`). A long measurement is cut with an ellipsis **and keeps the mark**: the arrow is
    /// reserved two cells, so a row that says "this ran through a chain" does not lose that fact at
    /// the same moment its numbers are abbreviated.
    #[test]
    fn a_long_test_result_is_cut_with_an_ellipsis_and_keeps_the_chain_mark() {
        let state = state_with_row(ServerSummary {
            id: ServerId::new(),
            group_id: GroupId::new(),
            protocol: ProtocolKind::Vless,
            required_backend: RequiredBackend::SingBox,
            address: Arc::from("edge.example.net"),
            port: 443,
            name: Arc::from("node"),
            geo_country_code: None,
            geo_city: None,
            test_status: TestStatus::Available,
            latency_ms: Some(1234),
            speed_down_mbps: Some(56.7),
            speed_up_mbps: Some(8.9),
            traffic_up_total: 0,
            traffic_down_total: 0,
            sort_order: 0,
            search_key: Arc::from("key"),
            update_rev: 1,
            measured_via_chain: true,
            unencrypted: false,
            test_degree: None,
            colo: None,
        });
        let screen = draw(&state, 96);
        let row = screen
            .iter()
            .find(|line| line.contains("1234ms"))
            .unwrap_or_else(|| panic!("the row is on screen: {screen:#?}"));
        assert!(row.contains('…'), "the cut report says so: {row}");
        assert!(row.contains('⇉'), "the chain mark survives the cut: {row}");
        assert!(
            !row.contains("↑8.9"),
            "the part that did not fit is gone: {row}"
        );
    }

    #[test]
    fn a_long_name_ends_in_an_ellipsis_and_a_short_one_does_not() {
        let long = state_with("edge.example.net", &"a-name-longer-than-the-name-column");
        let screen = draw(&long, 70);
        let row = screen
            .iter()
            .find(|line| line.contains("a-name-long"))
            .unwrap_or_else(|| panic!("the row is on screen: {screen:#?}"));
        assert!(row.contains('…'), "the clipped name says so: {row}");

        let short = state_with("edge.net", "short-name");
        let screen = draw(&short, 70);
        assert!(screen.iter().any(|line| line.contains("short-name")));
        assert!(
            !screen.iter().any(|line| line.contains('…')),
            "a value that fits carries no mark: {screen:#?}"
        );
    }
}
