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
use neko_domain::{OperationKind, OperationSnapshot, OperationState};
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
                |group| group_text(state, group),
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
/// The bar's text for the current stored group.
///
/// The shape is the one the zapret view keeps (`G:<name>  i/n · …`), so both bars read as the same
/// row whatever the table under them is.
fn group_text(state: &UiState, group: &neko_domain::GroupSummary) -> String {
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
        group.name,
        // The position in the *walk* order, not the index in `groups`: the list can be sorted, and
        // `]` steps through the sorted order, so a bar numbering the database's order would jump
        // `3/40` → `37/40` between two presses.
        //
        // `ADR-0114`: the walk includes the virtual `Zapret` entry while the tier is up, so the pair
        // reads `warp 2/94 · default 3/94` on a machine where `]` from `warp` reaches `Zapret` — the
        // numerator and the key name the same place. Without the tier the same machine reads
        // `warp 1/93`.
        state.current_group_number().unwrap_or(1),
        // The denominator is the same walk (`ADR-0112`, `ADR-0114`): a group the user put away is one
        // `]` cannot reach, and counting it would make the last reachable position read `n-1/n`.
        state.group_count(),
        // The row counter, which used to close the header (`ADR-0172`): the cursor's place in **this**
        // group's rows, beside the count it belongs with. The denominator is the projection — the rows
        // the table draws — rather than `server_count`, because those are the rows an arrow can reach,
        // and the two can disagree while a subscription is still filling in.
        cursor_counter(
            state.catalog.cursor_pos(state.cursor_id),
            state.catalog.projection.len(),
        ),
        profile,
        source,
        human_bytes(group.traffic_up_total),
        human_bytes(group.traffic_down_total)
    )
}

/// The cursor's place in the table the bar is over, as `i/n`.
///
/// The position used to close the **header** (`| 1/1 srv`) and moved here, because it is a fact about
/// the table and the bar is the line that already describes the table — the count beside it is the same
/// population, so the pair cannot disagree. A `-` rather than `0` when no row is under the cursor: the
/// table draws no `>` marker in that state, and `0/12` would be a position no row holds.
fn cursor_counter(position: Option<usize>, rows: usize) -> String {
    position.map_or_else(
        || format!("-/{rows}"),
        |position| format!("{}/{rows}", position + 1),
    )
}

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
        // The cursor's place among the strategies, in the same `i/n` shape the header used to carry
        // (`ADR-0172`). The denominator is the list the table draws, so the pair is one the arrows
        // can actually walk to.
        cursor_counter(state.zapret_cursor_pos(), state.zapret_strategies().len()),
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
///
/// There is no `label`/`marker` pair any more. The title row used to open with a `● TUN`-style tag
/// and fall back to `◆ SERVER SELECTED` / `○ RUNTIME OFF`, which the maintainer asked to drop: the
/// mode is now spelled out at the end of the same group as `| TUN |` / `| SYSTEM |`, and "nothing is
/// running" is said by that group being absent rather than by a word that reads like a state of its
/// own. What is left is what the struct is actually for — **one colour per mode**, which the buttons
/// borrow — so the type is now only `accent` + `surface` + the neutral flag that says "there is no
/// mode colour to borrow".
#[derive(Clone, Copy)]
struct HeaderMode {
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
//
// The ladder decides **colour only** now. Five rungs: TUN red, system proxy blue, a proxy server
// green (the Primary or an AUX node — `ADR-0173`), a channel with no proxy server on the lighter
// grey, and idle. The last two are both greys and neither prints a word: the table says which row
// is selected and the bar says whether there is anything at all, so a `SERVER SELECTED` tag was the
// header repeating the table. Both keep the idle-family surface and the muted accent, which is what
// "no proxy server owns the runtime" looks like.
fn header_mode(state: &UiState) -> HeaderMode {
    // The mega-chain management mode outranks every plane (`ADR-0246`). It is not a way of serving
    // the current mode: it is the one state in which a digit changes the plan, so a header that kept
    // saying "TUN" or "SYSTEM" would leave the next key unexplained. The maintainer asked for the
    // background itself to turn yellow, and for it to win over the other state colours.
    if state.mega_control.is_some() {
        HeaderMode {
            accent: theme::YELLOW,
            surface: theme::HEADER_MEGA_SURFACE,
            neutral: false,
        }
    } else if state.tun_active() {
        HeaderMode {
            accent: theme::RED,
            surface: theme::HEADER_TUN_SURFACE,
            neutral: false,
        }
    } else if state.system_proxy_active() {
        HeaderMode {
            accent: theme::BLUE,
            surface: theme::HEADER_SYSTEM_SURFACE,
            neutral: false,
        }
    } else if state.proxy_server_active() {
        // Green means **a proxy server is on** — a node on the Primary or the AUX role is serving
        // (`ADR-0173`). The Primary keeps its own rung *above* this one in the doc sense only: the
        // two are one colour now, because the maintainer's definition is "some proxy server is
        // enabled", and an AUX node is as much a proxy server as the Primary is.
        HeaderMode {
            accent: theme::GREEN,
            surface: theme::HEADER_SOCKS_SURFACE,
            neutral: false,
        }
    } else if state.zapret_channel_count() > 0 {
        // A channel is answering and not a single proxy server is connected: the only way out is a
        // strategy's container. The title row still counts the exit — `1 SOCKS` — because the count
        // is "every ready channel" (`ADR-0171`), but the colour is the maintainer's revision, not
        // the green this rung briefly carried: green is for proxy servers, and an exit can never be
        // one (`ADR-0042`). So the runtime gets the lighter grey that the AUX-only state used to
        // own (a channel is listening; nothing holds the runtime) rather than the idle grey, which
        // would say nothing is up — the original reported bug.
        HeaderMode {
            accent: theme::HEADER_MUTED,
            surface: theme::HEADER_CHANNEL_SURFACE,
            neutral: true,
        }
    } else {
        HeaderMode {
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
    // The subject is the table the header is over. The row counter used to close this line
    // (`| 1/1 srv`) and now lives on the **group bar** below, beside the same table's row count —
    // the header says what the runtime is doing, the bar says where the cursor is in the table, and
    // each fact sits on the line the user reads it from.
    let subject = if state.zapret_view {
        "Zapret Strategies"
    } else {
        "Proxy Servers"
    };
    let mode = header_mode(state);
    let background = mode.surface;
    // The mode group, in the order the maintainer asked for: how many channels are up, then the TUN,
    // then the system proxy — the two planes that are "on top of" the channels sit at the end, where
    // `SYSTEM` has always been. A segment that says nothing is **absent**, not printed as `0`: an
    // empty parenthetical and a `TUN` on a machine with no TUN are both noise the user asked to drop.
    //
    // The one exception is the channel count itself: nothing serving is said out loud, as
    // `RUNTIME OFF`, in the slot the count would have occupied. It is the same word the mode tag used
    // to carry, kept because an empty group would leave the row with no statement about the runtime
    // at all — and the user asked for exactly that placement.
    let mut segments: Vec<String> = Vec::new();
    // `socks_channel_count` and not `effective_connection_count`: a zapret exit publishes a local
    // port and is dialled like any other channel, so a machine whose only way out is a strategy reads
    // `1 SOCKS` here instead of `RUNTIME OFF` (`ADR-0170`).
    let socks = state.socks_channel_count();
    if socks > 0 {
        // The count includes the Primary — the user's explicit instruction: "3 SOCKS - считаем все
        // включая primary". `(N LAN)` is a subset of that same number and the whole parenthetical
        // disappears when nothing is shared, so a loopback-only setup reads `1 SOCKS` rather than
        // `1 SOCKS (0 LAN)`.
        let lan = state.socks_lan_channel_count();
        segments.push(if lan == 0 {
            format!("{socks} SOCKS")
        } else {
            format!("{socks} SOCKS ({lan} LAN)")
        });
    } else {
        segments.push("RUNTIME OFF".to_owned());
    }
    // The router, when one is actually routing (`ADR-0247`). `off` and a router with no port serve
    // nothing, and saying `SHUFFLE` for them would be the header claiming a behaviour the engine does
    // not have — the one thing this row must never do. It sits right after the channels because it
    // is a property **of** them: which of these listeners the active router touches.
    if state.active_router().is_some() {
        segments.push("SHUFFLE".to_owned());
    }
    if state.tun_active() {
        segments.push("TUN".to_owned());
    }
    if state.system_proxy_active() {
        segments.push("SYSTEM".to_owned());
    }
    // The backend tag (`[Embedded]`/`[Daemon]`) is gone: the right-hand buttons already carry
    // `Engine: [temporary]`/`Engine: [background]`, and printing the same fact twice in one row was
    // the one redundancy the user asked to remove. The row counter is gone for the same reason in the
    // other direction: it describes the **table**, and the group bar is the line that already describes
    // the table — so the cursor's `i/n` lives there now, beside the row count it belongs with.
    let mut left = format!(" 🐱 NekoTUI — {subject} | {}", segments.join(" | "));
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
        BarHint::hint("P", "shuffle"),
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

    let graph_visible = state.socks_channel_count() > 0 && state.graph != GraphMode::Off;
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
    if let Some(strip) = footer_strip(&state.status.operations, usize::from(area.width)) {
        let mut spans: Vec<Span> = strip
            .spans
            .into_iter()
            .map(|(text, style)| Span::styled(text, style))
            .collect();
        if let Some(label) = strip.hidden {
            // Right-aligned (`ADR-0250`): the count is a fact about the line rather than one more
            // item, and the footer's other status facts already live at that edge. The layout
            // reserved the separator, so the subtraction cannot leave the label glued to an item.
            let label_width = unicode_width::UnicodeWidthStr::width(label.as_str());
            let pad = usize::from(area.width).saturating_sub(strip.used + label_width);
            spans.push(Span::raw(" ".repeat(pad)));
            spans.push(Span::styled(
                label,
                Style::default().bg(surface).fg(theme::MUTED),
            ));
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
    // The armed mega-chain mode replaces the chain chip (`ADR-0243`), and it is **yellow** — the one
    // place in this footer where a colour is not the chain's blue. The maintainer asked for exactly
    // that: the mode is a *state over* the chain, and a chip that kept the chain's colour would read
    // as one more chain label rather than as "the next digit attaches a third level".
    //
    // It outranks the version, which is the opposite of the chain chip's rule (`§7.3`): the versions
    // are what a bug report needs, but they are also static for the session, while an armed mode is
    // one keystroke away from changing the plan. A footer that hid the mode to keep the version
    // visible would hide the explanation of the very key the user is about to press.
    let armed = state
        .mega_control_parent_port()
        .map(|port| format!(" {} ", crate::chain_view::mega_badge_text(port)));
    let armed_width = armed
        .as_deref()
        .map_or(0, unicode_width::UnicodeWidthStr::width);
    let armed = armed.filter(|_| armed_width <= budget);
    let chain_line = if armed.is_some() {
        None
    } else {
        chain.text().map(|text| format!(" {text} "))
    };
    let chain_width = chain_line
        .as_deref()
        .map_or(0, unicode_width::UnicodeWidthStr::width);
    let (right_width, show_version) = if let Some(_badge) = &armed {
        (
            armed_width.saturating_add(if armed_width.saturating_add(version_width) <= budget {
                version_width
            } else {
                0
            }),
            armed_width.saturating_add(version_width) <= budget,
        )
    } else {
        let fits_both = version_width.saturating_add(chain_width) <= budget;
        (
            if fits_both {
                version_width.saturating_add(chain_width)
            } else {
                version_width
            },
            true,
        )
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
        if let Some(text) = armed {
            spans.push(Span::styled(
                text,
                Style::default()
                    .bg(theme::YELLOW)
                    .fg(theme::BASE)
                    .add_modifier(Modifier::BOLD),
            ));
        } else if let Some(text) = chain_line {
            spans.push(Span::styled(
                text,
                Style::default()
                    .bg(theme::BLUE)
                    .fg(theme::BASE)
                    .add_modifier(Modifier::BOLD),
            ));
        }
        if show_version {
            spans.push(Span::styled(
                version,
                Style::default().bg(surface).fg(theme::MUTED),
            ));
        }
    }
    frame.render_widget(
        Paragraph::new(Line::from(spans)).style(Style::default().bg(surface)),
        area,
    );
}

/// The share of the footer the test items may take (`ADR-0250`).
///
/// Three quarters, not a number of entries: the strip scales with the terminal instead of guessing
/// how many tests a person wants to read. The last quarter is where the hidden count sits.
const FOOTER_STRIP_SHARE_NUM: usize = 3;
const FOOTER_STRIP_SHARE_DEN: usize = 4;

/// The chip that names a block of the strip (`ADR-0250`).
///
/// Uppercase and padded, the same inverted-chip form as the footer's chain label (`CHAIN ACTIVE
/// (2)`), so the two read as the footer's kinds of status — but in neutral grey rather than the
/// chain's blue, because a category is not a mode. `TESTING` rather than `TEST` or `TESTERS`: the
/// strip only ever shows **running** sweeps, and the word says that without needing the counters to
/// explain themselves. `RESTORING` is the same treatment for a snapshot transaction, which is not a
/// sweep.
#[derive(Clone, Copy)]
enum StripBadge {
    /// A sweep is running: the entry beside it is a tester's counters.
    Testing,
    /// A snapshot restore is running: the entry beside it is the transaction's phase.
    Restoring,
}

impl StripBadge {
    const fn text(self) -> &'static str {
        match self {
            Self::Testing => " TESTING ",
            Self::Restoring => " RESTORING ",
        }
    }

    /// A neutral grey block with the dark base colour for the text, the same for both chips.
    ///
    /// The word says which block this is; the colours in the strip belong to the **counters** (blue
    /// light, green full) and to nothing else, so an accent on the label would compete with the
    /// numbers it introduces. Grey also keeps the chip from reading as a mode: the chain label is
    /// blue because a mode is what it names, and these name a category.
    fn style(self) -> Style {
        Style::default()
            .bg(theme::MUTED)
            .fg(theme::BASE)
            .add_modifier(Modifier::BOLD)
    }
}

/// One placed entry of the strip: the chip that names its block (only on the block's first entry),
/// then its painted runs.
struct StripEntry {
    badge: Option<StripBadge>,
    spans: Vec<StripSpan>,
}

/// One styled run of the footer's active-operation strip.
type StripSpan = (String, Style);

/// The footer's active-operation strip, laid out for a `budget`-wide footer (`ADR-0250`).
struct FooterStrip {
    spans: Vec<StripSpan>,
    /// Display width of `spans`, including the leading space and the separators.
    used: usize,
    /// `N tests hidden` when not everything found a place, `None` when all of it did.
    hidden: Option<String>,
}

/// Lay out the footer's active-operation strip (`ADR-0250`).
///
/// The strip answers "what is running" and "how far has it got". Three rules keep it readable when
/// several sweeps run at once:
///
/// * each block names itself with an inverted chip — `TESTING` before the first sweep, `RESTORING`
///   before the restore phase — so a counter is never read as traffic and a phase is never read as a
///   sweep;
/// * every tester prints the same compact entry (`⏱ 15/133 (2+4)`), because the words are the same
///   for all of them and only the numbers change;
/// * the test entries take at most [`FOOTER_STRIP_SHARE_NUM`]/[`FOOTER_STRIP_SHARE_DEN`] of the
///   footer's width — the budget is the terminal's, not a guess about how many tests matter;
/// * whatever does not fit is counted at the right edge, so the strip never silently shows the
///   newest few and forgets the rest, and it never spends the width the count itself needs.
///
/// # What an entry means
///
/// ```text
/// ⏱ 15/133 (2+4)
/// │ │       │ │
/// │ │       │ └─ full: `TestProgressSummary::available`, green — nodes that also passed the
/// │ │       │    strict probe (a real request through the node)
/// │ │       └─── light: `TestProgressSummary::reachable`, blue — nodes that answered the relaxed
/// │ │            probe
/// │ └─────────── probes finished / probes in the sweep
/// └───────────── the tester: `⏱` latency, `⇅` speed (`modal::test_icon`)
/// ```
///
/// A zapret sweep and a snapshot restore carry a message instead of a counter (`ADR-0245`); they are
/// not testers. The restore still names its block with its own `RESTORING` chip, while the zapret
/// sweep keeps only its message. If one of them is dropped for width the label says `N hidden`, not
/// `N tests hidden`.
fn footer_strip(operations: &[OperationSnapshot], budget: usize) -> Option<FooterStrip> {
    if budget == 0 {
        return None;
    }
    let active: Vec<&OperationSnapshot> = operations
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
        .collect();
    if active.is_empty() {
        return None;
    }
    // One chip per block: the first sweep's and the first restore's. A compact entry is a tester's
    // counters and a message entry is a phase; the chip is what keeps the two from being read alike.
    let item_budget = budget * FOOTER_STRIP_SHARE_NUM / FOOTER_STRIP_SHARE_DEN;
    let mut laid: Vec<StripEntry> = Vec::new();
    // The leading space. Every chip and separator is counted as the entries are laid out, so the
    // three-quarter budget covers the whole test/restore block and not only its numbers.
    let mut width_sum = 1usize;
    // One chip per block: the first sweep's and the first restore's. A compact entry is a tester's
    // counters and a message entry is a phase; the chip is what keeps the two from being read alike.
    let mut testing_badge = true;
    let mut restoring_badge = true;
    for operation in active.iter().copied() {
        let mut badge = None;
        if is_counter_tester(operation) {
            if testing_badge {
                testing_badge = false;
                badge = Some(StripBadge::Testing);
            }
        } else if operation.kind == OperationKind::LayerRestore && restoring_badge {
            restoring_badge = false;
            badge = Some(StripBadge::Restoring);
        }
        let spans = if is_counter_tester(operation) {
            compact_item(operation)
        } else {
            message_item(operation)
        };
        let width = badge.map_or(0, |badge| {
            unicode_width::UnicodeWidthStr::width(badge.text()) + 2
        }) + spans_width(&spans);
        let addition = if laid.is_empty() { width } else { 2 + width };
        // The budget is the line's, not each entry's: once the next entry would pass it, that entry
        // and every older one are the hidden set. `laid` therefore stays a prefix of `active`, which
        // is what lets the loop below read the hidden set as `active[shown..]`.
        if width_sum.saturating_add(addition) > item_budget {
            break;
        }
        width_sum = width_sum.saturating_add(addition);
        laid.push(StripEntry { badge, spans });
    }
    let mut shown = laid.len();
    let (hidden, used) = loop {
        let hidden_ops = &active[shown..];
        if hidden_ops.is_empty() {
            break (None, strip_used(&laid, shown));
        }
        let label = hidden_label(hidden_ops);
        let label_width = unicode_width::UnicodeWidthStr::width(label.as_str());
        let used = strip_used(&laid, shown);
        // The count sits at the right edge, so one space has to remain between it and the entries.
        if used.saturating_add(1).saturating_add(label_width) <= budget {
            break (Some(label), used);
        }
        if shown == 0 {
            // Even the count alone does not fit; an empty line is better than a wrong one.
            return None;
        }
        shown -= 1;
    };
    let mut spans: Vec<StripSpan> = vec![(" ".to_owned(), strip_text())];
    for (index, entry) in laid.iter().take(shown).enumerate() {
        if index > 0 {
            spans.push(("  ".to_owned(), Style::default()));
        }
        if let Some(badge) = entry.badge {
            spans.push((badge.text().to_owned(), badge.style()));
            spans.push(("  ".to_owned(), Style::default()));
        }
        spans.extend(entry.spans.iter().cloned());
    }
    Some(FooterStrip {
        spans,
        used,
        hidden,
    })
}

/// The display width `laid[..shown]` occupies: the leading space, every chip, every separator.
fn strip_used(laid: &[StripEntry], shown: usize) -> usize {
    1 + laid[..shown]
        .iter()
        .enumerate()
        .map(|(index, entry)| {
            (if index > 0 { 2 } else { 0 })
                + entry.badge.map_or(0, |badge| {
                    unicode_width::UnicodeWidthStr::width(badge.text()) + 2
                })
                + spans_width(&entry.spans)
        })
        .sum::<usize>()
}

fn spans_width(spans: &[StripSpan]) -> usize {
    spans
        .iter()
        .map(|(text, _)| unicode_width::UnicodeWidthStr::width(text.as_str()))
        .sum()
}

fn strip_text() -> Style {
    Style::default().bg(theme::MANTLE).fg(theme::TEXT)
}

fn strip_blue() -> Style {
    Style::default()
        .bg(theme::MANTLE)
        .fg(theme::BLUE)
        .add_modifier(Modifier::BOLD)
}

fn strip_green() -> Style {
    Style::default()
        .bg(theme::MANTLE)
        .fg(theme::GREEN)
        .add_modifier(Modifier::BOLD)
}

fn strip_muted() -> Style {
    Style::default().bg(theme::MANTLE).fg(theme::MUTED)
}

fn strip_purple() -> Style {
    Style::default()
        .bg(theme::MANTLE)
        .fg(theme::PURPLE)
        .add_modifier(Modifier::BOLD)
}

fn strip_yellow() -> Style {
    Style::default()
        .bg(theme::MANTLE)
        .fg(theme::YELLOW)
        .add_modifier(Modifier::BOLD)
}

/// Whether an operation is one of the **sweeps** that carry a counter (`ADR-0245`).
///
/// `test_progress` is the fact: a zapret sweep reports verdicts through its message, and a snapshot
/// restore reports a phase. Neither is a `light`/`full` measurement, so neither is compacted into a
/// counter — there is no counter to compact.
fn is_counter_tester(operation: &OperationSnapshot) -> bool {
    operation.test_progress.is_some()
        && matches!(
            operation.kind,
            OperationKind::LatencyTest | OperationKind::SpeedTest
        )
}

fn kind_word(kind: OperationKind) -> &'static str {
    match kind {
        OperationKind::LatencyTest => "latency",
        OperationKind::SpeedTest => "speed",
        OperationKind::ZapretTest => "zapret",
        OperationKind::LayerRestore => "snapshot",
        _ => "test",
    }
}

fn total_text(operation: &OperationSnapshot) -> String {
    operation
        .total
        .map_or_else(|| "?".to_owned(), |value| value.to_string())
}

/// The entry for an operation that reports a **message** rather than counters (`ADR-0245`).
///
/// A zapret sweep and a snapshot restore print their own phase (`snapshot 3/6 · applied`) in purple.
/// They are not testers: they have no `light`/`full` pair, and inventing one would be the zeroed
/// `light 0 · full 0` that `ADR-0245` removed.
fn message_item(operation: &OperationSnapshot) -> Vec<StripSpan> {
    vec![
        (
            format!(
                "{} {}/{} · ",
                kind_word(operation.kind),
                operation.completed,
                total_text(operation)
            ),
            strip_text(),
        ),
        (
            operation.message.clone().unwrap_or_default(),
            strip_purple(),
        ),
    ]
}

/// The entry every tester prints: `⏱ 15/133 (2+4)` or `⇅ 7/133 (3+1)`.
///
/// * the glyph is the tester (`modal::test_icon`): `⏱` latency, `⇅` speed;
/// * `15/133` is probes finished / probes in the sweep;
/// * `(2+4)` is the pair the sweep measured: **blue** `2` is *light* — `TestProgressSummary::reachable`,
///   the nodes that answered the relaxed probe — and **green** `4` is *full* —
///   `TestProgressSummary::available`, the nodes that also passed the strict probe.
///
/// There is a **space** between the glyph and the counters: terminals draw `⏱`/`⇅` two cells wide
/// while their measured width is one, so without it the glyph sits on the first digit. The space is
/// the cell the wide glyph covers, and it keeps the counters readable in either rendering.
fn compact_item(operation: &OperationSnapshot) -> Vec<StripSpan> {
    let Some(progress) = operation.test_progress else {
        // Not reachable from `footer_strip`, which only compacts counter testers; the message form is
        // the safe answer rather than a made-up counter.
        return message_item(operation);
    };
    vec![
        (test_glyph(operation.kind).to_owned(), strip_yellow()),
        (
            format!(" {}/{} (", operation.completed, total_text(operation)),
            strip_text(),
        ),
        (progress.reachable.to_string(), strip_blue()),
        ("+".to_owned(), strip_muted()),
        (progress.available.to_string(), strip_green()),
        (")".to_owned(), strip_muted()),
    ]
}

/// The glyph the group row already uses for each tester, so the two surfaces cannot drift.
fn test_glyph(kind: OperationKind) -> &'static str {
    let kind = match kind {
        OperationKind::SpeedTest => neko_domain::GroupTestKind::Speed,
        _ => neko_domain::GroupTestKind::Latency,
    };
    modal::test_icon(kind)
}

/// `N tests hidden` for a hidden set made only of testers, `N hidden` when anything else is in it.
///
/// The word matters: the strip shares its line with a restore and a zapret sweep, and calling a
/// hidden restore a "test" would be the same kind of invented fact `ADR-0245` removed.
fn hidden_label(hidden: &[&OperationSnapshot]) -> String {
    let all_tests = hidden.iter().all(|operation| {
        matches!(
            operation.kind,
            OperationKind::LatencyTest | OperationKind::SpeedTest | OperationKind::ZapretTest
        )
    });
    match (hidden.len(), all_tests) {
        (1, true) => "1 test hidden".to_owned(),
        (count, true) => format!("{count} tests hidden"),
        (1, false) => "1 hidden".to_owned(),
        (count, false) => format!("{count} hidden"),
    }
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
            accent,
            surface: theme::HEADER_IDLE_SURFACE,
            neutral,
        }
    }

    /// The title row's **left half** flattened back into one string, which is what a user reads as
    /// the mode line. `header_line` answers a `Line` whose first span is the title and whose rest is
    /// the padding plus the right-hand controls; the controls have their own tests and would only
    /// make a `contains("TUN")` assertion vacuous, so the helper stops at the first span.
    fn header_text(state: &UiState) -> String {
        let (line, _) = header_line(400, state);
        line.spans
            .first()
            .map_or_else(String::new, |span| span.content.to_string())
    }

    /// A Primary-only runtime, which is the state every other header test starts from.
    fn with_primary() -> UiState {
        use crate::state::test_state;
        use neko_domain::{AppliedConnection, ObservedSlot, RuntimeStatus, ServerId};

        let mut state = test_state();
        state.runtime.applied.slots.primary = RuntimeStatus::Running;
        state.runtime.observed.slots.push(ObservedSlot {
            slot: neko_domain::RuntimeSlot::Primary,
            pid: Some(1),
            ready: true,
        });
        state.runtime.applied.connections.push(AppliedConnection {
            server_id: ServerId::new(),
            socks_addr: "0.0.0.0:2080".parse().expect("a literal address"),
            primary: true,
            share_lan: false,
        });
        state
    }

    /// The title row the maintainer specified, in order: the channel count, then the planes, then the
    /// table counter. Every part of this is a change that was asked for, so the assertions name the
    /// exact substrings rather than a loose `contains`.
    ///
    /// The pieces being held: the count **includes** the Primary (`3 SOCKS`, not `2 AUX`); `(N LAN)`
    /// is the LAN-shared subset and vanishes at zero; `TUN` and `SYSTEM` sit at the end of the group,
    /// not in front of it; the backend tag is gone.
    #[test]
    fn the_title_row_counts_channels_then_names_the_planes() {
        let state = with_primary();
        let text = header_text(&state);
        assert_eq!(
            text, " 🐱 NekoTUI — Proxy Servers | 1 SOCKS",
            "the row ends with the mode group: the counter moved to the group bar"
        );
        assert!(
            !text.contains("(0 LAN)"),
            "an empty parenthetical is omitted, not printed: {text}"
        );
        assert!(
            !text.contains("[Embedded]") && !text.contains("[Daemon]"),
            "the backend is the right-hand buttons' business now: {text}"
        );
    }

    /// The router is named **after the channels it touches**, and only while it touches any
    /// (`ADR-0247`). `off`, a router with no port and an inactive router all say nothing: the header
    /// states what is routing, not what is stored.
    #[test]
    fn the_shuffle_is_named_after_the_channels_only_while_it_applies() {
        use neko_domain::{Profile, ProfileId};

        let router = |ports: Vec<u16>| Profile {
            id: ProfileId::new(),
            name: "office".into(),
            selected_group_id: None,
            selected_server_id: None,
            ports,
            active: true,
        };

        let mut state = with_primary();
        state.profiles = vec![router(vec![2080])];
        assert_eq!(
            header_text(&state),
            " 🐱 NekoTUI — Proxy Servers | 1 SOCKS | SHUFFLE",
            "the shuffle is a property of the channel count, so it follows it"
        );

        // The `Off` entry parks the active router without changing its row (`ADR-0247`).
        state.profiles = vec![router(vec![2080])];
        state.status.routing_off = true;
        assert!(
            !header_text(&state).contains("SHUFFLE"),
            "a parked router applies nothing, so the header says nothing"
        );

        state.status.routing_off = false;
        state.profiles = vec![router(Vec::new())];
        assert!(
            !header_text(&state).contains("SHUFFLE"),
            "a router that serves no port shuffles nothing"
        );

        let mut inactive = router(vec![2080]);
        inactive.active = false;
        state.profiles = vec![inactive];
        assert!(
            !header_text(&state).contains("SHUFFLE"),
            "only the active router is the one the plan uses"
        );
    }

    /// Two AUX channels, one of them LAN-shared, plus the Primary: the parenthetical counts the
    /// shared subset of the same population.
    #[test]
    fn the_lan_counter_is_a_subset_of_the_channel_count() {
        use neko_domain::{AppliedConnection, ObservedSlot, RuntimeStatus, ServerId};

        let mut state = with_primary();
        state.runtime.applied.slots.aux = RuntimeStatus::Running;
        state.runtime.observed.slots.push(ObservedSlot {
            slot: neko_domain::RuntimeSlot::Aux,
            pid: Some(7),
            ready: true,
        });
        for (port, share_lan) in [(2081_u16, false), (2082, true)] {
            state.runtime.applied.connections.push(AppliedConnection {
                server_id: ServerId::new(),
                socks_addr: format!("127.0.0.1:{port}")
                    .parse()
                    .expect("a literal address"),
                primary: false,
                share_lan,
            });
        }
        assert_eq!(
            state.effective_connection_count(),
            3,
            "the premise: the Primary and both AUX channels are ready"
        );
        let text = header_text(&state);
        assert!(
            text.ends_with("| 3 SOCKS (1 LAN)"),
            "three channels, one of them shared: {text}"
        );
    }

    /// The planes are named **after** the channels and only while they are up. A TUN makes the
    /// header red and prints `TUN` at the end of the group; switching it off removes the word
    /// entirely rather than printing a dimmed one.
    #[test]
    fn the_planes_are_named_last_and_only_while_up() {
        let mut state = with_primary();
        assert!(
            !header_text(&state).contains("TUN"),
            "no TUN, no word for it"
        );

        state.runtime.applied.slots.tun = neko_domain::RuntimeStatus::Running;
        state
            .runtime
            .observed
            .slots
            .push(neko_domain::ObservedSlot {
                slot: neko_domain::RuntimeSlot::Tun,
                pid: Some(9),
                ready: true,
            });
        let text = header_text(&state);
        assert_eq!(
            text, " 🐱 NekoTUI — Proxy Servers | 1 SOCKS | TUN",
            "TUN closes the group, and nothing follows it"
        );
        assert_eq!(
            header_mode(&state).surface,
            theme::HEADER_TUN_SURFACE,
            "and it owns the header's colour"
        );

        // The system proxy is the second plane in that tail, and it comes after the TUN — the order
        // the user gave ("TUN переносим в конец, тут также системный прокси ... пишем SYSTEM").
        state.status.system_proxy.status = neko_domain::SystemProxyStatus::Enabled;
        let text = header_text(&state);
        assert_eq!(
            text, " 🐱 NekoTUI — Proxy Servers | 1 SOCKS | TUN | SYSTEM",
            "SYSTEM follows TUN, and the row ends there"
        );
    }

    /// Nothing is running: the channel slot says so out loud.
    ///
    /// `RUNTIME OFF` survives as a **segment** rather than a mode tag — the user asked for it in the
    /// place the count would occupy, because an empty group left the row with no statement about the
    /// runtime at all. `SERVER SELECTED` stays gone: the table says which row is selected.
    #[test]
    fn an_idle_header_says_the_runtime_is_off() {
        use crate::state::test_state;

        let idle = test_state();
        let text = header_text(&idle);
        assert_eq!(
            text, " 🐱 NekoTUI — Proxy Servers | RUNTIME OFF",
            "the row ends at the mode group: the counter lives on the group bar"
        );
        for word in ["SERVER SELECTED", "SOCKS", "TUN", "SYSTEM"] {
            assert!(
                !text.contains(word),
                "{word} must not appear while nothing is up: {text}"
            );
        }
        assert_eq!(
            header_mode(&idle).surface,
            theme::HEADER_IDLE_SURFACE,
            "and the header is grey"
        );
    }

    /// A zapret exit is a SOCKS channel (`ADR-0170`) — the reported bug, in one test.
    ///
    /// The machine has no server connected at all; its only way out is a strategy's container, which
    /// publishes a local port. Before this the title row read `RUNTIME OFF` on a grey header while a
    /// listener was answering, which is the claim `ADR-0037` forbids. The count and the word are the
    /// fix and still hold: one published exit is one channel and `1 SOCKS` replaces `RUNTIME OFF`.
    ///
    /// The colour is the maintainer's later revision (`ADR-0173`): this rung briefly went green on
    /// the theory that a channel is a channel, and the maintainer reserved green for proxy servers —
    /// a runtime exiting through an exit has no catalogue node connected. So the header is the
    /// lighter channel grey (a listener is answering; nothing owns the runtime), never the idle one.
    #[test]
    fn a_zapret_exit_counts_as_a_socks_channel() {
        use crate::state::test_state;
        use neko_control::{ZapretExitRow, ZapretExitStatus};

        let mut state = test_state();
        assert!(!state.primary_active(), "the premise: no server connected");
        state.zapret_exits = Some(ZapretExitStatus {
            runtime: Some("colima".to_owned()),
            daemon: true,
            image: "nekotui-zapret-exit:latest".to_owned(),
            image_present: true,
            exits: vec![ZapretExitRow {
                name: "nekotui-zapret-exit-2081".to_owned(),
                host_port: Some(2081),
                strategy: Some("alt9".to_owned()),
                engine: Some(neko_control::EngineFamily::Nfqws1),
                share_lan: false,
                running: true,
                probe: false,
                state: "running".to_owned(),
                lan_endpoint: None,
                lan_error: None,
            }],
            guidance: None,
        });

        assert_eq!(
            state.socks_channel_count(),
            1,
            "one published exit is one channel"
        );
        let text = header_text(&state);
        assert_eq!(
            text, " 🐱 NekoTUI — Proxy Servers | 1 SOCKS",
            "the count replaces `RUNTIME OFF`: {text}"
        );
        assert!(!text.contains("RUNTIME OFF"), "{text}");
        let header = header_mode(&state);
        assert_eq!(
            header.surface,
            theme::HEADER_CHANNEL_SURFACE,
            "the channel grey, not the idle one: a listener is answering"
        );
        assert!(
            header.neutral,
            "and it borrows no mode colour — green is for proxy servers"
        );
        assert_ne!(
            theme::HEADER_CHANNEL_SURFACE,
            theme::HEADER_IDLE_SURFACE,
            "the channel surface is a distinct, lighter grey"
        );
        assert_eq!(theme::HEADER_CHANNEL_SURFACE, Color::Rgb(54, 57, 76));
    }

    /// A LAN-shared exit counts in the parenthetical too, and a tier with nothing published does not
    /// count at all — the number must be one a client can act on.
    #[test]
    fn only_a_published_exit_is_counted_and_a_shared_one_says_lan() {
        use crate::state::test_state;
        use neko_control::{ZapretExitRow, ZapretExitStatus};

        let row = |port: Option<u16>, share_lan: bool, lan_endpoint: Option<&str>| ZapretExitRow {
            name: format!("nekotui-zapret-exit-{}", port.unwrap_or(0)),
            host_port: port,
            strategy: Some("alt9".to_owned()),
            engine: Some(neko_control::EngineFamily::Nfqws1),
            share_lan,
            running: true,
            probe: false,
            state: "running".to_owned(),
            lan_endpoint: lan_endpoint.map(str::to_owned),
            lan_error: None,
        };

        let mut state = test_state();
        // A running container with no published port is not an endpoint: `0 SOCKS`.
        state.zapret_exits = Some(ZapretExitStatus {
            runtime: Some("colima".to_owned()),
            daemon: true,
            image: "nekotui-zapret-exit:latest".to_owned(),
            image_present: true,
            exits: vec![row(None, false, None)],
            guidance: None,
        });
        assert_eq!(state.socks_channel_count(), 0, "nothing to dial");
        assert!(header_text(&state).contains("RUNTIME OFF"));

        // A shared exit is a channel **and** a LAN row.
        state.zapret_exits = Some(ZapretExitStatus {
            runtime: Some("colima".to_owned()),
            daemon: true,
            image: "nekotui-zapret-exit:latest".to_owned(),
            image_present: true,
            exits: vec![row(Some(2081), true, Some("192.168.3.2:2081"))],
            guidance: None,
        });
        assert_eq!(state.socks_lan_channel_count(), 1);
        assert!(
            header_text(&state).ends_with("| 1 SOCKS (1 LAN)"),
            "{}",
            header_text(&state)
        );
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

    /// An AUX node is a proxy server, and the header treats it as one (`ADR-0173`).
    ///
    /// The AUX-only state used to own a lighter grey of its own (`ADR-0064`) — the "channel up, no
    /// Primary held" nudge. The maintainer's colour revision collapsed that distinction: green means
    /// "some proxy server is enabled", and a node on the AUX role is as much a proxy server as the
    /// Primary. What survives of the old state is the *count* half — the title row counts the AUX
    /// channel like any other — and the grey itself, which now serves the runtime that has a channel
    /// and no proxy server at all (a zapret exit).
    #[test]
    fn an_aux_node_is_a_proxy_server_and_gets_the_green() {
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
        assert!(
            state.proxy_server_active(),
            "the premise: an AUX node is connected, so a proxy server is on"
        );

        let header = header_mode(&state);
        assert_eq!(
            header.surface,
            theme::HEADER_SOCKS_SURFACE,
            "the same green the Primary gets"
        );
        assert!(
            !header.neutral,
            "the AUX node borrows the SOCKS mode colour"
        );

        let text = header_text(&state);
        assert!(
            text.ends_with("| 1 SOCKS"),
            "an AUX-only runtime still counts one SOCKS channel: {text}"
        );
        assert!(
            !text.contains("TUN") && !text.contains("SYSTEM"),
            "neither plane is up, so neither is named: {text}"
        );
    }

    /// An exit does not turn the header green even next to nothing — but a node does, and the two
    /// facts live on one row: `2 SOCKS` on a green header.
    ///
    /// The count is "every ready channel" and the colour is "a proxy server is on"; this is the test
    /// that they are different facts about the same state and neither drags the other.
    #[test]
    fn an_exit_alongside_a_node_keeps_the_green_and_the_count() {
        use crate::state::test_state;
        use neko_control::{ZapretExitRow, ZapretExitStatus};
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
        state.zapret_exits = Some(ZapretExitStatus {
            runtime: Some("colima".to_owned()),
            daemon: true,
            image: "nekotui-zapret-exit:latest".to_owned(),
            image_present: true,
            exits: vec![ZapretExitRow {
                name: "nekotui-zapret-exit-2082".to_owned(),
                host_port: Some(2082),
                strategy: Some("alt9".to_owned()),
                engine: Some(neko_control::EngineFamily::Nfqws1),
                share_lan: false,
                running: true,
                probe: false,
                state: "running".to_owned(),
                lan_endpoint: None,
                lan_error: None,
            }],
            guidance: None,
        });

        assert_eq!(
            state.socks_channel_count(),
            2,
            "the node and the exit are both channels"
        );
        let header = header_mode(&state);
        assert_eq!(
            header.surface,
            theme::HEADER_SOCKS_SURFACE,
            "one node is enough for green; the exit neither adds nor subtracts colour"
        );
        assert!(!header.neutral);
        assert!(
            header_text(&state).ends_with("| 2 SOCKS"),
            "the count names both channels: {}",
            header_text(&state)
        );
    }

    /// The armed mega-chain mode paints the **whole title bar** yellow and outranks every other state
    /// colour (`ADR-0246`). The TUN is the strongest of the ordinary rungs, so it is the one the test
    /// puts underneath the mode.
    #[test]
    fn the_armed_mode_paints_the_title_bar_yellow_over_every_other_rung() {
        use crate::state::MegaControl;
        use crate::state::test_state;
        use neko_domain::{AppliedConnection, ObservedSlot, RuntimeSlot, RuntimeStatus, ServerId};

        let mut state = test_state();
        state.runtime.applied.slots.primary = RuntimeStatus::Running;
        state.runtime.applied.slots.tun = RuntimeStatus::Running;
        state.runtime.observed.slots.push(ObservedSlot {
            slot: RuntimeSlot::Primary,
            pid: Some(1),
            ready: true,
        });
        state.runtime.observed.slots.push(ObservedSlot {
            slot: RuntimeSlot::Tun,
            pid: Some(2),
            ready: true,
        });
        state.runtime.applied.connections.push(AppliedConnection {
            server_id: ServerId::new(),
            socks_addr: "0.0.0.0:2080".parse().expect("a literal address"),
            primary: true,
            share_lan: false,
        });
        assert!(state.tun_active(), "the premise: the TUN rung is held");
        assert_eq!(
            header_mode(&state).surface,
            theme::HEADER_TUN_SURFACE,
            "the TUN owns the bar before the mode is armed"
        );

        state.mega_control = Some(MegaControl { parent_port: 2082 });
        let header = header_mode(&state);
        assert_eq!(
            header.surface,
            theme::HEADER_MEGA_SURFACE,
            "the mode wins over the TUN"
        );
        assert_eq!(header.accent, theme::YELLOW);
        assert_ne!(
            theme::HEADER_MEGA_SURFACE,
            theme::HEADER_TUN_SURFACE,
            "yellow is a surface of its own, not a red repaint"
        );

        let (line, background) = header_line(400, &state);
        assert_eq!(background, theme::HEADER_MEGA_SURFACE);
        assert!(
            line.spans
                .iter()
                .all(|span| span.style.bg == Some(theme::HEADER_MEGA_SURFACE)),
            "every span of the bar sits on the yellow field"
        );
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
        assert!(
            text.contains("-/2 strateg"),
            "no strategy is under the cursor, and `-` says so rather than `0`: {text}"
        );
        assert!(text.contains("engine: running"), "{text}");

        // The cursor is the second half of the same counter: naming the row the table has marked.
        let second = state
            .zapret_strategies()
            .get(1)
            .map(|strategy| strategy.id)
            .expect("two strategies");
        state.zapret_cursor = Some(second);
        let text = zapret_group_text(&state);
        assert!(
            text.contains("2/2 strateg"),
            "the cursor's place, in the shape the header used to carry: {text}"
        );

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
            last_test_at_ms: None,
            last_test_kind: None,
            subscription_valid: None,
            last_opened_at_ms: None,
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

    /// The row counter the header used to carry, now on this line (`ADR-0172`).
    ///
    /// The pure half is asserted directly, because its shape is the contract: `i/n`, and a `-` —
    /// never a `0` — while no row is under the cursor, because `0/12` is a position no row holds and
    /// the table draws no `>` in that state.
    #[test]
    fn the_bar_counts_the_cursor_and_the_rows() {
        use super::{cursor_counter, group_text};

        assert_eq!(cursor_counter(None, 12), "-/12");
        assert_eq!(cursor_counter(Some(0), 12), "1/12");
        assert_eq!(cursor_counter(Some(11), 12), "12/12");

        // And the bar carries it: the fixture has a group but no catalog rows, so the denominator is
        // the projection's own length and the cursor is unplaced.
        let mut state = test_state();
        state.zapret = running(ZapretEngineStatus::Running);
        let group = neko_domain::GroupSummary {
            id: neko_domain::GroupId::new(),
            name: "manual".to_owned(),
            kind: neko_domain::GroupKind::Manual,
            revision: 0,
            server_count: 3,
            zapret_strategy_count: 0,
            traffic_up_total: 0,
            traffic_down_total: 0,
            last_update_at_ms: None,
            last_error: None,
            warp_label: false,
            last_test_at_ms: None,
            last_test_kind: None,
            subscription_valid: None,
            last_opened_at_ms: None,
        };
        state.groups = vec![group.clone()];
        state.status.current_group_id = Some(group.id);
        let text = group_text(&state, &state.groups[0]);
        assert!(
            text.contains("-/0 srv"),
            "the projection is what the bar counts, not `server_count`: {text}"
        );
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
        footer_line_at(state, WIDTH)
    }

    fn footer_line_at(state: &UiState, width: u16) -> (String, Vec<Color>, Vec<Color>) {
        let area = Rect::new(0, 0, width, 1);
        let mut terminal = Terminal::new(TestBackend::new(width, 1)).expect("a test terminal");
        terminal
            .draw(|frame| render_footer(frame, state, area))
            .expect("draw the footer");
        let buffer = terminal.backend().buffer();
        let line: String = (0..width)
            .filter_map(|x| buffer.cell((x, 0)).map(|cell| cell.symbol().to_owned()))
            .collect();
        let backgrounds = (0..width)
            .filter_map(|x| buffer.cell((x, 0)).map(|cell| cell.bg))
            .collect();
        let foregrounds = (0..width)
            .filter_map(|x| buffer.cell((x, 0)).map(|cell| cell.fg))
            .collect();
        (line, backgrounds, foregrounds)
    }

    /// A snapshot restore reports its **phase**, not a sweep's tally (`ADR-0245`).
    ///
    /// `LayerRestore` shares the strip with the testers and never fills `test_progress`; the first
    /// version of this renderer printed `light 0 · full 0` for it — a measurement the restore never
    /// made, sitting beside its progress.
    #[test]
    fn a_restore_strip_prints_its_phase_and_no_zeroed_measurement() {
        use neko_domain::{OperationId, OperationKind, OperationSnapshot, OperationState};

        let mut state = test_state();
        state.status.operations = vec![OperationSnapshot {
            id: OperationId::new(),
            kind: OperationKind::LayerRestore,
            state: OperationState::Running,
            scope: None,
            completed: 3,
            total: Some(6),
            message: Some("applied".into()),
            error: None,
            test_progress: None,
        }];
        let (line, _, _) = footer_line(&state);
        assert!(line.contains("snapshot 3/6"), "{line}");
        assert!(line.contains("applied"), "{line}");
        assert!(!line.contains("light"), "no zeroed tally: {line}");
        assert!(!line.contains("full"), "no zeroed tally: {line}");
        assert!(
            line.contains("RESTORING"),
            "a restore names its own block: {line}"
        );
        assert!(
            !line.contains("TESTING"),
            "a restore alone is not testing: {line}"
        );
    }

    /// A latency sweep prints the compact entry, counters included, so the guard above is not
    /// "never show the counters".
    #[test]
    fn a_sweep_prints_the_compact_counters() {
        use neko_domain::{
            OperationId, OperationKind, OperationSnapshot, OperationState, TestProgressSummary,
        };

        let mut state = test_state();
        state.status.operations = vec![OperationSnapshot {
            id: OperationId::new(),
            kind: OperationKind::LatencyTest,
            state: OperationState::Running,
            scope: Some("group:x".into()),
            completed: 4,
            total: Some(10),
            message: None,
            error: None,
            test_progress: Some(TestProgressSummary {
                reachable: 2,
                available: 1,
                ..TestProgressSummary::default()
            }),
        }];
        let (line, _, _) = footer_line(&state);
        assert!(line.contains("⏱ 4/10 (2+1)"), "{line}");
        assert!(!line.contains("light "), "the words are gone: {line}");
        assert!(!line.contains("full "), "the words are gone: {line}");
    }

    /// One running sweep with the counter the strip reads (`ADR-0250`).
    fn tester(
        kind: neko_domain::OperationKind,
        completed: u64,
        reachable: u64,
        available: u64,
    ) -> neko_domain::OperationSnapshot {
        use neko_domain::{OperationId, OperationSnapshot, OperationState, TestProgressSummary};

        OperationSnapshot {
            id: OperationId::new(),
            kind,
            state: OperationState::Running,
            scope: Some("group:x".into()),
            completed,
            total: Some(133),
            message: None,
            error: None,
            test_progress: Some(TestProgressSummary {
                reachable,
                available,
                ..TestProgressSummary::default()
            }),
        }
    }

    /// Every tester prints the same shape — the leftmost included (`ADR-0250`).
    ///
    /// The words ("latency", "light", "full") are the same for every sweep, so one shape with a
    /// glyph, the progress and two coloured numbers says everything three full sentences would, in a
    /// quarter of the width. The newest sweep is simply the leftmost entry.
    #[test]
    fn every_tester_prints_the_compact_form_in_the_same_shape() {
        use neko_domain::OperationKind;

        let mut state = test_state();
        // The list is oldest-first; the strip reads it newest-first.
        state.status.operations = vec![
            tester(OperationKind::SpeedTest, 7, 3, 1),
            tester(OperationKind::LatencyTest, 9, 2, 2),
            tester(OperationKind::LatencyTest, 15, 2, 4),
        ];
        let (line, _, _) = footer_line(&state);
        let trimmed = line.trim_start();
        assert!(trimmed.starts_with("TESTING   ⏱ 15/133 (2+4)"), "{line}");
        assert!(line.contains("⏱ 9/133 (2+2)"), "{line}");
        assert!(line.contains("⇅ 7/133 (3+1)"), "{line}");
        assert!(!line.contains("latency "), "no words: {line}");
        assert!(!line.contains("light "), "no words: {line}");
        assert!(!line.contains("full "), "no words: {line}");
        assert_eq!(line.matches('|').count(), 0, "no bar: {line}");
    }

    /// The strip names itself with a `TESTING` chip when a sweep is in it (`ADR-0250`).
    ///
    /// Without the chip the numbers read as traffic or as a restore's phase — the strip shares the
    /// footer with both. The chip is the footer's inverted-chip form (solid block, dark base text),
    /// the same shape as the chain label but neutral grey, so the counters keep the only accents.
    #[test]
    fn the_strip_names_itself_testing_when_a_sweep_is_in_it() {
        use neko_domain::OperationKind;

        let mut state = test_state();
        state.status.operations = vec![tester(OperationKind::LatencyTest, 15, 2, 4)];
        let strip =
            super::footer_strip(&state.status.operations, usize::from(WIDTH)).expect("a strip");
        let badge = strip
            .spans
            .iter()
            .find(|(text, _)| text == " TESTING ")
            .map(|(_, style)| *style);
        assert_eq!(
            badge.and_then(|style| style.bg),
            Some(theme::MUTED),
            "a neutral grey chip"
        );
        assert_eq!(
            badge.and_then(|style| style.fg),
            Some(theme::BASE),
            "dark text on the chip"
        );

        let (line, _, _) = footer_line(&state);
        assert!(line.contains("TESTING"), "{line}");
        assert!(line.contains("⏱ 15/133 (2+4)"), "{line}");
    }

    /// A running restore gets its own `RESTORING` chip, not the tester's one (`ADR-0250`).
    ///
    /// The phase is a transaction: it has no counters and it is not a sweep. The chip is the same
    /// inverted form, in the purple the phase text already uses, so the two read as one fact.
    #[test]
    fn a_running_restore_gets_its_own_restoring_chip() {
        use neko_domain::{OperationId, OperationKind, OperationSnapshot, OperationState};

        let restore = OperationSnapshot {
            id: OperationId::new(),
            kind: OperationKind::LayerRestore,
            state: OperationState::Running,
            scope: None,
            completed: 3,
            total: Some(6),
            message: Some("applied".into()),
            error: None,
            test_progress: None,
        };
        let mut state = test_state();
        state.status.operations = vec![restore];
        let strip =
            super::footer_strip(&state.status.operations, usize::from(WIDTH)).expect("a strip");
        let chip = strip
            .spans
            .iter()
            .find(|(text, _)| text == " RESTORING ")
            .map(|(_, style)| *style);
        assert_eq!(
            chip.and_then(|style| style.bg),
            Some(theme::MUTED),
            "the same neutral grey chip as the tester's"
        );
        assert_eq!(
            chip.and_then(|style| style.fg),
            Some(theme::BASE),
            "dark text on the chip"
        );
    }

    /// The two chips name their own blocks; a zapret sweep in the same strip gets neither (`ADR-0250`).
    #[test]
    fn each_block_gets_its_chip_and_a_zapret_sweep_gets_none() {
        use neko_domain::{OperationId, OperationKind, OperationSnapshot, OperationState};

        let mut state = test_state();
        // Oldest first: the restore is older than the sweep, so the strip reads sweep, then restore.
        state.status.operations = vec![
            OperationSnapshot {
                id: OperationId::new(),
                kind: OperationKind::LayerRestore,
                state: OperationState::Running,
                scope: None,
                completed: 3,
                total: Some(6),
                message: Some("applied".into()),
                error: None,
                test_progress: None,
            },
            tester(neko_domain::OperationKind::LatencyTest, 15, 2, 4),
        ];
        let (line, _, _) = footer_line(&state);
        let testing = line.find("TESTING").expect("the tester's chip");
        let restoring = line.find("RESTORING").expect("the restore's chip");
        assert!(testing < restoring, "the chips follow the entries: {line}");
        assert!(line.contains("⏱ 15/133 (2+4)"), "{line}");
        assert!(line.contains("snapshot 3/6 · applied"), "{line}");

        let zapret = OperationSnapshot {
            id: OperationId::new(),
            kind: OperationKind::ZapretTest,
            state: OperationState::Running,
            scope: None,
            completed: 3,
            total: Some(7),
            message: Some("chosen".into()),
            error: None,
            test_progress: None,
        };
        let mut state = test_state();
        state.status.operations = vec![zapret];
        let (line, _, _) = footer_line(&state);
        assert!(line.contains("zapret 3/7 · chosen"), "{line}");
        assert!(!line.contains("TESTING"), "{line}");
        assert!(!line.contains("RESTORING"), "{line}");
    }

    /// The entries are separated by two spaces, so the strip reads as one line and not as a table.
    #[test]
    fn the_compact_entries_are_separated_by_two_spaces() {
        use neko_domain::OperationKind;

        let mut state = test_state();
        state.status.operations = vec![
            tester(OperationKind::SpeedTest, 7, 3, 1),
            tester(OperationKind::LatencyTest, 9, 2, 2),
        ];
        let (line, _, _) = footer_line(&state);
        assert!(
            line.contains("⏱ 9/133 (2+2)  ⇅ 7/133 (3+1)"),
            "two spaces between entries: {line}"
        );
    }

    /// The compact pair keeps its meaning's colours: the light count blue, the full count green.
    #[test]
    fn the_compact_counts_keep_their_meaning_colours() {
        use neko_domain::OperationKind;

        let mut state = test_state();
        // Oldest first: the latency sweep is the older one, so its compact form is what carries the
        // `(2+4)` pair under test.
        state.status.operations = vec![
            tester(OperationKind::LatencyTest, 15, 2, 4),
            tester(OperationKind::SpeedTest, 7, 3, 1),
        ];
        let strip =
            super::footer_strip(&state.status.operations, usize::from(WIDTH)).expect("a strip");
        let style_of = |text: &str| {
            strip
                .spans
                .iter()
                .rev()
                .find(|(candidate, _)| candidate == text)
                .map(|(_, style)| *style)
        };
        assert_eq!(
            style_of("2").and_then(|style| style.fg),
            Some(theme::BLUE),
            "the light count is blue"
        );
        assert_eq!(
            style_of("4").and_then(|style| style.fg),
            Some(theme::GREEN),
            "the full count is green"
        );
    }

    /// The test items stay inside three quarters of the footer, and the rest is counted (`ADR-0250`).
    ///
    /// The budget is the terminal's, not a constant: a wide footer shows more of what is running, and
    /// a narrow one shows fewer — but it always says how many it left out.
    #[test]
    fn the_strip_spends_three_quarters_on_tests_and_counts_the_rest() {
        use neko_domain::OperationKind;

        let mut state = test_state();
        // Twelve, not nine: a compact entry is ~13 columns, so nine still fit in three quarters of a
        // 200-column footer and the test would be asserting that the budget works by never binding.
        state.status.operations = (0..12u64)
            .map(|index| tester(OperationKind::LatencyTest, index, 2, 4))
            .collect();
        let strip =
            super::footer_strip(&state.status.operations, usize::from(WIDTH)).expect("a strip");
        assert!(
            strip.used <= 3 * usize::from(WIDTH) / 4,
            "the items stay inside three quarters: {}",
            strip.used
        );
        let label = strip.hidden.clone().expect("a hidden count");

        assert!(label.ends_with("tests hidden"), "{label}");
        let hidden: usize = label
            .split_whitespace()
            .next()
            .and_then(|count| count.parse().ok())
            .expect("a leading number");
        let compact = strip
            .spans
            .iter()
            .filter(|(text, _)| text.contains('⏱'))
            .count();
        assert_eq!(compact + hidden, 12, "{label}");

        let wide =
            super::footer_strip(&state.status.operations, 2 * usize::from(WIDTH)).expect("a strip");
        assert!(
            wide.hidden.is_none(),
            "a wider footer hides nothing: {:?}",
            wide.hidden
        );
    }

    /// The hidden count sits at the right edge, in the quarter the items do not use (`ADR-0250`).
    #[test]
    fn the_hidden_count_sits_at_the_right_edge() {
        use neko_domain::OperationKind;

        let mut state = test_state();
        state.status.operations = (0..9u64)
            .map(|index| tester(OperationKind::LatencyTest, index, 2, 4))
            .collect();
        let (line, _, _) = footer_line_at(&state, 100);
        assert!(line.trim_end().ends_with("tests hidden"), "{line}");
        let start = line.find("tests hidden").expect("the count is drawn");
        assert!(start > 75, "the count belongs to the right quarter: {line}");
    }

    /// A hidden restore or zapret sweep is not called a test (`ADR-0250`).
    ///
    /// The word would be an invented fact of the kind `ADR-0245` removed: a restore is a phase, not a
    /// sweep with a `light`/`full` pair.
    #[test]
    fn a_hidden_operation_that_is_not_a_tester_is_not_called_a_test() {
        use neko_domain::{OperationId, OperationKind, OperationSnapshot, OperationState};

        let restore = OperationSnapshot {
            id: OperationId::new(),
            kind: OperationKind::LayerRestore,
            state: OperationState::Running,
            scope: None,
            completed: 3,
            total: Some(6),
            message: Some("applied".into()),
            error: None,
            test_progress: None,
        };
        assert_eq!(super::hidden_label(&[&restore]), "1 hidden");
        let sweep = tester(OperationKind::LatencyTest, 4, 2, 1);
        assert_eq!(super::hidden_label(&[&sweep]), "1 test hidden");
        assert_eq!(super::hidden_label(&[&sweep, &sweep]), "2 tests hidden");
        assert_eq!(super::hidden_label(&[&sweep, &restore]), "2 hidden");
    }

    /// An applied chain with one AUX channel on `2082`, and the mode armed on it (`ADR-0243`).
    fn armed_state() -> UiState {
        use crate::state::MegaControl;
        use neko_domain::{
            ChainSession, ChainSnapshot, DesiredRuntime, ProfileId, RuntimeConnection,
            SecretString, ServerId,
        };

        let mut state = test_state();
        state.base_port = 2080;
        let primary = ServerId::new();
        let aux = ServerId::new();
        state.runtime.chain = ChainSnapshot {
            intent: true,
            applied: true,
            primary: Some(primary),
            members: Vec::new(),
            mega: Vec::new(),
        };
        state.runtime.desired = Some(DesiredRuntime {
            generation: 2,
            profile_id: ProfileId::new(),
            socks_enabled: true,
            tun_enabled: false,
            tun_aux_port: None,
            connections: vec![RuntimeConnection {
                group_id: neko_domain::GroupId::new(),
                server_id: aux,
                profile_id: ProfileId::new(),
                socks_port: Some(2082),
                primary: false,
                share_lan: false,
                parent_port: None,
            }],
            chain: Some(ChainSession {
                port: 20_417,
                password: SecretString::new("session-secret"),
                generation: 2,
            }),
        });
        state.mega_control = Some(MegaControl { parent_port: 2082 });
        state
    }

    /// The armed mode is a **yellow** chip naming the channel and the way out, and the ordinary chain
    /// chip is gone while it is up (`ADR-0243`).
    #[test]
    fn the_armed_mode_paints_one_yellow_chip_naming_its_channel() {
        let (line, backgrounds, _) = footer_line(&armed_state());
        assert!(
            line.contains("MEGA-CHAIN MANAGEMENT MODE FOR :2082 (Esc to exit)"),
            "{line}"
        );
        assert!(
            backgrounds.contains(&theme::YELLOW),
            "the mode is the one yellow chip: {backgrounds:?}"
        );
        assert!(
            !line.contains("CHAIN PENDING") && !line.contains("CHAIN ACTIVE"),
            "the ordinary chain chip yields to the mode: {line}"
        );
    }

    /// The mode outranks the version: when both cannot fit, the versions go and the mode stays,
    /// because it explains the key the user is about to press (`ADR-0243`).
    #[test]
    fn the_mode_takes_the_footer_over_the_version() {
        let state = armed_state();
        let (line, _, _) = footer_line_at(&state, 70);
        assert!(line.contains("MEGA-CHAIN"), "{line}");
        assert!(
            !line.contains("sing-box"),
            "the version yields to the mode: {line}"
        );
    }

    /// The count names both levels (`ADR-0243`): the applied third-level chains behind the plus.
    #[test]
    fn the_footer_counts_the_third_level_after_the_plus() {
        use neko_domain::{ChainMegaMember, ChainMember};
        let mut state = test_state();
        let primary = neko_domain::ServerId::new();
        let aux = neko_domain::ServerId::new();
        state.runtime.chain = neko_domain::ChainSnapshot {
            intent: true,
            applied: true,
            primary: Some(primary),
            members: vec![ChainMember {
                server: aux,
                port: 2082,
            }],
            mega: vec![ChainMegaMember {
                parent: aux,
                parent_port: 2082,
                server: neko_domain::ServerId::new(),
                port: 3082,
            }],
        };
        let (line, ..) = footer_line(&state);
        assert!(line.contains("CHAIN ACTIVE (1+1)"), "{line}");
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

        state.runtime.chain.members = vec![neko_domain::ChainMember {
            server: neko_domain::ServerId::new(),
            port: 2081,
        }];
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
