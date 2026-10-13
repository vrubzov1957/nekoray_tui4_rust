use crate::{
    action::{Action, bindings},
    chain_view::ChainControl,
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

pub fn draw(
    frame: &mut Frame,
    state: &mut UiState,
    share_pending: Option<crate::state::ConnectOrigin>,
) {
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
        modal::render(frame, state, share_pending);
        return;
    }
    let lay = layout::split(area);
    render_server_panel(frame, state, lay.server);
    render_log(frame, state, lay.log);
    render_footer(frame, state, lay.footer);
    if state.effects_enabled {
        effects::render(frame, area, state.effects_tick);
    }
    modal::render(frame, state, share_pending);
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

    let group_text = if state.zapret_view {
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
                        //
                        // `ADR-0114`: the walk includes the virtual `Zapret` entry while the tier is
                        // up, so the pair reads `warp 2/94 · default 3/94` on a machine where `]`
                        // from `warp` reaches `Zapret` — the numerator and the key name the same
                        // place. Without the tier the same machine reads `warp 1/93`.
                        state.current_group_number().unwrap_or(1),
                        // The denominator is the same walk (`ADR-0112`, `ADR-0114`): a group the user
                        // put away is one `]` cannot reach, and counting it would make the last
                        // reachable position read `n-1/n`.
                        state.group_count(),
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
            !state.zapret_view && state.current_subscription().is_some(),
            // Snapshot handbook §13.2: the restore hint is a button when a snapshot is saved and is
            // absent entirely when the backend does not offer the feature (`UI-5`). Both facts are
            // the state's, so the line stays a pure function of what it is handed.
            state.layer_capable(),
            state.layer.is_some(),
            state.layer_restore_running(),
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

    // The two tables are mutually exclusive and the zapret helper answers `None` outside its own
    // view, which is what lets this stay a plain chain. There is no third table any more: the `WARP`
    // group's nodes are `servers` rows, so the ordinary table draws them (`ADR-0112`).
    let (table_widget, formatted) = if state.zapret_view {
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
        // `Z` is still the entry's name — the marker that says this row is not a stored group — and
        // the number beside it is now its position in the walk (`ADR-0114`), which is 1 while the
        // entry is present, and whose denominator is the walk rather than `groups`: the bar has to
        // read `Z 1/94` on the machine where its neighbour reads `2/94`.
        " G:Zapret  Z {}/{} · {} strateg · P:{} · engine: {} ",
        state.current_group_number().unwrap_or(1),
        state.group_count(),
        state.zapret_strategies().len(),
        profile,
        zapret_engine_label(&state.zapret),
    )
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
    /// The DNS resolver toggle (`DoH`). Like [`Self::Zapret`] it carries its own state rather than a
    /// `bool`, and for a sharper reason: the resolver's five states are already computed by the
    /// backend into [`neko_domain::DnsState`], so the view maps them to colours and invents nothing.
    ///
    /// It takes `DnsState` itself rather than a TUI-local mirror of it, unlike [`ZapretControl`].
    /// `ZapretControl` exists because the TUI *derives* it from several predicates (enabled, router
    /// availability, whether anything is steering); there is no such derivation here, so a second
    /// enum would be a second name for one value — the drift the codebase avoids elsewhere.
    Dns(neko_domain::DnsState),
    /// The WARP virtual-group control (`ADR-0104`). A toggle in every respect except colour, and it
    /// carries its own state for the same reason [`Self::Zapret`] does: "the group is shown" and "a
    /// node of the group is connected" are different facts, and only the second one is about traffic
    /// (`ADR-0147`).
    ///
    /// Gated with the subsystem (`ADR-0084`). The variant has to carry the `cfg` rather than the whole
    /// enum: a private enum's unconstructed variant is a `dead_code` warning, and the default build
    /// cannot construct this one.
    #[cfg(feature = "warp")]
    Warp(WarpControl),
    /// The chain-mode control (`Shift+C`, handbook §7.2). Like [`Self::Zapret`] it carries its own
    /// state rather than a `bool`, and for the reason the maintainer asked for the button to take
    /// zapret's active colour: "the user asked for chain" and "the chain is carrying traffic" are
    /// different facts about the **plan**, not ways of serving the current proxy mode, so borrowing
    /// the header's mode accent would make it say something about the VPN that it does not mean.
    ///
    /// Three states, and the two lit ones are distinct: `Armed` (blue) is a plan, or an applied chain
    /// with nothing in it; `Active` (purple) is at least one member actually going through the chain.
    ///
    /// Unlike the gated variants this one has no `cfg`: there is no Cargo feature for chain (`CD-20`).
    Chain(ChainControl),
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
            // Three states since `ADR-0147`, and the two lit ones are kept apart the way the zapret
            // tier's are: `Shown` is blue like an armed tier — the group is on screen and waiting —
            // while `Active` is purple, the colour the zapret tier and the chain control use for "this
            // is carrying traffic rather than merely switched on". The purple is answered from
            // **connections** and not from a subsystem snapshot: there is no WARP phase to read any
            // more (`ADR-0117`), so a node's liveness is the ordinary connection state the table
            // already paints, and the header is repeating it rather than second-guessing it.
            #[cfg(feature = "warp")]
            ControlKind::Warp(control) => match control {
                WarpControl::Hidden => (theme::HEADER_MUTED, theme::HEADER_TEXT),
                WarpControl::Shown => (theme::BLUE, theme::BLUE),
                WarpControl::Active => (theme::PURPLE, theme::PURPLE),
            },
            // The chain control decides its own colour, for the same reason the WARP one does: it
            // reports a plan rather than the proxy mode. `Armed` is `BLUE` — the colour `§7.2` already
            // specifies, kept so a plan waiting for a Primary is still lit, because a control that only
            // lit once a Primary connected would read as "chain is off" at the moment the user had just
            // switched it on. `Active` is `PURPLE`, which is the zapret tier's "a strategy is steering"
            // colour and the one the maintainer asked the chain button to borrow: the chain is carrying
            // traffic, which is a stronger fact than "the mode is on". `Off` is the ordinary inactive
            // pair.
            ControlKind::Chain(control) => match control {
                ChainControl::Off => (theme::HEADER_MUTED, theme::HEADER_TEXT),
                ChainControl::Armed => (theme::BLUE, theme::BLUE),
                ChainControl::Active => (theme::PURPLE, theme::PURPLE),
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
            // Likewise unreachable — `control_style` answers this kind first — and purple because that
            // is the colour of the strongest chain state, which is the only one in which this control
            // is ever `active`.
            (_, ControlKind::Chain(_)) => theme::PURPLE,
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
    chain: ChainControl,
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
        // The label is `DoH`, the maintainer's requested shorthand: the resolver's upstream set is
        // still DoT **and** DoH (`presets::CANDIDATES` gives every operator both, `sweep` keeps each
        // that answers rather than picking per operator, and `upstream_mode: parallel` asks them
        // all), so the caption names the subsystem compactly rather than claiming one protocol.
        (
            "H",
            "DoH".to_owned(),
            matches!(dns, neko_domain::DnsState::On),
            ControlKind::Dns(dns),
        ),
        // The chain control, beside the other two mode controls. Its `active` flag is "the control is
        // lit at all" — the **intent** (`§7.2`) — while its colour comes from `ChainControl`, which
        // distinguishes a plan from a chain carrying traffic. `applied` is the footer's business. `C`
        // is the uppercase form the other shift-bound control (`H`) uses; the footer and the help
        // screen carry the full `shift+c` label from the binding registry.
        (
            "C",
            "Chain".to_owned(),
            !matches!(chain, ChainControl::Off),
            ControlKind::Chain(chain),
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
    // Which table the header is counting: the virtual `Zapret` group, or the server projection. One
    // branch so the title, the counter and its unit can never disagree with the table below. There is
    // no `WARP` branch any more — the group's nodes are counted by the projection like every other
    // group's (`ADR-0112`).
    let (visible_start, total, subject, unit) = if state.zapret_view {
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
    // The WARP indicator is gone (`ADR-0117`). It used to draw the phase's marker, the transport
    // while one was known, and `PRIMARY` when the emergency channel held the Primary — all three read
    // from a subsystem snapshot. There is no snapshot any more: a WARP node is an ordinary row, so
    // "which node is up" and "which node is Primary" are what the table and the group bar already
    // say, and a header segment repeating them was a second place for the same fact to be wrong.
    let runtime_buttons = runtime_buttons(
        state.system_proxy_active(),
        state.tun_active(),
        state.zapret_control(),
        state.dns.state,
        crate::chain_view::chain_control(&state.runtime.chain),
        state.service.installed,
        state.mode,
    );
    // The `warp` control sits directly after `zapret` (`ADR-0104`), which is where the user asked for
    // it. What the two have in common is that each names a subsystem whose state the header has to
    // carry, not that they are the same kind of row: `Zapret` is an entry the walk synthesises and
    // `WARP` is a real group this control can also *hide* (`ADR-0112`). The header is a list of
    // subsystems, so both belong in it and the order between them is the one the user chose.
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

/// One right-hand hint on the second line.
///
/// `pinned` is what keeps the restore button on screen (snapshot handbook §13.2 п.3): the collapse
/// loop drops hints from the end while the line does not fit, and a pinned hint is never the one it
/// drops. It is not an absolute guarantee — if even the pinned hint and the left-hand state cannot
/// share the width, the hint is simply not printed, because the left-hand state is authoritative and
/// a truncated group name is a worse lie than a missing key.
#[derive(Debug, Clone, Copy)]
struct BarHint {
    key: &'static str,
    label: &'static str,
    pinned: bool,
}

impl BarHint {
    const fn hint(key: &'static str, label: &'static str) -> Self {
        Self {
            key,
            label,
            pinned: false,
        }
    }

    /// Its rendered width, including the chip's brackets and the spaces around the label.
    fn width(self) -> usize {
        unicode_width::UnicodeWidthStr::width(format!("┤{}├ {} ", self.key, self.label).as_str())
    }
}

/// The right-hand hints for a group line, in priority order from left to right.
fn bar_hints(subscription: bool, layer_capable: bool) -> Vec<BarHint> {
    let mut actions = vec![
        BarHint::hint("[", "prev"),
        BarHint::hint("]", "next"),
        BarHint::hint("G", "groups"),
        BarHint::hint("P", "profiles"),
        BarHint::hint("N", "new"),
        BarHint::hint("R", "refresh all"),
        BarHint::hint("?", "help"),
    ];
    if subscription {
        actions.insert(2, BarHint::hint("U", "refresh"));
    }
    // Snapshot handbook §13.2: the restore button sits **between** `R` and `?`, and it is pinned so
    // the collapse loop cannot take it. Absent entirely without the capability (`UI-5`) — a hint for
    // a feature the backend does not have is a key that appears to do nothing.
    if layer_capable {
        let index = actions
            .iter()
            .position(|hint| hint.key == "?")
            .unwrap_or(actions.len());
        actions.insert(
            index,
            BarHint {
                key: "f",
                // No marker: the owner's decision (`ADR-0141` deviation 9) is that the **colour of
                // the text** is the one presence indicator — the button reads "restore" either way,
                // and the style below says whether there is anything to restore.
                label: "restore",
                pinned: true,
            },
        );
    }
    actions
}

fn group_bar_line(
    width: u16,
    mut left: String,
    subscription: bool,
    layer_capable: bool,
    layer_present: bool,
    layer_restoring: bool,
) -> Line<'static> {
    let mut actions = bar_hints(subscription, layer_capable);
    let budget = usize::from(width);
    if unicode_width::UnicodeWidthStr::width(left.as_str()) > budget {
        left = truncate(&left, budget);
    }
    let left_width = unicode_width::UnicodeWidthStr::width(left.as_str());

    // Handbook §15.8: collapse low-priority right-side hints one by one instead of making the
    // whole action strip disappear. The left group/profile/source state remains authoritative.
    //
    // Snapshot handbook §13.2 п.3: the hint the loop drops is the last **unpinned** one. A pinned
    // hint is skipped over rather than popped, so a narrow terminal loses `help` before it loses the
    // restore button — and when only pinned hints remain, the loop stops rather than emptying the
    // line.
    while actions.iter().any(|hint| !hint.pinned) {
        let right_width = actions.iter().map(|hint| hint.width()).sum::<usize>();
        if left_width.saturating_add(right_width).saturating_add(1) <= budget {
            break;
        }
        let Some(index) = actions.iter().rposition(|hint| !hint.pinned) else {
            break;
        };
        actions.remove(index);
    }

    let right_width = actions.iter().map(|hint| hint.width()).sum::<usize>();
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
        for hint in actions {
            // The restore button has **three** faces, and they are the owner's spelling
            // (`ADR-0141` deviation 9):
            //
            // * a snapshot exists — the text turns accent-blue and nothing is filled: the colour is
            //   the one presence indicator, by decision, in place of the `●` marker this replaced;
            // * a restore transaction is **running** — the button fills, the way the footer's active
            //   chips do, because "the machine is mid-transaction" is worth more than a colour;
            // * nothing is saved — an ordinary hint.
            let active = hint.pinned && layer_restoring;
            let present = hint.pinned && layer_present;
            let (key_style, label_style) = if active {
                (
                    Style::default()
                        .bg(theme::BLUE)
                        .fg(theme::BASE)
                        .add_modifier(Modifier::BOLD),
                    Style::default().bg(theme::MANTLE).fg(theme::BLUE),
                )
            } else if present {
                (
                    Style::default()
                        .bg(theme::SURFACE)
                        .fg(theme::BLUE)
                        .add_modifier(Modifier::BOLD),
                    Style::default().bg(theme::MANTLE).fg(theme::BLUE),
                )
            } else {
                (
                    Style::default()
                        .bg(theme::SURFACE)
                        .fg(theme::BLUE)
                        .add_modifier(Modifier::BOLD),
                    Style::default().bg(theme::MANTLE).fg(theme::MUTED),
                )
            };
            spans.push(Span::styled(format!("┤{}├", hint.key), key_style));
            spans.push(Span::styled(format!(" {} ", hint.label), label_style));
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

/// The log line's clock: `HH:MM:SS` **in the machine's timezone**.
///
/// `at_ms` is an epoch instant, which carries no zone of its own, so the offset is the machine's —
/// read once by [`crate::local_time`]. Printing the instant's own time of day, as this used to, is
/// printing `UTC` and leaves every reader to subtract their own timezone on every line.
///
/// A machine whose zone cannot be read keeps printing `UTC` — the clock this showed before, and never
/// a number invented from a half-read file.
fn format_log_clock(at_ms: i64) -> String {
    let offset_ms = crate::local_time::local_offset_seconds().saturating_mul(1_000);
    clock_of_day(at_ms.saturating_add(offset_ms))
}

/// The time of day of a **local** millisecond count, as `HH:MM:SS`.
///
/// Split out so that the arithmetic is testable without a zone: what it is given is already local,
/// and the only thing it decides is which hour of which day that instant falls in.
fn clock_of_day(local_ms: i64) -> String {
    let day_ms = 86_400_000i64;
    let seconds = local_ms.rem_euclid(day_ms) / 1000;
    format!(
        "{:02}:{:02}:{:02}",
        seconds / 3600,
        (seconds / 60) % 60,
        seconds % 60
    )
}

fn render_footer(frame: &mut Frame, state: &UiState, area: Rect) {
    // `§7.2`: while chain intent is on the footer is the chain's — the key hints, the notices and the
    // active-test strip alike. What carries the signal is the **colour of the text**, not the surface:
    // the maintainer asked for the coloured band to go, because a tinted strip across the whole footer
    // fights the text it has to stay legible against. So the surface is `MANTLE` in every state, and
    // the hints and the chain label are painted in the chain's blue while the mode is on.
    //
    // The colour follows the **intent**, not the applied fact: a plan waiting for a Primary is still
    // the mode the user turned on, and the colour is half of how they know. The other half is the
    // label below, because `ADR-0037` forbids a state the interface shows only as a hue.
    let chain = crate::chain_view::ChainFooter::of(&state.runtime);
    let surface = theme::MANTLE;
    // The one place the chain's colour is decided, read by the hints below and the label further down.
    // Two independent `is_on()` calls would be two answers to one question, and they would drift the
    // first time a fifth state is added.
    //
    // `BLUE` and inverted, not `RED`: the maintainer asked for blue, and the *shape* they asked for is
    // the one the zapret tier already uses — the key chip is a solid block of the accent with the dark
    // base colour for text. That is why the chain key hint and the ordinary key hint differ by which
    // colour is the block rather than by hue: while the mode is on, every key in the footer is painted
    // the way an active control is, so the footer reads as "this mode owns the keyboard" at a glance.
    let chain_on = chain.is_on();
    let hint_styles = if chain_on {
        (
            Style::default()
                .bg(theme::BLUE)
                .fg(theme::BASE)
                .add_modifier(Modifier::BOLD),
            Style::default().bg(surface).fg(theme::BLUE),
        )
    } else {
        (
            Style::default()
                .bg(theme::SURFACE)
                .fg(theme::BLUE)
                .add_modifier(Modifier::BOLD),
            Style::default().bg(surface).fg(theme::TEXT),
        )
    };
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
                OperationKind::LatencyTest
                    | OperationKind::SpeedTest
                    | OperationKind::ZapretTest
                    // Snapshot handbook §13.7: a restore reports its phase through the same strip, so
                    // "restoring the snapshot 3/6: applied" is visible without opening anything.
                    | OperationKind::LayerRestore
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
                OperationKind::LayerRestore => "snapshot",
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
                    Style::default().bg(surface).fg(theme::TEXT),
                ));
                spans.push(Span::styled(
                    detail,
                    Style::default()
                        .bg(surface)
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
                Style::default().bg(surface).fg(theme::TEXT),
            ));
            spans.push(Span::styled(
                light,
                Style::default()
                    .bg(surface)
                    .fg(theme::BLUE)
                    .add_modifier(Modifier::BOLD),
            ));
            spans.push(Span::styled(
                full,
                Style::default()
                    .bg(surface)
                    .fg(theme::GREEN)
                    .add_modifier(Modifier::BOLD),
            ));
            spans.push(Span::raw(suffix));
            used = used.saturating_add(item_width);
        }
        frame.render_widget(
            Paragraph::new(Line::from(spans)).style(Style::default().bg(surface)),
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
                Style::default().bg(surface).fg(color),
            )]))
            .style(Style::default().bg(surface)),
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
    // The chain state rides on the **right**, immediately before the version, rather than at the head
    // of the line. Both are status facts about the runtime rather than keys, so they read as one
    // group; and a line that took the head would push key hints off the right edge, while `§7.3` is
    // explicit that the hints are preserved.
    //
    // It yields to the version when the two cannot both fit: the versions are what a bug report needs,
    // and a mode indicator must never be the reason they disappear. The fallback drops the chain line
    // and keeps the version, which is the pre-existing footer on a narrow terminal.
    // The label is drawn as an **inverted chip**: a solid block of the chain's blue with the dark base
    // colour for the text, padded by a space of the same block on each side. That is what replaced the
    // square brackets — the maintainer asked for the chip instead of `[…]`, and the two together would
    // be two ways of saying "this is a badge". The padding spaces are part of the string rather than
    // part of the span's style because the width is computed from the string, and a chip whose measured
    // width disagreed with its painted width is how a footer loses its right edge.
    let chain_line = chain.text().map(|text| format!(" {text} "));
    let chain_width = chain_line
        .as_deref()
        .map_or(0, unicode_width::UnicodeWidthStr::width);
    let fits_both = version_width.saturating_add(chain_width) <= budget;
    let chain_line = if fits_both { chain_line } else { None };
    let right_width = if fits_both {
        version_width.saturating_add(chain_width)
    } else {
        version_width
    };
    let left_budget = budget.saturating_sub(right_width.saturating_add(1));
    for binding in bindings().filter(|b| b.footer) {
        let key = format!("┤{}├", binding.key);
        let label = format!(" {}  ", binding.label);
        let width = unicode_width::UnicodeWidthStr::width(key.as_str())
            + unicode_width::UnicodeWidthStr::width(label.as_str());
        if used.saturating_add(width) > left_budget {
            break;
        }
        spans.push(Span::styled(key, hint_styles.0));
        spans.push(Span::styled(label, hint_styles.1));
        used = used.saturating_add(width);
    }
    if right_width <= budget {
        spans.push(Span::styled(
            " ".repeat(budget.saturating_sub(used.saturating_add(right_width))),
            Style::default().bg(surface),
        ));
        if let Some(text) = chain_line {
            spans.push(Span::styled(
                text,
                Style::default()
                    .bg(theme::BLUE)
                    .fg(theme::BASE)
                    .add_modifier(Modifier::BOLD),
            ));
        }
        spans.push(Span::styled(
            version,
            Style::default().bg(surface).fg(theme::MUTED),
        ));
    }
    frame.render_widget(
        Paragraph::new(Line::from(spans)).style(Style::default().bg(surface)),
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
            ChainControl::Off,
            true,
            BackendMode::Daemon,
        );
        assert_eq!(
            labels(&installed),
            [
                "System SOCKS",
                "TUN",
                "Zapret",
                "DoH",
                "Chain",
                "Service: [installed]",
                "Engine: [background]"
            ]
        );

        let temporary = runtime_buttons(
            true,
            true,
            ZapretControl::Active,
            neko_domain::DnsState::On,
            ChainControl::Armed,
            true,
            BackendMode::Embedded,
        );
        assert_eq!(
            labels(&temporary),
            [
                "System SOCKS",
                "TUN",
                "Zapret",
                "DoH",
                "Chain",
                "Service: [installed]",
                "Engine: [temporary]"
            ]
        );
        assert!(temporary[0].2, "the system-proxy flag is passed through");
        assert!(temporary[1].2, "the TUN flag is passed through");
        assert!(temporary[2].2, "an on zapret control is active");
        assert_eq!(temporary[2].0, "z", "the zapret control is bound to z");
        // The resolver sits immediately after the raw tier, and its key is `shift+h` so the two
        // controls can be shown at once — the pairing the user asked for.
        assert_eq!(temporary[3].0, "H", "the DNS control is bound to shift+h");
        assert!(temporary[3].2, "an on resolver control is active");
        // The chain control follows the resolver, and its flag is the **intent**: the third call
        // below passes `false` with everything else on, which is the state this assertion is about.
        assert_eq!(temporary[4].0, "C", "the chain control is bound to shift+c");
        assert!(temporary[4].2, "an on chain intent lights the control");
    }

    /// The chain control's three states, and the property the maintainer asked for: a plan waiting for
    /// a Primary is lit blue, and a chain actually carrying traffic is lit purple — the same purple an
    /// active zapret tier takes.
    #[test]
    fn the_chain_control_paints_its_three_states_distinctly() {
        let header = mode(theme::RED, false);
        assert_eq!(
            header.control_style(ControlKind::Chain(ChainControl::Off), false),
            (theme::HEADER_MUTED, theme::HEADER_TEXT),
            "an off chain control is an ordinary option, not a missing feature"
        );
        assert_eq!(
            header.control_style(ControlKind::Chain(ChainControl::Armed), true),
            (theme::BLUE, theme::BLUE),
            "a plan is blue, not the lit purple"
        );
        assert_eq!(
            header.control_style(ControlKind::Chain(ChainControl::Active), true),
            (theme::PURPLE, theme::PURPLE),
            "a chain carrying traffic is purple, whatever mode owns the header"
        );
        // Purple here is the *control's* meaning, not the `SYSTEM` mode's or the zapret tier's: the
        // same `PURPLE` constant the active tier uses, chosen for the same reason.
        assert_eq!(
            header.control_style(ControlKind::Chain(ChainControl::Active), true),
            header.control_style(ControlKind::Zapret(ZapretControl::Active), true),
        );
    }

    /// The control is lit whenever the intent is on, and the button's `active` flag is that — while
    /// its *colour* carries the stronger fact.
    #[test]
    fn the_chain_control_lights_on_the_intent_alone() {
        let planned = runtime_buttons(
            false,
            false,
            ZapretControl::Off,
            neko_domain::DnsState::Off,
            ChainControl::Armed,
            false,
            BackendMode::Embedded,
        );
        let control = planned
            .iter()
            .find(|(key, ..)| *key == "C")
            .expect("the chain control is always present");
        assert!(control.2, "an intent with no primary is still lit");

        let off = runtime_buttons(
            false,
            false,
            ZapretControl::Off,
            neko_domain::DnsState::Off,
            ChainControl::Off,
            false,
            BackendMode::Embedded,
        );
        let control = off.iter().find(|(key, ..)| *key == "C").expect("present");
        assert!(!control.2);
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
            ChainControl::Off,
            false,
            BackendMode::Embedded,
        );
        assert_eq!(
            labels(&absent),
            [
                "System SOCKS",
                "TUN",
                "Zapret",
                "DoH",
                "Chain",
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

    /// The bar names the virtual entry and **numbers** it, and both halves of the pair are the walk
    /// `[`/`]` actually steps through (`ADR-0114`) — so the number a user reads here is one the key
    /// reaches.
    ///
    /// It used to read `Z/<count of groups>`: the entry was named and its position left out, which
    /// put the bar's two halves in two different orders — the denominator counted `groups` while `]`
    /// walked the entry plus `groups`. On a machine with 74 real groups that reads `Z/74` next to a
    /// neighbour reading `2/75`, and the pair is what the maintainer reported as "zapret is not
    /// counted in the list".
    #[test]
    fn the_bar_names_the_virtual_group_and_numbers_its_place_in_the_walk() {
        let mut state = test_state();
        state.zapret = running(ZapretEngineStatus::Running);
        state.zapret_view = true;
        state.zapret_catalog = test_zapret_catalog(&[("a", false), ("b", true)]);
        let text = zapret_group_text(&state);
        assert!(text.starts_with(" G:Zapret  Z 1/1 "), "{text}");
        assert!(text.contains("2 strateg"), "{text}");
        assert!(text.contains("engine: running"), "{text}");

        // With real groups present the denominator is the **navigation order's** length, which is
        // one more than `groups` because the order holds the virtual entry too. That is the same
        // total the neighbouring bar reads (`2/2` here), which is the property being held: one walk,
        // two readers, one number.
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
            warp_label: false,
        }];
        with_groups.status.current_group_id = with_groups.groups.first().map(|group| group.id);
        with_groups.zapret_view = true;
        let text = zapret_group_text(&with_groups);
        assert!(text.starts_with(" G:Zapret  Z 1/2 "), "{text}");
        // The virtual entry is still *in* the order, and now the bar's own number says so: the entry
        // is 1 of 2 and the real group is 2 of 2. If this ever stops being true the denominator is
        // hiding a real entry.
        assert_eq!(
            with_groups.group_count(),
            2,
            "the navigation order still holds both entries"
        );
        assert_eq!(
            with_groups.current_group_position(),
            Some(0),
            "the view is the order's first entry"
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

/// The WARP control in the header (`ADR-0104`, `ADR-0147`).
///
/// The bar text and the header counter the module beside this one used to hold are gone with the
/// second table (`ADR-0112`): the group's nodes are counted by the ordinary projection, and the bar
/// names the group from `groups` like any other. What is left is the **control**, which is the one
/// surface that answers about WARP as a whole rather than about the table.
///
/// It has **three** states. `ADR-0117` had cut it to two because the third one reported a tunnel
/// phase that no longer exists; `ADR-0147` restores it on a different footing — a connection, which
/// is a fact the runtime owns and the header can read, rather than a subsystem phase it cannot.
#[cfg(all(test, feature = "warp"))]
mod warp_control_render_tests {
    use super::{ChainControl, ControlKind, HeaderMode, ZapretControl};
    use crate::state::WarpControl;
    use crate::theme;
    use ratatui::style::Color;

    /// The neutral mode, which is the one where a per-kind colour is observable at all: an owned mode
    /// paints its own accent over the top of the controls.
    fn neutral() -> HeaderMode {
        HeaderMode {
            marker: "·",
            label: "Idle",
            accent: theme::BLUE,
            surface: theme::MANTLE,
            neutral: true,
        }
    }

    /// A mode that owns the header, in the TUN colour. The point of the owned mode is that it is the
    /// case in which a control *could* borrow the header's accent — so a WARP button that does not
    /// is a choice, not an accident of which mode happens to be on screen.
    fn owned(accent: Color) -> HeaderMode {
        HeaderMode {
            marker: "●",
            label: "TEST",
            accent,
            surface: theme::HEADER_IDLE_SURFACE,
            neutral: false,
        }
    }

    /// The button has two states and they take different colours, because the colour is the whole of
    /// what a one-letter control can say: put away, or present.
    ///
    /// `Hidden` keeps the **ordinary inactive pair**, the same one an off zapret tier and an off
    /// resolver use — so what is asserted is that it is not the shown pair. The state is reachable
    /// because `w` sets it and the group's row stays in `groups` while it does.
    #[test]
    fn the_button_is_muted_while_hidden_and_blue_while_shown() {
        let mode = neutral();
        let style = |control| mode.control_style(ControlKind::Warp(control), false);
        let hidden = style(WarpControl::Hidden);
        let shown = style(WarpControl::Shown);
        assert_eq!(hidden, (theme::HEADER_MUTED, theme::HEADER_TEXT));
        assert_ne!(
            hidden, shown,
            "a hidden group must not look like a shown one"
        );
        assert_eq!(
            shown,
            (theme::BLUE, theme::BLUE),
            "the group is on screen and waiting"
        );
    }

    /// A connected node paints it purple — the colour the zapret tier and the chain control take for
    /// the same claim (`ADR-0147`).
    ///
    /// The three assertions are one requirement read three ways. `Active` is distinct from `Shown`,
    /// which is the maintainer's request stated exactly: "the group is enabled" and "a node of it is
    /// connected" must not look the same. It is the **same purple** an active zapret tier and an
    /// active chain take, because the colour has to mean one thing across the header — "this is
    /// carrying traffic" — and a fourth shade for WARP would make the header a puzzle. And it does
    /// not borrow the mode's accent: the header is built here in the TUN colour, and a WARP button
    /// painted red would be saying something about the VPN that it does not mean.
    #[test]
    fn a_connected_node_paints_the_button_purple() {
        let mode = owned(theme::RED);
        let style = |control| mode.control_style(ControlKind::Warp(control), true);
        assert_eq!(style(WarpControl::Active), (theme::PURPLE, theme::PURPLE));
        assert_ne!(
            style(WarpControl::Active),
            style(WarpControl::Shown),
            "a connected node must not look like an idle group"
        );
        assert_eq!(
            style(WarpControl::Active),
            mode.control_style(ControlKind::Zapret(ZapretControl::Active), true),
            "purple means one thing across the header"
        );
        assert_eq!(
            style(WarpControl::Active),
            mode.control_style(ControlKind::Chain(ChainControl::Active), true),
            "purple means one thing across the header"
        );
    }
}

/// The chain footer, asserted on a **rendered buffer** rather than on a value (handbook §7.2, §7.3).
///
/// The two things chain changes about the footer are a span and a **surface**, and neither is visible
/// in a value: `render_footer` returns nothing. So these tests draw it into `ratatui`'s own
/// `TestBackend` — part of the crate this file already depends on, so not a new dependency (`R10`) —
/// and read the result back. This is the closest thing this repository has to the "TUI snapshot" the
/// handbook's §3.5 asks for; every other UI test here asserts a composed string, and a rendered
/// buffer is strictly stronger than that.
#[cfg(test)]
mod chain_footer_render_tests {
    use super::{render_footer, theme};
    use crate::state::{UiState, test_state};
    use ratatui::{Terminal, backend::TestBackend, layout::Rect, style::Color};

    const WIDTH: u16 = 200;

    /// The footer's one row, its backgrounds and its foregrounds.
    ///
    /// The colours come back as sets rather than as single cells: the footer paints its key glyphs on
    /// a chip of their own, so a `(0, 0)` check would be asserting the first hint rather than the
    /// property under test — which is exactly what the first draft of this test got wrong.
    fn footer_line(state: &UiState) -> (String, Vec<Color>, Vec<Color>) {
        let area = Rect::new(0, 0, WIDTH, 1);
        let mut terminal = Terminal::new(TestBackend::new(WIDTH, 1)).expect("a test terminal");
        terminal
            .draw(|frame| render_footer(frame, state, area))
            .expect("draw the footer");
        let buffer = terminal.backend().buffer();
        let line: String = (0..WIDTH)
            .filter_map(|x| buffer.cell((x, 0)).map(|cell| cell.symbol().to_owned()))
            .collect();
        let backgrounds = (0..WIDTH)
            .filter_map(|x| buffer.cell((x, 0)).map(|cell| cell.bg))
            .collect();
        let foregrounds = (0..WIDTH)
            .filter_map(|x| buffer.cell((x, 0)).map(|cell| cell.fg))
            .collect();
        (line, backgrounds, foregrounds)
    }

    /// Intent off is the ordinary footer: the ordinary surface, no chain line, and **no blue block** —
    /// the footer must not claim a mode the user has not asked for (`ADR-0037`). The `BLUE` *background*
    /// is the signal, not the blue foreground: the ordinary key hints already print blue glyphs on
    /// `SURFACE`, so a test that looked at foregrounds could not tell the two footers apart.
    #[test]
    fn an_off_intent_paints_the_ordinary_footer() {
        let (line, backgrounds, _) = footer_line(&test_state());
        assert!(backgrounds.contains(&theme::MANTLE), "{backgrounds:?}");
        assert!(
            !backgrounds.contains(&theme::BLUE),
            "no chain, no chain block: {backgrounds:?}"
        );
        assert!(!line.contains("CHAIN"), "{line}");
    }

    /// Intent on repaints the **text** and names the state in words. Both halves are asserted because
    /// the colour alone is not allowed to be the signal (`ADR-0037`).
    ///
    /// The surface deliberately does **not** change: the maintainer asked for the coloured band across
    /// the footer to go, so the signal moved onto the key hints and the label, which are painted as
    /// inverted blue blocks. That is the property this test exists to hold — a future edit that
    /// "restores" a tinted surface, or that goes back to a plain coloured glyph, would fail it.
    #[test]
    fn an_on_intent_paints_the_hints_blue_and_names_the_state() {
        let mut state = test_state();
        state.runtime.chain.intent = true;
        let (line, backgrounds, _) = footer_line(&state);
        assert!(
            backgrounds.contains(&theme::BLUE),
            "the hints and the label are inverted blue blocks: {backgrounds:?}"
        );
        assert!(
            !backgrounds.iter().any(|bg| *bg != theme::MANTLE
                && *bg != theme::SURFACE
                && *bg != theme::BLUE
                && *bg != theme::BASE),
            "no coloured band across the footer: {backgrounds:?}"
        );
        assert!(
            line.contains("CHAIN PENDING"),
            "the footer names the state: {line}"
        );
        // The brackets are gone — the chip replaced them, and both together would be two ways of
        // saying "this is a badge".
        assert!(
            !line.contains('[') || !line.contains("CHAIN ["),
            "the label is a chip, not a bracketed badge: {line}"
        );
        // The key hints survive the chain line (§7.3): the mode is a fact *about* the footer, not a
        // replacement for it, and a footer that dropped the keys would leave the user with a colour
        // and no way to act on it. That the chain key is *registered* — and so appears in the footer
        // and the help screen as far as the terminal's width allows — is asserted in `input.rs`,
        // beside the binding table it is about.
        assert!(line.contains("help"), "the key hints survive: {line}");
        assert!(line.contains("sing-box"), "the version survives: {line}");
    }

    /// The three on-states are three different labels, and the count is the number of routes.
    #[test]
    fn the_footer_labels_the_three_on_states_differently() {
        let mut state = test_state();
        state.runtime.chain.intent = true;
        let (pending, ..) = footer_line(&state);
        assert!(pending.contains("CHAIN PENDING"), "{pending}");

        state.runtime.chain.applied = true;
        state.runtime.chain.primary = Some(neko_domain::ServerId::new());
        let (ready, ..) = footer_line(&state);
        assert!(ready.contains("CHAIN READY"), "{ready}");

        state.runtime.chain.members = vec![neko_domain::ServerId::new()];
        let (active, ..) = footer_line(&state);
        assert!(active.contains("CHAIN ACTIVE (1)"), "{active}");
    }
}

/// The restore button on the second line (snapshot handbook §13.2, §16.6).
#[cfg(test)]
mod layer_button_tests {
    use super::*;

    fn line_text(line: &Line<'_>) -> String {
        line.spans
            .iter()
            .map(|span| span.content.as_ref())
            .collect()
    }

    /// §13.2 п.3: the pinned button survives the collapse at every width the handbook names, and the
    /// lower-priority hints are the ones that go.
    #[test]
    fn restore_button_is_pinned_at_width_60_80_120() {
        for width in [60_u16, 80, 120] {
            let text = line_text(&group_bar_line(
                width,
                " servers ".to_owned(),
                false,
                true,
                true,
                false,
            ));
            assert!(text.contains("restore"), "width {width}: {text}");
        }
        // The narrowest case is the one that proves the pinning: `help` is unpinned and last, so it
        // is dropped before the button.
        let narrow = line_text(&group_bar_line(
            60,
            " servers ".to_owned(),
            false,
            true,
            true,
            false,
        ));
        assert!(
            !narrow.contains("help"),
            "at 60 columns the unpinned hints go first: {narrow}"
        );
        assert!(narrow.contains("restore"), "{narrow}");
    }

    /// The button's three faces (`ADR-0141` deviation 9): a snapshot present turns the **text**
    /// accent-blue with no fill at all — the colour is the one presence indicator, the marker is
    /// gone; a **running restore** fills the button the way an active footer chip is filled; and
    /// without a snapshot it is an ordinary hint. Every face is asserted on both spans, because
    /// either alone would pass on a style that happened to be blue.
    #[test]
    fn the_restore_button_has_three_faces() {
        let chip_of = |line: &Line<'_>| {
            line.spans
                .iter()
                .find(|span| span.content.as_ref() == "┤f├")
                .expect("the key chip")
                .style
        };
        let label_of = |line: &Line<'_>| {
            line.spans
                .iter()
                .find(|span| span.content.contains("restore"))
                .expect("the label span")
                .style
        };

        // Present, idle: blue text, no fill.
        let present = group_bar_line(120, " g ".to_owned(), false, true, true, false);
        assert!(!line_text(&present).contains('●'), "no marker: any state");
        let chip = chip_of(&present);
        assert_eq!(chip.fg, Some(theme::BLUE), "the key reads blue");
        assert_eq!(
            chip.bg,
            Some(theme::SURFACE),
            "and nothing is filled: the colour is the indicator"
        );
        let label = label_of(&present);
        assert_eq!(label.fg, Some(theme::BLUE), "the label carries the accent");

        // Restoring: the fill arrives, on the key alone.
        let restoring = group_bar_line(120, " g ".to_owned(), false, true, true, true);
        let chip = chip_of(&restoring);
        assert_eq!(
            chip.bg,
            Some(theme::BLUE),
            "a running transaction fills the button"
        );
        assert_eq!(chip.fg, Some(theme::BASE), "inverted, like an active chip");

        // Absent: an ordinary hint — muted, unfilled.
        let absent = group_bar_line(120, " g ".to_owned(), false, true, false, false);
        let label = label_of(&absent);
        assert_eq!(
            label.fg,
            Some(theme::MUTED),
            "nothing to restore, no accent"
        );
        assert_eq!(chip_of(&absent).bg, Some(theme::SURFACE));

        // `UI-5`: without the capability the hint is absent entirely, so a key that would do nothing
        // is not advertised.
        let incapable = line_text(&group_bar_line(
            120,
            " g ".to_owned(),
            false,
            false,
            false,
            false,
        ));
        assert!(!incapable.contains("restore"), "{incapable}");
    }

    /// The log clock's arithmetic, asked of an instant that is already local.
    ///
    /// Pinned because it is the half of [`format_log_clock`] that survives a machine with no zone
    /// file: the epoch is midnight, one second before midnight is the last second of the previous
    /// day, and a negative instant — a clock set before 1970 — still prints a time rather than
    /// panicking on a draw path.
    #[test]
    fn the_clock_of_day_is_the_hour_within_the_local_day() {
        assert_eq!(clock_of_day(0), "00:00:00");
        assert_eq!(clock_of_day(1_000), "00:00:01");
        assert_eq!(clock_of_day(3_661_000), "01:01:01");
        assert_eq!(clock_of_day(86_399_000), "23:59:59");
        // A negative instant wraps to the end of the previous day rather than to a minus sign.
        assert_eq!(clock_of_day(-1_000), "23:59:59");
    }

    /// The clock the panel shows is the **local** one, not the instant's own time of day.
    ///
    /// This is the regression the fix is for, asserted without depending on which zone this machine
    /// happens to sit in: with the real zone read away, the local clock must be the instant shifted by
    /// exactly the offset that zone declares, and — the point of the change — that shift is present at
    /// all. A UTC-only clock is this test with the offset left as zero.
    #[test]
    fn the_log_clock_shifts_the_instant_by_the_machines_offset() {
        let at_ms = 1_700_000_000_000;
        let offset_ms = crate::local_time::local_offset_seconds() * 1_000;
        assert_eq!(
            format_log_clock(at_ms),
            clock_of_day(at_ms + offset_ms),
            "the printed clock is the instant moved into the machine's zone"
        );
    }
}
