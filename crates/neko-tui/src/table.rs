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
mod tests {
    use super::{
        address_cell, chain_marker, colo_cell, protocol_badge, responsive_widths,
        service_badge_display, session_colo, stable_table_display_name, stable_table_name,
        test_result_display, visible_projection_range, zapret_widths,
    };
    use crate::theme;
    use neko_domain::{
        GroupId, ProtocolKind, RequiredBackend, ServerId, ServerLive, ServerSummary, TestStatus,
        ZapretTestDegree,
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

    /// The badge is letters only, and the one thing it cannot say with a letter — "measured, nothing
    /// answered" — stays a count. The three states must be distinguishable, because an empty cell
    /// already means "never measured".
    #[test]
    fn the_service_badge_separates_whole_partial_zero_and_unmeasured() {
        let degree = ZapretTestDegree {
            answered: 8,
            total: 9,
            clear_groups: vec!["Discord".into(), "Google".into(), "Cloudflare".into()],
            partial_groups: vec!["YouTube".into()],
        };
        assert_eq!(service_badge_display(Some(&degree)).0, "D+G+C+y");

        let nothing = ZapretTestDegree {
            answered: 0,
            total: 9,
            clear_groups: Vec::new(),
            partial_groups: Vec::new(),
        };
        assert_eq!(service_badge_display(Some(&nothing)).0, "0/9");

        assert_eq!(service_badge_display(None).0, "");
    }

    /// The `colo` column belongs to the WARP group; the `svc` column is a separate compile-time
    /// mode, off in this build. Turning the mode on inserts the badge without disturbing `colo`, and
    /// an ordinary group's table is unchanged down to the constraint list (`ADR-0223`).
    #[test]
    fn the_service_and_colo_columns_exist_only_when_the_group_asks_for_them() {
        assert!(
            !neko_domain::WARP_SERVICE_SUITE_ENABLED,
            "the service suite is compiled out in this build"
        );
        assert_eq!(responsive_widths(120, false, false).len(), 9);
        assert_eq!(responsive_widths(120, true, false).len(), 10);
        assert_eq!(
            responsive_widths(120, true, false)[7],
            ratatui::layout::Constraint::Length(4),
            "with the suite compiled out, `colo` takes the slot it used to follow"
        );
        // The enabled shape stays testable even though this build does not use it.
        assert_eq!(responsive_widths(120, true, true).len(), 11);
        assert_eq!(
            responsive_widths(120, true, true)[7],
            ratatui::layout::Constraint::Length(7),
            "the badge sits between `name` (6) and `colo` (8)"
        );
        assert_eq!(
            responsive_widths(120, true, true)[8],
            ratatui::layout::Constraint::Length(4),
            "`colo` sits between `svc` (7) and `test result` (9)"
        );
    }

    /// A row number is allowed five cells, because the catalogue is documented to hold 50 000+
    /// servers and a four-cell column truncated every number above 9 999.
    #[test]
    fn the_row_number_column_fits_five_digits() {
        assert_eq!(
            responsive_widths(120, false, false)[3],
            ratatui::layout::Constraint::Length(5),
            "the server table's `#` column"
        );
        assert_eq!(
            zapret_widths(120)[2],
            ratatui::layout::Constraint::Length(5),
            "the zapret table's `#` column"
        );
    }

    /// A code the configuration calls undesirable is red; a wanted one inherits the row's colour, so
    /// the cursor and the applied-green row still read as themselves.
    #[test]
    fn an_unwanted_colo_is_red_and_a_wanted_one_is_not_painted_here() {
        let (code, style) = colo_cell(Some("DME"), true);
        assert_eq!(code, "DME");
        assert_eq!(style.fg, Some(theme::RED));

        let (code, style) = colo_cell(Some("ARN"), false);
        assert_eq!(code, "ARN");
        assert_eq!(style.fg, None, "a wanted code keeps the row's own colour");

        let (code, _) = colo_cell(None, false);
        assert_eq!(
            code, "—",
            "measured without an answer is an em dash, not a blank"
        );
    }

    /// The live overlay outranks the persisted measurement, and a trace with no `colo` does not
    /// erase what the last measurement knew (`ADR-0219`).
    #[test]
    fn a_live_colo_outranks_the_measured_one_and_an_empty_trace_does_not_erase_it() {
        let id = ServerId::new();
        let live = ServerLive {
            server_id: id,
            via: "wg:162.159.195.200:5956".into(),
            colo: Some("DME".into()),
        };
        assert_eq!(session_colo(Some("ARN"), Some(&live)), (Some("DME"), true));

        let no_colo = ServerLive {
            server_id: id,
            via: "h2".into(),
            colo: None,
        };
        assert_eq!(
            session_colo(Some("ARN"), Some(&no_colo)),
            (Some("ARN"), false),
            "an admission trace without a colo is not a measurement"
        );
        assert_eq!(session_colo(Some("ARN"), None), (Some("ARN"), false));
    }

    /// The address cell names the endpoint the session actually dialled, and marks it only when it
    /// differs from the saved one. MASQUE has no endpoint in its label, so it keeps the saved value.
    #[test]
    fn a_live_wireguard_endpoint_replaces_the_saved_address_with_a_marker() {
        let mut summary = badge_row(ProtocolKind::Wg, RequiredBackend::Xray);
        summary.address = Arc::from("162.159.192.10");
        summary.port = 2408;
        let moved = ServerLive {
            server_id: summary.id,
            via: "wg:162.159.195.200:5956".into(),
            colo: Some("DME".into()),
        };
        assert_eq!(
            address_cell(&summary, Some(&moved)),
            "162.159.195.200:5956~"
        );

        let same = ServerLive {
            server_id: summary.id,
            via: "wg:162.159.192.10:2408".into(),
            colo: Some("ARN".into()),
        };
        assert_eq!(
            address_cell(&summary, Some(&same)),
            "162.159.192.10:2408",
            "an unchanged endpoint is byte-for-byte what it was"
        );

        let masque = ServerLive {
            server_id: summary.id,
            via: "h2".into(),
            colo: Some("DME".into()),
        };
        assert_eq!(address_cell(&summary, Some(&masque)), "162.159.192.10:2408");
        assert_eq!(address_cell(&summary, None), "162.159.192.10:2408");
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

    fn badge_row(protocol: ProtocolKind, backend: RequiredBackend) -> ServerSummary {
        ServerSummary {
            id: ServerId::new(),
            group_id: GroupId::new(),
            protocol,
            required_backend: backend,
            address: Arc::from("example.com"),
            port: 443,
            name: Arc::from("node"),
            geo_country_code: None,
            geo_city: None,
            test_status: TestStatus::Unknown,
            latency_ms: None,
            speed_down_mbps: None,
            speed_up_mbps: None,
            traffic_up_total: 0,
            traffic_down_total: 0,
            sort_order: 0,
            search_key: Arc::from("node"),
            update_rev: 1,
            measured_via_chain: false,
            unencrypted: false,
            test_degree: None,
            colo: None,
        }
    }

    /// The suffix names the **stored** engine, and it is the whole answer: the same VLESS row reads
    /// `x` or `lx` depending on what the database says, never on what the classifier would say today
    /// (`ADR-0213`). That is what makes the badge honest after migration 26 — it moved the stored
    /// value, so the badge followed.
    #[test]
    fn the_engine_suffix_is_the_stored_backend() {
        assert_eq!(
            protocol_badge(&badge_row(ProtocolKind::Vless, RequiredBackend::Xray)),
            "VLESSx"
        );
        assert_eq!(
            protocol_badge(&badge_row(ProtocolKind::Vless, RequiredBackend::SingBoxLx)),
            "VLESSlx"
        );
        assert_eq!(
            protocol_badge(&badge_row(ProtocolKind::Vless, RequiredBackend::SingBox)),
            "VLESS"
        );
    }

    /// `WGx` and `MASQUEx` are **composed** badges: the protocol is `WG`/`MASQUE`, and `x` is the
    /// engine suffix every Xray-backed node gets. WARP's engine is fixed by the job, not by
    /// `required_backend`, so the stored value must never relabel the badge — neither to an `lx`
    /// pair the product does not have, nor to a doubled `WGxx`.
    #[test]
    fn wg_and_masque_are_wireguard_and_masque_over_xray() {
        for (protocol, badge) in [(ProtocolKind::Wg, "WGx"), (ProtocolKind::Masque, "MASQUEx")] {
            // A real WARP row stores `SingBox`: no sidecar is selected from that field.
            assert_eq!(
                protocol_badge(&badge_row(protocol, RequiredBackend::SingBox)),
                badge
            );
            // A row written before iteration 74 could still say `xray`; the engine is already in the
            // name and must not be appended twice.
            assert_eq!(
                protocol_badge(&badge_row(protocol, RequiredBackend::Xray)),
                badge
            );
            // And `lx` is not an engine WARP runs on in this build, so a stray value cannot create
            // a `WGlx`/`MASQUElx` badge that no process would back.
            assert_eq!(
                protocol_badge(&badge_row(protocol, RequiredBackend::SingBoxLx)),
                badge
            );
        }
        // AmneziaWG is the counter-example: `AWG` names a protocol and lx is its real engine, so it
        // is suffixed. `AWG` is the one WARP-family label that is not a protocol+engine pair.
        assert_eq!(
            protocol_badge(&badge_row(ProtocolKind::Awg, RequiredBackend::SingBoxLx)),
            "AWGlx"
        );
        // The widest badge is what the protocol column must fit: `TROJANlx!` is nine cells, and a
        // marked MASQUE row is one cell narrower.
        let mut widest = badge_row(ProtocolKind::Trojan, RequiredBackend::SingBoxLx);
        widest.unencrypted = true;
        assert_eq!(protocol_badge(&widest), "TROJANlx!");
        let mut masque = badge_row(ProtocolKind::Masque, RequiredBackend::SingBox);
        masque.unencrypted = true;
        assert_eq!(protocol_badge(&masque), "MASQUEx!");
    }

    /// The last mark is the one that matters before sending traffic (`ADR-0214`): no encryption at
    /// all. It is independent of the engine, so it sits after the engine suffix.
    #[test]
    fn an_unencrypted_node_says_so_with_a_bang_after_its_engine() {
        let mut summary = ServerSummary {
            id: ServerId::new(),
            group_id: GroupId::new(),
            protocol: ProtocolKind::Socks,
            required_backend: RequiredBackend::SingBox,
            address: Arc::from("127.0.0.1"),
            port: 1080,
            name: Arc::from("plain"),
            geo_country_code: None,
            geo_city: None,
            test_status: TestStatus::Unknown,
            latency_ms: None,
            speed_down_mbps: None,
            speed_up_mbps: None,
            traffic_up_total: 0,
            traffic_down_total: 0,
            sort_order: 0,
            search_key: Arc::from("plain"),
            update_rev: 1,
            measured_via_chain: false,
            unencrypted: true,
            test_degree: None,
            colo: None,
        };
        assert_eq!(protocol_badge(&summary), "SOCKS!");
        summary.protocol = ProtocolKind::Vless;
        summary.required_backend = RequiredBackend::SingBoxLx;
        assert_eq!(protocol_badge(&summary), "VLESSlx!");
    }

    #[test]
    fn virtual_rows_clip_at_end() {
        let range = visible_projection_range(100_000, 99_975, 82);
        assert_eq!(range, 99_975..100_000);
    }

    // ── the `⇉` mark (`§7.4`'s last line, `CD-14`; `[C]` and leading `↠` were the earlier shapes) ──

    /// A row whose last measurement ran through a chain says so, and one that did not is untouched.
    ///
    /// Both halves matter: the mark is the only place a chained number is distinguishable from a
    /// direct one, and a mark that appeared on every row would be a mark on none.
    #[test]
    fn a_chained_measurement_marks_the_result_cell() {
        let mut server = ServerSummary {
            id: ServerId::new(),
            group_id: GroupId::new(),
            protocol: ProtocolKind::Vless,
            required_backend: RequiredBackend::SingBox,
            address: Arc::from("example.com"),
            port: 443,
            name: Arc::from("node"),
            geo_country_code: None,
            geo_city: None,
            test_status: TestStatus::Available,
            latency_ms: Some(42),
            speed_down_mbps: None,
            speed_up_mbps: None,
            traffic_up_total: 0,
            traffic_down_total: 0,
            sort_order: 0,
            search_key: Arc::from("node"),
            update_rev: 1,
            measured_via_chain: false,
            unencrypted: false,
            test_degree: None,
            colo: None,
        };
        let (direct, _) = test_result_display(&server);
        assert_eq!(chain_marker(&server, direct.clone()), direct);
        assert!(!direct.contains("chain"));

        server.measured_via_chain = true;
        let (chained, _) = test_result_display(&server);
        assert_eq!(chain_marker(&server, chained), "42ms ⇉");
        // The suffix is what makes it fit a narrow column: `⇉` is one cell, `[C]` was four.
        assert_eq!(unicode_width::UnicodeWidthStr::width("⇉"), 1);
    }

    /// A row with no measurement has nothing to qualify. `" ⇉"` on an empty cell would claim a
    /// measurement that never happened — and a `Running` row is the case that reaches this in
    /// practice, because a test in flight is exactly when the cell is otherwise blank. (The mark was
    /// `[C]`; a leading `↠` was tried and reverted; see `chain_marker`.)
    #[test]
    fn a_blank_result_is_never_marked() {
        let server = ServerSummary {
            id: ServerId::new(),
            group_id: GroupId::new(),
            protocol: ProtocolKind::Vless,
            required_backend: RequiredBackend::SingBox,
            address: Arc::from("example.com"),
            port: 443,
            name: Arc::from("node"),
            geo_country_code: None,
            geo_city: None,
            test_status: TestStatus::Unknown,
            latency_ms: None,
            speed_down_mbps: None,
            speed_up_mbps: None,
            traffic_up_total: 0,
            traffic_down_total: 0,
            sort_order: 0,
            search_key: Arc::from("node"),
            update_rev: 1,
            measured_via_chain: true,
            unencrypted: false,
            test_degree: None,
            colo: None,
        };
        let (blank, _) = test_result_display(&server);
        assert_eq!(blank, "");
        assert_eq!(chain_marker(&server, blank), "");

        // A running row is not blank — it says so — and the mark still applies to it.
        let mut running = server;
        running.test_status = TestStatus::Running;
        let (text, _) = test_result_display(&running);
        assert_eq!(chain_marker(&running, text), "testing… ⇉");
    }
}

#[cfg(test)]
mod zapret_table_tests {
    use super::{
        group_badge, strategy_name_cell, test_outcome_display, tier_label, zapret_degree_color,
        zapret_test_display, zapret_widths,
    };
    use crate::theme;
    use neko_domain::{CapabilityTier, PlatformMask, TestOutcome, ZapretTestDegree};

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
            engine: neko_domain::EngineFamily::Nfqws1,
            last_test: outcome,
            last_test_at_ms: outcome.map(|_| 1),
            last_test_degree: degree,
            update_rev: 1,
        }
    }

    /// A degree with no group lists, for the tests that are about the numbers alone.
    ///
    /// The colour takes the whole degree rather than two counts because its third input —
    /// `partial_groups` — is the one the tester's second pass writes, and a caller that passed the
    /// counts alone would be silently dropping it.
    fn numbers(answered: u32, total: u32) -> ZapretTestDegree {
        ZapretTestDegree {
            answered,
            total,
            clear_groups: Vec::new(),
            partial_groups: Vec::new(),
        }
    }

    /// The engine badge tells a `1` strategy from a `2` one in the same cell as the name.
    #[test]
    fn the_name_cell_carries_the_engine_badge() {
        let mut nfqws1 = strategy(None, None);
        nfqws1.engine = neko_domain::EngineFamily::Nfqws1;
        assert_eq!(strategy_name_cell(&nfqws1), "1 general-alt9");
        let mut nfqws2 = strategy(None, None);
        nfqws2.engine = neko_domain::EngineFamily::Nfqws2;
        assert_eq!(strategy_name_cell(&nfqws2), "2 general-alt9");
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
        // Six columns now that `platforms` is gone (ADR-0044): cursor, `c`, `#`, strategy, tier,
        // test. The name still gets the leftover, and the columns after it still collapse first.
        let narrow = zapret_widths(60);
        assert_eq!(narrow.len(), 6);
        assert_eq!(narrow[0], ratatui::layout::Constraint::Length(1));
        assert_eq!(narrow[3], ratatui::layout::Constraint::Min(6));
        assert_eq!(narrow[4], ratatui::layout::Constraint::Length(0));
        assert_eq!(narrow[5], ratatui::layout::Constraint::Length(0));
        let wide = zapret_widths(140);
        assert_eq!(wide[3], ratatui::layout::Constraint::Min(16));
    }

    /// The cell says how much of the endpoint set answered, and names each service's state: whole in
    /// uppercase, partly in lowercase, absent when nothing of it came back.
    #[test]
    fn the_test_cell_shows_the_degree_and_the_services_that_answered_in_full() {
        let degree = ZapretTestDegree {
            answered: 7,
            total: 9,
            clear_groups: vec!["Discord".to_owned(), "Google".to_owned()],
            partial_groups: Vec::new(),
        };
        let (label, style) =
            zapret_test_display(&strategy(Some(TestOutcome::Unreachable), Some(degree)));
        assert_eq!(label, "7/9 D+G");
        assert_eq!(
            style.fg,
            Some(theme::BLUE),
            "7 of 9 is the partial band, whatever the verdict says"
        );

        // A service that lost one endpoint is named in lowercase, after the whole ones: the badge is
        // the claim (`D`) followed by its qualifier (`y`).
        let youtube_cut = ZapretTestDegree {
            answered: 8,
            total: 9,
            clear_groups: vec!["Discord".to_owned()],
            partial_groups: vec!["YouTube".to_owned()],
        };
        assert_eq!(
            zapret_test_display(&strategy(Some(TestOutcome::Unreachable), Some(youtube_cut))).0,
            "8/9 D+y"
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
            partial_groups: Vec::new(),
        };
        let (label, style) =
            zapret_test_display(&strategy(Some(TestOutcome::Reachable), Some(clean)));
        assert_eq!(label, "9/9 D+Y+G+C");
        assert_eq!(style.fg, Some(theme::GREEN));
    }

    /// A service that answered *nothing* is in neither list, and its absence is the whole signal.
    ///
    /// This is the case the lowercase case must not swallow: `8/9` with YouTube half-answered and
    /// `8/9` with YouTube entirely cut have the same numbers, and the badge is the only thing that
    /// tells them apart. If a cut group ever rendered as a lowercase initial, the badge would claim
    /// YouTube was partly working when it was not.
    #[test]
    fn a_service_that_answered_nothing_is_named_in_neither_case() {
        let degree = ZapretTestDegree {
            answered: 8,
            total: 9,
            clear_groups: vec!["Discord".to_owned(), "Google".to_owned()],
            partial_groups: vec!["Cloudflare".to_owned()],
        };
        let (label, _) =
            zapret_test_display(&strategy(Some(TestOutcome::Unreachable), Some(degree)));
        assert_eq!(
            label, "8/9 D+G+c",
            "YouTube answered nothing, so it is named in neither case — and a badge that showed it \
             as `y` would be claiming half of it worked"
        );
        assert!(
            !label.contains('Y') && !label.contains('y'),
            "a group with nothing in either list must not reach the badge: {label}"
        );
    }

    /// The colour is a gradient over the numbers: `≤2` grey, a full house green, in between blue.
    ///
    /// The bands are the user's rule, and the boundaries are the part worth pinning: a binary
    /// green/red made `8/9` and `0/9` look the same, which hides the strategy most worth trying.
    #[test]
    fn the_colour_is_a_gradient_over_the_numbers() {
        assert_eq!(zapret_degree_color(&numbers(0, 9)), theme::MUTED);
        assert_eq!(zapret_degree_color(&numbers(1, 9)), theme::MUTED);
        assert_eq!(zapret_degree_color(&numbers(2, 9)), theme::MUTED);
        assert_eq!(zapret_degree_color(&numbers(3, 9)), theme::BLUE);
        assert_eq!(zapret_degree_color(&numbers(8, 9)), theme::BLUE);
        assert_eq!(zapret_degree_color(&numbers(9, 9)), theme::GREEN);
        // A degenerate set has no partial band, so only a full house is green and the floor is grey.
        assert_eq!(zapret_degree_color(&numbers(1, 1)), theme::MUTED);
        assert_eq!(zapret_degree_color(&numbers(2, 2)), theme::MUTED);
    }

    /// The extra measurement reaches the row in exactly two places, and they must agree: the letter
    /// goes lower-case and the cell leaves green.
    ///
    /// This is the user's own report reproduced as a test — "9/9, but it does not work". A strategy
    /// that answered every endpoint over HTTP/1.1 and lost one over HTTP/2 is `9/9` by the number,
    /// and the number is deliberately kept (it is the one every previous run and every database row
    /// carries). What must not be kept is the *green*: green means "this works", and a group the
    /// second pass lost is a group the browser breaks in. So `9/9` with `YouTube` demoted reads
    /// `9/9 D+G+C+y` in blue — one cell, one claim, no contradiction.
    #[test]
    fn a_group_the_second_pass_lost_takes_the_cell_out_of_green() {
        let mut degree = numbers(9, 9);
        degree.clear_groups = vec![
            "Discord".to_owned(),
            "Google".to_owned(),
            "Cloudflare".to_owned(),
        ];
        assert_eq!(zapret_degree_color(&degree), theme::GREEN);

        // The demotion the runtime lands when the h2 pass disagrees: the group moves out of
        // `clear_groups` and into `partial_groups`, and the counts do not move at all.
        degree.partial_groups.push("YouTube".to_owned());
        assert_eq!(
            zapret_degree_color(&degree),
            theme::BLUE,
            "a 9/9 whose second measurement disagreed is not green"
        );

        let (label, style) = zapret_test_display(&strategy(
            Some(TestOutcome::Reachable),
            Some(degree.clone()),
        ));
        assert_eq!(
            label, "9/9 D+G+C+y",
            "the number survives; the letter drops"
        );
        assert_eq!(
            style.fg,
            Some(theme::BLUE),
            "the cell and the letter must tell the same story"
        );
    }

    /// A demoted group can never *promote* a row: the second pass only ever takes a group away.
    ///
    /// The runtime only asks for the h2 pass after a full house over h1, so a strategy that missed an
    /// endpoint was never asked over h2 — its `http2` list is empty and `partial_groups` is what the h1
    /// counts made it. Pinned here because a colour rule that read `partial_groups` as "measured
    /// something" instead of "lost something" would paint every partially-working row the same as a
    /// demoted full house, which is the confusion the gradient exists to prevent.
    #[test]
    fn a_partial_row_is_blue_with_or_without_a_second_pass() {
        let mut degree = numbers(8, 9);
        degree.partial_groups = vec!["YouTube".to_owned()];
        assert_eq!(zapret_degree_color(&degree), theme::BLUE);
        degree.partial_groups.clear();
        assert_eq!(
            zapret_degree_color(&degree),
            theme::BLUE,
            "8/9 is blue either way — the second pass is not what makes it blue"
        );
    }

    /// A `≤2` result is grey in the cell, not red: two endpoints answering is the "does not work"
    /// floor, and grey says "ignore this row" rather than "this row is broken".
    #[test]
    fn a_two_of_nine_row_is_grey() {
        let degree = ZapretTestDegree {
            answered: 2,
            total: 9,
            clear_groups: Vec::new(),
            partial_groups: Vec::new(),
        };
        let (label, style) =
            zapret_test_display(&strategy(Some(TestOutcome::Unreachable), Some(degree)));
        assert_eq!(label, "2/9");
        assert_eq!(style.fg, Some(theme::MUTED));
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
                    partial_groups: Vec::new(),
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
                    partial_groups: Vec::new(),
                })
            ))
            .0,
            "testing…"
        );
    }

    /// The badge is initials, case carries the whole/partial distinction, and a nameless group
    /// contributes nothing rather than a stray separator.
    ///
    /// The case is *set* from the list a name came in, not inherited from how the name was spelled:
    /// a `discord` in the clear list still renders `D`, because the runtime's spelling is not the
    /// badge's business and a name that happened to be lower-cased would otherwise silently read as
    /// "partial".
    #[test]
    fn the_badge_uses_initials_and_skips_a_nameless_group() {
        assert_eq!(group_badge(&[], &[]), "");
        assert_eq!(group_badge(&["YouTube".to_owned()], &[]), "Y");
        assert_eq!(group_badge(&[], &["YouTube".to_owned()]), "y");
        assert_eq!(
            group_badge(&[String::new(), "discord".to_owned()], &[]),
            "D"
        );
        // The whole services come first and the partial ones follow, joined as one run.
        assert_eq!(
            group_badge(
                &["Discord".to_owned(), "Google".to_owned()],
                &["YouTube".to_owned(), "Cloudflare".to_owned()]
            ),
            "D+G+y+c"
        );
        // A nameless entry in either list is skipped, and does not leave a separator behind it.
        assert_eq!(
            group_badge(&[String::new()], &[String::new(), "YouTube".to_owned()]),
            "y"
        );
    }
}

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
