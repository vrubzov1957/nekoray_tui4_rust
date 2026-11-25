// Tests extracted from `crates/neko-tui/src/render.rs` (lines 1728-2560) without changes.
// `use super::...` in this file still names the same parent module as before.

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
        mode(theme::GREEN, false).control_style(ControlKind::Zapret(ZapretControl::Armed), true),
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
