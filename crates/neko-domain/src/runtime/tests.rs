// Tests extracted from `crates/neko-domain/src/runtime.rs` (lines 690-1408) without changes.
// `use super::...` in this file still names the same parent module as before.

use super::*;
use crate::chain::ChainSession;
use crate::server::SecretString;
use crate::{GroupId, ProfileId, ServerId};

fn connection(primary: bool) -> RuntimeConnection {
    RuntimeConnection {
        group_id: GroupId::new(),
        server_id: ServerId::new(),
        profile_id: ProfileId::new(),
        socks_port: None,
        primary,
        share_lan: false,
        parent_port: None,
    }
}

fn plan(connections: Vec<RuntimeConnection>) -> DesiredRuntime {
    DesiredRuntime {
        generation: 1,
        profile_id: ProfileId::new(),
        socks_enabled: true,
        tun_enabled: false,
        tun_aux_port: None,
        connections,
        chain: None,
    }
}

/// The state the old `normalize` could not represent: channels are up and none of them is the
/// Primary. It must survive normalization **without** promoting one of them — the reported defect
/// was exactly such a promotion happening behind the user's back.
#[test]
fn an_aux_only_set_keeps_no_primary() {
    let normalized = plan(vec![connection(false), connection(false)])
        .normalize()
        .expect("an AUX-only set is valid");
    assert!(!normalized.has_primary());
    assert!(normalized.primary().is_none());
    assert_eq!(normalized.aux().count(), 2);
    assert!(normalized.connections.iter().all(|conn| !conn.primary));
}

/// When a member does carry the role it is moved to the front and is the only one flagged, which
/// is the guarantee every `connections[0]`-shaped reader relies on.
#[test]
fn a_primary_is_moved_first_and_is_the_only_flag() {
    let normalized = plan(vec![connection(false), connection(true), connection(false)])
        .normalize()
        .expect("a set with a Primary is valid");
    assert!(normalized.connections[0].primary);
    assert_eq!(
        normalized.connections.iter().filter(|c| c.primary).count(),
        1
    );
    assert_eq!(normalized.aux().count(), 2);
}

/// The ceiling follows the block: one Primary plus [`crate::ports::AUX_SLOTS`] auxiliaries is the
/// widest plan, and a plan with no Primary has one fewer member, not the same count.
#[test]
fn the_ceiling_is_one_primary_plus_the_aux_block() {
    let mut full = vec![connection(true)];
    full.extend((0..crate::ports::AUX_SLOTS).map(|_| connection(false)));
    assert!(plan(full).normalize().is_ok());

    let mut aux_only: Vec<RuntimeConnection> = (0..crate::ports::AUX_SLOTS)
        .map(|_| connection(false))
        .collect();
    assert!(plan(aux_only.clone()).normalize().is_ok());
    aux_only.push(connection(false));
    assert!(plan(aux_only).normalize().is_err());
}

/// `CD-01`/`R11`: the chain session is not persisted and its password is not serialised. The
/// store writes the whole `DesiredRuntime` to `runtime_state.desired_json`, so this is the
/// guarantee that the session stays in memory only and that a restart starts chain off (`S-K`).
#[test]
fn a_chain_session_is_not_serialised_and_does_not_survive_a_round_trip() {
    let mut desired = plan(vec![connection(true)]);
    desired.chain = Some(ChainSession {
        port: 20_417,
        password: SecretString::new("session-secret"),
        generation: 4,
    });
    let json = serde_json::to_string(&desired).expect("serialise");
    assert!(
        !json.contains("session-secret"),
        "the password leaked: {json}"
    );
    assert!(!json.contains("20417"), "the port leaked: {json}");
    let restored: DesiredRuntime = serde_json::from_str(&json).expect("deserialise");
    assert!(
        restored.chain.is_none(),
        "intent must not survive a round trip (`CD-01`)"
    );
}

/// A plan that turns SOCKS off keeps nothing: the role is not a way to survive a shutdown.
#[test]
fn disabling_socks_clears_every_connection() {
    let mut desired = plan(vec![connection(true), connection(false)]);
    desired.socks_enabled = false;
    let normalized = desired.normalize().expect("a stopped plan is valid");
    assert!(normalized.connections.is_empty());
    assert!(!normalized.tun_enabled);
}

// ── the AUX key's intent (§7.5 M-9) ──────────────────────────────────────────────────────────

/// A connection for a **named** server, so the predicate can be asked about a row rather than
/// about "a row".
fn connection_for(server_id: ServerId, primary: bool) -> RuntimeConnection {
    RuntimeConnection {
        group_id: GroupId::new(),
        server_id,
        profile_id: ProfileId::new(),
        socks_port: None,
        primary,
        share_lan: false,
        parent_port: None,
    }
}

/// A server that holds the **Primary** role is **refused**, and — the whole point — is **not** read
/// as an AUX that can be removed.
///
/// This is the defect, pinned at its root. The old predicate asked "is this server in the plan",
/// answered `true` for the Primary, and the caller therefore *removed* it: `+` on the Primary row
/// tore the Primary down, and when it was the only connection it stopped the runtime. The
/// assertion that matters is `RefusePrimaryRole` and not `Remove` — a regression to the old
/// behaviour fails here rather than in a hand-driven session.
#[test]
fn the_aux_key_refuses_a_server_that_holds_the_primary_role() {
    let primary = ServerId::new();
    let desired = plan(vec![connection_for(primary, true)]);
    assert_eq!(
        desired.aux_key_intent(primary),
        AuxKeyIntent::RefusePrimaryRole,
        "the Primary is not an AUX, so the key cannot be a removal"
    );
}

/// A server that is not in the plan at all is an add, which is the ordinary case and the one the
/// refusal above must not swallow.
#[test]
fn the_aux_key_adds_a_server_the_plan_does_not_hold() {
    let desired = plan(vec![connection_for(ServerId::new(), true)]);
    assert_eq!(desired.aux_key_intent(ServerId::new()), AuxKeyIntent::Add);
}

/// A server that holds an AUX entry is a removal, and the answer names **which** entry — the one
/// the caller has to take out of the plan.
#[test]
fn the_aux_key_removes_an_existing_aux_and_names_its_position() {
    let primary = ServerId::new();
    let member = ServerId::new();
    let desired = plan(vec![
        connection_for(primary, true),
        connection_for(member, false),
    ]);
    assert_eq!(
        desired.aux_key_intent(member),
        AuxKeyIntent::Remove { index: 1 }
    );
    // And the Primary is still refused on the very same plan, so the two answers do not depend on
    // each other's absence.
    assert_eq!(
        desired.aux_key_intent(primary),
        AuxKeyIntent::RefusePrimaryRole
    );
}

/// An AUX-only plan: the key removes the member it names and adds any other. This is the plan
/// `normalize` could not represent before iteration 43, and the predicate has to work on it.
#[test]
fn the_aux_key_works_on_a_plan_with_no_primary() {
    let member = ServerId::new();
    let desired = plan(vec![connection_for(member, false)]);
    assert_eq!(
        desired.aux_key_intent(member),
        AuxKeyIntent::Remove { index: 0 }
    );
    assert_eq!(desired.aux_key_intent(ServerId::new()), AuxKeyIntent::Add);
}

// ── The TUN's target (`ADR-0169`) ────────────────────────────────────────────────────────────

/// A plan whose TUN exits through the AUX on `port`.
fn plan_with_aux_tun(port: u16) -> DesiredRuntime {
    let mut member = connection(false);
    member.socks_port = Some(port);
    DesiredRuntime {
        tun_enabled: true,
        tun_aux_port: Some(port),
        ..plan(vec![connection(true), member])
    }
}

/// The ordinary case: the target is a member of the plan, so `normalize` leaves the pair alone
/// and both readers answer.
#[test]
fn an_aux_tun_target_survives_when_its_channel_is_a_member() {
    let normalized = plan_with_aux_tun(2083)
        .normalize()
        .expect("a plan with an AUX TUN is valid");
    assert!(normalized.tun_enabled);
    assert_eq!(normalized.tun_aux_target(), Some(2083));
    assert_eq!(
        normalized.tun_aux_connection().map(|conn| conn.server_id),
        normalized.connections.get(1).map(|conn| conn.server_id),
        "the connection behind the target is the member that holds the port"
    );
}

/// The gesture the maintainer named: `shift+<n>` removes the **only** member on the TUN's port,
/// so nothing is left behind it. The TUN must come down with its channel — a capture whose exit
/// has no listener is not a state this model can hold.
#[test]
fn an_aux_tun_comes_down_when_its_channel_is_removed() {
    let mut desired = plan_with_aux_tun(2083);
    desired.connections.retain(|conn| conn.primary);
    let normalized = desired.normalize().expect("the Primary is still a member");
    assert!(!normalized.tun_enabled, "the TUN has no exit left");
    assert_eq!(normalized.tun_aux_port, None);
    assert_eq!(normalized.tun_aux_target(), None);
}

/// The other half of the same gesture: the port is still occupied — by **another** server, which
/// is what `shift+<n>` on a different row produces — so the TUN stays up and now exits through the
/// new member. This is the switch the maintainer asked not to break.
#[test]
fn an_aux_tun_survives_a_switch_onto_the_same_port() {
    let mut desired = plan_with_aux_tun(2083);
    let mut replacement = connection(false);
    // `shift+<n>` pushes the incoming server **on the pinned port**, which is the whole reason the
    // target is a port: the member changes, the channel does not.
    replacement.socks_port = Some(2083);
    let replacement_id = replacement.server_id;
    desired.connections[1] = replacement;
    let normalized = desired.normalize().expect("still a valid plan");
    assert!(normalized.tun_enabled);
    assert_eq!(normalized.tun_aux_target(), Some(2083));
    assert_eq!(
        normalized.tun_aux_connection().map(|conn| conn.server_id),
        Some(replacement_id)
    );
}

/// A plan that says "TUN on" with no target is a Primary TUN, which is what every plan written
/// before this field existed meant. `normalize` must not invent a target for it.
#[test]
fn a_tun_without_a_target_is_a_primary_tun() {
    let mut desired = plan(vec![connection(true), connection(false)]);
    desired.tun_enabled = true;
    let normalized = desired.normalize().expect("valid");
    assert!(normalized.tun_enabled);
    assert_eq!(normalized.tun_aux_port, None);
    assert_eq!(normalized.tun_aux_target(), None);
}

/// A target with the TUN switched off is a leftover, not a request: the pair is written by
/// `toggle_tun` and a plan that says "off" must not carry where it *was*.
#[test]
fn a_target_without_the_tun_is_cleared() {
    let mut desired = plan_with_aux_tun(2083);
    desired.tun_enabled = false;
    let normalized = desired.normalize().expect("valid");
    assert_eq!(normalized.tun_aux_port, None);
    assert!(!normalized.tun_enabled);
}

/// `socks_enabled = false` clears the whole plane, target included — the rule the flag already
/// had for `tun_enabled` alone. Note the flag's own precedence: TUN forces SOCKS **on**, so the
/// only plan that reaches this branch is one where both are off and a stale target was left
/// behind, which is exactly the shape a hand-edited or migrated row can have.
#[test]
fn switching_socks_off_clears_the_target_too() {
    let mut desired = plan_with_aux_tun(2083);
    desired.tun_enabled = false;
    desired.socks_enabled = false;
    let normalized = desired.normalize().expect("an empty plan is valid");
    assert!(!normalized.tun_enabled);
    assert_eq!(normalized.tun_aux_port, None);
    assert!(normalized.connections.is_empty());
}

// ── the third level (`Primary → AUX → AUXM`) ────────────────────────────────────────────────

fn session() -> ChainSession {
    ChainSession {
        port: 20_417,
        password: SecretString::new("session-secret"),
        generation: 1,
    }
}

/// A plan with chain intent, because a third level is only a plan while the promise holds.
fn chained(connections: Vec<RuntimeConnection>) -> DesiredRuntime {
    DesiredRuntime {
        chain: Some(session()),
        ..plan(connections)
    }
}

/// One member with an explicit role, port and parent.
fn member(
    server_id: ServerId,
    port: u16,
    primary: bool,
    parent_port: Option<u16>,
) -> RuntimeConnection {
    RuntimeConnection {
        group_id: GroupId::new(),
        server_id,
        profile_id: ProfileId::new(),
        socks_port: Some(port),
        primary,
        share_lan: false,
        parent_port,
    }
}

/// The ordinary shape: Primary on 2080, one AUX on 2081, one third level on 3081 through it.
fn primary_aux_mega() -> (ServerId, ServerId, ServerId, DesiredRuntime) {
    let primary = ServerId::new();
    let aux = ServerId::new();
    let exit = ServerId::new();
    let desired = chained(vec![
        member(primary, 2080, true, None),
        member(aux, 2081, false, None),
        member(exit, 3081, false, Some(2081)),
    ]);
    (primary, aux, exit, desired)
}

/// The role iterators stop at their own level: a third level is not an AUX, so `N` in the
/// footer cannot count it twice.
#[test]
fn the_role_iterators_stop_at_their_own_level() {
    let (primary, aux, exit, desired) = primary_aux_mega();
    let normalized = desired.normalize().expect("the shape is valid");
    assert_eq!(
        normalized.primary().map(|conn| conn.server_id),
        Some(primary)
    );
    assert_eq!(
        normalized
            .aux()
            .map(|conn| conn.server_id)
            .collect::<Vec<_>>(),
        vec![aux]
    );
    assert_eq!(
        normalized
            .mega()
            .map(|conn| conn.server_id)
            .collect::<Vec<_>>(),
        vec![exit]
    );
}

/// `CD-01` is why the third level fails closed. Intent is not persisted, so a restart
/// deserialises `chain = None`; keeping the member would start it as a direct listener on 3081.
#[test]
fn a_third_level_is_dropped_when_chain_intent_is_absent() {
    let (_, _, _, mut desired) = primary_aux_mega();
    desired.chain = None;
    let normalized = desired.normalize().expect("the two first levels remain");
    assert_eq!(
        normalized.mega().count(),
        0,
        "no third level without a chain"
    );
    assert_eq!(normalized.aux().count(), 1);
    assert!(
        normalized
            .connections
            .iter()
            .all(|conn| conn.parent_port.is_none())
    );
}

/// And the converse: with intent present, nothing is dropped.
#[test]
fn a_third_level_survives_when_chain_intent_is_present() {
    let (_, _, exit, desired) = primary_aux_mega();
    let normalized = desired.normalize().expect("the shape is valid");
    assert_eq!(normalized.mega().count(), 1);
    assert_eq!(
        normalized.mega().next().map(|conn| conn.server_id),
        Some(exit)
    );
}

/// A member cannot enter through itself: the flag and the parent are mutually exclusive, and the
/// model refuses instead of silently choosing one.
#[test]
fn a_third_level_cannot_hold_the_primary_role() {
    let desired = chained(vec![member(ServerId::new(), 2080, true, Some(2081))]);
    assert!(desired.normalize().is_err());
}

/// A parent must be a first-level channel. With every AUX port known, a parent that names none
/// of them is a chain with no hop to enter through.
#[test]
fn a_third_level_parent_must_be_a_first_level_aux() {
    let desired = chained(vec![
        member(ServerId::new(), 2080, true, None),
        member(ServerId::new(), 2081, false, None),
        member(ServerId::new(), 3081, false, Some(2099)),
    ]);
    assert!(desired.normalize().is_err());
}

/// The parent may be unanswered when the AUX has no port yet: `normalize` runs before the
/// coordinator assigns ports, so the link is deferred rather than guessed. `apply` re-asks once
/// the plan is complete.
#[test]
fn a_third_level_may_name_a_parent_whose_port_is_not_assigned_yet() {
    // The AUX has no port: the question cannot be answered here, and `normalize` must not turn
    // "not yet known" into "gone".
    let mut desired = chained(vec![
        member(ServerId::new(), 2080, true, None),
        member(ServerId::new(), 2081, false, None),
        member(ServerId::new(), 3081, false, Some(2081)),
    ]);
    desired.connections[1].socks_port = None;
    assert!(desired.normalize().is_ok());
}

/// Depth is exactly two. The engine accepted a self-referential `detour` in the research stand,
/// so a third level that is itself a parent would compile into a loop.
#[test]
fn the_chain_is_a_tree_of_depth_two() {
    let desired = chained(vec![
        member(ServerId::new(), 2080, true, None),
        member(ServerId::new(), 2081, false, None),
        member(ServerId::new(), 3081, false, Some(2081)),
        member(ServerId::new(), 3082, false, Some(3081)),
    ]);
    assert!(desired.normalize().is_err());
}

/// One server, one role: a duplicate id would be compiled into two processes and one WARP
/// sidecar would be chosen for both.
#[test]
fn a_server_cannot_hold_two_roles() {
    let shared = ServerId::new();
    let desired = chained(vec![
        member(ServerId::new(), 2080, true, None),
        member(shared, 2081, false, None),
        member(shared, 3081, false, Some(2081)),
    ]);
    assert!(desired.normalize().is_err());
}

/// The third level has its own ceiling: fifteen members fill the run, a sixteenth does not.
#[test]
fn the_mega_ceiling_is_the_mega_block() {
    let mut connections = vec![
        member(ServerId::new(), 2080, true, None),
        member(ServerId::new(), 2081, false, None),
    ];
    connections.extend((1..=crate::ports::MEGA_SLOTS).map(|slot| {
        member(
            ServerId::new(),
            crate::ports::mega_port(2080, slot).expect("slot is in range"),
            false,
            Some(2081),
        )
    }));
    assert!(chained(connections.clone()).normalize().is_ok());
    connections.push(member(ServerId::new(), 3096, false, Some(2081)));
    assert!(
        chained(connections).normalize().is_err(),
        "a sixteenth member has no port in the run"
    );
}

/// The design decision the maintainer asked for: the parent is the **port**, so replacing the
/// server on 2081 keeps the third level, and only its owner changes.
#[test]
fn replacing_the_aux_server_keeps_the_third_level_on_the_same_port() {
    let (_, aux, exit, desired) = primary_aux_mega();
    let desired = desired.normalize().expect("valid");
    let mut replacement = desired.clone();
    let replacement_id = ServerId::new();
    for conn in &mut replacement.connections {
        if conn.server_id == aux {
            conn.server_id = replacement_id;
        }
    }
    let normalized = replacement.normalize().expect("the port still exists");
    let mega = normalized.mega().next().expect("the third level survived");
    assert_eq!(mega.server_id, exit);
    assert_eq!(mega.parent_port, Some(2081));
    assert_eq!(
        normalized.aux().next().map(|conn| conn.server_id),
        Some(replacement_id)
    );
}

/// The TUN attaches to a channel port (`ADR-0169`), and a third-level port is a channel.
#[test]
fn a_tun_can_exit_through_a_third_level_port() {
    let (_, _, exit, mut desired) = primary_aux_mega();
    desired.tun_enabled = true;
    desired.tun_aux_port = Some(3081);
    let normalized = desired.normalize().expect("valid");
    assert_eq!(normalized.tun_aux_target(), Some(3081));
    assert_eq!(
        normalized.tun_aux_connection().map(|conn| conn.server_id),
        Some(exit)
    );
}

// ── serialisation ──────────────────────────────────────────────────────────────────────────

/// A row written before the third level existed has no `parent_port`, and that means `None`.
#[test]
fn an_older_connection_reads_without_a_parent() {
    let json = r#"{"group_id":"00000000-0000-0000-0000-000000000001",
        "server_id":"00000000-0000-0000-0000-000000000002",
        "profile_id":"00000000-0000-0000-0000-000000000003",
        "socks_port":2081,"primary":false,"share_lan":false}"#;
    let conn: RuntimeConnection = serde_json::from_str(json).expect("an older row reads");
    assert_eq!(conn.parent_port, None);
}

/// An ordinary plan serialises exactly as it did: the key is absent rather than `null`, so the
/// stored plan of a two-level installation is byte-compatible.
#[test]
fn an_ordinary_plan_does_not_grow_a_parent_key() {
    let desired = plan(vec![connection(true), connection(false)]);
    let json = serde_json::to_string(&desired).expect("serialise");
    assert!(!json.contains("parent_port"), "{json}");
}

/// And a third level round-trips with its parent port.
#[test]
fn a_third_level_round_trips_with_its_parent_port() {
    let (_, _, exit, desired) = primary_aux_mega();
    let json = serde_json::to_string(&desired).expect("serialise");
    let restored: DesiredRuntime = serde_json::from_str(&json).expect("deserialise");
    // The session is not persisted (`CD-01`), so the restored plan has no intent and the third
    // level is dropped by `normalize` — but the raw row still carried the parent port.
    let raw: serde_json::Value = serde_json::from_str(&json).expect("json");
    let connections = raw["connections"].as_array().expect("connections");
    let row = connections
        .iter()
        .find(|row| row["server_id"] == serde_json::json!(exit))
        .expect("the third level is in the row set");
    assert_eq!(row["parent_port"], serde_json::json!(2081));
    assert!(restored.chain.is_none());
    assert_eq!(restored.normalize().expect("valid").mega().count(), 0);
}

// ── the two keys ───────────────────────────────────────────────────────────────────────────

/// `+` on a third-level row refuses: the AUX key owns the second level, and removing a chain is
/// the mega key's gesture.
#[test]
fn the_aux_key_refuses_a_third_level_member() {
    let (_, _, exit, desired) = primary_aux_mega();
    let desired = desired.normalize().expect("valid");
    assert_eq!(desired.aux_key_intent(exit), AuxKeyIntent::RefuseMegaRole);
}

/// `shift+<n>` in management mode adds, removes, moves and rebuilds — the four gestures the
/// maintainer described, each pinned here so the call site composes them rather than re-deciding.
#[test]
fn the_mega_key_has_the_four_gestures() {
    let (primary, aux, exit, desired) = primary_aux_mega();
    let desired = desired.normalize().expect("valid");
    let new_server = ServerId::new();
    assert_eq!(
        desired.mega_key_intent(2081, 3082, new_server),
        MegaKeyIntent::Add
    );
    assert_eq!(
        desired.mega_key_intent(2081, 3081, exit),
        MegaKeyIntent::Remove { index: 2 }
    );
    assert_eq!(
        desired.mega_key_intent(2081, 3082, exit),
        MegaKeyIntent::Move { index: 2 }
    );
    assert_eq!(
        desired.mega_key_intent(2081, 3081, new_server),
        MegaKeyIntent::Replace { index: 2 }
    );
    assert_eq!(
        desired.mega_key_intent(2081, 3082, primary),
        MegaKeyIntent::RefusePrimaryRole
    );
    assert_eq!(
        desired.mega_key_intent(2081, 3082, aux),
        MegaKeyIntent::RefuseAuxRole
    );
    assert_eq!(
        desired.mega_key_intent(2082, 3082, new_server),
        MegaKeyIntent::RefuseParentMissing
    );
}

/// The channel lookup control uses to warn about a replace: the member listening on the port,
/// not the server the cursor is on.
#[test]
fn the_occupant_of_a_mega_port_is_the_member_that_owns_it() {
    let (_, _, exit, desired) = primary_aux_mega();
    let desired = desired.normalize().expect("valid");
    assert_eq!(
        desired.mega_occupant(3081).map(|conn| conn.server_id),
        Some(exit)
    );
    assert!(desired.mega_occupant(3082).is_none());
}

/// The composite the maintainer described: the exit row is a child of **another** AUX, and the
/// target port holds yet another chain. Both facts are answered, so control can ask one combined
/// confirmation instead of silently displacing either.
#[test]
fn a_move_onto_an_occupied_port_reports_both_facts() {
    let primary = ServerId::new();
    let aux_a = ServerId::new();
    let aux_b = ServerId::new();
    let exit = ServerId::new();
    let other = ServerId::new();
    let desired = chained(vec![
        member(primary, 2080, true, None),
        member(aux_a, 2081, false, None),
        member(aux_b, 2082, false, None),
        member(exit, 3082, false, Some(2082)),
        member(other, 3081, false, Some(2081)),
    ])
    .normalize()
    .expect("valid");
    assert_eq!(
        desired.mega_key_intent(2081, 3081, exit),
        MegaKeyIntent::Move { index: 3 }
    );
    assert_eq!(
        desired.mega_occupant(3081).map(|conn| conn.server_id),
        Some(other)
    );
}

// ── the third-level plane's status (`ADR-0240`) ─────────────────────────────────────────────

/// A snapshot written before the third level existed has no `mega` slot state, and its absence
/// means "no chains", not a missing field.
#[test]
fn an_older_slot_states_reads_as_no_third_level() {
    let json = r#"{"primary":"running","tun":"stopped","aux":"running","zapret":"stopped"}"#;
    let slots: SlotStates = serde_json::from_str(json).expect("an older snapshot reads");
    assert_eq!(slots.mega, RuntimeStatus::Stopped);
    assert_eq!(slots.aux, RuntimeStatus::Running);
}

/// The slot is part of the journal and the snapshot, so its wire spelling is a contract.
#[test]
fn the_third_level_slot_is_spelled_mega() {
    let json = serde_json::to_string(&RuntimeSlot::Mega).expect("serialise");
    assert_eq!(json, "\"mega\"");
    let restored: RuntimeSlot = serde_json::from_str(&json).expect("deserialise");
    assert_eq!(restored, RuntimeSlot::Mega);
}

/// Replacing an AUX keeps its children: the query the interface needs before it asks, and the
/// reason the chain is rebuilt rather than lost (`ADR-0242`).
#[test]
fn the_children_of_a_channel_are_named_by_its_port() {
    let (primary, aux, child_a, child_b, other) = (
        ServerId::new(),
        ServerId::new(),
        ServerId::new(),
        ServerId::new(),
        ServerId::new(),
    );
    let desired = chained(vec![
        member(primary, 2080, true, None),
        member(aux, 2082, false, None),
        member(child_a, 3081, false, Some(2082)),
        member(child_b, 3083, false, Some(2082)),
        member(other, 3082, false, Some(2081)),
    ]);
    let children = desired
        .mega_children(2082)
        .map(|conn| conn.server_id)
        .collect::<Vec<_>>();
    assert_eq!(children, vec![child_a, child_b]);
    assert_eq!(desired.mega_children(2081).count(), 1);
    assert_eq!(desired.mega_children(2080).count(), 0);
}

/// A child added without a number lands on the first third-level port the plan does not hold —
/// and never on an AUX slot.
#[test]
fn the_first_free_third_level_port_skips_what_the_plan_holds() {
    let (primary, aux, exit) = (ServerId::new(), ServerId::new(), ServerId::new());
    let desired = chained(vec![
        member(primary, 2080, true, None),
        member(aux, 2081, false, None),
        member(exit, 3081, false, Some(2081)),
    ]);
    assert_eq!(
        desired.first_free_mega_port(2080),
        crate::ports::mega_port(2080, 2)
    );
    let full = chained(vec![]);
    assert_eq!(
        full.first_free_mega_port(2080),
        crate::ports::mega_port(2080, 1)
    );
}
