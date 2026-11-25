// Tests extracted from `crates/neko-tui/src/state.rs` (lines 3800-4437) without changes.
// `use super::...` in this file still names the same parent module as before.

use super::*;
use neko_control::{ZapretExitRow, ZapretExitStatus};
use neko_domain::{ZapretEngineSnapshot, ZapretEngineStatus};

/// A state whose raw tier is armed: on, verified, and steering nothing.
fn armed(mut state: UiState) -> UiState {
    state.zapret = ZapretEngineSnapshot {
        status: ZapretEngineStatus::Armed,
        ..ZapretEngineSnapshot::default()
    };
    state
}

/// A TUN connection up — both halves of `tun_active()`: the primary slot running with a
/// connection marked primary, and the TUN slot observed ready. A slot counts as ready only when
/// it is both `applied` and `observed` (see `runtime_slot_ready`), so both are set.
fn tun_up() -> RuntimeSnapshot {
    let mut runtime = RuntimeSnapshot::default();
    runtime.applied.slots.primary = RuntimeStatus::Running;
    runtime.applied.slots.tun = RuntimeStatus::Running;
    runtime.applied.connections.push(AppliedConnection {
        server_id: ServerId::new(),
        socks_addr: "127.0.0.1:2080".parse().expect("a literal address"),
        primary: true,
        share_lan: false,
    });
    for slot in [RuntimeSlot::Primary, RuntimeSlot::Tun] {
        runtime.observed.slots.push(neko_domain::ObservedSlot {
            slot,
            pid: Some(42),
            ready: true,
        });
    }
    runtime
}

/// `ADR-0169`: a TUN riding an AUX channel is **up** with no Primary at all.
///
/// This is the state `tun_active` used to refuse — it required `primary_active()` — and the
/// refusal was right until the TUN could exit through an AUX channel. The predicate now asks
/// "is the plane up *and* is the thing it dials up", which for an AUX TUN is the channel, not
/// the Primary.
#[test]
fn an_aux_tun_is_active_without_a_primary() {
    let mut state = test_state();
    let server = ServerId::new();
    let mut runtime = RuntimeSnapshot::default();
    runtime.applied.slots.tun = RuntimeStatus::Running;
    runtime.applied.slots.aux = RuntimeStatus::Running;
    runtime.applied.connections.push(AppliedConnection {
        server_id: server,
        socks_addr: "127.0.0.1:2083".parse().expect("a literal address"),
        primary: false,
        share_lan: false,
    });
    runtime.observed.slots.push(neko_domain::ObservedSlot {
        slot: RuntimeSlot::Tun,
        pid: Some(7),
        ready: true,
    });
    runtime.desired = Some(neko_domain::DesiredRuntime {
        generation: 1,
        profile_id: ProfileId::new(),
        socks_enabled: true,
        tun_enabled: true,
        tun_aux_port: Some(2083),
        connections: vec![neko_domain::RuntimeConnection {
            group_id: GroupId::new(),
            server_id: server,
            profile_id: ProfileId::new(),
            socks_port: Some(2083),
            primary: false,
            share_lan: false,
            parent_port: None,
        }],
        chain: None,
    });
    state.runtime = runtime;

    assert!(!state.primary_active(), "the premise: no Primary role");
    assert!(state.tun_active(), "an AUX TUN is a live plane");
    assert_eq!(state.tun_aux_target(), Some(2083));
    assert_eq!(
        state.tun_carrier().map(|connection| connection.server_id),
        Some(server),
        "the `m` window must be able to name the channel"
    );
}

/// The Primary half is unchanged: a Primary TUN still reports the Primary as its carrier.
#[test]
fn a_primary_tun_still_names_the_primary() {
    let mut state = test_state();
    let runtime = tun_up();
    let primary = runtime.applied.connections[0].server_id;
    state.runtime = runtime;

    assert!(state.tun_active());
    assert_eq!(state.tun_aux_target(), None);
    assert_eq!(
        state.tun_carrier().map(|connection| connection.server_id),
        Some(primary)
    );
}

/// An armed tier is **on** for the group and the toggle, and **off** for the header's "is
/// anything steering" question, the toggle's stop predicate and the quit path.
#[test]
fn an_armed_tier_shows_the_group_without_holding_the_path() {
    let state = armed(test_state());

    // On: the tier is enabled, so the virtual entry is in the navigation order — with no real
    // group at all, which is the whole point of it being a view rather than a row.
    assert!(state.zapret_enabled());
    assert!(state.zapret_entry_present());
    assert_eq!(
        state.group_count(),
        1,
        "the virtual entry, and no real group"
    );

    // Off: nothing is steering, so the header does not claim traffic, `z` arms rather than
    // stops, and a quit has no plane of this process's own to tear down.
    assert!(!state.zapret_active());
    assert!(!state.zapret_plane_held());
    assert!(!state.zapret_strategy_steering());
    assert!(!state.runtime_owns_live_plane());
}

/// Hiding a live tier is a session fact, not an off switch (`ADR-0252`).
///
/// The reported defect was the opposite reading: `w` put a live WARP group away and nothing
/// said the connections were still up, so the group became unfindable. The virtual entry has
/// the same two operations, and the flag must leave every liveness answer untouched.
#[test]
fn hiding_a_live_tier_keeps_it_on_and_leaves_the_walk() {
    let mut state = armed(test_state());
    state.set_zapret_hidden(true);

    assert!(
        !state.zapret_entry_present(),
        "the entry is out of the walk"
    );
    assert_eq!(state.group_count(), 0, "and the bar agrees");
    assert!(
        state.zapret_enabled() && !state.zapret_active(),
        "hiding is not stopping: the tier is still armed"
    );
    assert_eq!(state.zapret_control(), ZapretControl::Armed);

    // A refresh in the same session must not undo the hide, exactly like `warp_hidden`.
    state.reconcile_zapret_view();
    assert!(state.zapret_hidden);

    // The tier leaving the order on its own releases the hide, so the next arm shows the entry.
    state.zapret = ZapretEngineSnapshot::default();
    state.reconcile_zapret_view();
    assert!(!state.zapret_hidden);
    assert!(!state.zapret_entry_present());
}

/// `ADR-0160`: a failed start is a **result**, not an off switch. The engine watch publishes
/// `Failed` when the last attempt failed, and the virtual group must stay in the walk — the
/// reported defect was the group vanishing as if `z` had been pressed, taking the rows the user
/// needed to retry with it. The narrower predicates keep the key honest: `zapret_enabled` is
/// false and the group's own `z` handler still arms rather than stops, so `z` retries.
#[test]
fn a_failed_start_keeps_the_group_without_claiming_the_tier_is_on() {
    let mut state = armed(test_state());
    state.zapret = ZapretEngineSnapshot {
        status: ZapretEngineStatus::Failed,
        last_error: Some("the exit started and stopped".to_owned()),
        ..ZapretEngineSnapshot::default()
    };
    assert!(
        !state.zapret_enabled(),
        "a failed start did not leave a tier to stop"
    );
    assert!(
        state.zapret_entry_present(),
        "but the only route to the strategies must not disappear"
    );
    assert_eq!(state.group_count(), 1);
    assert_eq!(state.zapret_control(), ZapretControl::Off);
    state.zapret_view = true;
    assert_eq!(
        state.current_group_ref(),
        Some(GroupRef::Zapret),
        "the view the failure came from stays current, so the user can retry in place"
    );

    // `Starting`/`Stopping` are not on either, but the group does not blink through a transition.
    for status in [ZapretEngineStatus::Starting, ZapretEngineStatus::Stopping] {
        state.zapret.status = status;
        assert!(
            state.zapret_entry_present(),
            "{status:?}: a transition is not `Idle`"
        );
    }
    state.zapret.status = ZapretEngineStatus::Idle;
    assert!(
        !state.zapret_entry_present(),
        "an idle tier has no group: that is the one state `z`-off produces"
    );
}

/// A TUN connection and an armed raw tier, up at the same time.
///
/// This is the coexistence the container placement made possible, and it is the state the user
/// reported as "the strategies disappeared from the virtual group": before this iteration `t`
/// stopped the raw tier on its way up, so the virtual group left the navigation order and took
/// the strategies with it. The two planes are independent now, and the property under test is
/// that **nothing about TUN changes any of the tier's answers**.
#[test]
fn a_tun_connection_and_an_armed_tier_coexist() {
    let mut state = armed(test_state());
    state.runtime = tun_up();
    assert!(state.tun_active(), "the premise: TUN really is up");

    assert!(state.zapret_enabled());
    assert!(
        state.zapret_entry_present(),
        "the virtual group survives TUN coming up"
    );
    assert_eq!(
        state.group_count(),
        1,
        "the virtual entry, and no real group"
    );

    // On but steering nothing: the header paints blue rather than purple, and `z` would arm
    // rather than stop. A tier that TUN had switched off could not answer either way.
    assert_eq!(state.zapret_control(), ZapretControl::Armed);
    assert!(!state.zapret_strategy_steering());
    assert!(!state.zapret_plane_held());
}

/// Entering the armed view makes the virtual entry the *current* one — the state a user is in
/// immediately after `z`, which is the moment they are about to pick a strategy.
#[test]
fn the_armed_entry_is_the_current_one_once_the_view_is_entered() {
    let mut state = armed(test_state());
    assert_eq!(state.current_group_ref(), None, "nothing is selected yet");
    state.zapret_view = true;
    assert_eq!(state.current_group_ref(), Some(GroupRef::Zapret));
}

/// The `m` window's lookup: a strategy is found by the exit that **names** it, and only when
/// that exit publishes a port.
///
/// The port-less and strategy-less rows are the two halves that are easy to get wrong. A
/// container carrying no port label is a real state (`ZapretExitRow::host_port` is an `Option`
/// for exactly this), and reporting it as a reachable port would send the user to a socket
/// nothing is listening on; a row with a port but no strategy belongs to no row in the table, so
/// no strategy may match it.
#[test]
fn a_strategy_is_located_by_the_exit_that_names_it() {
    let row = |strategy: Option<&str>, port: Option<u16>| {
        let number = port.unwrap_or(0);
        ZapretExitRow {
            name: format!("nekotui-zapret-exit-{number}"),
            host_port: port,
            strategy: strategy.map(str::to_owned),
            engine: Some(neko_control::EngineFamily::Nfqws1),
            share_lan: false,
            running: port.is_some(),
            probe: false,
            state: "Up 2 minutes".to_owned(),
            lan_endpoint: None,
            lan_error: None,
        }
    };
    let mut state = test_state();
    assert_eq!(
        state.zapret_exit_port("general", neko_control::EngineFamily::Nfqws1),
        None,
        "nothing has been read yet, which is not the same as an empty list"
    );

    state.zapret_exits = Some(ZapretExitStatus {
        runtime: Some("docker".to_owned()),
        daemon: true,
        image: "nekotui-zapret-exit".to_owned(),
        image_present: true,
        exits: vec![
            row(Some("general"), Some(2081)),
            row(Some("alt9"), None),
            row(None, Some(2083)),
        ],
        guidance: None,
    });

    assert_eq!(
        state.zapret_exit_port("general", neko_control::EngineFamily::Nfqws1),
        Some(2081)
    );
    assert_eq!(
        state.zapret_exit_port("alt9", neko_control::EngineFamily::Nfqws1),
        None,
        "an exit with no port label names no reachable port"
    );
    assert_eq!(
        state.zapret_exit_port("nothing", neko_control::EngineFamily::Nfqws1),
        None
    );
}

/// An exit list that reports `exits`, with the router either able to serve or not.
fn exits(ready: bool, rows: Vec<ZapretExitRow>) -> ZapretExitStatus {
    ZapretExitStatus {
        runtime: ready.then(|| "docker".to_owned()),
        daemon: ready,
        image: "nekotui-zapret-exit".to_owned(),
        image_present: ready,
        exits: rows,
        guidance: (!ready).then(|| "install a container runtime".to_owned()),
    }
}

fn exit_row(strategy: Option<&str>, port: Option<u16>, running: bool) -> ZapretExitRow {
    ZapretExitRow {
        name: format!("nekotui-zapret-exit-{}", port.unwrap_or(0)),
        host_port: port,
        strategy: strategy.map(str::to_owned),
        engine: Some(neko_control::EngineFamily::Nfqws1),
        share_lan: false,
        running,
        probe: false,
        state: if running {
            "Up 2 minutes".to_owned()
        } else {
            "Exited (0)".to_owned()
        },
        lan_endpoint: None,
        lan_error: None,
    }
}

/// A **running probe** exit: the instrument a measurement starts, which is not a channel.
///
/// Built by flipping the one field [`exit_row`] leaves at `false`, so a test that compares the
/// two is comparing nothing else.
fn probe_row(strategy: &str, port: u16) -> ZapretExitRow {
    ZapretExitRow {
        probe: true,
        ..exit_row(Some(strategy), Some(port), true)
    }
}

/// A measurement's instrument claims nothing the user did not establish.
///
/// This is the report that opened the fix. A sweep's exit is a `Running` container running a
/// strategy and publishing a port — identical to a channel in every field a reader could
/// otherwise check — so the `C` column drew `-` on a strategy that was merely *being measured*,
/// the row was painted green, and the header went purple over a tier that was steering nothing.
/// The role label is the only thing that distinguishes the two containers, and these five readers
/// are every place it has to be honoured.
#[test]
fn a_probe_exit_claims_nothing_the_user_did_not_establish() {
    let mut state = armed(test_state());
    state.zapret_exits = Some(exits(true, vec![probe_row("general", 2081)]));
    assert_eq!(
        state.zapret_exit_marker("general", neko_control::EngineFamily::Nfqws1),
        " "
    );
    assert!(!state.zapret_exit_connected("general", neko_control::EngineFamily::Nfqws1));
    assert!(!state.zapret_exit_shared("general", neko_control::EngineFamily::Nfqws1));
    assert_eq!(
        state.zapret_exit_port("general", neko_control::EngineFamily::Nfqws1),
        None
    );
    assert!(
        !state.zapret_strategy_steering(),
        "a measurement must not be reported as traffic"
    );
    assert_eq!(state.zapret_control(), ZapretControl::Armed);

    // The same container carrying the user's role is a channel, in every one of those readers.
    // Without this half the test would pass for a predicate that had simply stopped working.
    state.zapret_exits = Some(exits(
        true,
        vec![exit_row(Some("general"), Some(2081), true)],
    ));
    assert_eq!(
        state.zapret_exit_marker("general", neko_control::EngineFamily::Nfqws1),
        "-"
    );
    assert!(state.zapret_exit_connected("general", neko_control::EngineFamily::Nfqws1));
    assert_eq!(
        state.zapret_exit_port("general", neko_control::EngineFamily::Nfqws1),
        Some(2081)
    );
    assert!(state.zapret_strategy_steering());
    assert_eq!(state.zapret_control(), ZapretControl::Active);
}

/// `ADR-0086`/`ADR-0088`: one strategy name, two engines, two containers — and the `C` column
/// answers for the row the user is on.
///
/// `general ALT11 [flowseal]` is a real pair: the imported `z1` corpus and the vendored `z2` pack
/// both publish it, deliberately. A lookup by name alone would report the `z2` channel on the
/// `z1` row — a green row and a port for a strategy that has no exit at all.
#[test]
fn a_same_named_exit_on_the_other_engine_is_not_this_rows_channel() {
    let mut state = armed(test_state());
    let mut z2 = exit_row(Some("general ALT11 [flowseal]"), Some(2082), true);
    z2.engine = Some(neko_control::EngineFamily::Nfqws2);
    let mut z1 = exit_row(Some("general ALT11 [flowseal]"), Some(2081), true);
    z1.engine = Some(neko_control::EngineFamily::Nfqws1);
    state.zapret_exits = Some(exits(true, vec![z2, z1]));

    assert_eq!(
        state.zapret_exit_marker(
            "general ALT11 [flowseal]",
            neko_control::EngineFamily::Nfqws1
        ),
        "-"
    );
    assert_eq!(
        state.zapret_exit_port(
            "general ALT11 [flowseal]",
            neko_control::EngineFamily::Nfqws1
        ),
        Some(2081),
        "the z1 row reads the z1 container, not whichever was listed first"
    );
    assert_eq!(
        state.zapret_exit_port(
            "general ALT11 [flowseal]",
            neko_control::EngineFamily::Nfqws2
        ),
        Some(2082)
    );
}

/// A container with no engine label is not matched to either engine's row.
///
/// It was started by a build before the label existed, so its engine is unknown — and a reader
/// that treated unknown as "the one I meant" is the defect this pair of tests exists to keep out.
#[test]
fn an_exit_with_no_engine_label_matches_no_row() {
    let mut state = armed(test_state());
    let mut unlabelled = exit_row(Some("general"), Some(2081), true);
    unlabelled.engine = None;
    state.zapret_exits = Some(exits(true, vec![unlabelled]));

    for engine in [
        neko_control::EngineFamily::Nfqws1,
        neko_control::EngineFamily::Nfqws2,
    ] {
        assert_eq!(state.zapret_exit_port("general", engine), None);
        assert_eq!(state.zapret_exit_marker("general", engine), " ");
        assert!(!state.zapret_exit_connected("general", engine));
    }
}

/// The header's four states, which is the whole of what the `z` control's colour means.
///
/// The case that motivated the split is the last one: a tier whose **engine row still says
/// `Running`** while every exit has been stopped. The row is a last write rather than a live
/// report — `exit_down` does not rewrite it — so a colour derived from it would stay purple over
/// a tier that is steering nothing, which is exactly the claim this control exists to stop
/// telling. The live exit list is what the header reads instead.
#[test]
fn the_zapret_control_separates_the_tier_from_the_traffic() {
    let mut state = test_state();
    assert_eq!(
        state.zapret_control(),
        ZapretControl::Off,
        "the tier is off"
    );

    // Armed, and the router has not been asked yet: blue. Availability that is unknown must not
    // paint a red alarm — the check is what turns it red.
    state.zapret = armed(test_state()).zapret;
    assert_eq!(state.zapret_control(), ZapretControl::Armed);

    // The router answered "no". Red, and it outranks the other two on-states: a router that has
    // gone away takes any running exit with it, so this is the fact the user has to act on.
    state.zapret_exits = Some(exits(false, Vec::new()));
    assert_eq!(state.zapret_control(), ZapretControl::Lost);

    // The router is back and still nothing is steering: blue again, not purple.
    state.zapret_exits = Some(exits(true, Vec::new()));
    assert_eq!(state.zapret_control(), ZapretControl::Armed);

    // One exit up and publishing: purple.
    state.zapret_exits = Some(exits(
        true,
        vec![exit_row(Some("general"), Some(2081), true)],
    ));
    assert_eq!(state.zapret_control(), ZapretControl::Active);

    // A container that exists but is not running is not a channel, so it is not traffic: blue.
    state.zapret_exits = Some(exits(true, vec![exit_row(Some("general"), None, false)]));
    assert_eq!(state.zapret_control(), ZapretControl::Armed);

    // The reported lie: the engine row still says `Running` with a strategy id, and no exit is
    // serving it. The tier is on, so the group stays — but the control is blue, not purple.
    state.zapret = ZapretEngineSnapshot {
        status: ZapretEngineStatus::Running,
        active_strategy_id: Some(neko_domain::ZapretStrategyId::new()),
        ..ZapretEngineSnapshot::default()
    };
    state.zapret_exits = Some(exits(true, Vec::new()));
    assert!(state.zapret_enabled(), "the tier is still on");
    assert!(
        state.zapret_active(),
        "the stale row is what `active` reads"
    );
    assert_eq!(
        state.zapret_control(),
        ZapretControl::Armed,
        "and the header must not repeat the row's claim"
    );
}

/// One failed probe is not a verdict, and three are.
///
/// This is the reported defect, in the smallest form that has one: the `m` window printed the
/// install recipes for a couple of seconds on a machine whose container router never moved. Every
/// step below is one probe of that machine.
#[test]
fn one_failed_probe_is_not_a_verdict_and_three_are() {
    let mut state = armed(test_state());
    assert_eq!(
        state.zapret_router_available(),
        None,
        "a session that has not asked claims nothing"
    );
    assert_eq!(state.zapret_control(), ZapretControl::Armed);

    // The first refusal. Nothing is adopted and nothing is claimed: the screen does not move.
    let verdict = state.record_router_probe(RouterProbe::Answered(exits(false, Vec::new())));
    assert_eq!(verdict, RouterVerdict::InDoubt { strikes: 1 });
    assert!(
        state.zapret_exits.is_none(),
        "an uncorroborated refusal is not adopted, so the window keeps whatever it had"
    );
    assert_eq!(state.zapret_router_available(), None);
    assert_eq!(
        state.zapret_control(),
        ZapretControl::Armed,
        "one bad reading must not paint a red alarm"
    );

    // The second. Still nothing.
    let verdict = state.record_router_probe(RouterProbe::Answered(exits(false, Vec::new())));
    assert_eq!(verdict, RouterVerdict::InDoubt { strikes: 2 });
    assert_eq!(state.zapret_control(), ZapretControl::Armed);

    // The third is the verdict, and the transition is what raises the warning.
    let verdict = state.record_router_probe(RouterProbe::Answered(exits(false, Vec::new())));
    assert_eq!(
        verdict,
        RouterVerdict::Unavailable {
            strikes: ROUTER_UNAVAILABLE_STRIKES
        }
    );
    assert!(verdict.turned_unavailable());
    assert_eq!(state.zapret_router_available(), Some(false));
    assert_eq!(state.zapret_control(), ZapretControl::Lost);

    // A fourth is the state, not the transition: a warning must not re-raise itself every cadence.
    let verdict = state.record_router_probe(RouterProbe::Answered(exits(false, Vec::new())));
    assert!(
        !verdict.turned_unavailable(),
        "only the strike that crosses the threshold is a transition"
    );
    assert_eq!(state.zapret_control(), ZapretControl::Lost);
}

/// A probe that came back healthy clears the count, so a router that flaps is reported as serving.
///
/// The count is "consecutive" in the strict sense, and this is why: the machine the report came
/// from was never down, so the only way an unrelated pair of failures could ever add up to a
/// verdict is if the count survived good news.
#[test]
fn a_healthy_probe_clears_the_count() {
    let mut state = armed(test_state());
    state.record_router_probe(RouterProbe::Answered(exits(false, Vec::new())));
    state.record_router_probe(RouterProbe::Answered(exits(false, Vec::new())));
    assert_eq!(state.zapret_router_strikes, 2);

    let verdict = state.record_router_probe(RouterProbe::Answered(exits(true, Vec::new())));
    assert_eq!(verdict, RouterVerdict::Ready);
    assert_eq!(state.zapret_router_strikes, 0);
    assert_eq!(state.zapret_router_available(), Some(true));
    assert_eq!(state.zapret_control(), ZapretControl::Armed);

    // And the count really did restart: one more refusal is a doubt again, not a verdict.
    let verdict = state.record_router_probe(RouterProbe::Answered(exits(false, Vec::new())));
    assert_eq!(verdict, RouterVerdict::InDoubt { strikes: 1 });
    assert_eq!(state.zapret_control(), ZapretControl::Armed);
}

/// A silence counts like a refusal, and the list it could not read stays on screen.
///
/// The two halves are the ones a `bool` could not carry. A timeout has no facts to adopt, so the
/// last corroborated list survives it — which is what makes the `m` window's rows a *last report*
/// rather than a live one — and it still has to be able to conclude, because a wedged daemon that
/// never answers is exactly the router a user cannot start a strategy with.
#[test]
fn a_silence_counts_like_a_refusal_and_keeps_the_last_list() {
    let mut state = armed(test_state());
    state.record_router_probe(RouterProbe::Answered(exits(
        true,
        vec![exit_row(Some("general"), Some(2081), true)],
    )));
    assert_eq!(
        state.zapret_exit_port("general", neko_control::EngineFamily::Nfqws1),
        Some(2081)
    );

    for strike in 1..ROUTER_UNAVAILABLE_STRIKES {
        let verdict = state.record_router_probe(RouterProbe::Silent);
        assert_eq!(verdict, RouterVerdict::InDoubt { strikes: strike });
        assert_eq!(
            state.zapret_exit_port("general", neko_control::EngineFamily::Nfqws1),
            Some(2081),
            "a read that did not happen cannot delete a row"
        );
        assert_eq!(state.zapret_control(), ZapretControl::Active);
    }

    let verdict = state.record_router_probe(RouterProbe::Silent);
    assert!(verdict.turned_unavailable());
    assert_eq!(
        state.zapret_exit_port("general", neko_control::EngineFamily::Nfqws1),
        Some(2081),
        "even the verdict keeps the last report — the window labels it rather than erasing it"
    );
    assert_eq!(state.zapret_router_available(), Some(false));
    assert_eq!(state.zapret_control(), ZapretControl::Lost);
}
