// Tests extracted from `crates/neko-tui/src/state.rs` (lines 4885-5302) without changes.
// `use super::...` in this file still names the same parent module as before.

use super::*;
use neko_domain::GroupKind;

fn with_groups(count: usize) -> UiState {
    let mut state = test_state();
    state.groups = (0..count)
        .map(|index| GroupSummary {
            id: GroupId::new(),
            name: format!("g{index}"),
            kind: GroupKind::Manual,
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
        })
        .collect();
    state.status.current_group_id = state.groups.first().map(|group| group.id);
    state
}

/// A state whose raw tier is live, which is what puts the virtual entry in the order.
fn live(mut state: UiState) -> UiState {
    state.zapret.status = ZapretEngineStatus::Running;
    state
}

/// The navigation order is `[Zapret] + groups` while the plane is live, and the two directions
/// agree about it.
#[test]
fn the_navigation_order_is_virtual_first_then_every_real_group() {
    let state = live(with_groups(3));
    assert_eq!(
        state.group_count(),
        4,
        "one virtual entry plus three real ones"
    );
    assert_eq!(state.group_ref_at(0), Some(GroupRef::Zapret));
    assert_eq!(state.group_ref_at(1), Some(GroupRef::Real(0)));
    assert_eq!(state.group_ref_at(3), Some(GroupRef::Real(2)));
    assert_eq!(state.group_ref_at(4), None, "past the end");
    for position in 0..state.group_count() {
        let reference = state.group_ref_at(position).expect("in range");
        assert_eq!(state.group_ref_position(reference), Some(position));
    }
}

/// With the plane down the virtual entry is *not* in the order — §4's rule, restored by
/// ADR-0037 — and every real group keeps its own position.
#[test]
fn the_virtual_entry_is_absent_while_the_plane_is_down() {
    let state = with_groups(3);
    assert!(!state.zapret_entry_present());
    assert_eq!(state.group_count(), 3, "three real groups, no virtual one");
    assert_eq!(state.group_ref_at(0), Some(GroupRef::Real(0)));
    assert_eq!(state.group_ref_at(2), Some(GroupRef::Real(2)));
    assert_eq!(state.group_ref_at(3), None, "past the end");
    for position in 0..state.group_count() {
        let reference = state.group_ref_at(position).expect("in range");
        assert_eq!(state.group_ref_position(reference), Some(position));
    }
}

/// The virtual entry exists whether or not any real group does — that is the whole point of it
/// being a view rather than a row.
#[test]
fn the_virtual_entry_survives_a_catalog_with_no_groups() {
    let state = live(with_groups(0));
    assert_eq!(state.group_count(), 1);
    assert_eq!(state.group_ref_at(0), Some(GroupRef::Zapret));
    assert_eq!(state.group_ref_at(1), None);
    assert_eq!(state.current_group_ref(), None, "nothing is selected yet");
}

/// The current entry follows the view flag, not `current_group_id` — and only while the entry is
/// actually in the order, so the bar can never name a group that is not there.
#[test]
fn the_current_entry_reports_the_view_before_the_persisted_group() {
    let mut state = live(with_groups(2));
    assert_eq!(state.current_group_ref(), Some(GroupRef::Real(0)));
    state.zapret_view = true;
    assert_eq!(state.current_group_ref(), Some(GroupRef::Zapret));
    assert_eq!(state.group_ref_position(GroupRef::Zapret), Some(0));

    state.zapret.status = ZapretEngineStatus::Idle;
    assert_eq!(
        state.current_group_ref(),
        Some(GroupRef::Real(0)),
        "the view flag alone does not name an entry that is not in the order"
    );
}

/// `z`-off leaves the view, and leaving it is the whole of the focus handoff: the view never
/// touched `current_group_id`, so the bar and the table return to the real group that was
/// already selected.
#[test]
fn stopping_the_plane_leaves_the_view_and_keeps_the_persisted_group() {
    let mut state = live(with_groups(2));
    let selected = state.status.current_group_id;
    state.zapret_view = true;

    state.zapret.status = ZapretEngineStatus::Idle;
    assert!(state.reconcile_zapret_view(), "the view was left");
    assert!(!state.zapret_view);
    assert_eq!(state.status.current_group_id, selected);
    assert_eq!(state.current_group_ref(), Some(GroupRef::Real(0)));
    assert!(
        !state.reconcile_zapret_view(),
        "a second pass changes nothing"
    );
}

/// The marker's authority is the engine, not the catalog's persisted row: a catalog that still
/// says `active` while the plane is down must not name a running strategy.
#[test]
fn the_running_strategy_comes_from_the_engine_not_the_catalog() {
    let mut state = test_state();
    state.zapret_catalog = test_zapret_catalog(&[("first", true)]);
    let id = state.zapret_strategies()[0].id;
    assert_eq!(
        state.zapret_running_strategy(),
        None,
        "the catalog's `active` flag is not proof that anything runs"
    );

    state.zapret.status = ZapretEngineStatus::Running;
    state.zapret.active_strategy_id = Some(id);
    assert_eq!(state.zapret_running_strategy(), Some(id));

    state.zapret.status = ZapretEngineStatus::Idle;
    assert_eq!(state.zapret_running_strategy(), None);
}

/// The toggle's strategy comes from the view's cursor while the view is current, and from the
/// persisted choice outside it.
#[test]
fn the_toggle_selector_follows_the_cursor_only_inside_the_view() {
    let mut state = live(test_state());
    state.zapret_catalog = test_zapret_catalog(&[("first", true), ("second", false)]);
    let ids: Vec<String> = state
        .zapret_strategies()
        .iter()
        .map(|strategy| strategy.id.to_string())
        .collect();
    assert_eq!(
        state.active_zapret_selector().as_deref(),
        Some(ids[0].as_str()),
        "outside the view the row the engine reports as active is the only answer"
    );

    state.zapret_view = true;
    state.zapret_cursor = Some(state.zapret_strategies()[1].id);
    assert_eq!(
        state.active_zapret_selector().as_deref(),
        Some(ids[1].as_str()),
        "inside the view the cursor wins"
    );

    // A cursor left pointing at a strategy that has since been imported over is ignored rather
    // than handed to the engine as a selector.
    state.zapret_cursor = Some(neko_domain::ZapretStrategyId::new());
    assert_eq!(
        state.active_zapret_selector().as_deref(),
        Some(ids[0].as_str()),
        "a stale cursor falls back to the row the engine reports"
    );

    state.zapret_view = false;
    state.zapret_cursor = Some(state.zapret_strategies()[1].id);
    assert_eq!(
        state.active_zapret_selector().as_deref(),
        Some(ids[0].as_str()),
        "outside the view the cursor is not a selection"
    );
}

/// `z`-on no longer resurrects a strategy the user did not just name.
///
/// This is a reversal of ADR-0040's remembering half, and the reason is the container exit: an
/// exit is a per-strategy traffic path, so a plane that picks a strategy on the user's behalf
/// picks a path on their behalf. The remembered rung was the worst case, because it re-armed the
/// previous session's choice at the moment the user was least likely to be thinking about it —
/// and the first-row fallback was worse still, since it is not a choice at all.
#[test]
fn the_toggle_no_longer_resurrects_a_strategy_nobody_named() {
    let mut state = test_state();
    // Neither row is `active`: this is the state `disable` leaves behind, which is exactly when
    // the removed rungs used to supply an answer.
    state.zapret_catalog = test_zapret_catalog(&[("first", false), ("second", false)]);
    let ids: Vec<neko_domain::ZapretStrategyId> = state
        .zapret_strategies()
        .iter()
        .map(|strategy| strategy.id)
        .collect();

    assert_eq!(
        state.active_zapret_selector(),
        None,
        "nothing named and nothing active: no strategy is activated by default"
    );

    state.zapret.last_strategy_id = Some(ids[1]);
    assert_eq!(
        state.active_zapret_selector(),
        None,
        "the remembered strategy is no longer a rung, even when it still exists"
    );

    // Naming one — which is what moving the cursor in the view does — is the whole mechanism.
    state.zapret_view = true;
    state.zapret_cursor = Some(ids[1]);
    assert_eq!(
        state.active_zapret_selector().as_deref(),
        Some(ids[1].to_string().as_str()),
        "an explicit selection is still honoured"
    );
}

/// An empty catalog is a legitimate state the toggle reports instead of guessing.
#[test]
fn an_empty_catalog_has_no_selector() {
    let mut state = live(test_state());
    state.zapret_view = true;
    assert_eq!(state.active_zapret_selector(), None);
    assert_eq!(state.zapret_cursor_pos(), None);
}

/// A row in the `m` window reads the local port out of the exit list, by strategy name.
///
/// Three things are pinned here, and each is a way the row could lie. The name is what matches,
/// because that is what an exit carries in its label. A row with no published port is not a port
/// — `host_port` is optional in the carrier's own record, and returning `0` or the container's
/// internal 1080 would print a number an application cannot reach. And "not read yet" is not
/// "none": a session that never opened the window must not claim a strategy is off.
#[test]
fn a_strategy_is_located_by_the_exit_that_names_it() {
    let mut state = test_state();
    assert_eq!(
        state.zapret_exit_port("alt9", neko_control::EngineFamily::Nfqws1),
        None,
        "nothing has been read, so nothing is claimed"
    );

    state.zapret_exits = Some(neko_control::ZapretExitStatus {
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
            // A container whose port label is missing: it exists, but it names no port, so it
            // must not answer the question.
            neko_control::ZapretExitRow {
                name: "nekotui-zapret-exit-2082".into(),
                host_port: None,
                strategy: Some("alt11".into()),
                engine: Some(neko_control::EngineFamily::Nfqws1),
                share_lan: false,
                running: false,
                probe: false,
                state: "exited".into(),
                lan_endpoint: None,
                lan_error: None,
            },
            // A running probe on a third port. It has a strategy name and a published port and
            // is the *only* row that would otherwise answer for `alt12`, so the reader must skip
            // it rather than hand the `m` window a port that stops existing in a few seconds.
            neko_control::ZapretExitRow {
                name: "nekotui-zapret-exit-2083".into(),
                host_port: Some(2083),
                strategy: Some("alt12".into()),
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
    });

    assert_eq!(
        state.zapret_exit_port("alt9", neko_control::EngineFamily::Nfqws1),
        Some(2081)
    );
    assert_eq!(
        state.zapret_exit_port("alt11", neko_control::EngineFamily::Nfqws1),
        None,
        "a row with no published port cannot be reached by an application"
    );
    assert_eq!(
        state.zapret_exit_port("alt12", neko_control::EngineFamily::Nfqws1),
        None,
        "a probe's port is not a port the user can be pointed at"
    );
    assert_eq!(
        state.zapret_exit_port("never-imported", neko_control::EngineFamily::Nfqws1),
        None
    );
}

/// A sweep observation writes the verdict and the numbers in one go, and an observation that
/// arrives after a newer one is dropped rather than allowed to move the row backwards.
#[test]
fn a_strategy_patch_writes_the_verdict_and_the_degree_together() {
    let mut state = test_state();
    state.zapret_catalog = test_zapret_catalog(&[("first", false)]);
    let id = state.zapret_strategies()[0].id;
    let degree = ZapretTestDegree {
        answered: 7,
        total: 9,
        clear_groups: vec!["Discord".to_owned()],
        partial_groups: vec!["YouTube".to_owned()],
    };

    assert!(state.apply_zapret_strategy_patch(
        &id,
        4,
        Some(TestOutcome::Unreachable),
        Some(degree.clone())
    ));
    let row = state.zapret_strategies()[0];
    assert_eq!(row.last_test, Some(TestOutcome::Unreachable));
    assert_eq!(
        row.last_test_degree.as_ref().map(ZapretTestDegree::ratio),
        Some("7/9".to_owned()),
        "the numbers land with the verdict, not on a later refresh"
    );
    // Both group lists are part of the degree, so both have to arrive with it. A patch that
    // carried only the clear list would leave the row showing `D` where the observation said
    // `D+y`, which is the same disagreement between numbers and badge this test exists for.
    let degree = row.last_test_degree.clone().expect("the degree landed");
    assert_eq!(degree.clear_groups, vec!["Discord".to_owned()]);
    assert_eq!(degree.partial_groups, vec!["YouTube".to_owned()]);
    assert_eq!(row.update_rev, 4);

    // An older observation, still in flight while a newer one landed, must not undo it.
    assert!(!state.apply_zapret_strategy_patch(&id, 3, Some(TestOutcome::Reachable), None));
    let row = state.zapret_strategies()[0];
    assert_eq!(row.last_test, Some(TestOutcome::Unreachable));
    assert_eq!(row.update_rev, 4);

    // A row that is not in the catalog at all is not a change the caller must repaint for.
    assert!(!state.apply_zapret_strategy_patch(
        &neko_domain::ZapretStrategyId::new(),
        9,
        None,
        None
    ));
}

/// A patch carrying the row's **own** revision is accepted — the mechanism the sweep's in-flight
/// announcement is built on.
///
/// The guard exists to drop a patch older than the row it lands on, and it is `>=` rather than
/// `>`: the announcement is a statement about what this process is doing rather than an
/// observation, so it carries no new revision, and a guard tightened to `>` would pass every
/// other case in this module while silently killing `testing…`. The degree has to go with it —
/// the previous run's numbers beside `testing…` is the disagreement the degree exists to remove.
#[test]
fn an_announcement_at_the_rows_own_revision_is_accepted_and_clears_the_numbers() {
    let mut state = test_state();
    state.zapret_catalog = test_zapret_catalog(&[("first", false)]);
    let id = state.zapret_strategies()[0].id;
    assert!(state.apply_zapret_strategy_patch(
        &id,
        4,
        Some(TestOutcome::Unreachable),
        Some(ZapretTestDegree {
            answered: 7,
            total: 9,
            clear_groups: Vec::new(),
            partial_groups: Vec::new(),
        })
    ));

    assert!(
        state.apply_zapret_strategy_patch(&id, 4, Some(TestOutcome::Testing), None),
        "the announcement carries the row's current revision, so it must be applied"
    );
    let row = state.zapret_strategies()[0];
    assert_eq!(row.last_test, Some(TestOutcome::Testing));
    assert!(
        row.last_test_degree.is_none(),
        "the previous numbers are gone"
    );
    assert_eq!(row.update_rev, 4, "and the revision did not move");

    // The step's own patch then replaces it, on the bumped revision.
    assert!(state.apply_zapret_strategy_patch(&id, 5, Some(TestOutcome::Reachable), None));
    assert_eq!(
        state.zapret_strategies()[0].last_test,
        Some(TestOutcome::Reachable)
    );
}
