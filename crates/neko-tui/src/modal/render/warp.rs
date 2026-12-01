//! The WARP add form and its notices.
//!
//! One family of `ModalState` arms, moved out of `modal::render` in iteration 100 (analysis stage
//! 2d). Shared geometry and helpers come from the parent module; the body of each arm is unchanged.

use super::super::{
    Constraint, Layout, Line, Margin, Modifier, Paragraph, Span, Style, Text, WarpTunnelKind, Wrap,
    fill_row, scan_dots, theme,
};
use crate::state::{ModalState, UiState};
use ratatui::{Frame, layout::Rect, widgets::Block};

pub(crate) fn render_proton(
    frame: &mut Frame,
    state: &UiState,
    modal: &ModalState,
    area: Rect,
    block: Block,
) {
    let ModalState::WarpAdd {
        proton,
        via,
        field,
        error,
        busy,
        ..
    } = modal
    else {
        return;
    };
    let (via, field, error, busy) = (*via, *field, error.as_deref(), *busy);
    let inner = area.inner(Margin {
        horizontal: 1,
        vertical: 1,
    });
    if inner.width == 0 || inner.height == 0 {
        return;
    }
    let working = matches!(
        busy,
        crate::state::WarpBusy::ProtonAcquiring | crate::state::WarpBusy::ProtonCreating
    );
    let invert = Style::default()
        .bg(theme::SELECTION)
        .fg(theme::TEXT)
        .add_modifier(Modifier::BOLD);
    let muted = Style::default().fg(theme::MUTED);
    let plain = if working {
        muted
    } else {
        Style::default().fg(theme::TEXT)
    };
    let row_style = |index: u8| {
        if working {
            muted
        } else if field == index {
            invert
        } else {
            plain
        }
    };
    let chunks = Layout::vertical([
        Constraint::Length(9),
        Constraint::Length(1),
        Constraint::Min(1),
        Constraint::Length(5),
    ])
    .split(inner);
    frame.render_widget(block.title(" WARP — ProtonVPN (free) "), area);
    let width = usize::from(inner.width);

    let account_value = proton.account.as_ref().map_or_else(
        || "not created — press Enter".to_owned(),
        |account| {
            format!(
                "{} · cert to {} · {} conn · {}",
                account.plan,
                neko_domain::format_unix_date(account.cert_expires_at),
                account.max_connect,
                if account.cert_mode.is_empty() {
                    "no certificate"
                } else {
                    account.cert_mode.as_str()
                }
            )
        },
    );
    let via_value = state
        .warp_via_selected(via)
        .map_or_else(|| "— (direct)".to_owned(), |port| format!(":{port}"));
    let country_value = proton.country().unwrap_or_else(|| "—".to_owned());
    let server_value = proton.server().map_or_else(
        || "—".to_owned(),
        |server| format!("{} · {}", server.name, server.entry_ip),
    );
    let port_value = format!("{} (UDP)", proton.port());

    let mut top: Vec<Line> = Vec::new();
    let rows = [
        (
            "Source",
            crate::state::AcquisitionSource::Proton.label().to_owned(),
        ),
        ("Account", account_value),
        ("Via", via_value),
        ("Country", country_value),
        ("Server", server_value),
        ("Port", port_value),
    ];
    for (index, (label, value)) in rows.iter().enumerate() {
        let row = format!("{label:<11} [ < {value:<40} > ]");
        top.push(Line::from(Span::styled(
            fill_row(row, width),
            row_style(u8::try_from(index).unwrap_or(0)),
        )));
    }
    top.push(Line::from(Span::styled(
        fill_row(" Create node ".to_owned(), width),
        if working {
            muted
        } else if field == 6 {
            invert
        } else {
            Style::default()
                .fg(theme::BLUE)
                .add_modifier(Modifier::BOLD)
        },
    )));
    top.push(Line::from(Span::styled(
        "  one guest account · one node in the WARP group · Enter on Account refreshes",
        muted,
    )));
    if working {
        top.push(Line::from(Span::styled(
            if matches!(busy, crate::state::WarpBusy::ProtonAcquiring) {
                "  contacting ProtonVPN…   Esc cancels the wait"
            } else {
                "  creating the Proton node…"
            },
            muted,
        )));
    } else {
        top.push(Line::from(""));
    }
    frame.render_widget(Paragraph::new(Text::from(top)), chunks[0]);
    frame.render_widget(
        Paragraph::new(Line::from(Span::styled(
            "─".repeat(usize::from(chunks[1].width)),
            muted,
        ))),
        chunks[1],
    );

    let mut info: Vec<Line> = Vec::new();
    match (&proton.account, &proton.catalog) {
        (None, None) => info.push(Line::from(Span::styled(
            "  no Proton account and no catalogue yet — Enter on Account creates both",
            muted,
        ))),
        (Some(_), None) => info.push(Line::from(Span::styled(
            "  account ready; no catalogue yet — Enter on Account fetches it",
            muted,
        ))),
        (None, Some(catalog)) => info.push(Line::from(Span::styled(
            format!(
                "  catalogue: {} free servers in {} countries",
                catalog.servers.len(),
                catalog.countries().len()
            ),
            muted,
        ))),
        (Some(_), Some(catalog)) => {
            info.push(Line::from(Span::styled(
                format!(
                    "  catalogue: {} free servers in {} countries{}",
                    catalog.servers.len(),
                    catalog.countries().len(),
                    if proton.stale { " · stale" } else { "" }
                ),
                if proton.stale {
                    Style::default().fg(theme::YELLOW)
                } else {
                    muted
                },
            )));
            info.push(Line::from(Span::styled(
                "  Proton free is one account at a time; every node shares this one key",
                muted,
            )));
        }
    }
    if let Some(server) = proton.server() {
        info.push(Line::from(Span::styled(
            format!(
                "  {} · {} · load {} · score {:.2}",
                server.name, server.country, server.load, server.score
            ),
            muted,
        )));
    }
    frame.render_widget(
        Paragraph::new(Text::from(info)).wrap(Wrap { trim: false }),
        chunks[2],
    );

    let mut footer: Vec<Line> = vec![
        Line::from(Span::styled(
            "↑/↓ rows · ←/→ or [ ] change the selection · Enter activates the row",
            muted,
        )),
        Line::from(Span::styled(
            "Enter on Account: create or refresh · Enter on Create node: write the node",
            muted,
        )),
        Line::from(Span::styled(
            "[Esc] close · the node is an ordinary WireGuard row in the WARP group",
            muted,
        )),
        Line::from(""),
    ];
    if let Some(value) = error {
        footer.push(Line::from(Span::styled(
            format!("Error: {value}"),
            Style::default().fg(theme::RED),
        )));
    }
    frame.render_widget(
        Paragraph::new(Text::from(footer)).wrap(Wrap { trim: false }),
        chunks[3],
    );
}

pub(crate) fn render(
    frame: &mut Frame,
    state: &UiState,
    modal: &ModalState,
    area: Rect,
    block: Block,
    _clamped_scroll: &mut Option<u16>,
) {
    match modal {
        ModalState::WarpAdd {
            source,
            transport,
            via,
            field,
            error,
            section,
            devices,
            device_index,
            devices_loaded,
            endpoints,
            endpoint_index,
            bottom_row,
            picking,
            busy,
            ..
        } => {
            if *source == crate::state::AcquisitionSource::Proton {
                render_proton(frame, state, modal, area, block);
                return;
            }
            let inner = area.inner(Margin {
                horizontal: 1,
                vertical: 1,
            });
            if inner.width == 0 || inner.height == 0 {
                return;
            }
            let selected = devices.get(*device_index);
            let is_new = selected.is_none();
            let creating = matches!(busy, crate::state::WarpBusy::CreatingDevice);
            let scanning = matches!(busy, crate::state::WarpBusy::Scanning { .. });
            let scan_budget = match busy {
                crate::state::WarpBusy::Scanning { budget, .. } => *budget,
                _ => 0,
            };
            let accepting = matches!(busy, crate::state::WarpBusy::Accepting);
            let cancelling = matches!(busy, crate::state::WarpBusy::Cancelling);
            // Five rows now (Source, Device, Transport, Get Via, action), a blank, and the terms
            // line; the busy sentence takes one more.
            let top_height = if creating { 8 } else { 7 };
            let chunks = Layout::vertical([
                Constraint::Length(top_height),
                Constraint::Length(1),
                Constraint::Min(1),
                // Create, a separator, the hotkey hints, the navigation hint and an error.
                Constraint::Length(5),
            ])
            .split(inner);
            frame.render_widget(block.title(" WARP — device + endpoint "), area);

            let invert = Style::default()
                .bg(theme::SELECTION)
                .fg(theme::TEXT)
                .add_modifier(Modifier::BOLD);
            let muted = Style::default().fg(theme::MUTED);
            let plain = Style::default().fg(theme::TEXT);
            let top_style = if creating { muted } else { plain };
            let bottom_style = if scanning || accepting || cancelling {
                muted
            } else {
                plain
            };
            // `Create device` is the action that still has work to do; `Selected` is a statement
            // about a stored device, so it is green rather than the blue of a pending action.
            let action_style = |active: bool| {
                if active {
                    invert
                } else {
                    Style::default()
                        .fg(if is_new { theme::BLUE } else { theme::GREEN })
                        .add_modifier(Modifier::BOLD)
                }
            };

            let width = usize::from(inner.width);
            let mut top: Vec<Line> = Vec::new();
            let source_row = format!(
                "Source      [ < {:<40} > ]",
                crate::state::AcquisitionSource::Warp.label()
            );
            top.push(Line::from(Span::styled(
                fill_row(source_row, width),
                if *section == 0 && *field == 0 {
                    invert
                } else {
                    top_style
                },
            )));
            let device_value =
                selected.map_or_else(|| "New".to_owned(), |device| device.name.clone());
            let device_row = format!("Device      [ < {device_value:<40} > ]");
            top.push(Line::from(Span::styled(
                fill_row(device_row, width),
                if *section == 0 && *field == 1 {
                    invert
                } else {
                    top_style
                },
            )));
            // The transport of a stored device is a fact about its credential, not a setting. The row
            // stays — a form that drops two rows when the selection moves reads as a different form.
            let transport_value = match selected.map_or(*transport, |device| device.kind) {
                WarpTunnelKind::WireGuard => "WireGuard (xray)",
                WarpTunnelKind::Masque => "MASQUE (xray)",
            };
            let transport_row = format!("Transport   [ < {transport_value:<40} > ]");
            top.push(Line::from(Span::styled(
                fill_row(transport_row, width),
                if *section == 0 && *field == 2 && is_new {
                    invert
                } else if is_new {
                    top_style
                } else {
                    muted
                },
            )));
            let via_value = if is_new {
                state
                    .warp_via_selected(*via)
                    .map_or_else(|| "— (direct)".to_owned(), |port| format!(":{port}"))
            } else {
                // An existing device was obtained earlier; this panel is not fetching it again.
                "—".to_owned()
            };
            let via_row = format!("Get Via     [ < {via_value:<40} > ]");
            top.push(Line::from(Span::styled(
                fill_row(via_row, width),
                if *section == 0 && *field == 3 && is_new {
                    invert
                } else if is_new {
                    top_style
                } else {
                    muted
                },
            )));
            top.push(Line::from(""));
            let action = if is_new {
                " Create device "
            } else {
                " Selected "
            };
            top.push(Line::from(Span::styled(
                fill_row(action.to_owned(), width),
                action_style(*section == 0 && *field == 4),
            )));
            top.push(Line::from(Span::styled(
                if is_new {
                    "  pressing Create accepts Cloudflare's terms of service"
                } else {
                    "  using Cloudflare's services means accepting its terms of service"
                },
                muted,
            )));
            if creating {
                top.push(Line::from(Span::styled(
                    "  obtaining a device from Cloudflare…   Esc cancels",
                    muted,
                )));
            }
            frame.render_widget(Paragraph::new(Text::from(top)), chunks[0]);

            frame.render_widget(
                Paragraph::new(Line::from(Span::styled(
                    "─".repeat(usize::from(chunks[1].width)),
                    muted,
                ))),
                chunks[1],
            );

            // The endpoint half. `Scan`, `Select node` and `Create` are rows of the same cursor as
            // the device form, drawn as full-width buttons (`ADR-0109`, `ADR-0217`): blue when
            // available, inverted when the cursor is on them, grey when the action cannot run. The
            // table header is drawn **before** any row exists (or any device is chosen), because an
            // empty table with no headings reads as a broken one.
            let bottom_selected = *section == 1;
            let accept_row = 2;
            let scan_style = if scanning || cancelling {
                muted
            } else if bottom_selected && *bottom_row == 0 {
                invert
            } else {
                Style::default()
                    .fg(theme::BLUE)
                    .add_modifier(Modifier::BOLD)
            };
            // Create needs **both** halves: a stored device and one of its measured endpoints. Grey
            // is the panel saying "this cannot run yet", not a hidden key; the row is still on the
            // navigation ring so `Enter` can explain what is missing.
            let accept_ready = selected.is_some() && endpoints.get(*endpoint_index).is_some();
            let accept_style = if scanning || accepting || cancelling {
                muted
            } else if !accept_ready {
                // Grey says the button cannot run yet, but the cursor still has to be visible on it:
                // the background marks focus while the text stays muted.
                if bottom_selected && *bottom_row == accept_row {
                    Style::default().bg(theme::SELECTION).fg(theme::MUTED)
                } else {
                    muted
                }
            } else if bottom_selected && *bottom_row == accept_row {
                invert
            } else {
                Style::default()
                    .fg(theme::BLUE)
                    .add_modifier(Modifier::BOLD)
            };
            // Scan, its hint, `Select node` and the table. `Create` lives in the footer, under this
            // half and above the hotkey hints.
            let bottom = Layout::vertical([
                Constraint::Length(1),
                Constraint::Length(1),
                Constraint::Length(1),
                Constraint::Min(1),
            ])
            .split(chunks[2]);
            // A batch can take seconds, so the row that started it says so: the dots cycle without
            // touching anything else on the panel, because a frozen button reads as a lost keypress.
            let scan_label = match busy {
                crate::state::WarpBusy::Scanning { started, .. } => {
                    format!(" [n] Scan {}", scan_dots(started.elapsed()))
                }
                crate::state::WarpBusy::Cancelling => " [n] Scan · cancelling…".to_owned(),
                _ => " [n] Scan ".to_owned(),
            };
            frame.render_widget(
                Paragraph::new(Line::from(Span::styled(
                    fill_row(scan_label, width),
                    scan_style,
                ))),
                bottom[0],
            );
            frame.render_widget(
                Paragraph::new(Line::from(Span::styled(
                    "  measure a small batch, then open the list with Select node",
                    muted,
                ))),
                bottom[1],
            );
            // `Select node` is the only way into the list. While the mode is on, the same row is
            // the hint that says how to leave it — the button *becomes* the mode's instructions.
            let select_style = if scanning || cancelling {
                muted
            } else if *picking {
                Style::default()
                    .fg(theme::YELLOW)
                    .add_modifier(Modifier::BOLD)
            } else if bottom_selected && *bottom_row == 1 {
                if endpoints.is_empty() { muted } else { invert }
            } else if endpoints.is_empty() {
                muted
            } else {
                Style::default()
                    .fg(theme::BLUE)
                    .add_modifier(Modifier::BOLD)
            };
            frame.render_widget(
                Paragraph::new(Line::from(Span::styled(
                    if *picking {
                        fill_row(
                            "  [Enter] chooses the highlighted node   [Esc] leaves the list"
                                .to_owned(),
                            width,
                        )
                    } else {
                        fill_row(" [s] Select node ".to_owned(), width)
                    },
                    select_style,
                ))),
                bottom[2],
            );

            let mut rows: Vec<Line> = Vec::new();
            let ep_width = width.saturating_sub(24).max(12);
            let header = format!(
                " {:>2} {}  {:<ep_width$} {:>4} {:>7}",
                "#", "S", "endpoint", "colo", "ping",
            );
            rows.push(Line::from(Span::styled(
                header,
                Style::default()
                    .fg(theme::MUTED)
                    .add_modifier(Modifier::BOLD),
            )));
            if !*devices_loaded {
                rows.push(Line::from(Span::styled("  reading devices…", muted)));
            } else if is_new {
                rows.push(Line::from(Span::styled(
                    "  create or select a device to measure endpoints",
                    muted,
                )));
            } else if endpoints.is_empty() {
                rows.push(Line::from(Span::styled(
                    "  no measured endpoints yet — choose Scan above",
                    muted,
                )));
            } else {
                let view_height = usize::from(bottom[3].height).saturating_sub(1).max(1);
                // The window follows whichever row the user is looking at: the star outside the
                // selection mode, the cursor inside it.
                let focus = if *picking {
                    *bottom_row
                } else {
                    *endpoint_index
                };
                let start = focus.saturating_sub(view_height.saturating_sub(1));
                for (index, endpoint) in endpoints.iter().enumerate().skip(start).take(view_height)
                {
                    // The row's backdrop follows the **cursor**, and only exists in the selection
                    // mode. The star follows the chosen endpoint and moves only on `Enter`, so a
                    // row the cursor passed over is not chosen.
                    let on_cursor = *picking && *bottom_row == index;
                    let star = if index == *endpoint_index { "*" } else { " " };
                    let colo = endpoint.colo.as_deref().unwrap_or("—");
                    let ping = endpoint
                        .latency_ms
                        .map_or_else(|| "—".to_owned(), |ms| format!("{ms}ms"));
                    let unwanted = endpoint
                        .colo
                        .as_deref()
                        .is_some_and(|code| state.colo_is_unwanted(code));
                    let base = if on_cursor { invert } else { bottom_style };
                    let colo_style = if on_cursor {
                        invert
                    } else if unwanted {
                        Style::default().fg(theme::RED)
                    } else {
                        bottom_style
                    };
                    let head = format!(
                        "{:>3} {}  {:<ep_width$} ",
                        index + 1,
                        star,
                        endpoint.label(),
                    );
                    let colo_text = format!("{colo:>4} ");
                    let used = head.chars().count() + colo_text.chars().count();
                    let tail = fill_row(ping, width.saturating_sub(used));
                    rows.push(Line::from(vec![
                        Span::styled(head, base),
                        Span::styled(colo_text, colo_style),
                        Span::styled(tail, base),
                    ]));
                }
            }
            frame.render_widget(Paragraph::new(Text::from(rows)), bottom[3]);

            let mut footer: Vec<Line> = Vec::new();
            // The pair the button would build is a note **on** the button, not a separate
            // `Selected:` row: the panel's last action is also its statement about what is chosen.
            // A missing half is a `?` in its place, so the note says *what* is missing rather than
            // disappearing when the form is incomplete.
            let account = selected
                .map(|device| device.name.clone())
                .unwrap_or_else(|| "?".to_owned());
            let node = endpoints
                .get(*endpoint_index)
                .map_or_else(|| "?".to_owned(), neko_domain::WarpEndpointSummary::label);
            let create_label = format!(" [y] Create WARP-node  [{account} + {node}] ");
            footer.push(Line::from(Span::styled(
                fill_row(create_label, width),
                accept_style,
            )));
            footer.push(Line::from(""));
            if creating {
                footer.push(Line::from(Span::styled(
                    "obtaining a device…   Esc cancels",
                    muted,
                )));
            } else if scanning {
                footer.push(Line::from(Span::styled(
                    format!("measuring up to {scan_budget} endpoints…   Esc cancels"),
                    muted,
                )));
            } else if cancelling {
                footer.push(Line::from(Span::styled(
                    "cancelling the scan…   Esc waits; nothing is closed over live tunnels",
                    muted,
                )));
            } else if accepting {
                footer.push(Line::from(Span::styled("creating the node…", muted)));
            } else {
                footer.push(Line::from("[r] erase list and rescan   [Esc] close"));
            }
            footer.push(Line::from(Span::styled(
                "↑/↓ one ring · ←/→ or [ ] walk devices · Enter activates the row",
                muted,
            )));
            if let Some(value) = error {
                footer.push(Line::from(Span::styled(
                    format!("Error: {value}"),
                    Style::default().fg(theme::RED),
                )));
            }
            frame.render_widget(
                Paragraph::new(Text::from(footer)).wrap(Wrap { trim: false }),
                chunks[3],
            );
        }
        ModalState::WarpNotice {
            title,
            message,
            // The panel is the place to fix this, so the notice says so and returns to it. What it
            // must not do is decide for the user: `previous` is the whole `WarpAdd`, cursor and
            // measured rows included (`ADR-0217`); it is not drawn here.
            previous: _,
        } => {
            frame.render_widget(
                Paragraph::new(format!(
                    "{message}\n\nEnter / Esc returns to the panel; nothing was written."
                ))
                .block(block.title(format!(" {title} ")))
                .wrap(Wrap { trim: false }),
                area,
            );
        }
        _ => {}
    }
}
