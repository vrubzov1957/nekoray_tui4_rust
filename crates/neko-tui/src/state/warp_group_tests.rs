// Tests extracted from `crates/neko-tui/src/state.rs` (lines 5397-5900) without changes.
// `use super::...` in this file still names the same parent module as before.

use super::*;
use neko_domain::GroupKind;

/// `count` groups, the `warp_at`-th of them **labelled** — under a name nothing matches.
fn with_groups(count: usize, warp_at: Option<usize>) -> UiState {
    let mut state = test_state();
    state.groups = (0..count)
        .map(|index| GroupSummary {
            id: GroupId::new(),
            // Deliberately not `WARP`: the label is the identity, so a fixture that named the
            // group the way the product does would pass even if the code matched on the name.
            name: format!("g{index}"),
            kind: GroupKind::Manual,
            revision: 0,
            server_count: 0,
            zapret_strategy_count: 0,
            traffic_up_total: 0,
            traffic_down_total: 0,
            last_update_at_ms: None,
            last_error: None,
            warp_label: warp_at == Some(index),
            last_test_at_ms: None,
            last_test_kind: None,
            subscription_valid: None,
            last_opened_at_ms: None,
        })
        .collect();
    state.status.current_group_id = state.groups.first().map(|group| group.id);
    state
}

/// A state whose raw tier is live, which is what puts the *virtual* entry in the order.
fn live(mut state: UiState) -> UiState {
    state.zapret.status = ZapretEngineStatus::Running;
    state
}

/// Every position in the walk resolves to an entry and back to the same position.
///
/// Called after every mutation rather than written into one test, because it is the property the
/// filter is most likely to break: dropping a row from the middle of the order is exactly the
/// change that makes a hand-written offset disagree with itself.
fn inverses_hold(state: &UiState) {
    for position in 0..state.group_count() {
        let reference = state
            .group_ref_at(position)
            .unwrap_or_else(|| panic!("position {position} is in range but has no entry"));
        assert_eq!(
            state.group_ref_position(reference),
            Some(position),
            "the two directions disagree at {position}"
        );
    }
}

/// The labelled group is pinned to the **front of the stored half** (`ADR-0117`): it sits beside
/// the virtual `Zapret` entry and ahead of `Default`, whatever its index in the catalogue is and
/// whatever the sort says.
///
/// `with_groups(3, Some(1))` puts the labelled row in the **middle** of the catalogue on purpose:
/// an implementation that happened to return the database order would pass a test that put it
/// first.
#[test]
fn the_warp_group_is_pinned_to_the_front_of_the_walk() {
    let state = with_groups(3, Some(1));
    assert_eq!(
        state.group_count(),
        3,
        "three real groups, no virtual entry"
    );
    assert_eq!(
        state.group_ref_at(0),
        Some(GroupRef::Real(1)),
        "the labelled group is the first row of the walk, not its catalogue index"
    );
    assert_eq!(state.group_ref_at(1), Some(GroupRef::Real(0)));
    assert_eq!(state.group_ref_at(2), Some(GroupRef::Real(2)));
    assert_eq!(state.group_ref_at(3), None, "past the end");
    inverses_hold(&state);
}

/// The pin is not a sort, so `Original` — the order until the user asks for something else — keeps
/// it. This is the test that fails if the pin is moved inside the `is_sorted()` branch, which is
/// the natural-looking place for it and the wrong one: the default state of the interface is
/// exactly the state a pin inside that branch would not apply to.
#[test]
fn the_pin_survives_the_unsorted_order() {
    let state = with_groups(3, Some(2));
    assert_eq!(
        state.group_sort,
        GroupSort::Original,
        "the fixture must be in the state this test is about"
    );
    assert_eq!(state.group_ref_at(0), Some(GroupRef::Real(2)));
}

/// The hide is a filter on the walk: the row leaves the order and everything after it moves up
/// by one, which is the case a renderer-side filter would get wrong for the arrow keys.
#[test]
fn hiding_the_warp_group_closes_the_order_behind_it() {
    let mut state = with_groups(3, Some(1));
    state.set_warp_hidden(true);

    assert_eq!(state.group_count(), 2, "the hidden group left the walk");
    assert_eq!(state.group_ref_at(0), Some(GroupRef::Real(0)));
    assert_eq!(
        state.group_ref_at(1),
        Some(GroupRef::Real(2)),
        "the group after the hidden one took its place"
    );
    assert_eq!(state.group_ref_at(2), None);
    inverses_hold(&state);
}

/// A hidden group has no position, so a stale reference cannot resolve to a row the bar does not
/// list — the same guard the `Zapret` entry has for a plane that went down.
#[test]
fn a_hidden_group_has_no_position() {
    let mut state = with_groups(3, Some(1));
    assert_eq!(
        state.group_ref_position(GroupRef::Real(1)),
        Some(0),
        "pinned to the front of the walk"
    );
    state.set_warp_hidden(true);
    assert_eq!(
        state.group_ref_position(GroupRef::Real(1)),
        None,
        "the walk does not hold it, so it has no place in it"
    );
    assert_eq!(
        state.group_ref_position(GroupRef::Real(2)),
        Some(1),
        "and the row that moved up answers with its new position"
    );
}

/// `w` again is the way back, and the order is the one it was: the filter is a `bool`, not a
/// deletion, so nothing about the group has to be rebuilt.
#[test]
fn showing_it_again_puts_it_back_where_it_was() {
    let mut state = with_groups(3, Some(1));
    state.set_warp_hidden(true);
    state.set_warp_hidden(false);
    assert_eq!(state.group_count(), 3);
    assert_eq!(state.group_ref_at(0), Some(GroupRef::Real(1)));
    assert_eq!(state.group_ref_position(GroupRef::Real(1)), Some(0));
    inverses_hold(&state);
}

/// A hide is the **session's** own (`ADR-0106`), so the backend re-reading the catalogue must not
/// undo it.
///
/// The refresh here is the ordinary `set_groups` a `CatalogInvalidated` drives. There is nothing
/// else it could be any more: the flag used to be re-derived from a WARP snapshot, and the
/// snapshot is gone with the subsystem (`ADR-0117`) — so this test now pins the weaker, and
/// sufficient, property that a *new list of groups* leaves the flag alone.
#[test]
fn the_hide_survives_a_catalogue_refresh() {
    let mut state = with_groups(3, Some(1));
    state.set_warp_hidden(true);

    let refreshed: Vec<GroupSummary> = (0..3)
        .map(|index| GroupSummary {
            id: GroupId::new(),
            name: format!("g{index}"),
            kind: GroupKind::Manual,
            revision: 1,
            server_count: 2,
            zapret_strategy_count: 0,
            traffic_up_total: 0,
            traffic_down_total: 0,
            last_update_at_ms: None,
            last_error: None,
            warp_label: index == 1,
            last_test_at_ms: None,
            last_test_kind: None,
            subscription_valid: None,
            last_opened_at_ms: None,
        })
        .collect();
    state.set_groups(refreshed);

    assert!(state.warp_hidden, "a refresh is not a reason to reappear");
    assert_eq!(state.group_count(), 2);
}

/// Standing on a group the walk does not hold leaves the bar with no current entry rather than
/// pointing at whatever row happens to share the index.
///
/// This is the state `w` steps out of in the same keypress (`hide_warp_group` reads the position
/// *before* it moves the flag, because afterwards the same index names a different group), and it
/// is reachable anyway — a group delete from another window, a bootstrap that arrives with the
/// flag already set. The guard is what makes all of those harmless.
#[test]
fn standing_on_a_hidden_group_leaves_the_bar_without_a_current_entry() {
    let mut state = with_groups(3, Some(1));
    state.status.current_group_id = Some(state.groups[1].id);
    assert_eq!(state.current_group_ref(), Some(GroupRef::Real(1)));

    state.set_warp_hidden(true);
    assert_eq!(
        state.current_group_ref(),
        None,
        "the current group is not in the walk"
    );
    assert_eq!(state.current_group_position(), None);
}

/// The virtual `Zapret` entry still offsets the stored half, with a hidden group in between: the
/// two rules compose, and this is the arithmetic that composes them.
#[test]
fn the_zapret_entry_still_offsets_the_stored_half() {
    let mut state = live(with_groups(3, Some(1)));
    assert_eq!(state.group_count(), 4, "one virtual entry plus three real");
    assert_eq!(state.group_ref_at(0), Some(GroupRef::Zapret));
    assert_eq!(
        state.group_ref_at(1),
        Some(GroupRef::Real(1)),
        "the labelled group is the first stored row, right after the virtual entry"
    );
    assert_eq!(state.group_ref_at(3), Some(GroupRef::Real(2)));
    inverses_hold(&state);

    state.set_warp_hidden(true);
    assert_eq!(state.group_count(), 3, "zapret plus the two visible");
    assert_eq!(state.group_ref_at(0), Some(GroupRef::Zapret));
    assert_eq!(state.group_ref_at(1), Some(GroupRef::Real(0)));
    assert_eq!(state.group_ref_at(2), Some(GroupRef::Real(2)));
    assert_eq!(state.group_ref_position(GroupRef::Real(1)), None);
    inverses_hold(&state);
}

/// Hiding is the labelled group's own privilege: a flag set on a catalogue with no such group
/// changes nothing, which is what keeps the feature from being a general "hide a group" the
/// interface does not offer.
#[test]
fn a_group_that_is_not_warp_is_never_filtered() {
    let mut state = with_groups(3, None);
    state.set_warp_hidden(true);
    assert_eq!(state.group_count(), 3);
    assert_eq!(state.group_ref_at(1), Some(GroupRef::Real(1)));
    inverses_hold(&state);
}

/// The **label** is the identity, and nothing else is.
///
/// A group the user named `WARP` is an ordinary group: the old name test would have pinned it,
/// hidden it and given it the acquire modal, and a user who happened to type that word has no way
/// of knowing why. The two halves are asserted together because either one alone is satisfiable
/// by accident — a predicate that always answered `true` passes the first line, and one that
/// always answered `false` passes the second.
#[test]
fn the_label_is_the_identity_and_the_name_is_not() {
    let mut named_warp = with_groups(2, None);
    named_warp.groups[0].name = "WARP".to_owned();
    assert!(
        !is_warp_group(&named_warp.groups[0]),
        "a group merely called WARP is an ordinary group"
    );
    assert!(
        is_warp_group(&with_groups(2, Some(1)).groups[1]),
        "and the labelled one is the WARP group whatever it is called"
    );
}

/// `in_warp_group` reads the **selection**: it is true exactly when the group the table is
/// showing is the labelled one, and the `Zapret` view is not a group.
#[test]
fn in_warp_group_reads_the_selection() {
    let mut state = with_groups(2, Some(1));
    assert!(
        !state.in_warp_group(),
        "the first group is not the labelled one"
    );
    state.status.current_group_id = Some(state.groups[1].id);
    assert!(state.in_warp_group());

    // The `Zapret` view draws a different table, so the group behind it is not what the keys act
    // on — and `a`/`p` must not be routed to WARP while a strategy row is under the cursor.
    state.zapret_view = true;
    assert!(!state.in_warp_group());
}

/// The header control tracks the hide, which is still the one thing about the **session** it
/// answers: `w` is what moves it and the group's row stays in `groups` while it is set.
#[test]
fn the_header_control_tracks_the_hide() {
    let mut state = with_groups(2, Some(1));
    assert_eq!(state.warp_control(), WarpControl::Shown);

    state.set_warp_hidden(true);
    assert_eq!(
        state.warp_control(),
        WarpControl::Hidden,
        "a hide with nothing connected is the off state"
    );
}

/// A row, as the daemon would have sent one — built here rather than shared because what these
/// tests vary is the `group_id`, which is the whole of the question being asked.
fn summary(id: ServerId, group: GroupId) -> ServerSummary {
    use std::sync::Arc;
    ServerSummary {
        id,
        group_id: group,
        protocol: neko_domain::ProtocolKind::Wg,
        required_backend: neko_domain::RequiredBackend::SingBox,
        address: Arc::from("198.51.100.9"),
        port: 8443,
        name: Arc::from("a-warp-node"),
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

/// Apply `id` as a connection: in `applied.connections`, with its slot `Running` **and** observed
/// ready, and named by the session's memory so a later group switch cannot unname it.
///
/// Both halves of readiness, because [`UiState::effective_connection`] is what the colour reads
/// and it demands both — a slot that is applied but not answering is not carrying traffic.
fn connect(state: &mut UiState, id: ServerId, group: GroupId, primary: bool) {
    state
        .runtime
        .applied
        .connections
        .push(neko_domain::AppliedConnection {
            server_id: id,
            socks_addr: "127.0.0.1:2080".parse().expect("a literal address"),
            primary,
            share_lan: false,
        });
    let slot = if primary {
        RuntimeSlot::Primary
    } else {
        RuntimeSlot::Aux
    };
    if primary {
        state.runtime.applied.slots.primary = RuntimeStatus::Running;
    } else {
        state.runtime.applied.slots.aux = RuntimeStatus::Running;
    }
    state
        .runtime
        .observed
        .slots
        .push(neko_domain::ObservedSlot {
            slot,
            pid: Some(4242),
            ready: true,
        });
    state.remember_endpoint(&summary(id, group));
}

/// A connected node of the group lights the control, and one of another group does not.
///
/// The two halves are one test because either alone is satisfiable by accident: a predicate that
/// answered `true` for every applied connection passes the first line, and one that answered
/// `false` for all of them passes the second.
#[test]
fn only_a_node_of_the_warp_group_lights_the_control() {
    let mut state = with_groups(2, Some(1));
    let warp_group = state.groups[1].id;
    let other_group = state.groups[0].id;

    connect(&mut state, ServerId::new(), other_group, true);
    assert_eq!(
        state.warp_control(),
        WarpControl::Shown,
        "a Primary from another group leaves WARP idle"
    );

    connect(&mut state, ServerId::new(), warp_group, false);
    assert_eq!(
        state.warp_control(),
        WarpControl::Active,
        "one node of the group is enough"
    );
}

/// An **AUX** node of the group lights it, which is the chain case: in a chain the AUX channels
/// are applied connections too, and a WARP node going through a Primary is still a WARP node that
/// is connected. "Chain or not chain, the colour means the same thing" is the requirement.
#[test]
fn an_aux_node_of_the_group_lights_the_control() {
    let mut state = with_groups(2, Some(1));
    let warp_group = state.groups[1].id;
    connect(&mut state, ServerId::new(), warp_group, false);
    assert_eq!(state.warp_control(), WarpControl::Active);
    assert!(
        state.warp_node_connected(),
        "the predicate the button colours on"
    );
}

/// A slot that is applied but not observed ready does not light it.
///
/// `applied.connections` alone is intent plus a bind; the observation is what says traffic can
/// actually flow. Colouring on the first would paint the button purple over a channel the runtime
/// is still bringing up, which is the claim `ADR-0037` forbids.
#[test]
fn a_channel_that_is_not_ready_does_not_light_the_control() {
    let mut state = with_groups(2, Some(1));
    let warp_group = state.groups[1].id;
    connect(&mut state, ServerId::new(), warp_group, true);
    state.runtime.observed.slots.clear();
    assert!(!state.warp_node_connected());
    assert_eq!(state.warp_control(), WarpControl::Shown);
}

/// A connected node outranks hiding the group (`ADR-0147`).
///
/// `w` takes the group out of the walk; it disconnects nothing. Muting the control there would
/// say "WARP is not in use" over a live channel, which is a stronger lie than showing purple for
/// a group the user has put away — and it is the same ordering the zapret tier uses, where the
/// traffic fact is the one that wins.
#[test]
fn a_connected_node_outranks_hiding_the_group() {
    let mut state = with_groups(2, Some(1));
    let warp_group = state.groups[1].id;
    state.set_warp_hidden(true);
    assert_eq!(state.warp_control(), WarpControl::Hidden);

    connect(&mut state, ServerId::new(), warp_group, true);
    assert_eq!(
        state.warp_control(),
        WarpControl::Active,
        "traffic does not stop being traffic because the group is off screen"
    );
    assert!(
        state.warp_control().is_shown(),
        "and it is never the off state"
    );
}

/// Without a labelled group there is nothing to light: the answer to "is one of its nodes
/// connected" is `false`, not an error and not a purple button over a group that does not exist.
#[test]
fn a_catalogue_without_a_warp_group_never_lights_the_control() {
    let mut state = with_groups(2, None);
    let only_group = state.groups[0].id;
    connect(&mut state, ServerId::new(), only_group, true);
    assert!(!state.warp_node_connected());
    assert_eq!(state.warp_control(), WarpControl::Shown);
}

/// A node the session cannot name does not light it either.
///
/// The honest direction of failure: [`UiState::server_group`] reads the catalogue and the session's
/// memory, and a server restored from a snapshot whose group was never opened is in neither until
/// the runtime resolver's one read. The control then says "not connected", which is what it said
/// before `ADR-0147` and never a fabricated purple.
#[test]
fn a_node_the_session_cannot_name_does_not_light_the_control() {
    let mut state = with_groups(2, Some(1));
    let warp_group = state.groups[1].id;
    let id = ServerId::new();
    state
        .runtime
        .applied
        .connections
        .push(neko_domain::AppliedConnection {
            server_id: id,
            socks_addr: "127.0.0.1:2080".parse().expect("a literal address"),
            primary: true,
            share_lan: false,
        });
    state.runtime.applied.slots.primary = RuntimeStatus::Running;
    state
        .runtime
        .observed
        .slots
        .push(neko_domain::ObservedSlot {
            slot: RuntimeSlot::Primary,
            pid: Some(4242),
            ready: true,
        });
    assert!(
        !state.seen_labels.contains_key(&id),
        "the fixture leaves the server unnamed"
    );
    assert!(!state.warp_node_connected());

    // Once the resolver's read lands, the same state lights it — the memory is what closes the
    // gap, not a second guess about which group an unknown server might belong to.
    state.remember_endpoint(&summary(id, warp_group));
    assert!(state.warp_node_connected());
}
