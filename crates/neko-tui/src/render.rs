use crate::{
    action::{Action, bindings},
    effects, layout, modal,
    state::{FlashSeverity, FocusPanel, GraphMode, UiState, ZapretControl},
    table, theme, traffic,
};
// The WARP control's own state enum, imported separately because an attribute on a nested
// `use`-tree item is not accepted by rustc (`ADR-0084`).
#[cfg(feature = "warp")]
use crate::state::WarpControl;
use neko_domain::{OperationKind, OperationState};
use ratatui::{
    Frame,
    layout::{Constraint, Direction, Layout, Rect},
    style::{Color, Modifier, Style},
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

    let (header, header_bg) = header_line(chunks[0].width, state);
    frame.render_widget(
        Paragraph::new(header).style(Style::default().bg(header_bg).fg(theme::HEADER_TEXT)),
        chunks[0],
    );

    let group_text = if let Some(text) = warp_group_text(state) {
        text
    } else if state.zapret_view {
        zapret_group_text(state)
    } else {
        state
            .current_group_index()
            .and_then(|i| state.groups.get(i))
            .map_or_else(
                || " G:- · no groups ".into(),
                |g| {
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
                        // The position in the *walk* order, not the index in `groups`: the list can
                        // be sorted, and `]` steps through the sorted order, so a bar numbering the
                        // database's order would jump `3/40` → `37/40` between two presses.
                        state.current_stored_group_position().unwrap_or(1),
                        state.groups.len(),
                        g.server_count,
                        profile,
                        source,
                        human_bytes(g.traffic_up_total),
                        human_bytes(g.traffic_down_total)
                    )
                },
            )
    };
    frame.render_widget(
        Paragraph::new(group_bar_line(
            chunks[1].width,
            group_text,
            !state.zapret_view && !state.warp_view && state.current_subscription().is_some(),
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

    // The three tables are mutually exclusive and each helper answers `None` outside its own view,
    // which is what lets this stay a plain chain: the WARP half is `cfg`-paired rather than `cfg`-ed
    // here, so the default build compiles the same expression (`ADR-0084`).
    let (table_widget, formatted) = if let Some(warp) = table::warp_table(state, chunks[3]) {
        warp
    } else if state.zapret_view {
        table::zapret_table(state, chunks[3])
    } else {
        table::server_table(state, chunks[3])
    };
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

/// The group bar's text while the virtual `Zapret` group is current.
///
/// It keeps the bar's shape (`G:<name>  i/n · …`) so the row still reads as a group, and replaces
/// the two fields that mean nothing here: there is no subscription and no per-group traffic behind a
/// view, so the engine's own state takes their place — which is the fact a user in this view is
/// actually looking for.
///
/// The counter is the one field that does *not* keep the shape. `i/n` over the navigation order
/// would have to be `1/75` here — the virtual entry's own position over a total that includes it —
/// and that is a lie in the only way this bar can tell one: 75 is a number no `[`/`]` walk reaches,
/// because the last real group is `74/74`. The virtual entry is not a position in `groups`, so it
/// gets a *name* instead (`Z`) and the denominator stays the count the walk actually visits.
/// Reporting the order's index instead would make the bar's own total disagree with the number the
/// user reaches by pressing `]` one group at a time.
fn zapret_group_text(state: &UiState) -> String {
    let profile = state
        .profiles
        .iter()
        .find(|p| p.active)
        .map_or("-", |p| p.name.as_str());
    format!(
        " G:Zapret  Z/{} · {} strateg · P:{} · engine: {} ",
        state.groups.len(),
        state.zapret_strategies().len(),
        profile,
        zapret_engine_label(&state.zapret),
    )
}

/// The group bar's text while the virtual `WARP` group is current (`ADR-0104`), or nothing.
///
/// An `Option` rather than a plain `String` so the caller can chain it ahead of the `Zapret` and
/// server cases without a `cfg` of its own: the pair of functions below is the `cfg`, and the default
/// build's half answers `None` for every state — which is every state it can be in, because the flag
/// it tests is only ever set by a key that build does not have (`ADR-0084`).
///
/// The counts are the profile total and the chosen profile, because that is what the table below is
/// showing: the bar must not count the real groups while the table is listing profiles.
#[cfg(feature = "warp")]
fn warp_group_text(state: &UiState) -> Option<String> {
    state.warp_view.then(|| {
        let active = state
            .warp
            .active_profile_id
            .as_deref()
            .and_then(|id| state.warp_profiles().iter().find(|p| p.id == id))
            .map_or("-", |profile| profile.name.as_str());
        format!(
            " G:WARP  {} prof · active: {} · w to hide ",
            state.warp_profiles().len(),
            active,
        )
    })
}

#[cfg(not(feature = "warp"))]
fn warp_group_text(_state: &UiState) -> Option<String> {
    None
}

/// The header's counting subject while the `WARP` view is current (`ADR-0104`), or nothing.
///
/// `(visible_start, total, subject, unit)`, the same tuple the other two branches produce, so the
/// title, the counter and its unit stay one decision. `cfg`-paired with [`warp_group_text`] and for
/// the same reason.
#[cfg(feature = "warp")]
fn warp_header_subject(state: &UiState) -> Option<(usize, usize, &'static str, &'static str)> {
    state.warp_view.then(|| {
        (
            state.warp_cursor_pos().map_or(0, |position| position + 1),
            state.warp_profiles().len(),
            "WARP Profiles",
            "prof",
        )
    })
}

#[cfg(not(feature = "warp"))]
fn warp_header_subject(_state: &UiState) -> Option<(usize, usize, &'static str, &'static str)> {
    None
}

/// The engine's own status, named for the bar.
///
/// Read from the whole snapshot rather than its `status` alone because a `Running` engine that
/// carries a `last_error` is upstream's *degraded* case — alive but not desynchronising, which is
/// the state §2 of `zapret-open-work.md` is about. Calling that "running" would be the same lie in
/// the bar that the `*` marker used to tell.
fn zapret_engine_label(snapshot: &neko_domain::ZapretEngineSnapshot) -> &'static str {
    use neko_domain::ZapretEngineStatus;
    match snapshot.status {
        ZapretEngineStatus::Idle => "off",
        // Not "running": an armed tier has been verified available and nothing is steering yet, and
        // a label that said "running" here would be the claim ADR-0037 forbids. The word also has to
        // differ from "off", because the group is present and `z` means "turn it off".
        ZapretEngineStatus::Armed => "armed",
        ZapretEngineStatus::Starting => "starting",
        ZapretEngineStatus::Running if snapshot.last_error.is_some() => "degraded",
        ZapretEngineStatus::Running => "running",
        ZapretEngineStatus::Stopping => "stopping",
        ZapretEngineStatus::Failed => "failed",
    }
}

/// Runtime ownership of the title row. One branch paints one surface plus one accent, and the
/// right-side virtual controls borrow that accent so the header reads as a single mode instead of
/// mixing a mode surface with fixed per-button colours.
#[derive(Clone, Copy)]
struct HeaderMode {
    marker: &'static str,
    label: &'static str,
    accent: Color,
    surface: Color,
    /// True while no plane owns the runtime, so the surface is the neutral gray one. There is no
    /// mode colour to borrow then and the controls fall back to their own defaults.
    neutral: bool,
}

/// What a right-side control says about the runtime, which decides how an inactive one is painted.
#[derive(Clone, Copy, PartialEq, Eq)]
enum ControlKind {
    /// A plain on/off toggle (`System SOCKS`, `TUN`). An off toggle is an ordinary option rather
    /// than a missing feature, so it keeps white text and only takes a colour once it is on.
    Toggle,
    /// An installed-state readout (`Service`, `Engine`). Its text follows the header mode colour,
    /// because it describes how the mode is being served rather than which mode is selected.
    Status,
    /// The zapret raw-tier toggle (`Zapret`). A toggle in every respect except colour, and it carries
    /// its own state rather than a `bool`: a zapret tier is a second packet plane rather than the
    /// proxy mode, and it has a third state the others cannot express — on, with the container router
    /// it needs gone. See [`ZapretControl`].
    Zapret(ZapretControl),
    /// The DNS resolver toggle (`DoT/DoH`). Like [`Self::Zapret`] it carries its own state rather than a
    /// `bool`, and for a sharper reason: the resolver's five states are already computed by the
    /// backend into [`neko_domain::DnsState`], so the view maps them to colours and invents nothing.
    ///
    /// It takes `DnsState` itself rather than a TUI-local mirror of it, unlike [`ZapretControl`].
    /// `ZapretControl` exists because the TUI *derives* it from several predicates (enabled, router
    /// availability, whether anything is steering); there is no such derivation here, so a second
    /// enum would be a second name for one value — the drift the codebase avoids elsewhere.
    Dns(neko_domain::DnsState),
    /// The WARP virtual-group control (`ADR-0104`). A toggle in every respect except colour, and it
    /// carries its own state for the same reason [`Self::Zapret`] does: "the group is shown" and "the
    /// emergency channel is up" are different facts, and only the second one is about traffic.
    ///
    /// Gated with the subsystem (`ADR-0084`). The variant has to carry the `cfg` rather than the whole
    /// enum: a private enum's unconstructed variant is a `dead_code` warning, and the default build
    /// cannot construct this one.
    #[cfg(feature = "warp")]
    Warp(WarpControl),
}

impl HeaderMode {
    /// `(key glyph, label)` colours for one runtime control. An active control always borrows the
    /// mode accent; inactive controls differ by kind, because an off toggle is still a usable option
    /// while an uninstalled service is not.
    fn control_style(self, kind: ControlKind, active: bool) -> (Color, Color) {
        match kind {
            // The zapret control decides its own colour from its own four states, and never borrows
            // the header's mode accent: it is a second packet plane, not a way of serving the current
            // mode. The colours are a progress readout of the tier's own life: blue while it is armed
            // and waiting, purple once a strategy's exit is steering, red when the container router
            // it needs is gone. Off keeps the ordinary inactive pair.
            ControlKind::Zapret(control) => match control {
                ZapretControl::Off => (theme::HEADER_MUTED, theme::HEADER_TEXT),
                ZapretControl::Armed => (theme::BLUE, theme::BLUE),
                ZapretControl::Active => (theme::PURPLE, theme::PURPLE),
                ZapretControl::Lost => (theme::RED, theme::RED),
            },
            // The resolver's control decides its own colour from the backend's own state, for the
            // same reason the zapret one does: it is a local service with its own life, not a way of
            // serving the current proxy mode, so borrowing the header's mode accent would make it
            // say something about the VPN that it does not mean.
            //
            // The three colours that are not `On` are a progress readout, and the two that could be
            // confused are kept apart deliberately: `Ready` (engine up, system resolver untouched) is
            // blue like an armed tier, because the machine's DNS is *not* going through us yet;
            // `Degraded` (applied, canary failing) is amber, because the machine's DNS *is* going
            // through us and the answers are wrong — the one state a user has to act on.
            ControlKind::Dns(state) => match state {
                neko_domain::DnsState::Off => (theme::HEADER_MUTED, theme::HEADER_TEXT),
                neko_domain::DnsState::Busy => (theme::CYAN, theme::CYAN),
                neko_domain::DnsState::Ready => (theme::BLUE, theme::BLUE),
                neko_domain::DnsState::On => (theme::PURPLE, theme::PURPLE),
                neko_domain::DnsState::Degraded => (theme::YELLOW, theme::YELLOW),
            },
            // The WARP control decides its own colour for the reason the zapret one does: the group
            // being shown is a fact about the view, not a way of serving the current proxy mode.
            // `Shown` is blue like an armed tier — the catalogue is on screen and waiting — and `Up`
            // is the lit purple, which is only ever reached once the probe has said `on|plus`
            // (rule §22.18), so a tunnel that carries nothing cannot paint itself as working.
            #[cfg(feature = "warp")]
            ControlKind::Warp(control) => match control {
                WarpControl::Hidden => (theme::HEADER_MUTED, theme::HEADER_TEXT),
                WarpControl::Shown => (theme::BLUE, theme::BLUE),
                WarpControl::Up => (theme::PURPLE, theme::PURPLE),
            },
            ControlKind::Toggle | ControlKind::Status if active => {
                let accent = self.active_accent(kind);
                (accent, accent)
            }
            ControlKind::Toggle => (theme::HEADER_MUTED, theme::HEADER_TEXT),
            ControlKind::Status => (theme::MUTED, theme::MUTED),
        }
    }

    /// Colour of an active control. `Service`/`Engine` read as "running" in green on the neutral
    /// gray header, where the header itself has no mode colour; a toggle can only be active while
    /// its own mode owns the header, but keeps a white fallback rather than a gray accent. `Zapret`
    /// and `Dns` never reach this: each carries its own pair from `control_style`, because neither
    /// is a way of serving the current mode — the tier is a second packet plane and the resolver is
    /// a local service.
    fn active_accent(self, kind: ControlKind) -> Color {
        match (self.neutral, kind) {
            (true, ControlKind::Status) => theme::GREEN,
            (true, ControlKind::Toggle) => theme::HEADER_TEXT,
            // Unreachable from `control_style`, which answers the zapret arm first; kept so this
            // match stays exhaustive, and purple because that is the "a strategy is steering" colour.
            (_, ControlKind::Zapret(_)) => theme::PURPLE,
            // Likewise unreachable, and purple for the same reason one level over: it is the resolver's
            // "on" colour, which is the only state in which this control is ever `active`.
            (_, ControlKind::Dns(_)) => theme::PURPLE,
            // Unreachable for the same reason as the two above — `control_style` answers this kind
            // first — and purple because that is the colour of the channel actually carrying traffic.
            #[cfg(feature = "warp")]
            (_, ControlKind::Warp(_)) => theme::PURPLE,
            (false, _) => self.accent,
        }
    }
}

// Effective header state follows the Go reference and handbook §15.7. Persisted/applied intent
// alone never paints the UI as connected: a plane must also be observed ready.
fn header_mode(state: &UiState) -> HeaderMode {
    if state.tun_active() {
        HeaderMode {
            marker: "●",
            label: "TUN",
            accent: theme::RED,
            surface: theme::HEADER_TUN_SURFACE,
            neutral: false,
        }
    } else if state.system_proxy_active() {
        HeaderMode {
            marker: "●",
            label: "SYSTEM",
            accent: theme::BLUE,
            surface: theme::HEADER_SYSTEM_SURFACE,
            neutral: false,
        }
    } else if state.primary_active() {
        HeaderMode {
            marker: "●",
            label: "SOCKS",
            accent: theme::GREEN,
            surface: theme::HEADER_SOCKS_SURFACE,
            neutral: false,
        }
    } else if state.aux_only_active() {
        // A channel is serving and nothing holds the Primary role. Neutral like the idle surface
        // (there is no mode colour to borrow), but a step lighter, and labelled for what is actually
        // up rather than falling through to "SERVER SELECTED" or "RUNTIME OFF" — both of which would
        // be wrong while a listener is answering.
        HeaderMode {
            marker: "●",
            label: "AUX",
            accent: theme::HEADER_MUTED,
            surface: theme::HEADER_AUX_SURFACE,
            neutral: true,
        }
    } else if state.selected_id.is_some() {
        HeaderMode {
            marker: "◆",
            label: "SERVER SELECTED",
            accent: theme::BLUE,
            surface: theme::HEADER_IDLE_SURFACE,
            neutral: true,
        }
    } else {
        HeaderMode {
            marker: "○",
            label: "RUNTIME OFF",
            accent: theme::HEADER_MUTED,
            surface: theme::HEADER_IDLE_SURFACE,
            neutral: true,
        }
    }
}

/// Right-side runtime controls. Every label keeps the same bracketed `Thing: [state]` shape so the
/// row scans uniformly, and the colour is decided by `HeaderMode` rather than per button. The
/// arguments are the owning `UiState` predicates rather than the state itself, which keeps the
/// label/active contract unit-testable without a full bootstrap fixture.
// The owning `UiState` predicates are passed as plain bools on purpose: it keeps the label/active
// contract unit-testable without a full bootstrap fixture, and a bundle struct would only move the
// same four fields one level down.
#[allow(clippy::fn_params_excessive_bools)]
fn runtime_buttons(
    system_proxy_active: bool,
    tun_active: bool,
    zapret: ZapretControl,
    dns: neko_domain::DnsState,
    service_installed: bool,
    backend: neko_domain::BackendMode,
) -> Vec<(&'static str, String, bool, ControlKind)> {
    let mut buttons = vec![
        (
            "o",
            "System SOCKS".to_owned(),
            system_proxy_active,
            ControlKind::Toggle,
        ),
        ("t", "TUN".to_owned(), tun_active, ControlKind::Toggle),
        (
            "z",
            "Zapret".to_owned(),
            !matches!(zapret, ZapretControl::Off),
            ControlKind::Zapret(zapret),
        ),
        // The resolver sits beside the raw tier, which is where the user asked for it: the two are
        // the subsystem toggles, and both carry their state in their own colour. `active` is the
        // `On` predicate — the same one [`UiState::dns_on`] exposes — and the colour comes from the
        // state itself, so a `Degraded` resolver is amber rather than falsely lit.
        //
        // The label names the *transports*, not the subsystem, because that is the fact a reader
        // cannot get from the key or the colour: the resolver speaks DoT and DoH upstream. Both, and
        // not one of them — `presets::CANDIDATES` gives every operator a `tls://` and an `https://`
        // candidate, `sweep` keeps each one that answers rather than picking per operator, and
        // `upstream_mode: parallel` asks them all. Naming a single protocol would be a claim the
        // config does not make.
        (
            "Z",
            "DoT/DoH".to_owned(),
            matches!(dns, neko_domain::DnsState::On),
            ControlKind::Dns(dns),
        ),
        (
            "d",
            if service_installed {
                "Service: [installed]".to_owned()
            } else {
                "Service: [not installed]".to_owned()
            },
            service_installed,
            ControlKind::Status,
        ),
    ];
    if service_installed {
        buttons.push((
            "b",
            match backend {
                neko_domain::BackendMode::Embedded => "Engine: [temporary]".to_owned(),
                neko_domain::BackendMode::Daemon => "Engine: [background]".to_owned(),
            },
            true,
            ControlKind::Status,
        ));
    }
    buttons
}

fn header_line(width: u16, state: &UiState) -> (Line<'static>, Color) {
    // Which table the header is counting: whichever virtual group is current, or the server
    // projection. One branch so the title, the counter and its unit can never disagree with the
    // table below. The WARP half comes first because the two views are mutually exclusive and
    // `warp_header_subject` answers `None` outside its own view — which is also what keeps this
    // branch free of `cfg` (`ADR-0084`).
    let (visible_start, total, subject, unit) = if let Some(warp) = warp_header_subject(state) {
        warp
    } else if state.zapret_view {
        (
            state.zapret_cursor_pos().map_or(0, |position| position + 1),
            state.zapret_strategies().len(),
            "Zapret Strategies",
            "strat",
        )
    } else {
        (
            state
                .catalog
                .cursor_pos(state.cursor_id)
                .map_or(0, |position| position + 1),
            state.catalog.projection.len(),
            "Proxy Servers",
            "srv",
        )
    };
    let mode = header_mode(state);
    let background = mode.surface;
    let primary = state.primary_connection().map_or_else(
        || "-".into(),
        |connection| connection.socks_addr.to_string(),
    );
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
        " 🐱 NekoTUI — {subject}  {} {}{detail} | {visible_start}/{total} {unit}  [{:?}]",
        mode.marker, mode.label, state.mode,
    );
    // The WARP indicator (handbook §14.2): the phase's marker, the transport while one is known, and
    // `PRIMARY` when the emergency channel holds the Primary. It never claims `Up` unless the last
    // probe was `On|Plus` — `warp_on`/`warp_marker` read the processed snapshot, not the process.
    //
    // Gated with the subsystem (`ADR-0084`): `warp_marker` and the `warp` field do not exist without
    // the feature, and an indicator drawn from an absent field would be a header segment claiming a
    // state the build cannot observe.
    #[cfg(feature = "warp")]
    {
        left.push_str(" | ");
        left.push('w');
        left.push(state.warp_marker());
        if let Some(variant) = &state.warp.variant {
            left.push(' ');
            left.push_str(variant);
        }
        if state.warp.primary_held {
            left.push_str(" PRIMARY");
        }
    }
    let runtime_buttons = runtime_buttons(
        state.system_proxy_active(),
        state.tun_active(),
        state.zapret_control(),
        state.dns.state,
        state.service.installed,
        state.mode,
    );
    // The `warp` control sits directly after `zapret` (`ADR-0104`), which is where the user asked for
    // it: the two are the virtual groups, and the header then reads as the subsystems in walk order.
    //
    // It is inserted by **finding** `zapret` rather than at a fixed index, so a future reorder of the
    // row cannot silently move it — the position of a button is not something a later edit should be
    // able to break from three files away.
    //
    // Inserted here rather than inside `runtime_buttons` because the whole subsystem is `cfg`-gated
    // (`ADR-0084`) and an attribute on a `vec!` element is not something rustc accepts. The binding is
    // **shadowed** rather than declared `mut`, because in a default build the block below does not
    // exist and a `mut` that nothing mutates is a warning.
    #[cfg(feature = "warp")]
    let runtime_buttons = {
        let mut buttons = runtime_buttons;
        let control = state.warp_control();
        let at = buttons
            .iter()
            .position(|(key, ..)| *key == "z")
            .map_or(buttons.len(), |index| index + 1);
        buttons.insert(
            at,
            (
                "w",
                "Warp".to_owned(),
                control.is_shown(),
                ControlKind::Warp(control),
            ),
        );
        buttons
    };
    let mut right = String::new();
    for (key, label, _, _) in &runtime_buttons {
        right.push('┤');
        right.push_str(key);
        right.push_str("├ ");
        right.push_str(label);
        right.push(' ');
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
            .fg(mode.accent)
            .add_modifier(Modifier::BOLD),
    )];
    spans.push(Span::styled(
        " ".repeat(pad),
        Style::default().bg(background).fg(theme::HEADER_TEXT),
    ));
    if show_right {
        // An active control borrows the current mode accent (red on TUN, blue on system proxy, green
        // on SOCKS); `Service`/`Engine` read as running in green on the neutral gray header, while an
        // off `System SOCKS`/`TUN` stays white so the row never turns uniformly gray.
        for (key, label, active, kind) in runtime_buttons {
            let (key_fg, label_fg) = mode.control_style(kind, active);
            let key_style = Style::default()
                .bg(background)
                .fg(key_fg)
                .add_modifier(Modifier::BOLD);
            let label_style = Style::default().bg(background).fg(label_fg);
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
                OperationKind::LatencyTest | OperationKind::SpeedTest | OperationKind::ZapretTest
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
                OperationKind::ZapretTest => "zapret",
                _ => "test",
            };
            let total = operation
                .total
                .map_or_else(|| "?".to_owned(), |value| value.to_string());
            let prefix = format!(" {kind} {}/{total} · ", operation.completed);
            // A sweep counts *strategies* and reports one verdict each, so it shows the backend's own
            // running tally. It never fills `test_progress`, and rendering the pair below for it would
            // print `light 0 · full 0` — a measurement the sweep did not make, which is worse than
            // showing no number at all.
            if operation.kind == OperationKind::ZapretTest {
                let detail = operation.message.clone().unwrap_or_default();
                let suffix = "  ";
                let item_width = unicode_width::UnicodeWidthStr::width(prefix.as_str())
                    + unicode_width::UnicodeWidthStr::width(detail.as_str())
                    + suffix.len();
                if used.saturating_add(item_width) > budget {
                    break;
                }
                spans.push(Span::styled(
                    prefix,
                    Style::default().bg(theme::MANTLE).fg(theme::TEXT),
                ));
                spans.push(Span::styled(
                    detail,
                    Style::default()
                        .bg(theme::MANTLE)
                        .fg(theme::PURPLE)
                        .add_modifier(Modifier::BOLD),
                ));
                spans.push(Span::raw(suffix));
                used = used.saturating_add(item_width);
                continue;
            }
            let progress = operation.test_progress.unwrap_or_default();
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
    for binding in bindings().filter(|b| b.footer) {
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
        let Some(binding) = bindings().find(|b| b.action == *action) else {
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

#[cfg(test)]
mod tests {
    use super::*;
    use neko_domain::BackendMode;

    fn labels(buttons: &[(&'static str, String, bool, ControlKind)]) -> Vec<String> {
        buttons
            .iter()
            .map(|(_, label, _, _)| label.clone())
            .collect()
    }

    fn mode(accent: Color, neutral: bool) -> HeaderMode {
        HeaderMode {
            marker: "●",
            label: "TEST",
            accent,
            surface: theme::HEADER_IDLE_SURFACE,
            neutral,
        }
    }

    /// The right-side controls must read as one bracketed `Thing: [state]` family; the two service
    /// labels are also asserted by `scripts/verify-static.py`, which greps this file.
    #[test]
    fn runtime_controls_share_one_bracketed_label_shape() {
        let installed = runtime_buttons(
            false,
            false,
            ZapretControl::Off,
            neko_domain::DnsState::Off,
            true,
            BackendMode::Daemon,
        );
        assert_eq!(
            labels(&installed),
            [
                "System SOCKS",
                "TUN",
                "Zapret",
                "DoT/DoH",
                "Service: [installed]",
                "Engine: [background]"
            ]
        );

        let temporary = runtime_buttons(
            true,
            true,
            ZapretControl::Active,
            neko_domain::DnsState::On,
            true,
            BackendMode::Embedded,
        );
        assert_eq!(
            labels(&temporary),
            [
                "System SOCKS",
                "TUN",
                "Zapret",
                "DoT/DoH",
                "Service: [installed]",
                "Engine: [temporary]"
            ]
        );
        assert!(temporary[0].2, "the system-proxy flag is passed through");
        assert!(temporary[1].2, "the TUN flag is passed through");
        assert!(temporary[2].2, "an on zapret control is active");
        assert_eq!(temporary[2].0, "z", "the zapret control is bound to z");
        // The resolver sits immediately after the raw tier, and its key is the *uppercase* one so
        // the two controls can be shown at once — the pairing the user asked for.
        assert_eq!(temporary[3].0, "Z", "the DNS control is bound to shift+z");
        assert!(temporary[3].2, "an on resolver control is active");
    }

    /// The zapret control's four colours: blue while armed, purple once a strategy is steering, red
    /// when the container router is gone, and the ordinary inactive pair when off.
    ///
    /// Two of these are the user's report. The red state is the older one: before it, a lit control
    /// looked identical whether the tier could serve or not, so a user who had closed Docker saw a
    /// working-looking `zapret` and strategies that would not start. The blue/purple split is the
    /// newer one: arming made "the tier is on" and "something is going through it" different facts,
    /// and a single lit colour for both read as "a strategy is running" over a tier steering nothing.
    #[test]
    fn the_zapret_control_paints_its_four_states_distinctly() {
        let header = mode(theme::RED, false);
        assert_eq!(
            header.control_style(ControlKind::Zapret(ZapretControl::Off), false),
            (theme::HEADER_MUTED, theme::HEADER_TEXT)
        );
        assert_eq!(
            header.control_style(ControlKind::Zapret(ZapretControl::Armed), true),
            (theme::BLUE, theme::BLUE),
            "an armed tier steers nothing, so it is blue and not the lit purple"
        );
        assert_eq!(
            header.control_style(ControlKind::Zapret(ZapretControl::Active), true),
            (theme::PURPLE, theme::PURPLE),
            "a steering tier is purple whatever mode owns the header"
        );
        assert_eq!(
            header.control_style(ControlKind::Zapret(ZapretControl::Lost), true),
            (theme::RED, theme::RED),
            "a tier whose container router is gone is red, not purple"
        );
        // Red here is the *control's* meaning, not the TUN mode's: the same `RED` constant, chosen
        // for the same reason — something the user has to act on. Blue likewise is the control's,
        // not the `SYSTEM` mode's.
        assert_eq!(
            mode(theme::GREEN, false).control_style(ControlKind::Zapret(ZapretControl::Lost), true),
            (theme::RED, theme::RED)
        );
        assert_eq!(
            mode(theme::GREEN, false)
                .control_style(ControlKind::Zapret(ZapretControl::Armed), true),
            (theme::BLUE, theme::BLUE)
        );
    }

    /// `Engine` is a property of an installed service: without one there is no engine to name.
    #[test]
    fn engine_control_only_exists_while_the_service_is_installed() {
        let absent = runtime_buttons(
            false,
            false,
            ZapretControl::Off,
            neko_domain::DnsState::Off,
            false,
            BackendMode::Embedded,
        );
        assert_eq!(
            labels(&absent),
            [
                "System SOCKS",
                "TUN",
                "Zapret",
                "DoT/DoH",
                "Service: [not installed]"
            ]
        );
        assert!(absent.iter().all(|(key, _, _, _)| *key != "b"));
    }

    /// The resolver's five states are five distinct colours, and the two that matter most are kept
    /// apart: `On` is the lilac the user asked for, `Ready` is *not* lilac (the machine's DNS does
    /// not go through us yet), and `Degraded` is amber rather than either.
    ///
    /// This is the regression guard for the one mistake the pairing invites: making the DNS control
    /// borrow the header's mode accent the way `System SOCKS`/`TUN` do, which would paint a resolver
    /// that is off the same colour as one that is steering every lookup.
    #[test]
    fn the_dns_control_paints_its_five_states_distinctly() {
        let header = mode(theme::RED, false);
        assert_eq!(
            header.control_style(ControlKind::Dns(neko_domain::DnsState::Off), false),
            (theme::HEADER_MUTED, theme::HEADER_TEXT),
            "an off resolver is an ordinary option, not a missing feature"
        );
        assert_eq!(
            header.control_style(ControlKind::Dns(neko_domain::DnsState::Busy), false),
            (theme::CYAN, theme::CYAN),
            "a transaction in flight reads as work, not as a verdict"
        );
        assert_eq!(
            header.control_style(ControlKind::Dns(neko_domain::DnsState::Ready), true),
            (theme::BLUE, theme::BLUE),
            "the engine is up but the system resolver is untouched, so it is not lilac"
        );
        assert_eq!(
            header.control_style(ControlKind::Dns(neko_domain::DnsState::On), true),
            (theme::PURPLE, theme::PURPLE),
            "the enabled resolver is lilac, as requested"
        );
        assert_eq!(
            header.control_style(ControlKind::Dns(neko_domain::DnsState::Degraded), true),
            (theme::YELLOW, theme::YELLOW),
            "applied but failing is amber — the one state the user has to act on"
        );

        // And the five colours are **fixed**: the same pair whatever mode owns the header. That is the
        // property that matters, and it is stronger than "differs from the mode accent" — `Ready` is
        // deliberately the same blue as the `SYSTEM` mode accent, chosen as the resolver's own
        // "not through us yet" colour rather than borrowed from the header, so requiring the two to
        // differ would forbid a coincidence that carries no meaning.
        for state in [
            neko_domain::DnsState::Off,
            neko_domain::DnsState::Busy,
            neko_domain::DnsState::Ready,
            neko_domain::DnsState::On,
            neko_domain::DnsState::Degraded,
        ] {
            let expected = mode(theme::RED, true).control_style(ControlKind::Dns(state), true);
            for accent in [theme::RED, theme::BLUE, theme::GREEN, theme::HEADER_MUTED] {
                for neutral in [false, true] {
                    assert_eq!(
                        mode(accent, neutral).control_style(ControlKind::Dns(state), true),
                        expected,
                        "the resolver's {state:?} colour moved with the header's mode"
                    );
                }
            }
        }
    }

    /// An active control borrows the mode accent, so the whole header reads as one mode.
    #[test]
    fn active_controls_borrow_the_mode_accent() {
        for accent in [theme::RED, theme::BLUE, theme::GREEN] {
            let header = mode(accent, false);
            assert_eq!(
                header.control_style(ControlKind::Toggle, true),
                (accent, accent)
            );
            assert_eq!(
                header.control_style(ControlKind::Status, true),
                (accent, accent)
            );
        }
    }

    /// An off `System SOCKS`/`TUN` is an ordinary option, not a missing feature: it keeps the white
    /// label it has always had so the title row never turns uniformly gray.
    #[test]
    fn inactive_toggles_stay_white() {
        for accent in [theme::RED, theme::BLUE, theme::GREEN, theme::HEADER_MUTED] {
            for neutral in [false, true] {
                let header = mode(accent, neutral);
                assert_eq!(
                    header.control_style(ControlKind::Toggle, false),
                    (theme::HEADER_MUTED, theme::HEADER_TEXT)
                );
            }
        }
    }

    /// `Service`/`Engine` are readouts: an uninstalled service is gray, and an active one is green on
    /// the neutral gray header, which has no mode colour to borrow.
    #[test]
    fn service_and_engine_follow_the_header_colour() {
        assert_eq!(
            mode(theme::RED, false).control_style(ControlKind::Status, false),
            (theme::MUTED, theme::MUTED)
        );
        assert_eq!(
            mode(theme::RED, false).control_style(ControlKind::Status, true),
            (theme::RED, theme::RED)
        );
        assert_eq!(
            mode(theme::BLUE, false).control_style(ControlKind::Status, true),
            (theme::BLUE, theme::BLUE)
        );
        assert_eq!(
            mode(theme::GREEN, false).control_style(ControlKind::Status, true),
            (theme::GREEN, theme::GREEN)
        );
        assert_eq!(
            mode(theme::HEADER_MUTED, true).control_style(ControlKind::Status, true),
            (theme::GREEN, theme::GREEN),
            "a running service/engine is green while the header itself is neutral gray"
        );
    }

    /// The header's sixth state: an AUX channel is up and no Primary role is held.
    ///
    /// Two things are asserted, and both are the point of the state existing. The label names what is
    /// actually up (`AUX`) rather than falling through to `SERVER SELECTED` or `RUNTIME OFF`, and the
    /// surface is a step **lighter** than the idle one — the requested "yet another colour state",
    /// which is the only thing distinguishing it from an idle header at a glance.
    #[test]
    fn an_aux_only_runtime_gets_its_own_header_state() {
        use crate::state::test_state;
        use neko_domain::{AppliedConnection, ObservedSlot, RuntimeStatus, ServerId};

        let mut state = test_state();
        state.runtime.applied.slots.aux = RuntimeStatus::Running;
        state.runtime.observed.slots.push(ObservedSlot {
            slot: neko_domain::RuntimeSlot::Aux,
            pid: Some(7),
            ready: true,
        });
        state.runtime.applied.connections.push(AppliedConnection {
            server_id: ServerId::new(),
            socks_addr: "127.0.0.1:2081".parse().expect("a literal address"),
            primary: false,
            share_lan: false,
        });

        let header = header_mode(&state);
        assert_eq!(header.label, "AUX");
        assert_eq!(header.surface, theme::HEADER_AUX_SURFACE);
        assert!(header.neutral, "the AUX state borrows no mode colour");
        assert_ne!(
            theme::HEADER_AUX_SURFACE,
            theme::HEADER_IDLE_SURFACE,
            "the AUX surface is a distinct, lighter grey"
        );
        assert_eq!(theme::HEADER_AUX_SURFACE, Color::Rgb(54, 57, 76));
    }
}

#[cfg(test)]
mod zapret_group_bar_tests {
    use super::{zapret_engine_label, zapret_group_text};
    use crate::state::{test_state, test_zapret_catalog};
    use neko_domain::{ZapretEngineSnapshot, ZapretEngineStatus};

    /// A snapshot in the state a running plane is in, which is the only state the view exists in.
    fn running(status: ZapretEngineStatus) -> ZapretEngineSnapshot {
        ZapretEngineSnapshot {
            status,
            ..ZapretEngineSnapshot::default()
        }
    }

    /// The bar names the virtual entry instead of numbering it, and its denominator is the count
    /// `[`/`]` actually walks — so the number a user reads here is one they can reach.
    #[test]
    fn the_bar_names_the_virtual_group_and_counts_only_the_real_ones() {
        let mut state = test_state();
        state.zapret = running(ZapretEngineStatus::Running);
        state.zapret_view = true;
        state.zapret_catalog = test_zapret_catalog(&[("a", false), ("b", true)]);
        let text = zapret_group_text(&state);
        assert!(text.starts_with(" G:Zapret  Z/0 "), "{text}");
        assert!(text.contains("2 strateg"), "{text}");
        assert!(text.contains("engine: running"), "{text}");

        // With real groups present the denominator is their count — **not** the navigation order's
        // length. The order includes the virtual entry, so numbering it made the bar read `1/75` on
        // a machine with 74 real groups: a total no `]` walk reaches, because the last real group is
        // `74/74`. The virtual entry is named instead.
        let mut with_groups = test_state();
        with_groups.zapret = running(ZapretEngineStatus::Running);
        with_groups.groups = vec![neko_domain::GroupSummary {
            id: neko_domain::GroupId::new(),
            name: "manual".to_owned(),
            kind: neko_domain::GroupKind::Manual,
            revision: 0,
            server_count: 0,
            zapret_strategy_count: 0,
            traffic_up_total: 0,
            traffic_down_total: 0,
            last_update_at_ms: None,
            last_error: None,
        }];
        with_groups.status.current_group_id = with_groups.groups.first().map(|group| group.id);
        with_groups.zapret_view = true;
        let text = zapret_group_text(&with_groups);
        assert!(text.starts_with(" G:Zapret  Z/1 "), "{text}");
        // The virtual entry is still *in* the order — it is only the counter that does not number
        // it. If this ever stops being true the bar's denominator is hiding a real entry.
        assert_eq!(
            with_groups.group_count(),
            2,
            "the navigation order still holds both entries"
        );
    }

    /// Every engine state has a name, so no branch of the bar can fall through — and a `Running`
    /// engine that carries an error is *degraded*, not running: it is alive without desynchronising.
    #[test]
    fn the_engine_state_is_always_named() {
        for status in [
            ZapretEngineStatus::Idle,
            ZapretEngineStatus::Armed,
            ZapretEngineStatus::Starting,
            ZapretEngineStatus::Running,
            ZapretEngineStatus::Stopping,
            ZapretEngineStatus::Failed,
        ] {
            assert!(!zapret_engine_label(&running(status)).is_empty());
        }
        assert_eq!(
            zapret_engine_label(&running(ZapretEngineStatus::Running)),
            "running"
        );
        // An armed tier is on but not steering, and the label has to say both: "running" would claim
        // a packet is being touched, and "off" would contradict the group being present.
        assert_eq!(
            zapret_engine_label(&running(ZapretEngineStatus::Armed)),
            "armed"
        );

        let degraded = ZapretEngineSnapshot {
            last_error: Some("the daemon is up but its datapath is not active".to_owned()),
            ..running(ZapretEngineStatus::Running)
        };
        assert_eq!(zapret_engine_label(&degraded), "degraded");
    }
}

/// The `WARP` group's bar text, its header counter and its button (`ADR-0104`).
///
/// Gated with the feature the group is behind (`ADR-0084`): without it these functions answer `None`
/// for every state, which is a fact about the default build rather than about the group.
#[cfg(all(test, feature = "warp"))]
mod warp_group_render_tests {
    use super::{ControlKind, HeaderMode, warp_group_text, warp_header_subject};
    use crate::state::{WarpControl, test_state, test_warp_snapshot};
    use crate::theme;

    /// A state with the group open on a two-row catalogue, the second row chosen.
    fn open() -> crate::state::UiState {
        let mut state = test_state();
        state.set_warp(test_warp_snapshot(&[("a", "one"), ("b", "two")]));
        state.warp_group_shown = true;
        state.warp_view = true;
        state.warp_cursor = Some("a".to_owned());
        state
    }

    /// The bar counts the **profiles**, and names the chosen one. Counting the real groups here would
    /// put a number next to a table that is not showing them — the class of disagreement the bar
    /// exists to prevent.
    #[test]
    fn the_group_bar_counts_profiles_and_names_the_active_one() {
        let mut state = open();
        assert_eq!(
            warp_group_text(&state).as_deref(),
            Some(" G:WARP  2 prof · active: one · w to hide ")
        );

        // With nothing chosen the name falls back to a dash rather than to the first row: the active
        // profile is what `Enter` would start, and a bar that named a row the engine would not start
        // would be naming the wrong thing.
        state.warp.active_profile_id = None;
        assert_eq!(
            warp_group_text(&state).as_deref(),
            Some(" G:WARP  2 prof · active: - · w to hide ")
        );
    }

    /// No text when the view is closed, which is what lets the caller chain this ahead of the
    /// `Zapret` and server cases without a `cfg` of its own.
    #[test]
    fn a_closed_group_has_no_bar_text() {
        let mut state = open();
        state.warp_view = false;
        assert_eq!(warp_group_text(&state), None);
    }

    /// The header's subject is the profile table's, and the counter is the **row the cursor is on**,
    /// one-based, exactly as the other two branches report it — so the title, the counter and the unit
    /// remain one decision.
    #[test]
    fn the_header_counts_the_profiles_and_the_cursor_row() {
        let mut state = open();
        assert_eq!(
            warp_header_subject(&state),
            Some((1, 2, "WARP Profiles", "prof"))
        );
        state.warp_cursor = Some("b".to_owned());
        assert_eq!(
            warp_header_subject(&state),
            Some((2, 2, "WARP Profiles", "prof"))
        );
        // A cursor that names nothing reports row 0 rather than row 1: "no row" is not "the first row".
        state.warp_cursor = Some("gone".to_owned());
        assert_eq!(
            warp_header_subject(&state),
            Some((0, 2, "WARP Profiles", "prof"))
        );
    }

    /// The button has three states and each takes a different colour, because the colour is the whole
    /// of what a one-letter control can say: absent, present-but-idle, and carrying traffic.
    ///
    /// `Hidden` keeps the **ordinary inactive pair**, the same one an off zapret tier and an off
    /// resolver use — so what is asserted is that it is not the lit pair and not either of the two
    /// live ones. The `Hidden` state is never actually drawn (the header inserts the button only while
    /// the group is present), so the point is that the exhaustive match has an answer for it rather
    /// than an accident of which arm happens to come first.
    #[test]
    fn the_button_is_muted_while_hidden_blue_while_shown_and_purple_while_up() {
        // The neutral mode is the one where the controls fall back to their own defaults, which is
        // where a per-kind colour is observable at all: an owned mode paints its accent over the top.
        let mode = HeaderMode {
            marker: "·",
            label: "Idle",
            accent: theme::BLUE,
            surface: theme::MANTLE,
            neutral: true,
        };
        let style = |control| mode.control_style(ControlKind::Warp(control), false);
        let hidden = style(WarpControl::Hidden);
        let shown = style(WarpControl::Shown);
        let up = style(WarpControl::Up);
        assert_eq!(hidden, (theme::HEADER_MUTED, theme::HEADER_TEXT));
        assert_ne!(
            hidden, shown,
            "a hidden group must not look like a shown one"
        );
        assert_ne!(
            shown, up,
            "and a running tunnel must not look like an idle one"
        );
        assert_ne!(hidden, up);
        assert_eq!(
            shown,
            (theme::BLUE, theme::BLUE),
            "the catalogue is on screen"
        );
        assert_eq!(up, (theme::PURPLE, theme::PURPLE), "and the tunnel carries");
    }
}
