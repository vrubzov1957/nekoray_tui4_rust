// Tests extracted from `crates/neko-control/src/app.rs` (lines 9781-11114) without changes.
// `use super::...` in this file still names the same parent module as before.

use super::*;

/// Promoting a fallback Primary never creates the two roles the plan forbids at once.
///
/// `normalize` refuses a member that is both `primary` and a third-level child. The old
/// last-resort promoted `connections[0]` blindly, so an AUX-only set whose first row happened to
/// be a child became an invalid plan. The root row is chosen instead, and its parent is cleared
/// if the set has no root at all.
#[test]
fn a_fallback_primary_is_a_root_and_never_a_child() {
    let mut desired = DesiredRuntime {
        generation: 1,
        profile_id: ProfileId::new(),
        socks_enabled: true,
        tun_enabled: true,
        tun_aux_port: None,
        connections: vec![RuntimeConnection {
            group_id: GroupId::new(),
            server_id: ServerId::new(),
            profile_id: ProfileId::new(),
            socks_port: Some(3081),
            primary: false,
            share_lan: false,
            parent_port: Some(2081),
        }],
        chain: None,
    };
    assert!(AppService::promote_first_connection(&mut desired));
    let promoted = &desired.connections[0];
    assert!(promoted.primary);
    assert_eq!(
        promoted.socks_port, None,
        "a Primary owns the preferred port"
    );
    assert_eq!(
        promoted.parent_port, None,
        "the two roles are mutually exclusive"
    );

    assert!(
        !AppService::promote_first_connection(&mut DesiredRuntime {
            connections: Vec::new(),
            ..desired
        }),
        "nothing to promote"
    );
}

/// Closing a group removes its nodes and everything chained **through their ports**
/// (`ADR-0252`).
///
/// A third-level child names its parent by port, not by server id, so a plan walk that only
/// matched server ids would leave a child dialling a listener that the same operation just
/// removed. The walk repeats for the same reason one level deeper.
#[test]
fn a_closed_group_takes_its_chained_children_with_it() {
    let group = GroupId::new();
    let other = GroupId::new();
    let profile = ProfileId::new();
    let primary = ServerId::new();
    let aux = ServerId::new();
    let child = ServerId::new();
    let grandchild = ServerId::new();
    let unrelated = ServerId::new();
    let connection = |group_id, server_id, socks_port, primary, parent_port| RuntimeConnection {
        group_id,
        server_id,
        profile_id: profile,
        socks_port,
        primary,
        share_lan: false,
        parent_port,
    };
    let connections = vec![
        connection(other, primary, Some(2080), true, None),
        connection(group, aux, Some(2081), false, None),
        connection(group, child, Some(3081), false, Some(2081)),
        connection(other, grandchild, Some(3082), false, Some(3081)),
        connection(other, unrelated, Some(2082), false, None),
    ];
    let nodes = std::collections::HashSet::from([aux]);
    let (kept, primary_removed) = AppService::reduce_group_connections(&connections, &nodes);

    let kept_ids = kept.iter().map(|c| c.server_id).collect::<Vec<_>>();
    assert_eq!(
        kept_ids,
        vec![primary, unrelated],
        "the AUX went, and so did both levels chained through its port"
    );
    assert!(
        !primary_removed,
        "the Primary lives in another group, so the runtime survives"
    );

    let nodes = std::collections::HashSet::from([primary]);
    let (kept, primary_removed) = AppService::reduce_group_connections(&connections, &nodes);
    assert!(
        primary_removed,
        "a closed group that held the Primary stops the plan"
    );
    assert_eq!(
        kept.len(),
        4,
        "everything except the Primary: nothing hangs off its port"
    );
}

/// The three answers of [`member_hop`] (`ADR-0248`).
///
/// The Primary never hops — chaining it through its own `chain-in` is the loop `CD-04` forbids.
/// An AUX hops into the Primary. A **third-level child** hops into its **parent AUX's** `mega-in`,
/// which is what makes its sidecar keep the chain instead of dialling the node directly.
#[test]
fn a_member_hops_to_its_own_level_and_a_child_without_a_port_is_refused() {
    let profile = Profile {
        id: ProfileId::new(),
        name: "p".into(),
        selected_group_id: None,
        selected_server_id: None,
        ports: Vec::new(),
        active: true,
    };
    let primary_id = ServerId::new();
    let aux_id = ServerId::new();
    let child_id = ServerId::new();
    let session = neko_domain::ChainSession {
        port: 20_000,
        password: neko_domain::SecretString::new("session-secret"),
        generation: 1,
    };
    let desired = DesiredRuntime {
        generation: 2,
        profile_id: profile.id,
        socks_enabled: true,
        tun_enabled: false,
        tun_aux_port: None,
        connections: vec![
            RuntimeConnection {
                group_id: GroupId::new(),
                server_id: primary_id,
                profile_id: profile.id,
                socks_port: Some(2080),
                primary: true,
                share_lan: false,
                parent_port: None,
            },
            RuntimeConnection {
                group_id: GroupId::new(),
                server_id: aux_id,
                profile_id: profile.id,
                socks_port: Some(2081),
                primary: false,
                share_lan: false,
                parent_port: None,
            },
            RuntimeConnection {
                group_id: GroupId::new(),
                server_id: child_id,
                profile_id: profile.id,
                socks_port: Some(3081),
                primary: false,
                share_lan: false,
                parent_port: Some(2081),
            },
        ],
        chain: Some(session),
    };
    let aux_hop = Some(ChainHop {
        port: 20_000,
        password: neko_domain::SecretString::new("session-secret"),
        epoch: 4,
    });
    let mega_ins = HashMap::from([(3081, 20_017)]);
    let hop = |id: ServerId| {
        let connection = desired
            .connections
            .iter()
            .find(|connection| connection.server_id == id)
            .expect("the member");
        member_hop(&desired, connection, &mega_ins, aux_hop.clone(), 4)
    };
    assert_eq!(hop(primary_id).expect("primary"), None);
    assert_eq!(
        hop(aux_id).expect("aux").expect("a hop").port,
        20_000,
        "an AUX enters the Primary"
    );
    let child = hop(child_id).expect("child").expect("a hop");
    assert_eq!(child.port, 20_017, "the child enters its parent AUX");
    assert_eq!(child.password.expose(), "session-secret");
    assert_eq!(child.epoch, 4);

    // A chained child with no internal port must never start un-hopped: it would dial its node
    // directly, outside the chain.
    let refusal = member_hop(&desired, &desired.connections[2], &HashMap::new(), None, 4)
        .expect_err("no port, no hop");
    assert_eq!(refusal.code, ErrorCode::SidecarUnreachable);
    assert!(refusal.message.contains("internal entry"), "{refusal:?}");
}

/// The completion message names what changed, so a manual refresh that found a newer source does
/// not read like one that received the same body.
#[test]
fn a_refresh_message_names_what_changed() {
    let changed = neko_store::SubscriptionReplaceResult {
        inserted: 12,
        updated: 3,
        removed: 4,
        revision: 9,
    };
    assert_eq!(
        AppService::subscription_refresh_message(&changed),
        "subscription refreshed: +12 ~3 -4"
    );
    let unchanged = neko_store::SubscriptionReplaceResult {
        inserted: 0,
        updated: 0,
        removed: 0,
        revision: 9,
    };
    assert_eq!(
        AppService::subscription_refresh_message(&unchanged),
        "subscription unchanged"
    );
}

/// The live-colo persistence gate: the first observation and a real change are written; a repeat
/// of what this process already stored is not. That is what keeps an unchanged 20 s supervisor
/// pass off the database (`ADR-0219`).
#[test]
fn the_live_colo_write_gate_only_fires_on_a_new_code() {
    assert!(live_colo_changed(None, "DME"));
    assert!(!live_colo_changed(Some("DME"), "DME"));
    assert!(live_colo_changed(Some("DME"), "ARN"));
    assert!(live_colo_changed(Some("ARN"), "DME"));
}

/// A supervisor trace may publish its colo only when it says the request came through the
/// tunnel. `warp=off` is an edge of some other path, and a plain WireGuard link never reaches
/// this helper at all (`ADR-0224`).
#[test]
fn only_a_tunnelled_trace_names_the_tunnels_colo() {
    let report = |verdict| neko_domain::WarpProbeReport {
        variant: "wg:188.114.97.196:854".to_owned(),
        at_ms: 0,
        verdict,
        latency_ms: None,
        colo: Some("ARN".to_owned()),
        loc: None,
        ip: None,
        detail: None,
    };
    assert_eq!(
        observed_colo(&report(neko_domain::WarpVerdict::On)),
        Some("ARN".to_owned())
    );
    assert_eq!(
        observed_colo(&report(neko_domain::WarpVerdict::Plus)),
        Some("ARN".to_owned())
    );
    assert_eq!(
        observed_colo(&report(neko_domain::WarpVerdict::Off)),
        None,
        "a reachable edge that is not the tunnel must not name it"
    );
    assert_eq!(
        observed_colo(&report(neko_domain::WarpVerdict::Unreachable)),
        None
    );
}

fn runtime_conn(server_id: ServerId, primary: bool) -> RuntimeConnection {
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

fn summary_group(kind: GroupKind, warp_label: bool, name: &str) -> GroupSummary {
    GroupSummary {
        id: GroupId::new(),
        name: name.to_owned(),
        kind,
        revision: 1,
        server_count: 0,
        zapret_strategy_count: 0,
        warp_label,
        last_test_at_ms: None,
        last_test_kind: None,
        subscription_valid: None,
        last_opened_at_ms: None,
        traffic_up_total: 0,
        traffic_down_total: 0,
        last_update_at_ms: None,
        last_error: None,
    }
}

/// A one-node local file is a node, not a subscription. A multi-node file and a URL keep the
/// source-import behaviour.
#[test]
fn a_one_node_local_file_is_not_a_subscription() {
    assert!(is_single_node_file(Some(SourceKind::File), 1));
    assert!(!is_single_node_file(Some(SourceKind::File), 2));
    assert!(!is_single_node_file(Some(SourceKind::Url), 1));
    assert!(!is_single_node_file(Some(SourceKind::Clipboard), 1));
}

/// The WARP and zapret groups refuse an imported WireGuard/AmneziaWG node; an ordinary group
/// accepts it (ADR-0206). The rule is about the **destination**, so a preview without a `Wg`
/// draft is never refused by this check.
#[test]
fn a_wgx_draft_is_refused_only_by_the_warp_and_zapret_groups() {
    let ordinary = summary_group(GroupKind::Manual, false, "ordinary");
    assert!(
        wgx_import_destination_refusal(true, &ordinary).is_none(),
        "an ordinary group is the destination this path exists for"
    );

    let warp = summary_group(GroupKind::Manual, true, "WARP");
    assert!(
        wgx_import_destination_refusal(false, &warp).is_none(),
        "a preview without a Wg draft is not refused"
    );
    let error =
        wgx_import_destination_refusal(true, &warp).expect("the WARP group refuses the node");
    assert!(
        error.message.contains("cannot be imported"),
        "{}",
        error.message
    );
    assert!(error.detail.unwrap_or_default().contains("WARP group"));

    let zapret = summary_group(GroupKind::Zapret, false, "zapret");
    let error = wgx_import_destination_refusal(true, &zapret).expect("zapret refuses");
    assert!(error.detail.unwrap_or_default().contains("zapret group"));
}

/// P0.1: a plan with no Primary keeps every AUX channel when a Primary is connected.
#[test]
fn with_primary_keeps_every_aux_when_the_plan_has_no_primary() {
    let (a, b, c) = (ServerId::new(), ServerId::new(), ServerId::new());
    let conns = with_primary(
        vec![runtime_conn(a, false), runtime_conn(b, false)],
        runtime_conn(c, true),
    );
    let ids: Vec<ServerId> = conns.iter().map(|conn| conn.server_id).collect();
    assert_eq!(ids, vec![c, a, b]);
    assert!(conns[0].primary && !conns[1].primary && !conns[2].primary);
}

/// The old Primary is replaced, and an AUX that becomes the Primary leaves its AUX slot.
#[test]
fn with_primary_replaces_the_primary_and_promotes_an_aux_in_place() {
    let (p, a, c) = (ServerId::new(), ServerId::new(), ServerId::new());
    let conns = with_primary(
        vec![
            runtime_conn(p, true),
            runtime_conn(a, false),
            runtime_conn(c, false),
        ],
        runtime_conn(c, true),
    );
    let ids: Vec<ServerId> = conns.iter().map(|conn| conn.server_id).collect();
    assert_eq!(ids, vec![c, a]);
    assert!(conns[0].primary && !conns[1].primary);
}

/// A suspend is read off the wall clock, and the threshold is the product's own apply budget
/// rather than a guess (`ADR-0144`).
///
/// This is the test that would have caught the original defect's *second* half: even with the
/// liveness probe in place, a machine that slept leaves every monotonic schedule saying
/// "recently", so the probe that would find the dead tunnel is not due. The detector is what
/// makes the first probe after a wake immediate, and it is pure, so the boundary can be pinned
/// without a stand. The upstream supervisor shares it (`ADR-0151`), so the test is not gated on
/// the WARP feature.
#[test]
fn a_late_tick_is_a_suspend_only_when_it_is_later_than_any_apply_could_be() {
    let tick_ms = 2_000;
    // A merely late tick is not a sleep. The bound is not arbitrary: one command is allowed up to
    // forty seconds, so a tick that spans an apply is forty-odd seconds late with nothing wrong.
    assert!(!was_suspended(0, tick_ms), "a tick on time");
    assert!(!was_suspended(2_500, tick_ms), "a tick a little late");
    assert!(
        !was_suspended(40_000, tick_ms),
        "the apply budget is not a suspend: a false positive here spends a probe on a healthy tunnel"
    );
    assert!(
        !was_suspended(60_000, tick_ms),
        "the threshold itself is not past it"
    );
    // A machine that was away for a minute or more is, and that is every sleep a user reports.
    assert!(was_suspended(60_001, tick_ms), "just past the threshold");
    assert!(was_suspended(3_600_000, tick_ms), "an hour");
    assert!(
        was_suspended(24 * 60 * 60 * 1_000, tick_ms),
        "the reported case: a day away"
    );
    // A clock that moved backwards is not a sleep: nothing about the runtime is stale, so treating
    // it as one would spend a probe and clear counts for nothing.
    assert!(!was_suspended(-5_000, tick_ms), "a backwards clock");
}

/// A refused chained measurement is **not** a node verdict (`S-I′`, `R2`).
///
/// The assertion names `Error` because `Error` is the value both arms used to write, and it is the
/// value a future edit will reach for again: it is the only status in the vocabulary that reads as
/// "the measurement went wrong", and a refusal *is* a measurement going wrong — just not this
/// node's. What the row must keep is whatever it last earned, which is `None` here: no probe ran,
/// so there is nothing to write and nothing to overwrite. `table.rs` renders `Error` as a red
/// `error`, which is why the difference is visible to a user rather than a matter of taste.
#[test]
fn a_refused_measurement_leaves_the_rows_verdict_alone() {
    let status = status_after_a_refused_measurement();
    assert_ne!(
        status,
        Some(TestStatus::Error),
        "a policy refusal must not paint the node red: no probe ran"
    );
    assert_eq!(
        status, None,
        "`None` is `leave the mark alone`, and it is the only honest answer here"
    );
}

/// A per-probe release keeps the plan **and** the probes still running (`ADR-0244`).
#[test]
fn a_release_keeps_the_plan_and_every_probe_still_running() {
    let keep = sidecar_keep_set(
        vec!["plan-a".into(), "plan-b".into()],
        vec!["plan-a".into(), "probe-c".into()],
    );
    assert_eq!(keep, vec!["plan-a", "plan-b", "probe-c"]);
    assert_eq!(
        sidecar_keep_set(Vec::new(), Vec::new()),
        Vec::<String>::new(),
        "nothing in the plan and nothing running releases everything"
    );
}

/// A sidecar that ran but did not reach the tunnel is **`unavailable`**, not `error`.
///
/// The row is evidence about the node. A remote that did not answer is a node that is out of
/// reach — the same verdict a direct probe of it would write — while `error` is reserved for a
/// configuration or installation this build refused before any packet could be sent. Conflating
/// the two makes the user debug a config that is fine.
#[test]
fn a_sidecar_that_never_reached_the_tunnel_is_unavailable_not_error() {
    let unreachable = PublicError::new(
        ErrorCode::SidecarUnreachable,
        "the sidecar for node x did not reach the tunnel",
    );
    assert_eq!(
        verdict_after_a_sidecar_failure(&unreachable),
        Some(TestStatus::Unavailable),
        "the tunnel carried nothing: the node is out of reach, not misconfigured"
    );

    // A busy actor means no probe ran at all, so the row keeps the verdict it last earned.
    let busy = PublicError::new(
        ErrorCode::RuntimeBusy,
        "the WARP sidecar engine is already working on a command",
    );
    assert_eq!(
        verdict_after_a_sidecar_failure(&busy),
        None,
        "queue contention must not paint a node that was never dialled"
    );

    // An engine that never came up leaves the row alone: nothing was dialled, and a sweep can
    // produce these from memory pressure or a lost port race (`ADR-0244`). A start the sweep itself
    // cancelled after its watchdog or its user is the same shape: no probe ran (`ADR-0263`).
    for code in [
        ErrorCode::ExternalProcessFailed,
        ErrorCode::Timeout,
        ErrorCode::IoError,
        ErrorCode::Cancelled,
    ] {
        let error = PublicError::new(code, "the engine did not start");
        assert_eq!(
            verdict_after_a_sidecar_failure(&error),
            None,
            "{code:?} is the machine's, not the node's: no probe ran"
        );
    }

    // A refusal that names this build's own limit stays `error`: retrying will not help, and the
    // detail is what the user acts on.
    for code in [
        ErrorCode::SidecarEngineUnavailable,
        ErrorCode::UnsupportedProtocol,
        ErrorCode::SingBoxCheckFailed,
    ] {
        let error = PublicError::new(code, "refused");
        assert_eq!(
            verdict_after_a_sidecar_failure(&error),
            Some(TestStatus::Error),
            "{code:?} is a property of the configuration or the install, not of the remote end"
        );
    }
}

fn test_summary(
    group_id: GroupId,
    id: ServerId,
    sort_order: i64,
    name: &'static str,
) -> neko_domain::ServerSummary {
    neko_domain::ServerSummary {
        id,
        group_id,
        protocol: neko_domain::ProtocolKind::Socks,
        required_backend: neko_domain::RequiredBackend::SingBox,
        address: "127.0.0.1".into(),
        port: 1080,
        name: name.into(),
        geo_country_code: None,
        geo_city: None,
        test_status: TestStatus::Unknown,
        latency_ms: None,
        speed_down_mbps: None,
        speed_up_mbps: None,
        traffic_up_total: 0,
        traffic_down_total: 0,
        sort_order,
        search_key: name.to_ascii_lowercase().into(),
        update_rev: 0,
        measured_via_chain: false,
        unencrypted: false,
        test_degree: None,
        colo: None,
    }
}

fn flow(slot: RuntimeSlot) -> RuntimeFlowSummary {
    RuntimeFlowSummary {
        id: String::new(),
        slot,
        network: Some("tcp".into()),
        source: Some("127.0.0.1:50123".into()),
        destination: Some("1.1.1.1:443".into()),
        host: Some("example.com".into()),
        process: Some("gh (user)".into()),
        inbound: Some("tun-in".into()),
        rule: Some("final:proxy".into()),
        upload: 10,
        download: 20,
        chains: vec!["proxy".into()],
    }
}

#[test]
fn process_path_falls_back_to_basename() {
    assert_eq!(
        process_path_basename(r"C:\Program Files\GitHub CLI\gh.exe").as_deref(),
        Some("gh.exe")
    );
    assert_eq!(
        process_path_basename("/usr/bin/curl").as_deref(),
        Some("curl")
    );
}

// -----------------------------------------------------------------------------------------
// The zapret sweep's walk
// -----------------------------------------------------------------------------------------

/// A catalog of `names.len()` strategies, in the given order.
fn sweep_catalog(names: &[&str]) -> ZapretCatalog {
    ZapretCatalog {
        groups: vec![crate::zapret::ZapretGroup {
            id: GroupId::new(),
            name: "zapret".into(),
            strategies: names
                .iter()
                .map(|name| neko_domain::ZapretStrategySummary {
                    id: ZapretStrategyId::new(),
                    group_id: GroupId::new(),
                    name: (*name).to_owned(),
                    tier: neko_domain::CapabilityTier::RawRequired,
                    platforms: neko_domain::PlatformMask::ALL,
                    active: false,
                    engine: neko_domain::EngineFamily::Nfqws1,
                    last_test: None,
                    last_test_at_ms: None,
                    last_test_degree: None,
                    update_rev: 1,
                })
                .collect(),
        }],
    }
}

/// The walk starts at the cursor and runs to the end — not the whole catalog, and not the rows
/// above the cursor.
#[test]
fn a_sweep_walks_from_the_cursor_to_the_end_of_the_catalog() {
    let catalog = sweep_catalog(&["a", "b", "c", "d"]);
    let ids: Vec<ZapretStrategyId> = catalog
        .strategies()
        .iter()
        .map(|strategy| strategy.id)
        .collect();

    let all = zapret_sweep_selectors(&catalog, None).expect("the whole catalog");
    assert_eq!(all, ids.iter().map(ToString::to_string).collect::<Vec<_>>());

    let from_second = zapret_sweep_selectors(&catalog, Some(ids[1])).expect("from the cursor");
    assert_eq!(
        from_second,
        ids[1..].iter().map(ToString::to_string).collect::<Vec<_>>(),
        "the cursor's own row is included, and nothing above it is"
    );

    let from_last = zapret_sweep_selectors(&catalog, Some(ids[3])).expect("one row");
    assert_eq!(from_last.len(), 1);
}

/// A row that already carries a verdict stays in the walk.
///
/// The regression the maintainer reported as `l` "skipping" rows was not a hole in this list —
/// it was §9.4's window answering those rows from the database in the same tick as their
/// `testing…` announcement. Both halves are now pinned: the list never drops a measured row, and
/// `ZapretService::sweep_step` passes `refresh = true` so the row is actually measured again
/// (`ADR-0196`). A filter here would be a second, quieter way to skip.
#[test]
fn a_sweep_keeps_rows_that_were_already_tested() {
    let mut catalog = sweep_catalog(&["fresh", "tested", "harmful"]);
    let now = 1_700_000_000_000_i64;
    let rows = &mut catalog.groups[0].strategies;
    rows[1].last_test = Some(neko_domain::TestOutcome::Reachable);
    rows[1].last_test_at_ms = Some(now);
    rows[1].last_test_degree = Some(neko_domain::ZapretTestDegree {
        answered: 9,
        total: 9,
        clear_groups: Vec::new(),
        partial_groups: Vec::new(),
    });
    rows[2].last_test = Some(neko_domain::TestOutcome::Harmful);
    rows[2].last_test_at_ms = Some(now);
    let ids: Vec<ZapretStrategyId> = rows.iter().map(|strategy| strategy.id).collect();

    let selected = zapret_sweep_selectors(&catalog, Some(ids[1])).expect("from the cursor");
    assert_eq!(
        selected,
        ids[1..].iter().map(ToString::to_string).collect::<Vec<_>>(),
        "the measured row and the harmful row are both walked, in order"
    );
}

/// A sweep of an empty catalog is a named state, not a silent no-op: pressing the key on a fresh
/// install has to say what to do about it.
#[test]
fn sweeping_an_empty_catalog_is_refused_with_the_fix() {
    let error =
        zapret_sweep_selectors(&ZapretCatalog::default(), None).expect_err("nothing to sweep");
    assert_eq!(error.code, ErrorCode::NotFound);
    assert!(
        error
            .detail
            .as_deref()
            .is_some_and(|detail| detail.contains("import")),
        "the refusal has to name the command that fixes it: {error:?}"
    );
}

/// A start id that is no longer in the catalog is refused rather than rounded to the first row —
/// the user's cursor pointed at a strategy that has since been deleted, and sweeping from
/// somewhere else would measure a different set than the one they asked for.
#[test]
fn a_stale_cursor_is_refused_rather_than_moved() {
    let catalog = sweep_catalog(&["a", "b"]);
    let error = zapret_sweep_selectors(&catalog, Some(ZapretStrategyId::new()))
        .expect_err("a strategy that is not in the catalog");
    assert_eq!(error.code, ErrorCode::NotFound);
}

/// The in-flight announcement moves nothing and clears the numbers.
///
/// Both halves are silent when they are wrong, which is why they are pinned here rather than
/// left to the renderer: a revision of its own would make the row claim a change no store made
/// and would let a stale observation from a concurrent writer through the guard the patch
/// applies, and a degree left in place would draw the previous run's `x/y` beside `testing…`.
#[test]
fn the_in_flight_announcement_moves_nothing_and_clears_the_numbers() {
    let strategy = ZapretStrategySummary {
        id: ZapretStrategyId::new(),
        group_id: GroupId::new(),
        name: "general-alt9".to_owned(),
        tier: neko_domain::CapabilityTier::RawRequired,
        platforms: neko_domain::PlatformMask::ALL,
        active: false,
        engine: neko_domain::EngineFamily::Nfqws1,
        last_test: Some(neko_domain::TestOutcome::Reachable),
        last_test_at_ms: Some(1_700_000_000_000),
        last_test_degree: Some(neko_domain::ZapretTestDegree {
            answered: 9,
            total: 9,
            clear_groups: Vec::new(),
            partial_groups: Vec::new(),
        }),
        update_rev: 7,
    };
    let Event::ZapretStrategyChanged {
        id,
        update_rev,
        outcome,
        degree,
    } = zapret_testing_patch(&strategy)
    else {
        panic!("the announcement is a strategy-row patch, not a whole-catalog invalidation");
    };
    assert_eq!(id, strategy.id);
    assert_eq!(update_rev, 7, "the announcement must not invent a revision");
    assert_eq!(outcome, Some(neko_domain::TestOutcome::Testing));
    assert!(
        degree.is_none(),
        "the previous run's numbers must not survive into `testing…`"
    );
}

#[test]
fn semantic_connection_log_preserves_process_target_chain_and_rule() {
    let item = flow(RuntimeSlot::Tun);
    let line = connection_log_line(&item).expect("connection line");
    assert!(line.contains("conn: gh (user) -> example.com:443"));
    assert!(line.contains("via proxy"));
    assert!(line.contains("rule=final:proxy"));
    assert!(!stable_flow_id(&item).is_empty());
}

#[test]
fn primary_tun_bridge_is_not_double_logged() {
    let mut item = flow(RuntimeSlot::Primary);
    item.inbound = Some("tun-bridge-in".into());
    assert!(is_internal_tun_bridge(&item));
    assert!(connection_log_line(&item).is_none());
}

#[test]
fn traffic_graph_sampler_emits_one_second_rates_for_every_source() {
    let t0 = Instant::now();
    let mut sampler = TrafficGraphSampler::new();
    let none = HashMap::new();
    assert!(
        sampler
            .observe(Some((1_000, 2_000)), Some((500, 700)), &none, t0)
            .is_none(),
        "the first poll only seeds baselines"
    );
    assert!(
        sampler
            .observe(
                Some((1_250, 2_500)),
                Some((625, 875)),
                &none,
                t0 + Duration::from_millis(250),
            )
            .is_none(),
        "no bar before a full second"
    );

    let rates = sampler
        .observe(
            Some((2_000, 4_000)),
            Some((1_000, 1_400)),
            &none,
            t0 + Duration::from_secs(1),
        )
        .expect("one-second sample");
    assert_eq!(rates.primary_up, 1_000);
    assert_eq!(rates.primary_down, 2_000);
    assert_eq!(rates.aux_up, 500);
    assert_eq!(rates.aux_down, 700);
    assert_eq!(rates.zapret_up, 0);
    assert_eq!(rates.zapret_down, 0);
}

#[test]
fn traffic_graph_sampler_uses_actual_elapsed_time_for_the_primary_rate() {
    let t0 = Instant::now();
    let mut sampler = TrafficGraphSampler::new();
    assert!(
        sampler
            .observe(Some((0, 0)), None, &HashMap::new(), t0)
            .is_none()
    );
    let rates = sampler
        .observe(
            Some((1_250, 2_500)),
            None,
            &HashMap::new(),
            t0 + Duration::from_millis(1_250),
        )
        .expect("a closed interval");
    assert_eq!(rates.primary_up, 1_000);
    assert_eq!(rates.primary_down, 2_000);
}

#[test]
fn traffic_graph_sampler_sums_exits_and_survives_one_restarting() {
    let t0 = Instant::now();
    let mut sampler = TrafficGraphSampler::new();
    let first = HashMap::from([("2081".to_owned(), (1_000, 2_000))]);
    assert!(sampler.observe(Some((0, 0)), None, &first, t0).is_none());
    let rates = sampler
        .observe(
            Some((0, 0)),
            None,
            &HashMap::from([("2081".to_owned(), (3_000, 6_000))]),
            t0 + Duration::from_secs(1),
        )
        .expect("one exit interval");
    assert_eq!(rates.zapret_up, 2_000);
    assert_eq!(rates.zapret_down, 4_000);

    // The container restarted on the same port: the counter is back to nearly zero. One empty
    // interval, then the new baseline is the truth — not a negative delta.
    let restarted = sampler
        .observe(
            Some((0, 0)),
            None,
            &HashMap::from([("2081".to_owned(), (10, 20))]),
            t0 + Duration::from_secs(2),
        )
        .expect("a boundary still happens");
    assert_eq!(restarted.zapret_up, 0);
    assert_eq!(restarted.zapret_down, 0);
    let resumed = sampler
        .observe(
            Some((0, 0)),
            None,
            &HashMap::from([("2081".to_owned(), (1_010, 2_020))]),
            t0 + Duration::from_secs(3),
        )
        .expect("the restarted interval");
    assert_eq!(resumed.zapret_up, 1_000);
    assert_eq!(resumed.zapret_down, 2_000);
}

#[test]
fn traffic_graph_sampler_drops_a_source_that_stops_answering() {
    let t0 = Instant::now();
    let mut sampler = TrafficGraphSampler::new();
    assert!(
        sampler
            .observe(Some((0, 0)), Some((0, 0)), &HashMap::new(), t0)
            .is_none()
    );
    let first = sampler
        .observe(
            Some((1_000, 1_000)),
            Some((1_000, 1_000)),
            &HashMap::new(),
            t0 + Duration::from_secs(1),
        )
        .expect("first graph sample");
    assert_eq!(first.aux_up, 1_000);

    // A missed tick is not a repeat: the elapsed bytes were already reported, so the next
    // boundary has nothing new to add.
    let missed = sampler
        .observe(
            Some((2_000, 2_000)),
            None,
            &HashMap::new(),
            t0 + Duration::from_secs(2),
        )
        .expect("primary boundary");
    assert_eq!(missed.aux_up, 0);

    // Gone for longer than the freshness window. The return seeds a baseline and reports
    // nothing for that interval, rather than averaging the bytes of the gap.
    let returned = sampler
        .observe(
            Some((4_000, 4_000)),
            Some((9_000, 9_000)),
            &HashMap::new(),
            t0 + Duration::from_secs(4),
        )
        .expect("primary continues");
    assert_eq!(returned.aux_up, 0);

    let recovered = sampler
        .observe(
            Some((5_000, 5_000)),
            Some((10_000, 10_000)),
            &HashMap::new(),
            t0 + Duration::from_secs(5),
        )
        .expect("a full recovered interval");
    assert_eq!(recovered.aux_up, 1_000);
}

#[test]
fn the_all_scope_is_a_union_and_a_chain_does_not_count_aux_twice() {
    let rates = TrafficGraphRates {
        primary_up: 100,
        primary_down: 200,
        aux_up: 40,
        aux_down: 80,
        zapret_up: 10,
        zapret_down: 20,
    };
    assert_eq!(all_scope_rates(rates, false), (150, 300));
    // In a chain every AUX byte is carried by the Primary (`CD-03`): the two scopes still show
    // it (overlap is the point), but `All` must not add it a second time.
    assert_eq!(all_scope_rates(rates, true), (110, 220));
}

#[test]
fn a_zapret_connection_line_names_the_destination_and_skips_the_exits_own_resolver() {
    let mut item = flow(RuntimeSlot::Aux);
    item.source = Some("172.17.0.1:50000".to_owned());
    item.destination = Some("93.184.216.34:443".to_owned());
    item.host = Some("example.com".to_owned());
    item.chains = vec!["direct".to_owned()];
    item.rule = Some("final".to_owned());
    assert_eq!(
        zapret_connection_log_line(&item).as_deref(),
        Some("conn: -> example.com:443")
    );

    // The exit's DoT lookup happens before anything can be desynchronised; it is plumbing, not
    // traffic a user asked about.
    item.destination = Some("1.1.1.1:853".to_owned());
    item.host = None;
    assert!(zapret_connection_log_line(&item).is_none());
}

#[test]
fn test_selection_starts_at_cursor_and_never_includes_rows_above_it() {
    let group_id = GroupId::new();
    let first = ServerId::new();
    let cursor = ServerId::new();
    let third = ServerId::new();
    let rows = vec![
        test_summary(group_id, third, 30, "third"),
        test_summary(group_id, first, 10, "first"),
        test_summary(group_id, cursor, 20, "cursor"),
    ];

    let selected =
        test_rows_from(rows, Some(cursor), TestOrder::Original).expect("cursor must exist");
    assert_eq!(
        selected.iter().map(|row| row.id).collect::<Vec<_>>(),
        vec![cursor, third]
    );
    assert!(!selected.iter().any(|row| row.id == first));
}

#[test]
fn clash_flow_parser_maps_process_path_inbound_and_rule() {
    let raw = serde_json::json!({
        "id": "",
        "metadata": {
            "network": "tcp",
            "type": "socks/aux-socks-in-2",
            "sourceIP": "127.0.0.1",
            "sourcePort": "50123",
            "destinationIP": "1.1.1.1",
            "destinationPort": "443",
            "host": "example.com",
            "processPath": "/usr/bin/curl"
        },
        "chains": ["aux-proxy-2"],
        "rule": "final",
        "rulePayload": "proxy",
        "upload": 10,
        "download": 20
    });
    let parsed = parse_runtime_flow(&raw, RuntimeSlot::Aux);
    assert_eq!(parsed.process.as_deref(), Some("curl"));
    assert_eq!(parsed.inbound.as_deref(), Some("aux-socks-in-2"));
    assert_eq!(parsed.rule.as_deref(), Some("final:proxy"));
    assert!(!parsed.id.is_empty());
    assert_eq!(
        parsed.inbound.as_deref().and_then(parse_aux_runtime_index),
        Some(2)
    );
}

// ---------------------------------------------------------------------------------------------
// `with_primary`: Enter changes the Primary role and nothing else
// ---------------------------------------------------------------------------------------------

/// A connection in the shape `connect_primary` builds one.
fn conn(server: ServerId, port: Option<u16>, primary: bool, share_lan: bool) -> RuntimeConnection {
    RuntimeConnection {
        group_id: GroupId::new(),
        server_id: server,
        profile_id: ProfileId::new(),
        socks_port: port,
        primary,
        share_lan,
        parent_port: None,
    }
}

/// The server ids of a set, in order, so an assertion reads as the order the user sees.
fn order(conns: &[RuntimeConnection]) -> Vec<ServerId> {
    conns.iter().map(|conn| conn.server_id).collect()
}

/// The ports of a set, in order. `None` is "the coordinator will allocate one".
fn ports_of(conns: &[RuntimeConnection]) -> Vec<Option<u16>> {
    conns.iter().map(|conn| conn.socks_port).collect()
}

#[test]
fn a_runtime_owned_aux_port_does_not_need_the_zapret_lookup() {
    // A live node has already been enabled with `+` on 2081. Replacing that slot with a
    // `shift+1` request must recognize our own listener from the desired plan; the port being
    // busy is not evidence that a Zapret exit owns it.
    let applied = |port| AppliedConnection {
        server_id: ServerId::new(),
        socks_addr: std::net::SocketAddr::from(([127, 0, 0, 1], port)),
        primary: false,
        share_lan: false,
    };
    let active = applied(2081);
    let others = [applied(2082)];

    assert!(runtime_owns_applied_port(&[active], 2081));
    assert!(!runtime_owns_applied_port(&others, 2081));
}

fn only_primary_is_first(conns: &[RuntimeConnection]) {
    for (index, conn) in conns.iter().enumerate() {
        assert_eq!(
            conn.primary,
            index == 0,
            "index {index} of {conns:?} claims the wrong role"
        );
    }
}

#[test]
fn switching_the_primary_keeps_the_aux_set_and_its_ports() {
    // The reported symptom, as an invariant: the AUX servers must still be there afterwards,
    // on the ports they were on. The old body built `vec![one]`, so this failed by construction
    // — the incoming set was never read.
    let (a, b, c, incoming) = (
        ServerId::new(),
        ServerId::new(),
        ServerId::new(),
        ServerId::new(),
    );
    let before = vec![
        conn(a, Some(2080), true, false),
        conn(b, Some(2081), false, false),
        conn(c, Some(2082), false, false),
    ];
    let after = with_primary(before, conn(incoming, Some(2080), true, false));

    assert_eq!(order(&after), vec![incoming, b, c]);
    assert_eq!(
        ports_of(&after),
        vec![Some(2080), Some(2081), Some(2082)],
        "the AUX members keep their own ports; only the role port moves"
    );
    only_primary_is_first(&after);
    // The former Primary is released, so the set does not grow on a switch — which is what keeps
    // the 16-connection limit unreachable by pressing Enter repeatedly.
    assert_eq!(after.len(), 3);
}

#[test]
fn promoting_an_aux_member_releases_the_former_primary() {
    let (a, b, c) = (ServerId::new(), ServerId::new(), ServerId::new());
    let before = vec![
        conn(a, Some(2080), true, false),
        conn(b, Some(2081), false, false),
        conn(c, Some(2082), false, false),
    ];
    // `b` was an AUX member on 2081 and takes the role port; `a` is gone rather than demoted.
    let after = with_primary(before, conn(b, Some(2080), true, false));

    assert_eq!(order(&after), vec![b, c]);
    assert_eq!(ports_of(&after), vec![Some(2080), Some(2082)]);
    assert!(
        !after.iter().any(|conn| conn.server_id == a),
        "the former Primary must be released, not moved into an AUX slot: {after:?}"
    );
    assert_eq!(after.len(), 2, "promoting a member costs exactly one slot");
    only_primary_is_first(&after);
}

#[test]
fn connecting_a_new_server_keeps_the_aux_set_and_the_size() {
    let (a, b, c, incoming) = (
        ServerId::new(),
        ServerId::new(),
        ServerId::new(),
        ServerId::new(),
    );
    let before = vec![
        conn(a, Some(2080), true, false),
        conn(b, Some(2081), false, false),
        conn(c, Some(2082), false, false),
    ];
    let after = with_primary(before, conn(incoming, Some(2080), true, false));

    assert_eq!(order(&after), vec![incoming, b, c]);
    assert_eq!(after.len(), 3, "one in, one out: the set never grows");
    assert!(!after.iter().any(|conn| conn.server_id == a));
    only_primary_is_first(&after);
}

#[test]
fn making_the_current_primary_primary_again_changes_nothing() {
    let (a, b) = (ServerId::new(), ServerId::new());
    let before = vec![
        conn(a, Some(2080), true, true),
        conn(b, Some(2081), false, false),
    ];
    let after = with_primary(before, conn(a, Some(2080), true, true));

    assert_eq!(order(&after), vec![a, b]);
    assert_eq!(ports_of(&after), vec![Some(2080), Some(2081)]);
    only_primary_is_first(&after);
}

#[test]
fn the_role_port_and_lan_flag_travel_with_the_role() {
    // `connect_primary` reads both off the applied Primary and puts them on the incoming
    // connection, so the port applications are pointed at keeps working across a switch. This is
    // the same rule `toggle_aux` applies when it promotes a member.
    let (a, b, incoming) = (ServerId::new(), ServerId::new(), ServerId::new());
    let before = vec![
        conn(a, Some(2080), true, true),
        conn(b, Some(2081), false, false),
    ];
    // `incoming` carries the role's attributes; `b` is untouched and keeps its own.
    let after = with_primary(before, conn(incoming, Some(2080), true, true));

    assert_eq!(after[0].socks_port, Some(2080));
    assert!(after[0].share_lan, "the role's LAN exposure is inherited");
    assert_eq!(after[1].socks_port, Some(2081));
    assert!(
        !after[1].share_lan,
        "an AUX member's LAN setting is its own, not the Primary's"
    );
}

#[test]
fn a_switch_never_grows_the_set_past_the_connection_limit() {
    // The limit is 16 (`neko-domain/src/runtime.rs`). Under `Р2 = B` a switch is one-in-one-out,
    // so the way to reach it is `+`, never Enter — which is what makes "press Enter a lot"
    // harmless.
    let servers: Vec<ServerId> = (0..16).map(|_| ServerId::new()).collect();
    let before: Vec<RuntimeConnection> = servers
        .iter()
        .enumerate()
        .map(|(index, id)| {
            conn(
                *id,
                Some(2080 + u16::try_from(index).expect("small")),
                index == 0,
                false,
            )
        })
        .collect();
    assert_eq!(before.len(), 16);

    let mut current = before;
    for incoming in (0..8).map(|_| ServerId::new()) {
        let len_before = current.len();
        current = with_primary(current, conn(incoming, Some(2080), true, false));
        assert!(
            current.len() <= len_before,
            "a switch grew the set: {len_before} -> {}",
            current.len()
        );
        only_primary_is_first(&current);
    }
    assert_eq!(current.len(), 16);
}

#[test]
fn a_switch_from_an_empty_set_is_just_the_new_connection() {
    // The first connection of a session has no former Primary to release, and the incoming set
    // is empty rather than absent — the two must not be confused, which is why this is its own
    // case rather than the degenerate branch of another one.
    let incoming = ServerId::new();
    let after = with_primary(Vec::new(), conn(incoming, None, true, false));
    assert_eq!(order(&after), vec![incoming]);
    assert_eq!(after[0].socks_port, None);
    only_primary_is_first(&after);
}

// ── the upstream supervisor's arithmetic (`ADR-0151`) ────────────────────────────────────────

/// The retry ladder doubles and then stops. A loop that retried every tick would turn a router
/// reboot into a process-start loop; a loop that gave up would be the bug this fixes.
#[test]
fn the_upstream_retry_ladder_doubles_from_fifteen_seconds_and_caps_at_five_minutes() {
    let expected = [
        (0, 15),
        (1, 30),
        (2, 60),
        (3, 120),
        (4, 240),
        (5, 300),
        (6, 300),
        (99, 300),
    ];
    for (failed_heals, seconds) in expected {
        assert_eq!(
            upstream_heal_delay(failed_heals).as_secs(),
            seconds,
            "after {failed_heals} failed heals"
        );
    }
}

/// Two strikes, not one: a single request can fail because one endpoint is blocked while the
/// tunnel itself works, and a reconnect there is a self-inflicted outage.
#[test]
fn two_consecutive_probe_failures_are_required_before_reconnecting() {
    assert!(!upstream_strikes_reached(0));
    assert!(!upstream_strikes_reached(1));
    assert!(upstream_strikes_reached(2));
    assert!(upstream_strikes_reached(3));
}

/// A generation change is a new plan and resets every deadline and the ladder; a suspend does
/// the same. Both must make the next probe and the next heal due immediately.
#[test]
fn a_new_generation_forgets_the_probe_schedule_and_the_retry_ladder() {
    let now = Instant::now();
    let mut state = UpstreamSupervisorState::default();
    assert!(state.probe_due(now), "the first probe is immediate");
    assert!(state.heal_due(now), "the first heal is immediate");

    state.last_probe = Some(now);
    state.last_heal = Some(now);
    state.strikes = 1;
    state.failed_heals = 3;
    assert!(!state.probe_due(now));
    assert!(
        !state.heal_due(now),
        "the ladder says two minutes, not zero"
    );

    state.observe_generation(7);
    assert_eq!(state.generation, Some(7));
    assert!(state.probe_due(now));
    assert!(state.heal_due(now));
    assert_eq!(state.strikes, 0);
    assert_eq!(state.failed_heals, 0);

    state.strikes = 2;
    state.failed_heals = 4;
    state.reset();
    assert_eq!(state.generation, None);
    assert_eq!(state.strikes, 0);
    assert_eq!(state.failed_heals, 0);
    assert!(state.probe_due(now));
}

/// An AUX-only plan is valid and must not be read as a dead Primary: restarting it every
/// backoff tick would bump the generation and restart the AUX for no reason.
#[test]
fn only_a_plan_with_a_primary_is_supervised() {
    let mut desired = DesiredRuntime {
        generation: 1,
        profile_id: ProfileId::new(),
        socks_enabled: true,
        tun_enabled: false,
        tun_aux_port: None,
        connections: vec![runtime_conn(ServerId::new(), false)],
        chain: None,
    };
    assert!(!upstream_is_supervised(&desired), "AUX-only");
    desired
        .connections
        .push(runtime_conn(ServerId::new(), true));
    assert!(upstream_is_supervised(&desired));
    desired.socks_enabled = false;
    assert!(!upstream_is_supervised(&desired), "stopped");
    desired.socks_enabled = true;
    desired.connections.clear();
    assert!(!upstream_is_supervised(&desired), "disconnected");
}

/// The Primary is found by its role, not by its position: AUX ordering is not a contract and a
/// supervisor that assumed index 0 would probe somebody else's port.
#[test]
fn the_applied_primary_is_found_by_role_not_by_position() {
    let primary = ServerId::new();
    let aux = ServerId::new();
    let connection = |server_id, primary: bool| AppliedConnection {
        server_id,
        socks_addr: "127.0.0.1:2080".parse().expect("a literal address"),
        primary,
        share_lan: false,
    };
    let snapshot = RuntimeSnapshot {
        desired: None,
        applied: neko_domain::AppliedRuntime {
            connections: vec![connection(aux, false), connection(primary, true)],
            ..neko_domain::AppliedRuntime::default()
        },
        observed: neko_domain::ObservedRuntime::default(),
        chain: neko_domain::ChainSnapshot::default(),
    };
    assert_eq!(
        applied_primary(&snapshot).map(|found| found.server_id),
        Some(primary)
    );

    let without_primary = RuntimeSnapshot {
        applied: neko_domain::AppliedRuntime {
            connections: vec![connection(aux, false)],
            ..neko_domain::AppliedRuntime::default()
        },
        ..snapshot
    };
    assert!(applied_primary(&without_primary).is_none());
}
