//! Which stored groups are the user's, and how a reorder of them reaches the store.
//!
//! # The problem this module exists for
//!
//! `groups` holds two different things behind one table. A `Manual` or `Subscription` row is a group
//! the user created, named, sorted and can delete. A `GroupKind::Zapret` row is the raw tier's
//! **storage partition**: `zapret_strategies.group_id` is a non-null foreign key, so the strategies
//! need a row to hang from, and the `zapret-ctr-setup` recipe's import creates exactly one
//! ([`crate::zapret::DEFAULT_GROUP`], created by `ZapretService::ensure_group`).
//!
//! The user's surface for those strategies is the **virtual `Zapret` group** (ADR-0036) — a view over
//! the strategies in every partition, rendered next to `Default`. So a partition that is *also*
//! listed as an ordinary group is the same catalog shown twice: once under a name that looks
//! manageable, and once as the view that actually is. That was the reported defect — a group row that
//! read `0 srv` (a partition never carries servers), which the user believed was empty and deleted,
//! taking the catalog with it through `ON DELETE CASCADE`.
//!
//! # Why the rule lives here rather than in the store or the view
//!
//! * **Not in `neko-store`.** `list_groups` is a raw listing, and the store's own callers need the
//!   partitions: `ZapretService::catalog` walks them to build the virtual view, and `ensure_group`
//!   looks one up by name to find the partition to import into. A store that hid them would have to
//!   grow a second, unfiltered accessor — the same rule in two shapes.
//! * **Not in `neko-tui`.** A view that filters is a view that can disagree with the walk: the `G`
//!   modal's cursor, the `[`/`]` order and the group bar's `i/n` all read the same permutation, and a
//!   row list computed in one place while the cursor is computed in another is precisely the drift
//!   the modal's own documentation warns about. The TUI instead *asserts* the invariant on the way in
//!   (`UiState::set_groups`), so a daemon of an older build cannot reintroduce the row.
//!
//! So the boundary is `AppService`: the layer that already owns "what a group is" for the CLI, the
//! HTTP API and the TUI alike. One predicate
//! ([`GroupKind::is_user_group`](neko_domain::GroupKind::is_user_group)), enforced at the boundary
//! every consumer reads from.

use neko_domain::{ErrorCode, GroupId, GroupSummary, PublicError};

/// The groups a user manages, in the order the store returned them.
///
/// The filter is [`GroupKind::is_user_group`](neko_domain::GroupKind::is_user_group), which is the one
/// place the question is answered; this function is the one place it is *applied* to a list.
#[must_use]
pub fn user_groups(groups: Vec<GroupSummary>) -> Vec<GroupSummary> {
    groups
        .into_iter()
        .filter(|group| group.kind.is_user_group())
        .collect()
}

/// Turn a reorder of the **visible** groups into a permutation of every stored group.
///
/// # Why this is not a pass-through
///
/// `neko-store::reorder_groups` numbers rows `0,10,20…` from the list it is handed, and refuses a
/// list that is not *every* group exactly once — a contract worth keeping, because a partial list
/// would silently renumber the rows it names and leave the rest interleaved at whatever values they
/// happened to hold.
///
/// The caller, however, can only see [`user_groups`]. A TUI that reorders what it displays would
/// therefore fail a check about rows it is not allowed to know about. Completing the permutation here
/// is what lets the store keep its strict contract and the caller keep its honest one.
///
/// The partitions are **appended in their stored order**, and their absolute position is deliberately
/// not preserved: nothing a user sees depends on where a partition sits, and the only thing that does
/// — the order the virtual view lists them in — is their order *relative to each other*, which
/// appending leaves untouched.
///
/// # Errors
///
/// [`ErrorCode::InvalidArgument`] when `visible` is not exactly the set of user groups, each named
/// once. That is a caller that has drifted from [`user_groups`] — a view holding a group the
/// boundary would not have given it, or the same group twice — and renumbering from it would
/// scramble the order the user arranged.
pub fn complete_group_reorder(
    visible: &[GroupId],
    stored: &[GroupSummary],
) -> Result<Vec<GroupId>, PublicError> {
    let mut expected: Vec<GroupId> = stored
        .iter()
        .filter(|group| group.kind.is_user_group())
        .map(|group| group.id)
        .collect();
    if visible.len() != expected.len() {
        return Err(PublicError::new(
            ErrorCode::InvalidArgument,
            format!(
                "the reorder names {} groups but {} are listed",
                visible.len(),
                expected.len()
            ),
        )
        .detail(
            "a reorder must name every group the group list shows, exactly once; a list holding one \
             the list would not have shown — or missing one it would have — is a caller that has \
             drifted from the group boundary, and renumbering from it would scramble the order the \
             user arranged",
        ));
    }
    let mut named: Vec<GroupId> = visible.to_vec();
    named.sort_unstable();
    expected.sort_unstable();
    if named != expected {
        return Err(PublicError::new(
            ErrorCode::InvalidArgument,
            "the reorder must name every listed group exactly once",
        )
        .detail("the named groups are not the groups the list holds"));
    }
    // The user's order first, then the partitions. `stored` is already the store's order
    // (`sort_order, created_at, id`), so filtering it preserves the partitions' relative order
    // without a second sort that would have to be kept in step with the first.
    let mut full = visible.to_vec();
    full.extend(
        stored
            .iter()
            .filter(|group| !group.kind.is_user_group())
            .map(|group| group.id),
    );
    Ok(full)
}

#[cfg(test)]
mod tests {
    use super::*;
    use neko_domain::{GroupId, GroupKind};

    fn group(name: &str, kind: GroupKind) -> GroupSummary {
        GroupSummary {
            id: GroupId::new(),
            name: name.to_owned(),
            kind,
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

    /// The reported defect, as an assertion: the recipe's partition is stored, and it is not listed.
    #[test]
    fn a_storage_partition_is_not_listed_as_a_group() {
        let listed = user_groups(vec![
            group("Default", GroupKind::Manual),
            group("zapret", GroupKind::Zapret),
            group("Sub", GroupKind::Subscription),
        ]);

        assert_eq!(
            listed
                .iter()
                .map(|group| group.name.as_str())
                .collect::<Vec<_>>(),
            vec!["Default", "Sub"],
            "the virtual Zapret view is the only zapret entry a user sees"
        );
    }

    /// A reorder of what the user can see is completed with the partitions, so the store's
    /// "every group exactly once" contract holds without the caller knowing they exist.
    #[test]
    fn a_visible_reorder_is_completed_with_the_partitions() {
        let first = group("Default", GroupKind::Manual);
        let partition = group("zapret", GroupKind::Zapret);
        let third = group("Work", GroupKind::Manual);
        let stored = vec![first.clone(), partition.clone(), third.clone()];

        // The user swapped `Default` and `Work`; the partition is not theirs to place.
        let full =
            complete_group_reorder(&[third.id, first.id], &stored).expect("a visible reorder");

        assert_eq!(
            full,
            vec![third.id, first.id, partition.id],
            "the visible order is kept and the partition follows it"
        );
        assert_eq!(full.len(), stored.len(), "the permutation is complete");
    }

    /// Two partitions keep their order relative to each other, which is the only thing about their
    /// position the virtual view reads.
    #[test]
    fn partitions_keep_their_relative_order() {
        let a = group("Default", GroupKind::Manual);
        let one = group("zapret", GroupKind::Zapret);
        let two = group("zapret-2", GroupKind::Zapret);
        let stored = vec![one.clone(), a.clone(), two.clone()];

        let full = complete_group_reorder(&[a.id], &stored).expect("a visible reorder");

        assert_eq!(full, vec![a.id, one.id, two.id]);
    }

    /// A caller that has drifted — it named a group the list would not have given it — is refused
    /// rather than renumbered from, because the store would otherwise silently accept a partial set.
    #[test]
    fn a_reorder_naming_a_group_the_list_does_not_hold_is_refused() {
        let visible = group("Default", GroupKind::Manual);
        let stored = vec![visible.clone()];

        let error = complete_group_reorder(&[visible.id, GroupId::new()], &stored)
            .expect_err("an extra id is not a reorder of the visible groups");
        assert_eq!(error.code, ErrorCode::InvalidArgument);

        // And omitting one is the same refusal from the other side.
        let error = complete_group_reorder(&[], &stored)
            .expect_err("an empty reorder is not a reorder of the visible groups");
        assert_eq!(error.code, ErrorCode::InvalidArgument);
    }

    /// A reorder that names one visible group twice is refused: the count matches, the set does not.
    #[test]
    fn a_reorder_naming_one_group_twice_is_refused() {
        let first = group("Default", GroupKind::Manual);
        let second = group("Work", GroupKind::Manual);
        let stored = vec![first.clone(), second.clone()];

        let error = complete_group_reorder(&[first.id, first.id], &stored)
            .expect_err("a repeated id is not a permutation");
        assert_eq!(error.code, ErrorCode::InvalidArgument);
    }
}
