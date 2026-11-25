// Tests extracted from `crates/neko-tui/src/modal/mod.rs` (lines 4385-4717) without changes.
// `use super::...` in this file still names the same parent module as before.

use super::render;
use crate::state::{ModalState, ServerSort, UiState, test_state};
use neko_domain::{AppliedConnection, ChainSnapshot, GroupId, ServerId};
use ratatui::{Terminal, backend::TestBackend};

const WIDTH: u16 = 140;
const HEIGHT: u16 = 44;

/// A state whose catalogue resolves the chain's endpoints, which is what the map needs.
///
/// `UiCatalog::row` reads the id index, and only `replace` builds it — the other fixture in this
/// file assigns `summaries` directly, so a test built on it would silently render `unknown`. The
/// addresses are distinct so the route line is checkable: a map that printed the same endpoint
/// twice would pass a test that only looked for `destination`.
fn state_with_chain(chain: Option<ChainSnapshot>) -> UiState {
    use std::sync::Arc;
    let group = GroupId::new();
    let primary = ServerId::new();
    let aux = ServerId::new();
    let row = |id: ServerId, name: &str, address: &str, port: u16| neko_domain::ServerSummary {
        id,
        group_id: group,
        protocol: neko_domain::ProtocolKind::Vless,
        required_backend: neko_domain::RequiredBackend::SingBox,
        address: Arc::from(address),
        port,
        name: Arc::from(name),
        geo_country_code: None,
        geo_city: None,
        test_status: neko_domain::TestStatus::Unknown,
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
    };
    let mut state = test_state();
    state.catalog.replace(
        1,
        vec![
            row(primary, "Tokyo", "203.0.113.10", 443),
            row(aux, "Oslo", "198.51.100.7", 8443),
        ],
        ServerSort::Original,
        None,
    );
    // Through the same funnel production uses, so the fixture also fills `seen_endpoints` — the
    // cache a Primary from another group is resolved from.
    state.remember_endpoints();
    state.runtime.applied.connections = vec![
        AppliedConnection {
            server_id: primary,
            socks_addr: "127.0.0.1:2080".parse().expect("a literal address"),
            primary: true,
            share_lan: false,
        },
        AppliedConnection {
            server_id: aux,
            socks_addr: "127.0.0.1:2081".parse().expect("a literal address"),
            primary: false,
            share_lan: false,
        },
    ];
    state.runtime.chain = chain.unwrap_or_else(|| ChainSnapshot {
        intent: true,
        applied: true,
        primary: Some(primary),
        members: vec![neko_domain::ChainMember {
            server: aux,
            port: 2081,
        }],
        mega: Vec::new(),
    });
    state
}

fn drawn(state: &UiState) -> String {
    drawn_with_scroll(state, 0)
}

/// The window at a given scroll offset. Separate from [`drawn`] so a test can drive the offset the
/// arrows drive, and so the clamp can be asserted with `u16::MAX` — which is what `End` stores.
fn drawn_with_scroll(state: &UiState, scroll: u16) -> String {
    let mut state = state.clone();
    state.modal = Some(ModalState::Connections {
        error: None,
        scroll,
    });
    let mut terminal = Terminal::new(TestBackend::new(WIDTH, HEIGHT)).expect("a test terminal");
    terminal
        .draw(|frame| render(frame, &mut state, None))
        .expect("draw the connections window");
    let buffer = terminal.backend().buffer();
    (0..HEIGHT)
        .map(|y| {
            (0..WIDTH)
                .filter_map(|x| buffer.cell((x, y)).map(|cell| cell.symbol().to_owned()))
                .collect::<String>()
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// A flow row, numbered so a test can tell where the window is looking.
fn flow(index: usize) -> neko_domain::RuntimeFlowSummary {
    neko_domain::RuntimeFlowSummary {
        id: format!("flow-{index}"),
        slot: neko_domain::RuntimeSlot::Primary,
        network: Some("tcp".to_owned()),
        source: Some(format!("127.0.0.1:{}", 20_000 + index)),
        destination: Some(format!("host{index}.example:443")),
        host: Some(format!("host{index}.example")),
        process: None,
        inbound: None,
        rule: None,
        upload: 1,
        download: 2,
        chains: Vec::new(),
    }
}

/// An applied chain draws its routes and the address disclosure (`R-18`).
///
/// Each hop is an **endpoint**, not a name: the maintainer asked for it, and the fixture's two
/// rows deliberately have the same shape of name and different addresses, which is the case a
/// name-based map cannot render legibly. The route starts at `You`, and there is no `Chain map:`
/// heading above the block — the map's own first line is already one, and a heading over a heading
/// spends a third of the window's height saying the same thing twice.
#[test]
fn an_applied_chain_draws_its_routes_and_the_disclosure() {
    let screen = drawn(&state_with_chain(None));
    assert!(screen.contains("Chain: active"), "{screen}");
    assert!(
        screen.contains("You → 203.0.113.10:443 → 198.51.100.7:8443 → destination"),
        "{screen}"
    );
    assert!(
        !screen.contains("Tokyo → "),
        "the map names endpoints, not node names: {screen}"
    );
    assert!(
        screen.contains("The remote server sees the primary's IP, not yours."),
        "{screen}"
    );
}

/// A Primary in **another group** still resolves — the report this cache exists for.
///
/// The map printed `unknown` for a WARP-group Primary while the user was looking at a subscription
/// group, because the catalogue holds one group's rows and a WARP node lives in its own
/// (`ADR-0112`). The fixture empties the catalogue and leaves the Primary only in the session's
/// `seen_endpoints`, which is exactly the state after a group switch.
#[test]
fn a_primary_from_another_group_is_resolved_rather_than_unknown() {
    let mut state = state_with_chain(None);
    let primary = state
        .runtime
        .chain
        .primary
        .expect("the fixture applies a chain");
    let endpoint = state
        .server_endpoint(primary)
        .expect("the fixture's primary is known");
    state.catalog = crate::state::UiCatalog::empty();
    assert!(
        state.catalog.row(primary).is_none(),
        "the Primary is no longer in the current group"
    );
    assert_eq!(
        state.server_endpoint(primary),
        Some(endpoint),
        "the session cache is what keeps the map honest"
    );
    let screen = drawn(&state);
    assert!(
        screen.contains("You → 203.0.113.10:443 → 198.51.100.7:8443 → destination"),
        "{screen}"
    );
    assert!(
        !screen.contains("unknown"),
        "a Primary this session has seen is never `unknown`: {screen}"
    );
}

/// An **AUX** in another group resolves too — the half a Primary-only fix leaves open.
///
/// The maintainer's report came after a snapshot restore: `You → <primary> → unknown → destination`,
/// while the connection was carrying traffic correctly. The Primary was named anyway because
/// `traffic_connection` covers it; the AUX was not, because the only thing that knew it was a
/// catalogue entry for a group this session had never opened. The fixture is that state exactly —
/// the catalogue emptied and **both** memories cleared — and the second half is what
/// `app::resolve_runtime_servers` does with the rows it read back.
#[test]
fn an_aux_from_another_group_is_resolved_rather_than_unknown() {
    let mut state = state_with_chain(None);
    let primary = state
        .runtime
        .chain
        .primary
        .expect("the fixture applies a chain");
    let aux = state.runtime.chain.members[0].server;
    let primary_row = state
        .catalog
        .row(primary)
        .cloned()
        .expect("the fixture's primary is catalogued");
    let aux_row = state
        .catalog
        .row(aux)
        .cloned()
        .expect("the fixture's aux is catalogued");

    state.catalog = crate::state::UiCatalog::empty();
    state.seen_endpoints.clear();
    state.seen_labels.clear();
    assert!(
        drawn(&state).contains("unknown"),
        "the hole is real before the read: {}",
        drawn(&state)
    );

    state.remember_endpoint(&primary_row);
    state.remember_endpoint(&aux_row);
    let screen = drawn(&state);
    assert!(
        screen.contains("You → 203.0.113.10:443 → 198.51.100.7:8443 → destination"),
        "{screen}"
    );
    assert!(
        !screen.contains("unknown"),
        "an AUX this session has resolved is never `unknown`: {screen}"
    );
}

/// An unread flow list says so, rather than claiming there are none.
///
/// The read is issued off the render thread now, so the window draws before the answer exists. The
/// distinction is the whole reason `live_flows` is an `Option`: with a slow clash controller it is
/// a second, and `(none)` during it would be a claim the window has not earned (`ADR-0037`).
#[test]
fn an_unread_flow_list_says_so() {
    let screen = drawn(&state_with_chain(None));
    assert!(screen.contains("Live sing-box flows"), "{screen}");
    assert!(screen.contains("reading…"), "{screen}");
}

/// An exit list that was read and is **empty** is not announced.
///
/// This is the maintainer's first item, and the screenshot is the argument: `(no exits)` sat in the
/// middle of a window on a machine that does not use zapret at all — a claim about a subsystem
/// nobody asked about, between two sections that do have content. "Nothing to show" needs no
/// announcement; "nothing was read" does, and that branch is asserted beside it.
#[test]
fn an_empty_exit_list_is_silent_but_an_unread_one_is_not() {
    let mut state = state_with_chain(None);
    state.zapret_exits = Some(neko_control::ZapretExitStatus {
        runtime: Some("docker".to_owned()),
        daemon: true,
        image: "ghcr.io/example/exit".to_owned(),
        image_present: true,
        exits: Vec::new(),
        guidance: None,
    });
    let screen = drawn(&state);
    assert!(
        !screen.contains("(no exits)"),
        "an empty list is not announced: {screen}"
    );

    // The `None` state — nothing has read the exits — still says so, because that one is a fact the
    // window owes the user rather than noise.
    let unread = drawn(&state_with_chain(None));
    assert!(unread.contains("(exits not read"), "{unread}");
}

/// A list taller than the window is reachable, and the hint stays pinned while it moves.
///
/// The maintainer's third item: the flow list is unbounded and the modal is not, so without an
/// offset the rows past the bottom edge could not be read at all. `u16::MAX` is what `End` stores,
/// so asserting it also pins the **clamp** — the offset has to land on the last page rather than
/// running off the end.
#[test]
fn a_long_flow_list_scrolls_and_keeps_its_hint() {
    let mut state = state_with_chain(None);
    state.live_flows = Some((0..80).map(flow).collect());
    let hint = "r refresh · ↑↓ scroll · Esc close";

    let top = drawn_with_scroll(&state, 0);
    assert!(top.contains("host0.example"), "{top}");
    assert!(
        !top.contains("host79.example"),
        "the tail is below the fold"
    );
    assert!(top.contains(hint), "the hint is pinned: {top}");

    let bottom = drawn_with_scroll(&state, u16::MAX);
    assert!(
        bottom.contains("host79.example"),
        "the clamp lands on the last page: {bottom}"
    );
    assert!(bottom.contains(hint), "the hint is pinned: {bottom}");
    assert_ne!(top, bottom, "scrolling moved the window");
}

/// No chain, no map: the window must not show an empty box claiming a mode the user has not
/// asked for (`ADR-0037`).
#[test]
fn no_chain_draws_no_map() {
    let screen = drawn(&state_with_chain(Some(ChainSnapshot::default())));
    assert!(!screen.contains("Chain map:"), "{screen}");
    assert!(!screen.contains("Chain:"), "{screen}");
}

/// A plan with no Primary yet says so, and does not draw a route it does not have.
#[test]
fn a_waiting_chain_says_so() {
    let screen = drawn(&state_with_chain(Some(ChainSnapshot {
        intent: true,
        ..ChainSnapshot::default()
    })));
    assert!(screen.contains("Chain: waiting for a primary"), "{screen}");
    assert!(!screen.contains("destination"), "{screen}");
}
