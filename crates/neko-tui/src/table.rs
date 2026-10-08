use crate::{state::UiState, theme};
use ratatui::{
    layout::{Constraint, Rect},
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
                Cell::from(format!("{:>4}", position + 1)),
                Cell::from(strategy_name_cell(strategy)),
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
        Table::new(rows, zapret_widths(area.width))
            .header(header)
            .column_spacing(1),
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
            Constraint::Length(4),
            Constraint::Min(6),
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
            Constraint::Length(12),
        ]
    } else {
        vec![
            Constraint::Length(1),
            Constraint::Length(1),
            Constraint::Length(4),
            Constraint::Min(16),
            Constraint::Length(7),
            Constraint::Length(14),
        ]
    }
}

/// The `WARP` view's table: Cloudflare profiles, not servers (`ADR-0104`).
///
/// `None` outside the view, which is what lets `render_server_panel` chain it ahead of the zapret and
/// server cases without a `cfg` of its own — the pair of functions here *is* the gate, and the default
/// build's half answers `None` for every state it can reach (`ADR-0084`).
///
/// The row is the whole profile, not a summary of one: the name, the `label()` the domain composes
/// (`transport · engine · endpoint · decoy`) and the verdict of the last probe. Nothing secret is
/// reachable from here by construction — [`neko_domain::warp::WarpProfileSummary`] cannot hold a key
/// (rule §22.11).
#[cfg(feature = "warp")]
#[must_use]
pub fn warp_table(state: &UiState, area: Rect) -> Option<(Table<'_>, usize)> {
    state.warp_view.then(|| {
        let profiles = state.warp_profiles();
        let visible =
            visible_projection_range(profiles.len(), state.warp_viewport_start, area.height);
        let cursor = state.warp_cursor_pos();
        // Read once for the whole table rather than per row: it is a fact about the sidecar, not about
        // a profile, and the marker below is the pair (chosen, carrying traffic).
        let up = state.warp_on();
        let mut rows = Vec::with_capacity(visible.len());
        for position in visible {
            let Some(profile) = profiles.get(position) else {
                continue;
            };
            let on_cursor = cursor == Some(position);
            let active = state.warp_profile_is_active(&profile.id);
            // The same three-value marker the server table uses, from the same pair of facts: `*` is
            // carrying traffic, `-` is the chosen row that is not, blank is neither. A profile that is
            // `active` while the tunnel is down is a real state — it is what `up` would start — and
            // painting it `*` would be the claim §22.18 exists to forbid.
            let marker = if active && up {
                "*"
            } else if active {
                "-"
            } else {
                " "
            };
            let style = if on_cursor {
                Style::default().bg(theme::SELECTION).fg(theme::TEXT)
            } else if active {
                Style::default().fg(theme::GREEN)
            } else {
                Style::default().fg(theme::TEXT)
            };
            let (result, result_style) = warp_test_result_display(profile);
            rows.push(
                Row::new(vec![
                    Cell::from(if on_cursor { ">" } else { " " }),
                    Cell::from(marker),
                    Cell::from(format!("{:>4}", position + 1)),
                    Cell::from(Line::from(Span::styled(
                        warp_protocol_badge(profile),
                        warp_badge_style(profile),
                    ))),
                    Cell::from(profile.endpoint.clone().unwrap_or_else(|| "—".to_owned())),
                    Cell::from(warp_profile_cell(profile)),
                    Cell::from(Line::from(Span::styled(result, result_style))),
                ])
                .style(style),
            );
        }
        let formatted = rows.len();
        let header = Row::new(vec![
            "",
            "c",
            "#",
            "proto",
            "address",
            "name",
            "test result",
        ])
        .style(
            Style::default()
                .fg(theme::MUTED)
                .add_modifier(Modifier::BOLD),
        );
        (
            Table::new(rows, warp_widths(area.width))
                .header(header)
                .column_spacing(1),
            formatted,
        )
    })
}

#[cfg(not(feature = "warp"))]
#[must_use]
pub fn warp_table(_state: &UiState, _area: Rect) -> Option<(Table<'_>, usize)> {
    None
}

/// Column widths for [`warp_table`], responsive the same way [`responsive_widths`] is: the name
/// column takes the leftover and the test column is dropped first, then the address.
///
/// Seven columns, matching the header: cursor, chosen/marker, `#`, `proto`, `address`, `name`,
/// `test result`.
///
/// **Two of the server table's nine are deliberately absent** — `s` and `traffic` — and this is the
/// one place the two tables differ in shape. Neither can hold a value here: `s` marks the row `Enter`
/// will connect to, and in this view `Enter` acts on the **cursor**, which is the first column
/// already; `traffic` is per-server accounting that a WARP profile has no counterpart for
/// (`WarpProfileSummary` carries no counters). A column that is blank in every row is not a column,
/// it is a hole — and drawing nine to look like the other table would be the interface claiming a
/// symmetry it does not have (`ADR-0037`). Every column that *does* carry a fact is the server
/// table's, with the server table's header names.
#[cfg(feature = "warp")]
fn warp_widths(width: u16) -> Vec<Constraint> {
    if width < 78 {
        vec![
            Constraint::Length(1),
            Constraint::Length(1),
            Constraint::Length(4),
            Constraint::Length(4),
            Constraint::Length(0),
            Constraint::Min(8),
            Constraint::Length(0),
        ]
    } else if width < 96 {
        vec![
            Constraint::Length(1),
            Constraint::Length(1),
            Constraint::Length(4),
            Constraint::Length(4),
            Constraint::Length(17),
            Constraint::Min(8),
            Constraint::Length(10),
        ]
    } else if width < 120 {
        vec![
            Constraint::Length(1),
            Constraint::Length(1),
            Constraint::Length(4),
            Constraint::Length(4),
            Constraint::Length(21),
            Constraint::Min(10),
            Constraint::Length(14),
        ]
    } else {
        vec![
            Constraint::Length(1),
            Constraint::Length(1),
            Constraint::Length(4),
            Constraint::Length(4),
            Constraint::Length(24),
            Constraint::Min(14),
            Constraint::Length(20),
        ]
    }
}

/// The protocol badge for a profile: the transport, and `x` when the sidecar is Xray.
///
/// The same rule [`protocol_badge`] applies to a server — `vlessx` for a Vless server that needs the
/// Xray backend — so the two tables spell the same distinction the same way. `WGx` is therefore
/// "`WireGuard`, through Xray", which is the combination this project measured as the one that tunnels
/// on this network (`ADR-0106`; MASQUE through `usque` did not).
#[cfg(feature = "warp")]
fn warp_protocol_badge(profile: &neko_domain::warp::WarpProfileSummary) -> String {
    use neko_domain::warp::{WarpEngineKind, WarpTunnelKind};
    let mut label = match profile.tunnel {
        WarpTunnelKind::WireGuard => "WG".to_owned(),
        WarpTunnelKind::Masque => "M".to_owned(),
    };
    if profile.engine == WarpEngineKind::Xray {
        label.push('x');
    }
    label
}

/// The badge's colour: [`theme::BROWN`] for `WGx`, muted for the rest.
///
/// The colour carries the *measured* fact rather than decorating the column: `WireGuard` through Xray
/// is the only combination that produced `warp=on` here, and the other three are either the transport
/// that did not connect (MASQUE, `ADR-0106`) or a pairing the resolver does not build. Colouring all
/// four alike would make the one thing the user needs to notice the one thing the table does not say.
#[cfg(feature = "warp")]
fn warp_badge_style(profile: &neko_domain::warp::WarpProfileSummary) -> Style {
    use neko_domain::warp::{WarpEngineKind, WarpTunnelKind};
    if profile.tunnel == WarpTunnelKind::WireGuard && profile.engine == WarpEngineKind::Xray {
        Style::default()
            .fg(theme::BROWN)
            .add_modifier(Modifier::BOLD)
    } else {
        Style::default().fg(theme::MUTED)
    }
}

/// The name column's cell: the name, the decoy it rides, and the one flag neither carries — that the
/// key was made somewhere else (`third_party_key`).
///
/// It used to hold `label()` — `transport · engine · endpoint · decoy` — and it no longer does, because
/// the transport, the engine and the endpoint are the `proto` and `address` columns now. What is left
/// for this cell is the decoy, which is the one fact about *how* the tunnel is disguised and has no
/// column of its own.
///
/// A named function rather than an inline `format!` for the reason `strategy_name_cell` is one: the
/// cell is then unit-tested without building twenty `Row`s. The flag is spelled out rather than
/// abbreviated because an unexplained `!` in a column is worse than a longer cell, and the fact it
/// carries is the one the user has to weigh before trusting the profile.
#[cfg(feature = "warp")]
fn warp_profile_cell(profile: &neko_domain::warp::WarpProfileSummary) -> String {
    let mut cell = profile.name.clone();
    if let Some(decoy) = &profile.decoy {
        cell.push_str(" · ");
        cell.push_str(decoy);
    }
    if profile.third_party_key {
        cell.push_str(" · чужой ключ");
    }
    cell
}

/// The `test result` column: the last probe's verdict, and which variant produced it.
///
/// The verdict text is the **domain's** ([`neko_domain::warp::WarpProfileSummary::verdict_cell`])
/// rather than a second spelling here, so the table, the `W` window and the CLI cannot describe the
/// same probe three ways. What the UI adds is the variant, which is the answer to the question the
/// column exists for in this subsystem: not "how fast" — a WARP profile has no latency counter — but
/// *which path worked*, and the measurement in `ADR-0106` is exactly that a profile's variants differ
/// in whether they work at all.
#[cfg(feature = "warp")]
fn warp_test_result_display(profile: &neko_domain::warp::WarpProfileSummary) -> (String, Style) {
    let mut cell = profile.verdict_cell();
    if let Some(variant) = &profile.last_ok_variant {
        cell.push_str(" · ");
        cell.push_str(variant);
    }
    (cell, warp_verdict_style(profile.verdict))
}

/// The verdict cell's colour: green for an answer that came through WARP, red for a refusal, amber
/// for an answer this parser does not understand, muted for a profile nobody has probed.
///
/// `None` is the muted case and not a zero: "never tested" is not "tested and failed", and painting
/// it red would be the same class of lie `ADR-0092` forbids one layer down.
#[cfg(feature = "warp")]
fn warp_verdict_style(verdict: Option<neko_domain::warp::WarpVerdict>) -> Style {
    use neko_domain::warp::WarpVerdict;
    match verdict {
        None => Style::default().fg(theme::MUTED),
        Some(WarpVerdict::On | WarpVerdict::Plus) => Style::default().fg(theme::GREEN),
        Some(WarpVerdict::Off | WarpVerdict::Unreachable) => Style::default().fg(theme::RED),
        Some(WarpVerdict::Error) => Style::default().fg(theme::YELLOW),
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
    // proportion, not about the number nine.
    let style = Style::default().fg(zapret_degree_color(degree.answered, degree.total));
    (label, style)
}

/// The colour of a strategy's `x/y` cell, from the numbers alone.
///
/// `≤2` answered is grey, a full house is green, and everything between is blue. The `total` guard
/// keeps a degenerate one- or two-endpoint set from painting everything green: a set that small has
/// no "partial" band to distinguish, so it follows the same rule as any other — only a full house is
/// green.
fn zapret_degree_color(answered: u32, total: u32) -> Color {
    if answered <= 2 {
        theme::MUTED
    } else if answered >= total && total > 2 {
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
        assert_eq!(zapret_degree_color(0, 9), theme::MUTED);
        assert_eq!(zapret_degree_color(1, 9), theme::MUTED);
        assert_eq!(zapret_degree_color(2, 9), theme::MUTED);
        assert_eq!(zapret_degree_color(3, 9), theme::BLUE);
        assert_eq!(zapret_degree_color(8, 9), theme::BLUE);
        assert_eq!(zapret_degree_color(9, 9), theme::GREEN);
        // A degenerate set has no partial band, so only a full house is green and the floor is grey.
        assert_eq!(zapret_degree_color(1, 1), theme::MUTED);
        assert_eq!(zapret_degree_color(2, 2), theme::MUTED);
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

/// The `WARP` profile table's cells and colours (`ADR-0104`).
///
/// The pure halves only: there is no render harness in this crate, so what is asserted is the text a
/// cell carries and the colour a verdict takes, which is the whole of what the row decides. The table
/// itself is built from those two, and a test that drew it would be asserting ratatui.
#[cfg(all(test, feature = "warp"))]
mod warp_table_tests {
    use super::{
        warp_badge_style, warp_profile_cell, warp_protocol_badge, warp_test_result_display,
        warp_verdict_style, warp_widths,
    };
    use crate::{state::test_warp_snapshot, theme};
    use neko_domain::warp::WarpVerdict;
    use ratatui::layout::Constraint;

    fn first(rows: &[(&str, &str)]) -> neko_domain::warp::WarpProfileSummary {
        test_warp_snapshot(rows)
            .profiles
            .into_iter()
            .next()
            .expect("the fixture built a row")
    }

    /// The profile cell carries the name and the decoy, and the transport, the engine and the
    /// endpoint are **not** in it any more — they are the `proto` and `address` columns, which is the
    /// whole of the shape change. Asserted as a negative as well as a positive, because "the cell got
    /// shorter" is exactly the edit that could silently drop the endpoint from the table entirely.
    #[test]
    fn the_profile_cell_is_the_name_and_the_decoy() {
        let profile = first(&[("a", "WARP (WireGuard)")]);
        let cell = warp_profile_cell(&profile);
        assert!(cell.starts_with("WARP (WireGuard)"), "{cell}");
        assert!(
            cell.contains("quic"),
            "the decoy rides with the name: {cell}"
        );
        assert!(
            !cell.contains("162.159.192.8"),
            "the endpoint has its own column now: {cell}"
        );
        assert!(
            !cell.contains("wireguard"),
            "and so do the transport and the engine: {cell}"
        );
    }

    /// The three facts that left the profile cell are each still reachable — from the two new cells
    /// and the badge. This is the test that would catch "the column was added but nothing feeds it".
    #[test]
    fn the_facts_that_left_the_profile_cell_have_a_column_each() {
        let profile = first(&[("a", "one")]);
        assert_eq!(
            profile.endpoint.as_deref(),
            Some("162.159.192.8:2408"),
            "the address column's source"
        );
        assert_eq!(
            warp_protocol_badge(&profile),
            "WGx",
            "the transport and the engine are one badge"
        );
        assert_eq!(
            warp_badge_style(&profile).fg,
            Some(theme::BROWN),
            "and the working combination is the brown one"
        );
    }

    /// The badge rule is [`protocol_badge`]'s: the transport, then `x` for the Xray sidecar. The
    /// other three combinations are asserted so that a fourth transport cannot be added without this
    /// test noticing, and so the colour rule is pinned as "only the measured one is brown".
    #[test]
    fn the_badge_names_the_transport_and_the_engine() {
        use neko_domain::warp::{WarpEngineKind, WarpTunnelKind};
        let mut profile = first(&[("a", "one")]);

        profile.tunnel = WarpTunnelKind::WireGuard;
        profile.engine = WarpEngineKind::Xray;
        assert_eq!(warp_protocol_badge(&profile), "WGx");
        assert_eq!(warp_badge_style(&profile).fg, Some(theme::BROWN));

        profile.engine = WarpEngineKind::Usque;
        assert_eq!(warp_protocol_badge(&profile), "WG");
        assert_eq!(
            warp_badge_style(&profile).fg,
            Some(theme::MUTED),
            "a pairing the resolver does not build is not painted as the working one"
        );

        profile.tunnel = WarpTunnelKind::Masque;
        assert_eq!(warp_protocol_badge(&profile), "M");
        profile.engine = WarpEngineKind::Xray;
        assert_eq!(warp_protocol_badge(&profile), "Mx");
        assert_eq!(warp_badge_style(&profile).fg, Some(theme::MUTED));
    }

    /// The `test result` column says *which variant* produced the verdict, which is the question the
    /// column answers in this subsystem — a WARP profile has no latency counter, and the measurement
    /// behind `ADR-0106` is that a profile's variants differ in whether they work at all.
    #[test]
    fn the_test_column_names_the_variant_that_worked() {
        let mut profile = first(&[("a", "one")]);
        assert_eq!(warp_test_result_display(&profile).0, "·", "never probed");

        profile.verdict = Some(WarpVerdict::On);
        profile.last_ok_variant = Some("wg-xray".to_owned());
        let (cell, style) = warp_test_result_display(&profile);
        assert_eq!(cell, "✓ · wg-xray", "the verdict and the path that gave it");
        assert_eq!(style.fg, Some(theme::GREEN));

        // A refusal is red and names no variant — nothing succeeded, so there is no path to name.
        profile.verdict = Some(WarpVerdict::Unreachable);
        profile.last_ok_variant = None;
        let (cell, style) = warp_test_result_display(&profile);
        assert_eq!(cell, "✗ нет ответа");
        assert_eq!(style.fg, Some(theme::RED));
    }

    /// The header and the width list are the same length, at every breakpoint. This is the assertion
    /// that catches a column added to one and not the other, which ratatui renders as a row that
    /// silently loses its last cell rather than as an error.
    #[test]
    fn every_breakpoint_has_a_width_for_every_header_cell() {
        const HEADER: [&str; 7] = ["", "c", "#", "proto", "address", "name", "test result"];
        for width in [40, 60, 77, 78, 95, 96, 119, 120, 200] {
            assert_eq!(warp_widths(width).len(), HEADER.len(), "at width {width}");
        }
    }

    /// A key made somewhere else is the one fact neither the name nor the label carries, and the one
    /// a user has to weigh before trusting the profile — so it is spelled out rather than abbreviated.
    #[test]
    fn a_third_party_key_is_named_rather_than_abbreviated() {
        let mut profile = first(&[("a", "imported")]);
        assert!(!warp_profile_cell(&profile).contains("чужой"));
        profile.third_party_key = true;
        assert!(warp_profile_cell(&profile).ends_with(" · чужой ключ"));
    }

    /// "Never probed" is not "probed and failed": the verdict cell is muted for the first and red for
    /// the second, which is the same distinction `ADR-0092` draws one layer down.
    #[test]
    fn an_unprobed_profile_is_muted_and_a_refusal_is_red() {
        assert_eq!(warp_verdict_style(None).fg, Some(theme::MUTED));
        assert_eq!(
            warp_verdict_style(Some(WarpVerdict::On)).fg,
            Some(theme::GREEN)
        );
        assert_eq!(
            warp_verdict_style(Some(WarpVerdict::Plus)).fg,
            Some(theme::GREEN),
            "WARP+ is the same tunnel on a paid plan"
        );
        assert_eq!(
            warp_verdict_style(Some(WarpVerdict::Off)).fg,
            Some(theme::RED)
        );
        assert_eq!(
            warp_verdict_style(Some(WarpVerdict::Unreachable)).fg,
            Some(theme::RED)
        );
        assert_eq!(
            warp_verdict_style(Some(WarpVerdict::Error)).fg,
            Some(theme::YELLOW),
            "an answer this parser does not understand is neither a success nor a refusal"
        );
    }

    /// Seven columns, and on a narrow terminal the **test result** goes first, then the address — the
    /// name and the badge are what the row is, and a table that dropped the name to keep a verdict
    /// would be the wrong trade at exactly the width where the trade has to be made.
    ///
    /// The name column is the one that keeps the leftover, at every breakpoint, which is the property
    /// the profile cell depends on: it is the only column whose content has no natural width.
    #[test]
    fn the_name_column_survives_a_narrow_terminal() {
        let narrow = warp_widths(60);
        assert_eq!(narrow.len(), 7);
        assert_eq!(
            narrow[6],
            Constraint::Length(0),
            "the test result goes first"
        );
        assert_eq!(narrow[4], Constraint::Length(0), "then the address");
        assert!(
            matches!(narrow[5], Constraint::Min(_)),
            "the name keeps the leftover: {narrow:?}"
        );
        assert_eq!(narrow[3], Constraint::Length(4), "the badge never goes");

        let middle = warp_widths(90);
        assert_eq!(middle[6], Constraint::Length(10));
        assert_eq!(middle[4], Constraint::Length(17));

        let wide = warp_widths(160);
        assert_eq!(wide[6], Constraint::Length(20));
        assert_eq!(wide[4], Constraint::Length(24));
        assert!(
            matches!(wide[5], Constraint::Min(14)),
            "and it is the widest of the four: {wide:?}"
        );
    }
}
