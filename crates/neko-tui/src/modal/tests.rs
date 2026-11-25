// Tests extracted from `crates/neko-tui/src/modal/mod.rs` (lines 2395-3473) without changes.
// `use super::...` in this file still names the same parent module as before.

use super::{
    connection_rows, group_list_offset, group_manager_rows, router_note, wrapped_line_count,
    zapret_exit_rows,
};
use crate::state::{ROUTER_UNAVAILABLE_STRIKES, RouterProbe, test_state, test_zapret_catalog};
use crate::theme;
use std::net::Ipv4Addr;

/// `ADR-0169`: the window says **which** channel the TUN leaves through.
///
/// The maintainer's ask was to be able to see the node *and* its local SOCKS port — and to have
/// that work for the Primary too, which is why the mark is on the row rather than a separate
/// line that only appears for an AUX target. Both states are asserted here because the failure
/// that matters is the marker staying put when the target moves.
#[test]
fn the_row_carrying_the_tun_says_so() {
    use neko_domain::{DesiredRuntime, ObservedSlot, ProfileId, RuntimeSlot, RuntimeStatus};
    let mut state = with_slots();
    state.runtime.applied.slots.tun = RuntimeStatus::Running;
    state.runtime.observed.slots.push(ObservedSlot {
        slot: RuntimeSlot::Tun,
        pid: Some(42),
        ready: true,
    });
    let aux_id = state.runtime.applied.connections[1].server_id;

    // A Primary TUN: the mark is on the PRIMARY row, and only there.
    let rows = connection_rows(&state, None);
    let primary = rows
        .lines()
        .find(|line| line.starts_with("PRIMARY"))
        .expect("a primary row");
    let aux = rows
        .lines()
        .find(|line| line.starts_with("AUX"))
        .expect("an aux row");
    assert!(primary.ends_with("· TUN"), "{rows}");
    assert!(!aux.contains("· TUN"), "{rows}");

    // An AUX TUN: the mark moves to the channel it dials, and the Primary's row loses it.
    state.runtime.desired = Some(DesiredRuntime {
        generation: 1,
        profile_id: ProfileId::new(),
        socks_enabled: true,
        tun_enabled: true,
        tun_aux_port: Some(2081),
        connections: vec![neko_domain::RuntimeConnection {
            group_id: state.catalog.summaries[1].group_id,
            server_id: aux_id,
            profile_id: ProfileId::new(),
            socks_port: Some(2081),
            primary: false,
            share_lan: true,
            parent_port: None,
        }],
        chain: None,
    });
    let rows = connection_rows(&state, None);
    let primary = rows
        .lines()
        .find(|line| line.starts_with("PRIMARY"))
        .expect("a primary row");
    let aux = rows
        .lines()
        .find(|line| line.starts_with("AUX"))
        .expect("an aux row");
    assert!(!primary.contains("· TUN"), "{rows}");
    assert!(aux.ends_with("· TUN"), "{rows}");
    assert_eq!(
        state.tun_carrier().map(|connection| connection.server_id),
        Some(aux_id),
        "and the carrier is the AUX, not the Primary"
    );
}

/// A TUN that is down marks nothing, whatever the plan says — the mark is about the datapath.
#[test]
fn a_tun_that_is_not_running_marks_no_row() {
    let state = with_slots();
    assert!(!connection_rows(&state, None).contains("· TUN"));
}

/// A catalog row. The `name` is deliberately not the address: the row proves the window prints
/// the **address** the header prints, so a test that made them equal would pass either way.
fn summary(
    id: neko_domain::ServerId,
    group: neko_domain::GroupId,
    address: &str,
    country: &str,
    city: Option<&str>,
) -> neko_domain::ServerSummary {
    use std::sync::Arc;
    neko_domain::ServerSummary {
        id,
        group_id: group,
        protocol: neko_domain::ProtocolKind::Socks,
        required_backend: neko_domain::RequiredBackend::SingBox,
        address: Arc::from(address),
        port: 443,
        name: Arc::from("a-name-that-is-not-the-address"),
        geo_country_code: Some(Arc::from(country)),
        geo_city: city.map(Arc::from),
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
    }
}

/// A third-level exit is a row of its own (`ADR-0243`): `MEGA`, its own local port — the one a
/// client dials — and the AUX channel it enters through. All three are asserted together, because
/// the row is what tells the user which of two indistinguishable listeners is the far end.
#[test]
fn a_third_level_row_names_its_own_port_and_the_channel_it_enters_through() {
    use neko_domain::{
        AppliedConnection, DesiredRuntime, ObservedSlot, ProfileId, RuntimeConnection, RuntimeSlot,
        RuntimeStatus, ServerId,
    };
    let mut state = with_slots();
    let parent = state.runtime.applied.connections[1].server_id;
    let exit = ServerId::new();
    state.runtime.applied.slots.mega = RuntimeStatus::Running;
    state.runtime.observed.slots.push(ObservedSlot {
        slot: RuntimeSlot::Mega,
        pid: Some(43),
        ready: true,
    });
    state.runtime.applied.connections.push(AppliedConnection {
        server_id: exit,
        socks_addr: "127.0.0.1:3081".parse().expect("a literal address"),
        primary: false,
        share_lan: false,
    });
    state.runtime.desired = Some(DesiredRuntime {
        generation: 2,
        profile_id: ProfileId::new(),
        socks_enabled: true,
        tun_enabled: false,
        tun_aux_port: None,
        connections: vec![RuntimeConnection {
            group_id: neko_domain::GroupId::new(),
            server_id: exit,
            profile_id: ProfileId::new(),
            socks_port: Some(3081),
            primary: false,
            share_lan: false,
            parent_port: Some(2081),
        }],
        chain: None,
    });
    // The row is drawn from the **per-chain** fact, not the aggregate (`ADR-0243`): a child is
    // connected when its own chain started, which is what `ChainSnapshot.mega` names.
    state.runtime.chain = neko_domain::ChainSnapshot {
        intent: true,
        applied: true,
        primary: Some(state.runtime.applied.connections[0].server_id),
        members: vec![neko_domain::ChainMember {
            server: parent,
            port: 2081,
        }],
        mega: vec![neko_domain::ChainMegaMember {
            parent,
            parent_port: 2081,
            server: exit,
            port: 3081,
        }],
    };

    let rows = connection_rows(&state, None);
    let mega = rows
        .lines()
        .find(|line| line.starts_with("MEGA"))
        .expect("a MEGA row");
    assert!(mega.contains("127.0.0.1:3081"), "{rows}");
    assert!(mega.contains("· via 2081"), "{rows}");
}

/// A state with one primary and one LAN-shared AUX channel, both ready, and the catalog that
/// names them.
///
/// Ready is both halves — the slot applied `Running` *and* observed ready (`runtime_slot_ready`)
/// — because the modal filters on `effective_connection`, so a test that set only one half would
/// render no rows at all and assert nothing.
///
/// Order is part of the fixture: `connections[0]` is the primary and `summaries[0]` is its row, so
/// a test that needs the ids reads them back rather than the helper returning a four-tuple.
///
/// `pub(super)` so the Share modal's own render tests can build on the same fixture rather than
/// restating it: a second two-connection plan would be a second answer to "what does a ready slot
/// look like", and the two would drift the first time either changed.
pub(super) fn with_slots() -> crate::state::UiState {
    use neko_domain::{AppliedConnection, ObservedSlot, RuntimeSlot, RuntimeStatus};
    let group = neko_domain::GroupId::new();
    let primary = neko_domain::ServerId::new();
    let aux = neko_domain::ServerId::new();
    let mut state = test_state();
    state.groups = vec![neko_domain::GroupSummary {
        id: group,
        name: "All Config Premium".to_owned(),
        kind: neko_domain::GroupKind::Manual,
        revision: 0,
        server_count: 2,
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
    state.catalog.summaries = vec![
        summary(primary, group, "edge.example.com", "PL", Some("Warsaw")),
        summary(aux, group, "edge2.example.com", "NL", None),
    ];
    state.runtime.applied.slots.primary = RuntimeStatus::Running;
    state.runtime.applied.slots.aux = RuntimeStatus::Running;
    state.runtime.applied.connections = vec![
        AppliedConnection {
            server_id: primary,
            socks_addr: "127.0.0.1:2080".parse().expect("a literal address"),
            primary: true,
            share_lan: false,
        },
        AppliedConnection {
            server_id: aux,
            // The wildcard, because that is what the runtime applies for a LAN-shared listener
            // (`coordinator.rs` builds `AppliedConnection::socks_addr` from `share_lan`), and
            // because it is the value `dialable` exists to substitute. A fixture that put
            // `127.0.0.1` here would assert the substitution away.
            socks_addr: "0.0.0.0:2081".parse().expect("a literal address"),
            primary: false,
            share_lan: true,
        },
    ];
    for slot in [RuntimeSlot::Primary, RuntimeSlot::Aux] {
        state.runtime.observed.slots.push(ObservedSlot {
            slot,
            pid: Some(42),
            ready: true,
        });
    }
    state
}

/// A slot is named the way the graph header names it, and never by its UUID.
///
/// The report was `PRIMARY 01a0ad59-… • 127.0.0.1:2080`: a row whose second half is a stable,
/// unique string that names nothing a user recognises, in a window whose top half already names
/// connections a different way. The contract is now that both halves of the window spell a server
/// the same way — the header's `endpoint [geo] (group)` — and the UUID appears nowhere.
#[test]
fn a_runtime_slot_is_named_the_way_the_graph_header_names_it() {
    let state = with_slots();
    let rows = connection_rows(&state, Some(Ipv4Addr::new(192, 168, 3, 2)));
    assert_eq!(
        rows,
        "PRIMARY 127.0.0.1:2080 → edge.example.com [PL, Warsaw] (All Config Premium)\n\
         AUX 192.168.3.2:2081 → edge2.example.com [NL] (All Config Premium) · LAN"
    );
    for connection in &state.runtime.applied.connections {
        assert!(
            !rows.contains(&connection.server_id.to_string()),
            "the UUID is what this row stopped printing: {rows}"
        );
    }
}

/// A server nothing on hand can name is left unnamed rather than given a made-up name.
///
/// The LAN-shared row still shows the wildcard it is bound on, because no address was discovered
/// to substitute into it: `dialable`'s contract is that an unresolved wildcard is printed as-is
/// rather than fabricated, and `0.0.0.0:2081` is at least an honest reading of "this listener has
/// no dialable address of its own".
#[test]
fn a_slot_without_a_catalog_row_prints_only_its_endpoint() {
    let mut state = with_slots();
    state.catalog.summaries.clear();
    state.clear_traffic_connection();
    assert_eq!(
        connection_rows(&state, None),
        "PRIMARY 127.0.0.1:2080\nAUX 0.0.0.0:2081 · LAN"
    );
}

/// The primary is named from the header's own snapshot when the catalog has moved on.
///
/// `traffic_connection` is what the graph header renders from, and it survives a group switch
/// because it is keyed by server id. Without the fallback the modal would stop naming the primary
/// the moment the user browsed to another group — and would disagree with the header above it.
#[test]
fn the_primary_is_named_from_the_headers_snapshot_when_the_catalog_moved_on() {
    let mut state = with_slots();
    let primary = state.runtime.applied.connections[0].server_id;
    let group = state.catalog.summaries[0].group_id;
    state.catalog.summaries.clear();
    state.set_traffic_connection_summary(&summary(
        primary,
        group,
        "edge.example.com",
        "PL",
        Some("Warsaw"),
    ));
    let rows = connection_rows(&state, None);
    assert!(
        rows.starts_with(
            "PRIMARY 127.0.0.1:2080 → edge.example.com [PL, Warsaw] (All Config Premium)"
        ),
        "{rows}"
    );
    assert!(rows.ends_with("AUX 0.0.0.0:2081 · LAN"), "{rows}");
}

/// A restored snapshot's AUX is named once the session has resolved it — the maintainer's report.
///
/// `f` restores a plan of **ids**, and the groups those ids belong to may never have been opened
/// in this session: the catalogue holds the group on screen, the session's memory was never
/// filled, and the window printed `AUX 127.0.0.1:2081` with nothing after it while the connection
/// was carrying traffic correctly (the same hole read `unknown` in the chain map above it).
///
/// The fixture is that state exactly, including the asymmetry that made the report confusing: the
/// Primary resolves because `traffic_connection` names it, the AUX does not because nothing does.
/// The second half is what `app::resolve_runtime_servers` does with the row it read back — one
/// call, and both memories are filled.
#[test]
fn a_restored_aux_is_named_once_the_session_has_resolved_it() {
    let mut state = with_slots();
    let primary = state.runtime.applied.connections[0].server_id;
    let aux = state.runtime.applied.connections[1].server_id;
    let group = state.catalog.summaries[0].group_id;
    let aux_row = summary(aux, group, "edge2.example.com", "NL", None);

    // The state after a restore: the catalogue holds another group's rows, the memories are
    // empty, and the header's snapshot carries the Primary alone.
    state.catalog.summaries.clear();
    state.seen_endpoints.clear();
    state.seen_labels.clear();
    state.set_traffic_connection_summary(&summary(
        primary,
        group,
        "edge.example.com",
        "PL",
        Some("Warsaw"),
    ));

    let before = connection_rows(&state, None);
    assert!(
        before.contains(
            "PRIMARY 127.0.0.1:2080 → edge.example.com [PL, Warsaw] (All Config Premium)"
        ),
        "the Primary is the row that did resolve: {before}"
    );
    assert!(
        before.contains("AUX 0.0.0.0:2081 · LAN"),
        "and the AUX is the hole the report names: {before}"
    );

    state.remember_endpoint(&aux_row);
    let after = connection_rows(&state, None);
    assert!(
        after.contains("AUX 0.0.0.0:2081 → edge2.example.com [NL] (All Config Premium) · LAN"),
        "{after}"
    );
}

/// The exit rows say the local endpoint and the strategy, and nothing else.
///
/// The contract the user named, pinned twice over: the row must carry the **dialable** string —
/// `127.0.0.1:2081`, not a bare port, because a bare port is not something a client can be given —
/// and it must not grow a *remote* address, which is the thing this list was asked not to show and
/// the thing an exit genuinely does not have.
#[test]
fn an_exit_row_names_the_local_endpoint_and_the_strategy() {
    let status = neko_control::ZapretExitStatus {
        runtime: Some("docker".into()),
        daemon: true,
        image: "nekotui-zapret-exit:latest".into(),
        image_present: true,
        exits: vec![
            neko_control::ZapretExitRow {
                name: "nekotui-zapret-exit-2081".into(),
                host_port: Some(2081),
                strategy: Some("alt9".into()),
                engine: Some(neko_control::EngineFamily::Nfqws1),
                share_lan: false,
                running: true,
                probe: false,
                state: "running".into(),
                lan_endpoint: None,
                lan_error: None,
            },
            neko_control::ZapretExitRow {
                name: "nekotui-zapret-exit-2082".into(),
                host_port: Some(2082),
                strategy: Some("alt11".into()),
                engine: Some(neko_control::EngineFamily::Nfqws1),
                share_lan: false,
                running: false,
                probe: false,
                state: "exited".into(),
                lan_endpoint: None,
                lan_error: None,
            },
            neko_control::ZapretExitRow {
                name: "nekotui-zapret-exit-2083".into(),
                host_port: None,
                strategy: Some("alt12".into()),
                engine: Some(neko_control::EngineFamily::Nfqws1),
                share_lan: false,
                running: true,
                probe: false,
                state: "running".into(),
                lan_endpoint: None,
                lan_error: None,
            },
            // A measurement's instrument. It is a real container, so it is listed — but it is
            // not a channel the user established, and the row has to say so.
            neko_control::ZapretExitRow {
                name: "nekotui-zapret-exit-2084".into(),
                host_port: Some(2084),
                strategy: Some("alt13".into()),
                engine: Some(neko_control::EngineFamily::Nfqws1),
                share_lan: false,
                running: true,
                probe: true,
                state: "running".into(),
                lan_endpoint: None,
                lan_error: None,
            },
        ],
        guidance: None,
    };
    let rows = zapret_exit_rows(&status, None, false);
    assert_eq!(
        rows,
        "AUX 127.0.0.1:2081 → alt9\nAUX 127.0.0.1:2082 → alt11 · exited\nAUX — → alt12\n\
         AUX 127.0.0.1:2084 → alt13 · test probe"
    );
    assert!(
        !rows.contains("1080"),
        "the container's own port is unreachable from the host and must never be shown as the \
         local one"
    );
    assert!(
        !rows.contains(":443") && !rows.contains("://"),
        "the row names a loopback listener, never a remote endpoint"
    );
}

/// A TUN holding the exit's egress is labelled, because the row otherwise claims a datapath that
/// is not there.
///
/// The strategy is running in both calls and the rows differ by one word, which is the point: the
/// marker is about *where the traffic goes*, not about the container's state. `ADR-0037` and
/// `ADR-0052` are the records this pins — a running exit whose traffic a TUN captures is steering
/// nothing, and the surface that lists it may not leave that unsaid.
#[test]
fn an_exit_whose_traffic_a_tun_captures_says_so() {
    let status = neko_control::ZapretExitStatus {
        runtime: Some("docker".into()),
        daemon: true,
        image: "nekotui-zapret-exit:latest".into(),
        image_present: true,
        exits: vec![neko_control::ZapretExitRow {
            name: "nekotui-zapret-exit-2081".into(),
            host_port: Some(2081),
            strategy: Some("alt9".into()),
            engine: Some(neko_control::EngineFamily::Nfqws1),
            share_lan: false,
            running: true,
            probe: false,
            state: "running".into(),
            lan_endpoint: None,
            lan_error: None,
        }],
        guidance: None,
    };
    assert_eq!(
        zapret_exit_rows(&status, None, false),
        "AUX 127.0.0.1:2081 → alt9"
    );
    assert_eq!(
        zapret_exit_rows(&status, None, true),
        "AUX 127.0.0.1:2081 → alt9 · through TUN"
    );
}

/// The router's own health is stated in the window whose rows it decides.
///
/// The report was a window that printed the install recipes for a couple of seconds on a machine
/// whose router never moved; the fix is that the rows survive a failure, and this is the other half
/// of it. Rows that outlive the read that produced them are no longer a live report, so the window
/// says which they are — and it says nothing at all while the router is answering, because a note
/// that is always there is a note nobody reads.
#[test]
fn the_window_says_when_the_rows_are_a_last_report() {
    let mut state = test_state();
    assert_eq!(
        router_note(&state),
        "",
        "a healthy router owes the window no note at all"
    );

    // One failed probe: a doubt, stated as a count, with nothing painted red.
    state.record_router_probe(RouterProbe::Silent);
    let note = router_note(&state);
    assert!(
        note.contains(&format!("1 of {ROUTER_UNAVAILABLE_STRIKES}")),
        "a doubt names its count so the threshold is auditable: {note}"
    );
    assert!(
        note.contains("last ones it reported"),
        "and it still says the rows are not live: {note}"
    );

    // The verdict, which is the same strike count the header's colour reads.
    while state.zapret_router_strikes < ROUTER_UNAVAILABLE_STRIKES {
        state.record_router_probe(RouterProbe::Silent);
    }
    let note = router_note(&state);
    assert!(
        note.contains("has not answered 3 times in a row"),
        "the verdict is a sentence, not a ratio: {note}"
    );

    // And a healthy answer takes the note away, because the rows are live again.
    state.record_router_probe(RouterProbe::Answered(neko_control::ZapretExitStatus {
        runtime: Some("docker".into()),
        daemon: true,
        image: "nekotui-zapret-exit:latest".into(),
        image_present: true,
        exits: Vec::new(),
        guidance: None,
    }));
    assert_eq!(router_note(&state), "");
}

/// A LAN-shared exit prints the address the product **published**, not the wildcard the container
/// was bound on, and not an address it only meant to publish on.
///
/// The container's `-p 0.0.0.0:<port>:1080` is a bind address, and on Windows it is inside the
/// WSL2 VM where no other device can reach it. Since `ADR-0159` the row carries the host-side
/// publication, and that is the string a user pastes into a client on another machine — the whole
/// reason the LAN address is displayed at the top of this window.
#[test]
fn a_lan_shared_exit_names_the_published_address() {
    let row = |lan_endpoint: Option<&str>, lan_error: Option<&str>| neko_control::ZapretExitRow {
        name: "nekotui-zapret-exit-2081".into(),
        host_port: Some(2081),
        strategy: Some("alt9".into()),
        engine: Some(neko_control::EngineFamily::Nfqws1),
        share_lan: true,
        running: true,
        probe: false,
        state: "running".into(),
        lan_endpoint: lan_endpoint.map(str::to_owned),
        lan_error: lan_error.map(str::to_owned),
    };
    let status = |row: neko_control::ZapretExitRow| neko_control::ZapretExitStatus {
        runtime: Some("docker".into()),
        daemon: true,
        image: "nekotui-zapret-exit:latest".into(),
        image_present: true,
        exits: vec![row],
        guidance: None,
    };

    // The published endpoint wins, and it is the one the reconciler produced rather than the LAN
    // address this function was handed.
    let rows = zapret_exit_rows(
        &status(row(Some("192.168.1.44:2081"), None)),
        Some(Ipv4Addr::new(192, 168, 1, 45)),
        false,
    );
    assert_eq!(rows, "AUX 192.168.1.44:2081 → alt9");

    // A share that produced no listener reads as loopback: the m window does not repeat the
    // container's intent after the machine has just said it could not publish it.
    let rows = zapret_exit_rows(
        &status(row(None, Some("could not publish"))),
        Some(Ipv4Addr::new(192, 168, 1, 44)),
        false,
    );
    assert_eq!(rows, "AUX 127.0.0.1:2081 → alt9");

    // Without a discovered address the loopback endpoint is printed rather than the wildcard.
    let rows = zapret_exit_rows(&status(row(Some("192.168.1.44:2081"), None)), None, false);
    assert_eq!(rows, "AUX 192.168.1.44:2081 → alt9");
}

#[test]
fn wrapped_line_count_tracks_newlines_and_wrapping() {
    assert_eq!(wrapped_line_count("", 10), 1);
    assert_eq!(wrapped_line_count("short", 10), 1);
    // 20 display columns at width 10 needs two rows.
    assert_eq!(wrapped_line_count("12345678901234567890", 10), 2);
    // A blank separator plus a hint line is two rows.
    assert_eq!(wrapped_line_count("\nhint", 10), 2);
    // An error block contributes its own blank line and text line.
    assert_eq!(wrapped_line_count("\nhint\n\nError: nope", 80), 4);
    // Zero width must not panic; it degrades to one row per logical line.
    assert_eq!(wrapped_line_count("a\nb", 0), 2);
}

/// A stored group, so the offset the virtual entry introduces is visible in the rows.
fn with_group() -> crate::state::UiState {
    let mut state = test_state();
    state.groups = vec![neko_domain::GroupSummary {
        id: neko_domain::GroupId::new(),
        name: "g0".to_owned(),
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
    state.status.current_group_id = state.groups.first().map(|group| group.id);
    state
}

/// A state with the raw tier enabled — `z` was pressed, so the virtual group exists.
fn armed(mut state: crate::state::UiState) -> crate::state::UiState {
    state.zapret.status = neko_domain::ZapretEngineStatus::Armed;
    state.zapret_catalog = test_zapret_catalog(&[("general-alt9", false)]);
    state
}

/// The virtual group is a row of the `G` modal while the tier is enabled: first, typed
/// `Zapret`, and carrying the strategy count — the report was that it was missing entirely.
///
/// Position 0 is load-bearing: it is the same position `[`/`]` walks, so the cursor and Enter
/// act on the row the user reads (`app.rs` moves `index` over this very order).
#[test]
fn the_virtual_group_is_a_row_of_the_modal_while_the_tier_is_enabled() {
    let state = armed(with_group());
    let rows = group_manager_rows(&state, 0);
    assert_eq!(rows.len(), 2, "one virtual row plus one stored group");
    assert!(
        rows[0].contains("Zapret · Zapret · 1 strategies · virtual"),
        "{}",
        rows[0]
    );
    assert!(rows[0].selected, "the cursor sits on it at index 0");
    // The stored group keeps its own row, shifted down and renumbered — nothing was displaced.
    assert!(rows[1].contains(" 2. g0 · Manual"), "{}", rows[1]);
    assert!(!rows[1].contains("Zapret"));

    // The cursor moves off the virtual row without the row leaving: `index` covers both.
    let rows = group_manager_rows(&state, 1);
    assert!(!rows[0].selected, "{}", rows[0]);
    assert!(rows[1].selected, "{}", rows[1]);
}

/// With the tier off the modal is exactly what it was: stored groups only, numbered from 1.
#[test]
fn the_modal_lists_only_stored_groups_while_the_tier_is_off() {
    let rows = group_manager_rows(&with_group(), 0);
    assert_eq!(rows.len(), 1);
    assert!(rows[0].contains(" 1. g0 · Manual"), "{}", rows[0]);
    assert!(!rows[0].contains("virtual"));
}

/// A stored group with a name and a size, in the order the database returns it.
fn named(name: &str, server_count: u32) -> neko_domain::GroupSummary {
    neko_domain::GroupSummary {
        id: neko_domain::GroupId::new(),
        name: name.to_owned(),
        kind: neko_domain::GroupKind::Manual,
        revision: 0,
        server_count,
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
    }
}

/// The raw tier's **storage partition**, which is what `zapret-ctr-setup` creates: strategies and
/// no servers, because `zapret_strategies` and `servers` are different tables.
fn zapret_partition(name: &str, strategies: u32) -> neko_domain::GroupSummary {
    neko_domain::GroupSummary {
        id: neko_domain::GroupId::new(),
        name: name.to_owned(),
        kind: neko_domain::GroupKind::Zapret,
        revision: 0,
        // Zero by construction: a zapret partition never carries a `servers` row.
        server_count: 0,
        zapret_strategy_count: strategies,
        traffic_up_total: 0,
        traffic_down_total: 0,
        last_update_at_ms: None,
        last_error: None,
        warp_label: false,
        last_test_at_ms: None,
        last_test_kind: None,
        subscription_valid: None,
        last_opened_at_ms: None,
    }
}

/// The reported defect, as an assertion: the recipe's partition is stored, and it is not a row.
///
/// `zapret-ctr-setup` creates a `GroupKind::Zapret` row so that `zapret_strategies.group_id` has
/// something to point at, and the modal used to list it beside the user's own groups — the same
/// catalog twice, once under a name that looked manageable and once as the view that actually is.
/// The manageable-looking half read as empty, because a partition holds strategies rather than
/// servers, and it was believed and deleted; `ON DELETE CASCADE` then took the catalog with it.
///
/// The list now holds the groups the user manages and nothing else, so the strategies appear
/// exactly once, under the virtual entry the raw tier owns.
#[test]
fn the_stored_zapret_partition_is_not_a_row_of_the_modal() {
    let mut state = armed(with_group());
    let mut stored = state.groups.clone();
    stored.push(zapret_partition("zapret", 22));
    state.set_groups(stored);

    assert_eq!(state.groups.len(), 1, "a partition is not a group");
    assert_eq!(state.groups[0].name, "g0");

    let rows = group_manager_rows(&state, 0);
    assert_eq!(rows.len(), 2, "the virtual row plus the one managed group");
    assert!(
        rows[0].contains("1. Zapret · Zapret · 1 strategies · virtual"),
        "{}",
        rows[0]
    );
    assert!(rows[1].contains(" 2. g0 · Manual"), "{}", rows[1]);
    assert!(
        !rows.iter().any(|row| row.contains("22 strategies")),
        "the catalog is not counted a second time by a stored row: {rows:?}"
    );
}

/// The virtual row's strategy count is the row's number, so it wears the count's yellow — the
/// same colour every stored group's `srv` count already had.
#[test]
fn the_virtual_rows_strategy_count_is_yellow_like_every_other_count() {
    let state = armed(with_group());
    let rows = group_manager_rows(&state, 0);
    let count = rows[0]
        .spans
        .iter()
        .find(|span| span.content.as_ref() == "1")
        .expect("the strategy count is its own span");
    assert_eq!(count.style.fg, Some(theme::YELLOW), "{:?}", rows[0].spans);
}

/// A subscription's last refresh produced a number, and the row keeps it beside the kind
/// (`0032`): `Subscription (325)` is the denominator the surviving `srv` count is read against.
#[test]
fn a_subscription_row_names_the_count_its_last_refresh_offered() {
    let mut state = armed(with_group());
    let mut group = named("sub", 190);
    group.kind = neko_domain::GroupKind::Subscription;
    group.subscription_valid = Some(325);
    state.set_groups(vec![group]);

    let rows = group_manager_rows(&state, 0);
    assert!(
        rows[1].contains("Subscription (325) · 190 srv"),
        "{}",
        rows[1]
    );
    let count = rows[1]
        .spans
        .iter()
        .find(|span| span.content.as_ref() == " (325)")
        .expect("the offered count is its own span");
    // Grey, like the rest of the metadata: the number belongs to the last refresh, not to the
    // group's current size. The live `190` below is the yellow one (iteration 95).
    assert_eq!(count.style.fg, Some(theme::MUTED), "{:?}", rows[1].spans);
    let live = rows[1]
        .spans
        .iter()
        .find(|span| span.content.as_ref() == "190")
        .expect("the live count is its own span");
    assert_eq!(live.style.fg, Some(theme::YELLOW));
}

/// A measurement newer than the group's last opening is a result the user has not read, and the
/// row says so with the separator dot in the count's yellow (`0032`).
#[test]
fn a_group_tested_and_not_opened_since_wears_the_yellow_dot() {
    let mut state = armed(with_group());
    let mut group = named("late", 3);
    group.last_test_at_ms = Some(1_800_000);
    group.last_opened_at_ms = Some(1_700_000);
    state.set_groups(vec![group]);
    let rows = group_manager_rows(&state, 0);
    assert!(rows[1].ends_with(" •"), "{}", rows[1]);
    let dot = rows[1].spans.last().expect("a trailing span");
    assert_eq!(dot.content.as_ref(), " •");
    assert_eq!(dot.style.fg, Some(theme::YELLOW), "{:?}", rows[1].spans);

    // Opening the group after the measurement is what clears it.
    let mut group = named("read", 3);
    group.last_test_at_ms = Some(1_800_000);
    group.last_opened_at_ms = Some(1_900_000);
    state.set_groups(vec![group]);
    let rows = group_manager_rows(&state, 0);
    assert!(!rows[1].contains(" •"), "{}", rows[1]);
}

/// A group that has never been measured has no dot, and neither has one opened before the
/// column existed (`None`): the mark is about an unread **result**, and nothing was measured.
#[test]
fn the_dot_needs_a_measurement_to_point_at() {
    let state = armed(with_group());
    let rows = group_manager_rows(&state, 0);
    assert!(!rows[1].contains(" •"), "{}", rows[1]);

    let mut state = armed(with_group());
    let mut group = named("open", 3);
    group.last_test_at_ms = Some(1_800_000);
    group.last_opened_at_ms = None;
    state.set_groups(vec![group]);
    let rows = group_manager_rows(&state, 0);
    assert!(rows[1].ends_with(" •"), "{}", rows[1]);
}

/// The modal lists the **walk** order, not the database's: the sort permutes the stored half, the
/// pinned `Default` group leads it, and the virtual entry stays ahead of both.
///
/// The point is the numbering: the modal prints a row's *position*, and `[`/`]` and Enter act on
/// positions. A modal that rendered the database order would list rows the `]` key does not
/// visit, which is the drift the shared row order exists to prevent.
#[test]
fn the_modal_lists_the_stored_groups_in_the_sorted_walk_order() {
    let mut state = armed(with_group());
    state.groups = vec![named("Zeta", 3), named("alpha", 10), named("Default", 1)];
    state.status.current_group_id = Some(state.groups[2].id);
    state.group_sort = crate::state::GroupSort::NameAsc;

    let rows = group_manager_rows(&state, 1);
    assert_eq!(rows.len(), 4, "the virtual row plus three stored ones");
    assert!(rows[0].contains("1. Zapret · Zapret"), "{}", rows[0]);
    // The pinned group is the first *stored* row, whatever index it holds in `groups`.
    assert!(rows[1].contains(" 2. Default · Manual"), "{}", rows[1]);
    assert!(rows[1].contains("*"), "and it is the group the table shows");
    assert!(rows[2].contains(" 3. alpha · Manual"), "{}", rows[2]);
    assert!(rows[3].contains(" 4. Zeta · Manual"), "{}", rows[3]);

    // The cursor addresses position 1, which is the second row — the numbering and the
    // highlight come from one list, so they cannot disagree.
    assert!(!rows[0].selected, "{}", rows[0]);
    assert!(rows[1].selected, "{}", rows[1]);
}

/// `G` lists the same numbered walk the bar and `[`/`]` use (`ADR-0114`): Zapret, the WARP
/// group, Default, then the remaining sorted groups. With the tier off, only Zapret disappears
/// and the WARP numerator and denominator both move back by one.
///
/// The WARP row is **labelled**, not named (`ADR-0117`): it is still called `WARP` here because
/// the assertion reads better that way, but the pin comes from the label — a fixture that set
/// only the name would now fail, which is exactly the identity change this iteration made.
#[test]
fn the_group_modal_numbers_zapret_warp_and_default_as_one_walk() {
    let mut state = armed(with_group());
    let mut warp = named("WARP", 3);
    warp.warp_label = true;
    state.groups = vec![named("Sub", 0), named("Default", 0), warp];
    state.group_sort = crate::state::GroupSort::NameAsc;
    let rows = group_manager_rows(&state, 0);
    assert!(rows[0].contains("1. Zapret"), "{}", rows[0]);
    assert!(rows[1].contains("2. WARP"), "{}", rows[1]);
    assert!(rows[2].contains("3. Default"), "{}", rows[2]);
    assert!(rows[3].contains("4. Sub"), "{}", rows[3]);

    state.zapret.status = neko_domain::ZapretEngineStatus::Idle;
    let rows = group_manager_rows(&state, 0);
    assert!(rows[0].contains("1. WARP"), "{}", rows[0]);
    assert!(rows[1].contains("2. Default"), "{}", rows[1]);
    assert!(rows[2].contains("3. Sub"), "{}", rows[2]);
}

/// The `*` marker is one question with two answers: the virtual row is current while the table
/// shows the `Zapret` view, a stored row when its group is `current_group_id`.
#[test]
fn the_current_marker_follows_what_the_table_shows() {
    let mut state = armed(with_group());
    state.zapret_view = true;
    let rows = group_manager_rows(&state, 1);
    // The highlight is the cursor, `*` is what the table shows; the two are independent, which
    // is what lets a user tell "where I am" from "what is open".
    assert!(rows[0].starts_with('*'), "{}", rows[0]);
    assert!(!rows[0].selected, "{}", rows[0]);
    assert!(rows[0].contains("1. Zapret"), "{}", rows[0]);
    // The stored group is still `current_group_id`, and the marker says so independently.
    assert!(rows[1].starts_with('*'), "{}", rows[1]);
    assert!(rows[1].selected, "{}", rows[1]);
    assert!(rows[1].contains("2. g0"), "{}", rows[1]);

    state.zapret_view = false;
    let rows = group_manager_rows(&state, 0);
    assert!(rows[0].selected, "{}", rows[0]);
    assert!(rows[0].contains("1. Zapret"), "{}", rows[0]);
    assert!(!rows[0].starts_with('*'), "{}", rows[0]);
}

/// A running tester is a mark on the group it is walking, read from the operation rather than
/// stored — and `all-groups` marks every group it is actually testing.
#[test]
fn a_running_tester_marks_its_group_and_is_not_persisted() {
    let mut state = with_group();
    let group = state.groups[0].id;
    state.status.operations = vec![neko_domain::OperationSnapshot {
        id: neko_domain::OperationId::new(),
        kind: neko_domain::OperationKind::LatencyTest,
        state: neko_domain::OperationState::Running,
        scope: Some(format!("group:{group}")),
        completed: 0,
        total: Some(3),
        message: None,
        error: None,
        test_progress: None,
    }];
    let rows = group_manager_rows(&state, 0);
    assert!(rows[0].contains(" · ⏱ testing... (0/3)"), "{}", rows[0]);

    // The counts are the operation's own `completed`/`total`, the pair the footer prints: a
    // sweep over thousands of nodes has to say how far it has got, not only that it is running.
    state.status.operations[0].completed = 2;
    let rows = group_manager_rows(&state, 0);
    assert!(rows[0].contains(" · ⏱ testing... (2/3)"), "{}", rows[0]);

    state.status.operations[0].kind = neko_domain::OperationKind::SpeedTest;
    state.status.operations[0].scope = Some("all-groups".to_owned());
    let rows = group_manager_rows(&state, 0);
    assert!(rows[0].contains(" · ⇅ testing... (2/3)"), "{}", rows[0]);

    // A sweep that does not know its size has no pair to show; the mark stays readable.
    state.status.operations[0].total = None;
    let rows = group_manager_rows(&state, 0);
    assert!(rows[0].contains(" · ⇅ testing..."), "{}", rows[0]);
    assert!(!rows[0].contains('('), "{}", rows[0]);

    // A finished operation is not "running now"; the row falls back to the last measurement.
    state.status.operations[0].state = neko_domain::OperationState::Finished;
    let rows = group_manager_rows(&state, 0);
    assert!(!rows[0].contains("testing..."), "{}", rows[0]);
    assert!(!rows[0].contains("⇅"), "{}", rows[0]);
    assert!(rows[0].contains(" · ⏱ never"), "{}", rows[0]);
}

/// The list's window follows the cursor only at its edges, so `↑` inside a scrolled list moves
/// the highlight rather than the rows.
///
/// This is the arithmetic behind the `G` fix: a bottom-anchored `cursor_end - height` kept the
/// cursor on the last visible line, so every press scrolled the list under a highlight that
/// appeared not to move.
#[test]
fn the_group_window_keeps_a_moving_cursor_until_an_edge() {
    // View height 5, total 20 lines (its last page starts at 15).
    // Cursor lines 12..13 are inside a window that starts at 10: nothing moves.
    assert_eq!(group_list_offset(10, 12, 1, 5, 20), 10);
    // Cursor at the top visible line (10) still fits; one line above pulls the window up.
    assert_eq!(group_list_offset(10, 10, 1, 5, 20), 10);
    assert_eq!(group_list_offset(10, 9, 1, 5, 20), 9);
    // Down past the bottom: the window moves just enough to keep the cursor's last line.
    assert_eq!(group_list_offset(10, 15, 1, 5, 20), 11);
    // A stored overrun lands on the last page instead of scrolling past the end.
    assert_eq!(group_list_offset(u16::MAX, 19, 1, 5, 20), 15);
    // A wrapped cursor row taller than the window is top-aligned, not pushed off the bottom.
    assert_eq!(group_list_offset(0, 3, 8, 5, 20), 3);
}

/// The last measurement is the group's own aggregate, printed as an absolute local time under
/// the icon of the tester that produced it.
#[test]
fn a_group_row_says_when_its_last_tester_ran_and_which_one() {
    let mut state = with_group();
    // A fixed instant: the assertion is the formatter's output, not the wall clock's.
    let at = 1_700_000_000_000i64;
    let when = crate::local_time::format_local_datetime(at);
    state.groups[0].last_test_at_ms = Some(at);
    state.groups[0].last_test_kind = Some(neko_domain::GroupTestKind::Latency);
    let rows = group_manager_rows(&state, 0);
    assert!(rows[0].contains(&format!(" · ⏱ {when}")), "{}", rows[0]);

    state.groups[0].last_test_kind = Some(neko_domain::GroupTestKind::Speed);
    let rows = group_manager_rows(&state, 0);
    assert!(rows[0].contains(&format!(" · ⇅ {when}")), "{}", rows[0]);

    // A pre-migration measurement has a time but no kind; the clock is the neutral default
    // rather than claiming the speed tester ran.
    state.groups[0].last_test_kind = None;
    let rows = group_manager_rows(&state, 0);
    assert!(rows[0].contains(&format!(" · ⏱ {when}")), "{}", rows[0]);

    // Never tested: the clock and the word, never an empty tail.
    state.groups[0].last_test_at_ms = None;
    let rows = group_manager_rows(&state, 0);
    assert!(rows[0].contains(" · ⏱ never"), "{}", rows[0]);
}

/// The row's colours are the request: only the name is white, the metadata is muted, and the
/// server count itself is yellow.
#[test]
fn a_group_row_colours_only_its_name_and_its_server_count() {
    let mut state = with_group();
    state.groups[0].name = "Tokyo".to_owned();
    state.groups[0].server_count = 12;
    let rows = group_manager_rows(&state, 0);
    let line = rows[0].line(120);
    let span = |text: &str| {
        line.spans
            .iter()
            .find(|span| span.content == text)
            .unwrap_or_else(|| panic!("{text} in {line:?}"))
    };
    assert_eq!(span("Tokyo").style.fg, Some(crate::theme::TEXT));
    assert_eq!(span("12").style.fg, Some(crate::theme::YELLOW));
    assert_eq!(span("  1. ").style.fg, Some(crate::theme::MUTED));
    assert_eq!(span("Manual").style.fg, Some(crate::theme::MUTED));
    assert_eq!(span("rev 0").style.fg, Some(crate::theme::MUTED));
    assert_eq!(span(" never").style.fg, Some(crate::theme::MUTED));
}

/// The cursor is a full-width background, and it stays full-width when a name wraps: padding to
/// a multiple of the viewport width is what covers the continuation line too.
#[test]
fn the_cursor_is_a_full_width_background() {
    let mut state = with_group();
    state.groups[0].name = "a name long enough to wrap past twenty cells".to_owned();
    let rows = group_manager_rows(&state, 0);
    let line = rows[0].line(20);
    assert!(
        line.spans
            .iter()
            .all(|span| span.style.bg == Some(crate::theme::SELECTION)),
        "every span carries the selection background: {line:?}"
    );
    let width: usize = line
        .spans
        .iter()
        .map(|span| unicode_width::UnicodeWidthStr::width(span.content.as_ref()))
        .sum();
    assert_eq!(width % 20, 0, "the highlight ends on a row boundary");

    // An unselected row is not padded and carries no background.
    let rows = group_manager_rows(&state, 1);
    let line = rows[0].line(20);
    assert!(
        line.spans
            .iter()
            .all(|span| span.style.bg != Some(crate::theme::SELECTION)),
        "{line:?}"
    );
}
