// Tests extracted from `crates/neko-tui/src/state.rs` (lines 5908-6177) without changes.
// `use super::...` in this file still names the same parent module as before.

use super::*;
use std::sync::Arc;

fn row(id: ServerId, group: GroupId, address: &str, port: u16) -> ServerSummary {
    ServerSummary {
        id,
        group_id: group,
        protocol: neko_domain::ProtocolKind::Wg,
        required_backend: neko_domain::RequiredBackend::SingBox,
        address: Arc::from(address),
        port,
        name: Arc::from("node"),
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
    }
}

/// A catalogue install is also the live overlay's boundary: switching groups or reloading the
/// current one must not leave a claim from the previous snapshot, and the snapshot carries the
/// current sessions (`ADR-0219`).
#[test]
fn a_catalog_install_replaces_the_live_overlay() {
    let mut state = test_state();
    let group = GroupId::new();
    let id = ServerId::new();
    let live = ServerLive {
        server_id: id,
        via: "wg:162.159.195.200:5956".into(),
        colo: Some("DME".into()),
    };
    state.install_catalog(
        1,
        vec![row(id, group, "162.159.192.10", 2408)],
        ServerSort::Original,
        None,
        vec![live.clone()],
    );
    assert_eq!(state.live.get(&id), Some(&live));

    state.install_catalog(
        2,
        vec![row(id, group, "162.159.192.10", 2408)],
        ServerSort::Original,
        None,
        Vec::new(),
    );
    assert!(
        state.live.is_empty(),
        "a snapshot without sessions clears the overlay"
    );
}

/// A WARP-group Primary stays resolvable after the user goes back to a subscription group. This
/// is the report, end to end: the row was loaded once, the catalogue moved on, and the map still
/// needs the address.
#[test]
fn an_endpoint_survives_the_group_it_was_loaded_from() {
    let mut state = test_state();
    let warp_group = GroupId::new();
    let warp_node = ServerId::new();
    state.install_catalog(
        1,
        vec![row(warp_node, warp_group, "198.51.100.9", 8443)],
        ServerSort::Original,
        None,
        Vec::new(),
    );
    assert_eq!(
        state.server_endpoint(warp_node),
        Some(("198.51.100.9".to_owned(), 8443))
    );

    // The user switches to a subscription group: the catalogue no longer holds the WARP node...
    let other = ServerId::new();
    state.install_catalog(
        2,
        vec![row(other, GroupId::new(), "203.0.113.5", 443)],
        ServerSort::Original,
        None,
        Vec::new(),
    );
    assert!(state.catalog.row(warp_node).is_none(), "the row is gone");
    // ...and the map still resolves it, which is the whole point.
    assert_eq!(
        state.server_endpoint(warp_node),
        Some(("198.51.100.9".to_owned(), 8443))
    );
}

/// A server this session has never loaded is `unknown`, not fabricated. The cache is strictly an
/// improvement: it can only ever answer more than the catalogue did.
#[test]
fn a_server_never_loaded_is_still_unknown() {
    let state = test_state();
    assert_eq!(state.server_endpoint(ServerId::new()), None);
}

fn group(id: GroupId, name: &str) -> GroupSummary {
    GroupSummary {
        id,
        name: name.to_owned(),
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
    }
}

/// A **restored** plan names servers this session has never opened, and resolving them is what
/// makes the `m` window legible. This is the maintainer's report: after `f` the window showed
/// `AUX 127.0.0.1:2081` with nothing after it, and `unknown` in the chain map, on a connection
/// that was carrying traffic correctly.
///
/// [`UiState::unresolved_runtime_servers`] is the load-bearing half — nothing is read unless it
/// says so — and it is asserted on **both** sides of the round trip, and for the chain's Primary
/// and hops as well as for the applied connections. The asymmetry in the report is the reason:
/// the Primary resolved and the AUX did not, because `traffic_connection` names the Primary and
/// nothing named the AUX.
#[test]
fn a_restored_plan_names_the_servers_it_could_not_before() {
    let mut state = test_state();
    let primary = ServerId::new();
    let aux = ServerId::new();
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
    state.runtime.chain = neko_domain::ChainSnapshot {
        intent: true,
        applied: true,
        primary: Some(primary),
        members: vec![neko_domain::ChainMember {
            server: aux,
            port: 2081,
        }],
        mega: Vec::new(),
    };
    assert_eq!(
        state.unresolved_runtime_servers(),
        vec![primary, aux],
        "nothing on hand can name either server"
    );

    // What `app::resolve_runtime_servers` does with the rows it read back: one call each, and the
    // server is one read rather than two even though it is both a connection and a chain hop.
    state.remember_endpoint(&row(primary, GroupId::new(), "198.51.100.9", 8443));
    state.remember_endpoint(&row(aux, GroupId::new(), "203.0.113.5", 443));

    assert!(
        state.unresolved_runtime_servers().is_empty(),
        "the plan is legible now"
    );
    assert_eq!(
        state.server_endpoint(aux),
        Some(("203.0.113.5".to_owned(), 443)),
        "the chain map's half"
    );
}

/// One resolved row fills **both** memories, which is why they are written in one place.
///
/// The chain map asks for `host:port` and the `m` window's slot row asks for a label, so a
/// resolver that filled one and forgot the other would leave the same server half-named — the
/// reported defect's exact shape, one section lower down.
#[test]
fn one_resolved_row_fills_both_memories() {
    let mut state = test_state();
    let id = GroupId::new();
    let node = ServerId::new();
    state.groups = vec![group(id, "  All Config Premium  ")];
    state.remember_endpoint(&row(node, id, "198.51.100.9", 8443));

    assert_eq!(
        state.server_endpoint(node),
        Some(("198.51.100.9".to_owned(), 8443)),
        "the chain map's half"
    );
    let meta = state
        .seen_labels
        .get(&node)
        .expect("the slot row's half is filled by the same call");
    assert_eq!(meta.endpoint, "198.51.100.9");
    assert_eq!(
        meta.group_label, "All Config Premium",
        "the group is trimmed, as the graph header prints it"
    );
}

/// A group this session cannot name falls back to its id — in one place, for every surface.
///
/// The header, the slot rows and the runtime-server memory all spell a group through
/// [`UiState::group_label`], so the fallback is asserted once rather than three times: a group the
/// session does not hold, and a group whose name is blank, must both read as something a user can
/// still match against `groups`.
#[test]
fn a_group_that_cannot_be_named_falls_back_to_its_id() {
    let mut state = test_state();
    let absent = GroupId::new();
    assert_eq!(state.group_label(absent), absent.to_string());

    let blank = GroupId::new();
    state.groups = vec![group(blank, "   ")];
    assert_eq!(state.group_label(blank), blank.to_string());

    let named = GroupId::new();
    state.groups.push(group(named, " Named "));
    assert_eq!(state.group_label(named), "Named");
}

/// The live catalogue wins over the cache, so an edited address is not shadowed by a stale one.
#[test]
fn the_live_catalogue_wins_over_the_cache() {
    let mut state = test_state();
    let id = ServerId::new();
    let group = GroupId::new();
    state.install_catalog(
        1,
        vec![row(id, group, "198.51.100.9", 8443)],
        ServerSort::Original,
        None,
        Vec::new(),
    );
    // The same row comes back with a new address, as an edit would produce.
    state.install_catalog(
        2,
        vec![row(id, group, "203.0.113.77", 443)],
        ServerSort::Original,
        None,
        Vec::new(),
    );
    assert_eq!(
        state.server_endpoint(id),
        Some(("203.0.113.77".to_owned(), 443))
    );
}
