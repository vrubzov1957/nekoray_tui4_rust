// Tests extracted from `crates/neko-runtime/src/coordinator.rs` (lines 2920-3507) without changes.
// `use super::...` in this file still names the same parent module as before.

use super::*;

/// The AUX search must not leave the pool the zapret exits publish from (ADR-0047).
///
/// The number is *taken from* the exit side rather than restated, because the failure this guards
/// is silent: a pool the two writers disagree about is a pool neither can reserve against, and the
/// symptom is a bind failure inside sing-box on a machine with several connections — the reported
/// "with more than three groups sing-box cannot start, it writes a lot of open ports".
#[test]
fn the_aux_pool_is_the_range_the_exits_publish_from() {
    use crate::zapret::exit::HOST_PORT_SPAN;
    use neko_domain::ports;
    assert_eq!(AUX_POOL_SPAN, HOST_PORT_SPAN);
    // With the default base the AUX search therefore covers exactly the exits' own range:
    // `ports::first_aux_port(base)` .. `ports::last_aux_port(base)`.
    let base = ports::DEFAULT_BASE_PORT;
    assert_eq!(
        ports::last_aux_port(base),
        ports::first_aux_port(base) + AUX_POOL_SPAN
    );
    // The base is not the exit range's origin by any second definition — the first AUX port is
    // one above it, and the block is what both writers share.
    assert_eq!(ports::first_aux_port(base), base + 1);
    // And the primary's own walk is deliberately wider: it is not a channel and has no slot.
    assert!(PRIMARY_PORT_SPAN > AUX_POOL_SPAN);
}

/// A full AUX pool is reported, not escaped.
///
/// The search used to walk 128 ports, so a pool with every channel taken produced a listener on
/// 2200 — a port no slot names and the exits' allocator does not know about. The bound makes the
/// answer `PortBusy`, which is the honest one: the pool holds as many channels as the runtime model
/// holds AUX connections, and an installation that has filled it has filled it.
#[test]
fn a_full_aux_pool_is_refused_rather_than_escaped() {
    // A base far from any service, so the bind probe cannot be answered by the machine itself.
    let start = 45_000u16;
    let span = AUX_POOL_SPAN;

    // The first free channel inside the pool wins.
    let used: HashSet<u16> = [start, start + 1].into_iter().collect();
    assert_eq!(
        find_available_port(start, span, &HashSet::new(), &used).expect("a free slot"),
        start + 2
    );

    // A port the runtime already *owns* is reusable without a bind probe — that is how a plan
    // re-applied without a generation change keeps the ports it already had.
    let owned: HashSet<u16> = [start].into_iter().collect();
    assert_eq!(
        find_available_port(start, span, &owned, &HashSet::new()).expect("an owned port"),
        start
    );

    // Every channel of the pool taken, none of them ours: the walk stops at the pool's edge and
    // the answer is a refusal rather than a port beyond it.
    let used: HashSet<u16> = (start..=start + span).collect();
    let error = find_available_port(start, span, &HashSet::new(), &used)
        .expect_err("a full pool has no port to hand out");
    assert_eq!(error.code, ErrorCode::PortBusy);
}

fn plane(health: ZapretEngineHealth) -> ZapretPlane {
    ZapretPlane {
        snapshot: ZapretEngineSnapshot::default(),
        health,
    }
}

/// The exclusion is a *platform policy* slot, but no platform is currently permissive
/// (§1 п.11 as amended by ADR-0030).
///
/// This test used to assert the opposite for macOS, on the strength of a `--exclude-if` flag.
/// That flag does not exist in the pinned upstream, and the daemon's real gate ("a tunnel holds
/// the IPv4 default route") is tripped by our own `auto_route: true` TUN profile — so the
/// carve-out allowed a combination that upstream refuses and would have degraded silently to the
/// `proxy` transport. A regression that made this permissive again would reintroduce that, so it
/// is asserted for every platform rather than only the two that used to forbid it.
#[test]
fn the_coexistence_policy_refuses_the_combination_everywhere() {
    assert!(
        tun_and_raw_tier_are_mutually_exclusive(),
        "ADR-0030: every platform refuses TUN + raw tier"
    );
    // The permissive branch still exists in the predicate and must still behave, because a later
    // slice may take it again for a split-tunnel TUN (`--allow-vpn`/`--iface`).
    assert!(mutual_exclusion_error(false, true, true).is_none());
}

#[tokio::test]
async fn a_live_plane_needs_no_daemon_probe_to_satisfy_the_exclusion() {
    // When this process owns the engine there is nothing to ask over a socket: the in-memory
    // plane short-circuits, and the answer must not depend on the daemon being installed. Only
    // the `Stopped` case reaches the daemon, so only the live cases are asserted here (the
    // stopped case would do real I/O on a machine that happens to have the daemon).
    assert!(raw_tier_is_live(&plane(ZapretEngineHealth::Running)).await);
    assert!(
        raw_tier_is_live(&plane(ZapretEngineHealth::Degraded {
            reason: "x".to_owned(),
        }))
        .await,
        "a degraded engine still holds the packet path"
    );
}

#[test]
fn the_exclusion_needs_both_planes_live_and_a_policy_that_forbids_it() {
    // Both live on a host that forbids it: the one case that is a conflict.
    assert!(mutual_exclusion_error(true, true, true).is_some());
    // Either plane alone is fine.
    assert!(mutual_exclusion_error(true, false, true).is_none());
    assert!(mutual_exclusion_error(true, true, false).is_none());
    // Both live on a host that allows it is fine too.
    assert!(mutual_exclusion_error(false, true, true).is_none());
}

#[test]
fn the_exclusion_reports_the_specific_zapret_code() {
    // §1 п.11 names `RuntimeConflict` and §9.6 defines `ZapretMutualExclusionTun` for this exact
    // case. The specific code is used, and the message has to name the way out, because the user
    // has to choose which of the two planes to keep.
    let error = mutual_exclusion_error(true, true, true).expect("a conflict");
    assert_eq!(error.code, ErrorCode::ZapretMutualExclusionTun);
    assert!(error.message.contains("TUN"), "{error:?}");
    assert!(
        error.detail.as_deref().is_some_and(|d| d.contains("TUN")),
        "the detail must say which action resolves it: {error:?}"
    );
}

#[test]
fn a_degraded_engine_still_counts_as_alive_for_the_exclusion() {
    // A degraded engine is alive and still holds its NFQUEUE, so the packet path is occupied even
    // though nothing is being filtered. Treating it as absent would let TUN start on top of it.
    let degraded = ZapretEngineHealth::Degraded {
        reason: "no capture rule".to_owned(),
    };
    assert!(degraded.is_alive());
    assert!(
        !degraded.is_ready(),
        "alive is not the same as doing its job"
    );
    assert!(mutual_exclusion_error(true, true, degraded.is_alive()).is_some());
}

#[test]
fn the_status_mapping_is_total() {
    let cases = [
        (ZapretEngineHealth::Running, ZapretEngineStatus::Running),
        (
            ZapretEngineHealth::Degraded {
                reason: "x".to_owned(),
            },
            ZapretEngineStatus::Running,
        ),
        (ZapretEngineHealth::Stopped, ZapretEngineStatus::Idle),
        (
            ZapretEngineHealth::Failed {
                error: PublicError::new(ErrorCode::ExternalProcessFailed, "gone"),
            },
            ZapretEngineStatus::Failed,
        ),
    ];
    for (health, expected) in cases {
        assert_eq!(engine_status_for_health(&health), expected, "{health:?}");
    }
    // Every engine status maps to a runtime status, and `Failed` is never flattened into
    // `Stopped`: a plane that died must not look like one that was never started.
    assert_eq!(
        runtime_status_for(ZapretEngineStatus::Failed),
        RuntimeStatus::Failed
    );
    assert_eq!(
        runtime_status_for(ZapretEngineStatus::Idle),
        RuntimeStatus::Stopped
    );
    // An armed tier is *enabled* but not *steering*, and the slot answers the second question.
    // Reading it as `Running` would light the plane in every reader that asks the slot for a
    // machine where no packet is being touched.
    assert_eq!(
        runtime_status_for(ZapretEngineStatus::Armed),
        RuntimeStatus::Stopped
    );
    assert_eq!(
        runtime_status_for(ZapretEngineStatus::Running),
        RuntimeStatus::Running
    );
}

#[test]
fn only_a_ready_engine_appears_in_the_observed_slots() {
    // The readiness helper every consumer uses requires an observed slot *and* a running applied
    // status, so an engine that is alive but not capturing must not produce one. Otherwise the
    // badge would go green for an engine that is filtering nothing.
    let idle = observed(
        RuntimeOwner::None,
        &None,
        &None,
        &None,
        &[],
        &plane(ZapretEngineHealth::Stopped),
        &[],
    );
    assert!(idle.slots.is_empty(), "nothing running, nothing observed");

    let degraded = observed(
        RuntimeOwner::None,
        &None,
        &None,
        &None,
        &[],
        &plane(ZapretEngineHealth::Degraded {
            reason: "no capture rule".to_owned(),
        }),
        &[],
    );
    assert!(
        degraded.slots.is_empty(),
        "a degraded engine must not be reported ready"
    );

    let mut ready_plane = plane(ZapretEngineHealth::Running);
    ready_plane.snapshot.pid = Some(1234);
    let ready = observed(
        RuntimeOwner::None,
        &None,
        &None,
        &None,
        &[],
        &ready_plane,
        &[],
    );
    assert_eq!(ready.slots.len(), 1);
    assert_eq!(ready.slots[0].slot, RuntimeSlot::Zapret);
    assert_eq!(ready.slots[0].pid, Some(1234));
    assert!(ready.slots[0].ready);
    // §11.1: the plane owns no socket, so it contributes no port to the observed runtime. A
    // regression that invented one would make the runtime look like it had a listening proxy.
    assert!(ready.ports.is_empty());
}

#[test]
fn a_refused_request_does_not_mark_the_plane_as_running() {
    let mut current = RuntimeSnapshot::default();
    let conflict = mutual_exclusion_error(true, true, true).expect("a conflict");
    let refused = ZapretFailure::from(conflict);
    let plane = ZapretPlane {
        snapshot: refused.snapshot,
        health: refused.health,
    };

    refresh_zapret(&mut current, &None, &None, &None, &[], &plane);

    assert_eq!(current.applied.slots.zapret, RuntimeStatus::Failed);
    assert!(
        current.observed.slots.is_empty(),
        "a refused request starts no engine, so nothing can be observed"
    );
    // The reason survives into the snapshot even though no slot exists to carry it.
    assert!(
        plane
            .snapshot
            .last_error
            .as_deref()
            .is_some_and(|m| m.contains("TUN")),
        "{:?}",
        plane.snapshot
    );
}

#[test]
fn a_stopped_engine_leaves_the_zapret_slot_stopped() {
    let mut current = RuntimeSnapshot::default();
    refresh_zapret(
        &mut current,
        &None,
        &None,
        &None,
        &[],
        &plane(ZapretEngineHealth::Stopped),
    );
    assert_eq!(current.applied.slots.zapret, RuntimeStatus::Stopped);
}

#[test]
fn a_sing_box_plane_changing_does_not_reset_the_zapret_slot() {
    // The two are independent (§11.1): a TUN apply must not make the raw-tier plane look stopped.
    let mut current = RuntimeSnapshot::default();
    current.applied.slots.tun = RuntimeStatus::Running;
    refresh_zapret(
        &mut current,
        &None,
        &None,
        &None,
        &[],
        &plane(ZapretEngineHealth::Running),
    );
    assert_eq!(current.applied.slots.zapret, RuntimeStatus::Running);
    assert_eq!(
        current.applied.slots.tun,
        RuntimeStatus::Running,
        "refreshing one plane must not disturb another"
    );
}

#[test]
fn the_timestamp_is_a_plausible_epoch_millisecond() {
    // The snapshot is persisted, so a zero or a negative value would look like a never-updated
    // row. 2020-01-01 in milliseconds is a floor that any real clock clears.
    assert!(now_ms() > 1_577_836_800_000);
}

// ── the third level (`ADR-0240`, `ADR-0241`) ────────────────────────────────────────────────

fn member(port: Option<u16>, primary: bool, parent_port: Option<u16>) -> DesiredRuntime {
    DesiredRuntime {
        generation: 1,
        profile_id: neko_domain::ProfileId::new(),
        socks_enabled: true,
        tun_enabled: false,
        tun_aux_port: None,
        connections: vec![neko_domain::RuntimeConnection {
            group_id: neko_domain::GroupId::new(),
            server_id: ServerId::new(),
            profile_id: neko_domain::ProfileId::new(),
            socks_port: port,
            primary,
            share_lan: false,
            parent_port,
        }],
        chain: Some(neko_domain::ChainSession {
            port: 20_417,
            password: neko_domain::SecretString::new("session-secret"),
            generation: 1,
        }),
    }
}

/// A base far from any service, so the bind probe cannot be answered by the machine itself and
/// the expected numbers are stable while the rest of the suite runs in parallel.
const TEST_BASE: u16 = 45_000;

fn three_level_plan() -> DesiredRuntime {
    let mut desired = member(Some(TEST_BASE), true, None);
    let aux = member(None, false, None).connections.remove(0);
    let child = member(None, false, Some(TEST_BASE + 1))
        .connections
        .remove(0);
    desired.connections.push(aux);
    desired.connections.push(child);
    desired
}

/// A child arrives without a number, so the coordinator places it on the **third-level** run —
/// `base + 1000 + 1` — and never on an AUX slot.
#[test]
fn a_third_level_member_takes_a_port_from_its_own_run() {
    let mut desired = three_level_plan();
    assign_missing_ports(&mut desired, &RuntimeSnapshot::default(), &[], TEST_BASE)
        .expect("the block has room");
    let child = desired.mega().next().expect("one child");
    let child_port = child.socks_port.expect("the child got a port");
    assert!(
        neko_domain::ports::is_mega_port(TEST_BASE, child_port),
        "{child_port} is not in the third-level run"
    );
    let aux_port = desired.aux().next().and_then(|aux| aux.socks_port);
    assert!(
        aux_port.is_some_and(|port| (TEST_BASE + 1..=TEST_BASE + 15).contains(&port)),
        "the AUX stays in its own block: {aux_port:?}"
    );
    assert_ne!(
        Some(child_port),
        aux_port,
        "the child must not share the AUX channel's port"
    );
}

/// `normalize` cannot answer "is this parent an AUX channel" before ports exist, so it defers.
/// The coordinator re-asks once they do — and a parent that names nothing is refused then.
#[test]
fn the_deferred_parent_check_is_answered_after_assignment() {
    let mut desired = three_level_plan();
    assert!(
        desired.clone().normalize().is_ok(),
        "the AUX has no port yet, so the question is deferred"
    );
    assign_missing_ports(&mut desired, &RuntimeSnapshot::default(), &[], TEST_BASE)
        .expect("the block has room");
    // The AUX may have been placed above the base if the probe found it busy; the child follows
    // the port the AUX actually got, which is what control passes in the real gesture.
    let aux_port = desired
        .aux()
        .next()
        .and_then(|aux| aux.socks_port)
        .expect("the AUX got a port");
    let child = desired
        .connections
        .iter_mut()
        .find(|conn| conn.parent_port.is_some())
        .expect("one child");
    child.parent_port = Some(aux_port);
    assert!(desired.clone().normalize().is_ok(), "the parent now exists");

    let child = desired
        .connections
        .iter_mut()
        .find(|conn| conn.parent_port.is_some())
        .expect("one child");
    child.parent_port = Some(2099);
    assert!(
        desired.normalize().is_err(),
        "a parent that is not an AUX channel has no hop to enter through"
    );
}

/// The internal ports are stable across applies and a removed child releases its own.
#[test]
fn the_third_level_entry_ports_are_remembered_and_pruned() {
    let mut desired = three_level_plan();
    let second = member(None, false, Some(2081)).connections.remove(0);
    desired.connections.push(second);
    assign_missing_ports(&mut desired, &RuntimeSnapshot::default(), &[], TEST_BASE)
        .expect("the block has room");
    let mut memory = HashMap::new();
    let first = assign_mega_in_ports(
        &desired,
        &RuntimeSnapshot::default(),
        &[],
        &mut memory,
        &HashMap::new(),
        TEST_BASE,
    )
    .expect("the window has room");
    assert_eq!(first.len(), 2);
    let again = assign_mega_in_ports(
        &desired,
        &RuntimeSnapshot::default(),
        &[],
        &mut memory,
        &HashMap::new(),
        TEST_BASE,
    )
    .expect("the remembered ports are reused");
    assert_eq!(again, first, "an unchanged plan must not move the AUX");

    let second = neko_domain::ports::mega_port(TEST_BASE, 2).expect("slot two");
    desired
        .connections
        .retain(|conn| conn.socks_port != Some(second));
    let pruned = assign_mega_in_ports(
        &desired,
        &RuntimeSnapshot::default(),
        &[],
        &mut memory,
        &HashMap::new(),
        TEST_BASE,
    )
    .expect("one child remains");
    assert_eq!(pruned.len(), 1);
    assert_eq!(memory.len(), 1, "the removed child's port is forgotten");
}

/// Private shuffle entries exist exactly while the router emits rules, cover every channel (the
/// target list is not limited to the served set), and keep their numbers across applies.
#[test]
fn shuffle_entries_follow_the_rules_and_are_remembered() {
    let mut desired = three_level_plan();
    assign_missing_ports(&mut desired, &RuntimeSnapshot::default(), &[], TEST_BASE)
        .expect("the block has room");
    let ports: Vec<u16> = desired
        .connections
        .iter()
        .filter_map(|conn| conn.socks_port)
        .collect();
    let router = neko_domain::Profile {
        id: neko_domain::ProfileId::new(),
        name: "router".into(),
        selected_group_id: None,
        selected_server_id: None,
        ports: ports.clone(),
        active: true,
    };
    let rule = neko_domain::SplitRule {
        id: neko_domain::RuleId::new(),
        profile_id: router.id,
        value: ".ru".into(),
        negate: true,
        enabled: true,
        sort_order: 0,
        target_port: ports[0],
    };
    let mut memory = HashMap::new();
    let first = assign_shuffle_in_ports(
        &desired,
        &router,
        std::slice::from_ref(&rule),
        &RuntimeSnapshot::default(),
        None,
        None,
        &[],
        &mut memory,
        TEST_BASE,
        &HashMap::new(),
    )
    .expect("the window has room");
    assert_eq!(first.len(), ports.len(), "every channel can be a target");
    assert_eq!(
        first
            .values()
            .collect::<std::collections::HashSet<_>>()
            .len(),
        ports.len(),
        "one private entry per channel"
    );
    for (public, private) in &first {
        assert!(
            neko_domain::is_chain_port(TEST_BASE, *private),
            "{public} -> {private}"
        );
    }
    let again = assign_shuffle_in_ports(
        &desired,
        &router,
        std::slice::from_ref(&rule),
        &RuntimeSnapshot::default(),
        None,
        None,
        &[],
        &mut memory,
        TEST_BASE,
        &HashMap::new(),
    )
    .expect("the remembered entries are reused");
    assert_eq!(again, first, "an unchanged plan must not restart a channel");

    let none = assign_shuffle_in_ports(
        &desired,
        &router,
        &[],
        &RuntimeSnapshot::default(),
        None,
        None,
        &[],
        &mut memory,
        TEST_BASE,
        &HashMap::new(),
    )
    .expect("no rules, no entries");
    assert!(none.is_empty());
    assert!(
        memory.is_empty(),
        "the entries are released with their rules"
    );
}

/// The aggregate is `Stopped` with nothing planned, `Running` when all are up, `Degraded` when
/// some are, and `Failed` when every planned chain is down.
#[test]
fn the_third_level_slot_state_is_the_aggregate() {
    assert_eq!(mega_status(0, 0), RuntimeStatus::Stopped);
    assert_eq!(mega_status(2, 2), RuntimeStatus::Running);
    assert_eq!(mega_status(2, 1), RuntimeStatus::Degraded);
    assert_eq!(mega_status(2, 0), RuntimeStatus::Failed);
}

/// The plan hash covers every chain, so a change to one child is an apply the journal can name.
#[test]
fn the_plan_hash_names_every_third_level_chain() {
    let chain = |hash: &str| SlotPlan {
        slot: RuntimeSlot::Mega,
        generation: 1,
        privileged: false,
        config: serde_json::json!({}),
        expected_listeners: Vec::new(),
        semantic_hash: hash.to_owned(),
    };
    let mut plan = RuntimePlan::default();
    plan.mega = vec![chain("a"), chain("b")];
    let hash = plan_hash(&plan);
    assert!(hash.contains('a'));
    assert!(hash.contains('b'));
    plan.mega[1] = chain("c");
    assert_ne!(hash, plan_hash(&plan), "one changed child changes the plan");
}
