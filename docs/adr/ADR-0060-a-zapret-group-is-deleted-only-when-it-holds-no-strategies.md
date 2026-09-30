# ADR-0060: A zapret group is deleted only when it holds no strategies, and it never reads as empty

Status: Accepted — **decision 1 superseded by ADR-0062**; decisions 2 and 3 stand
Date: 2026-09-30
Updated: 2026-09-30 (decision 1 superseded by ADR-0062)

Relates to: **ADR-0062** (the storage partition is not a group the user manages). Decision 1 below made
the zapret group's row *readable*; ADR-0062 removes the row from the list instead, so there is nothing
left for decision 1 to format. Decisions 2 and 3 are unaffected and are the store-side half of the rule.

Relates to: **ADR-0037** (the raw-tier UI must not claim a state it is not in). A row that says `0 srv`
about a group full of strategies is a claim about a state the group is not in — the same class of defect,
in the group list rather than the header.

Relates to: **ADR-0041/0044** (the engine is a container exit) and the `zapret-ctr-setup` recipe, which is
what creates the stored `GroupKind::Zapret` group in the first place.

## Context

A user deleted the real-but-apparently-empty `zapret` group — the stored group the `zapret-ctr-setup`
recipe creates — and every strategy vanished from the virtual `Zapret` group. The user's framing is the
requirement: *there must not be a group that reads as empty, and deleting an empty group must not delete
strategies.*

Two independent causes, and both had to be fixed for the report to be true of the product:

1. **The row said the group was empty.** `zapret_strategies.group_id` references `groups(id)` with
   `ON DELETE CASCADE`, so deleting the group deletes its strategies. `GroupSummary::server_count` is
   **`0` for a zapret group by construction** — the group holds strategies, not servers (handbook §1
   п.4), so it never carries a `servers` row. The group modal rendered every stored group as
   `{name} · {kind:?} · {server_count} srv · rev {revision}`, which for a zapret group was always
   `0 srv`. The row did not merely omit the count; it *asserted* the wrong one, and the user believed it.
   The count that describes the group was already on the row — `GroupSummary::zapret_strategy_count` —
   and simply was not read.

2. **The delete was unconditional.** `delete_group` removed the row after only the "cannot delete the
   last group" guard, so the cascade ran and the catalog went with it. The virtual `Zapret` view is a
   **view over that catalog**, so "deleting a group that looked empty" emptied the view.

The two causes are of different kinds: one is a lie in the interface, the other is a missing guard in the
store. Fixing only the second would leave the lie (the user would be refused a delete for a reason the
row never explained); fixing only the first would leave the cascade armed for anyone who deleted the
group deliberately. The report asks for both, and both are here.

## Decision 1 — the row reads the count that matches the kind

> **Superseded by ADR-0062.** The stored zapret row is no longer listed at all, so there is no row for
> this decision to format: `group_manager_rows` has no branch on `GroupKind::Zapret`, and a managed row's
> contents are always `{n} srv`. The reasoning below is kept because it is why the defect survived an
> iteration — a legible row is a *more* convincing row, and making the count honest made the wrong row
> easier to act on, not harder.

`group_manager_rows` formats the contents of a group according to its kind: a `GroupKind::Zapret` group
prints `{n} strategies` from `zapret_strategy_count`; every other kind prints `{n} srv` from
`server_count`. The two counts are mutually exclusive — a group is either a strategy group or a server
group — so reading the one that matches the kind cannot be wrong about the other.

This is a rendering decision rather than a data one: nothing about the store changes, because the number
that describes a zapret group was already carried on the summary and was simply not displayed. A zapret
group can now no longer read as empty when it is not.

## Decision 2 — a zapret group holding strategies is refused, by name and with the count

`delete_group` refuses to delete a `GroupKind::Zapret` group that still holds strategies, with
`ErrorCode::Conflict`, the count in the message (`this group holds {n} zapret strategies; delete them
first`), and a `detail` that says *why* deleting it would matter: a zapret group's strategies are removed
with the group, and the `Zapret` view is a view over exactly those strategies.

The refusal is the same rule `update_group` already applies one function away — "a zapret group with
strategies cannot change kind" — so the store now treats *losing the strategies* the same way whether it
happens through a kind change or a delete. The consistency is the point: a group whose contents are the
catalog is not a group the user can delete out from under those contents.

## Decision 3 — a genuinely empty zapret group still deletes cleanly

The guard is on the *contents*, not on the kind. A `GroupKind::Zapret` group with no strategies deletes
exactly as before, and touches no strategy, because there is nothing in it to touch. That is what the
report asked for in its own words: deleting an empty group must not delete strategies — and with nothing
in it, there is nothing to delete.

This also keeps the `zapret-ctr-setup` recipe's group manageable: a user who wants it gone removes the
strategies first (which the refusal tells them to do) and then the group, rather than being left with a
group they cannot delete at all.

## Consequences

**Positive.** The reported desync cannot recur: no zapret group reads as empty while it holds strategies,
and the delete that would have cascaded is refused with the count that explains the refusal.

**Positive.** No schema change and no migration. The count was already stored, already loaded, and
already on the summary type; the fix is a `match` on the kind and a guard on the contents. The store's
`CURRENT_SCHEMA_VERSION` does not move.

**Negative.** A user who genuinely wants to delete a non-empty zapret group must do it in two steps —
delete the strategies, then the group. That is deliberate: one keystroke should not be able to remove a
catalog, and the refusal names the first step.

**Neutral.** `GroupKind::Zapret` is unchanged as a type and the virtual `Zapret` view is untouched. The
view was never the bug; it was the thing the bug emptied.

## References

* `crates/neko-store/src/actor.rs` — `delete_group` (the guard), `update_group` (the precedent one
  function away), `group_row_count`, and the test `deleting_a_zapret_group_is_refused_while_it_holds_strategies`.
* `crates/neko-tui/src/modal/mod.rs` — `group_manager_rows` and the `zapret_partition` test helper. The
  helper and the test decision 1 named (`a_zapret_group_row_counts_strategies_rather_than_servers`) were
  replaced by `the_stored_zapret_partition_is_not_a_row_of_the_modal` in ADR-0062; the partition shape
  they described is unchanged.
* `crates/neko-domain/src/group.rs` — `GroupSummary::server_count` and `zapret_strategy_count`, and why
  the first is `0` for a zapret group by construction.
* `crates/neko-store/migrations/0004_zapret.sql` — `zapret_strategies.group_id ON DELETE CASCADE`.
* ADR-0037 (a UI must not claim a state it is not in).
