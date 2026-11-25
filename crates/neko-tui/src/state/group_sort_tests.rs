// Tests extracted from `crates/neko-tui/src/state.rs` (lines 4514-4757) without changes.
// `use super::...` in this file still names the same parent module as before.

use super::*;
use neko_domain::GroupKind;

/// A group with a name and a size, in the order the database returns it.
fn group(name: &str, server_count: u32) -> GroupSummary {
    GroupSummary {
        id: GroupId::new(),
        name: name.to_owned(),
        kind: GroupKind::Manual,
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

/// The names the walk order visits, which is what every surface that numbers the list reads.
fn names(state: &UiState) -> Vec<String> {
    state
        .group_order()
        .into_iter()
        .map(|index| state.groups[index].name.clone())
        .collect()
}

/// Deliberately not alphabetical and deliberately not in size order, so a mode that does nothing
/// cannot pass: `Zeta`/`alpha` also pins the case-insensitive comparison, and `Default` sits in
/// the middle so the pin is visible wherever it is applied.
fn state() -> UiState {
    let mut state = test_state();
    state.groups = vec![
        group("Zeta", 3),
        group("alpha", 10),
        group("Default", 1),
        group("beta", 3),
    ];
    state.status.current_group_id = Some(state.groups[2].id);
    state
}

/// The cycle is a ring, and it visits each mode once: a sort control that cannot be turned off
/// leaves the user with a list they cannot get back to their own arrangement.
#[test]
fn the_sort_cycles_through_every_mode_and_comes_home() {
    let mut sort = GroupSort::Original;
    let mut seen = vec![sort];
    for _ in 0..4 {
        sort = sort.cycle();
        seen.push(sort);
    }
    assert_eq!(
        seen,
        vec![
            GroupSort::Original,
            GroupSort::NameAsc,
            GroupSort::NameDesc,
            GroupSort::ServersAsc,
            GroupSort::ServersDesc,
        ],
        "ascending before descending for each key, so one press flips the direction"
    );
    assert_eq!(sort.cycle(), GroupSort::Original, "and the ring closes");
    assert!(!GroupSort::Original.is_sorted());
    for mode in seen.into_iter().skip(1) {
        assert!(mode.is_sorted(), "{mode:?} reorders the list");
    }
}

/// `Original` is the database's order, untouched — which is what makes clearing the sort restore
/// the arrangement the user dragged into place rather than an approximation of it.
#[test]
fn the_original_order_is_the_database_order_exactly() {
    let state = state();
    assert_eq!(state.group_sort, GroupSort::Original);
    assert_eq!(state.group_order(), vec![0, 1, 2, 3]);
    assert_eq!(
        names(&state),
        ["Zeta", "alpha", "Default", "beta"],
        "including a `Default` that is not first: nothing is pinned here"
    );
}

/// Sorting by name is case-insensitive, so `Zeta` does not sort above `alpha`.
#[test]
fn name_sorting_is_case_insensitive_and_pins_the_default_group() {
    let mut state = state();
    state.group_sort = GroupSort::NameAsc;
    assert_eq!(
        names(&state),
        ["Default", "alpha", "beta", "Zeta"],
        "`Default` first whatever the sort, then A→Z ignoring case"
    );

    state.group_sort = GroupSort::NameDesc;
    assert_eq!(names(&state), ["Default", "Zeta", "beta", "alpha"]);
}

/// Size sorting is stable, so two groups with the same count keep the database's relative order —
/// without that, every keystroke would reshuffle them and the cursor would appear to wander.
#[test]
fn server_count_sorting_is_stable_and_pins_the_default_group() {
    let mut state = state();
    state.group_sort = GroupSort::ServersAsc;
    assert_eq!(
        names(&state),
        ["Default", "Zeta", "beta", "alpha"],
        "1, then the two 3s in database order, then 10"
    );

    state.group_sort = GroupSort::ServersDesc;
    assert_eq!(names(&state), ["Default", "alpha", "Zeta", "beta"]);
}

/// The navigation walks the sorted order, and the two directions still agree about it. This is
/// the property that makes the sort a *view*: `[`/`]`, the modal's cursor and `group_ref_at` all
/// read one permutation, so a sorted list cannot be one the navigation disagrees with.
#[test]
fn navigation_follows_the_sorted_order() {
    let mut state = state();
    state.group_sort = GroupSort::NameAsc;
    assert_eq!(
        state.group_ref_at(0),
        Some(GroupRef::Real(2)),
        "`Default` is the pinned first row, whatever index it has in `groups`"
    );
    assert_eq!(state.group_ref_at(1), Some(GroupRef::Real(1)), "alpha");
    assert_eq!(state.group_ref_at(3), Some(GroupRef::Real(0)), "Zeta");
    assert_eq!(state.group_ref_at(4), None, "past the end");
    for position in 0..state.group_count() {
        let reference = state.group_ref_at(position).expect("in range");
        assert_eq!(
            state.group_ref_position(reference),
            Some(position),
            "the inverse holds at {position}"
        );
    }

    // The group bar's numerator is a position in this order, not an index in `groups`: the
    // current group is `Default`, which is index 2 in the database and position 1 here.
    assert_eq!(state.current_group_number(), Some(1));
}

/// The virtual entry is first in *every* mode, because it is not a row in `groups` at all — the
/// sort permutes the stored half and the entry is placed ahead of position 0.
#[test]
fn the_virtual_entry_stays_first_in_every_sort_mode() {
    let mut state = state();
    state.zapret.status = ZapretEngineStatus::Armed;
    state.group_sort = GroupSort::ServersDesc;
    assert_eq!(state.group_ref_at(0), Some(GroupRef::Zapret));
    assert_eq!(
        state.group_ref_at(1),
        Some(GroupRef::Real(2)),
        "position 1 is the first *stored* row — the pinned `Default`, at index 2 in `groups`"
    );
    assert_eq!(state.group_ref_at(2), Some(GroupRef::Real(1)), "then alpha");
    assert_eq!(
        state.group_ref_at(4),
        Some(GroupRef::Real(3)),
        "then the last 3-server group"
    );
    assert_eq!(state.group_count(), 5, "four stored groups plus the entry");
    // `ADR-0114`: the bar numbers the **whole** walk, so with the tier up the current group —
    // `Default`, the first stored row — is 2 of 5 and not 1 of 4: position 1 is `Zapret`, and
    // `[` from here lands on it. The pair is `group_count()`, never `groups.len()`.
    assert_eq!(
        state.current_group_number(),
        Some(2),
        "the virtual entry occupies position 1 while it is present"
    );
}

/// The maintainer's own arithmetic, in the two shapes it takes (`ADR-0114`).
///
/// `zapret 1/94 · warp 2/94 · default 3/94` with the tier armed, and `warp 1/93 · default 2/93`
/// with it down. Written out rather than folded into the assertions above because the numbers a
/// reader sees on a real machine — ninety-odd subscription groups — are too large to eyeball, and
/// because the second shape is the one that has to survive the tier going down: a bar that kept
/// the virtual entry in the denominator after it left the walk would read `1/94` where `]` can
/// only reach 93.
#[test]
fn the_bar_numbers_the_whole_walk_in_both_shapes() {
    // A name sort, with the labelled group inserted as the first stored row just as
    // `group_order()` pins it. This models the maintainer's exact sequence: virtual Zapret, the
    // WARP group, Default, other groups. The label is what pins it (`ADR-0117`), so the fixture
    // sets that rather than relying on the name.
    let mut state = state();
    let warp = GroupSummary {
        id: GroupId::new(),
        name: "WARP".to_owned(),
        kind: GroupKind::Manual,
        revision: 0,
        server_count: 3,
        zapret_strategy_count: 0,
        traffic_up_total: 0,
        traffic_down_total: 0,
        last_update_at_ms: None,
        last_error: None,
        warp_label: true,
        last_test_at_ms: None,
        last_test_kind: None,
        subscription_valid: None,
        last_opened_at_ms: None,
    };
    let warp_id = warp.id;
    state.groups.push(warp);
    state.group_sort = GroupSort::NameAsc;
    state.zapret.status = ZapretEngineStatus::Armed;

    // `Zapret 1/6 · WARP 2/6 · Default 3/6`: one virtual entry plus five stored groups.
    state.status.current_group_id = Some(warp_id);
    assert_eq!(
        state.current_group_number(),
        Some(2),
        "WARP follows virtual Zapret"
    );
    assert_eq!(state.group_count(), 6);
    state.status.current_group_id = Some(state.groups[2].id);
    assert_eq!(
        state.current_group_number(),
        Some(3),
        "Default is the third walk entry"
    );

    // Without the tier the same walk loses exactly its virtual first entry:
    // `WARP 1/5 · Default 2/5`.
    state.zapret.status = ZapretEngineStatus::Idle;
    state.status.current_group_id = Some(warp_id);
    assert_eq!(state.current_group_number(), Some(1));
    assert_eq!(state.group_count(), 5);
    state.status.current_group_id = Some(state.groups[2].id);
    assert_eq!(state.current_group_number(), Some(2));
}
