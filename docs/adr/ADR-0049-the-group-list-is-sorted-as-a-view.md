# ADR-0049: The group list is sorted as a view, and the order is never written back

Status: Accepted
Date: 2026-09-29

Extends: **ADR-0002** (`groups.sort_order` is the order `[`/`]` walks) — that decision made the stored
order the *only* order; this one adds a display order on top of it and says which of the two each
surface reads.

## Context

The `G` groups modal lists stored groups and the `[`/`]` keys walk the same list. The user asked for a
sort control in that modal:

> «реализовать в списке групп (модалка по G) — кнопку сортировки групп — стандартное (запомнить порядок
> до применения сортировки, тут в порядке времени добавления то есть расположены — запомнить и потом
> переключая на стандартную сортировку оставалась такая), по имени, по количеству серверов — все
> циклично чтобы переключая могли сортировать сначала вверх, затем вниз. Подумай как лучше — или не
> сохранять в бд также и не меняя, а при нажатии кнопок включенной сортировки просто отображать или и
> менять сортировку в бд … разработай сам механизм сортировки оптимальный именно у нас, что не
> усложнит, не утяжелит работу с БД (что нам важно, где могут быть десятки тысяч нод-серверов в каждой
> и сотни групп). сортируем за исключением группы default (ее всегда первой ставим) и zapret (это
> виртуальная группа самая первая когда активна).»

Two mechanisms were possible, and the question "which is lighter on the database" decides it.

**Write the order back** through `ZapretService`-adjacent `reorder_groups`: one `UPDATE` per group
inside a transaction, every `updated_at` invalidated, and — the part that is not about cost at all —
`reorder_groups` renumbers the rows `0,10,20…` from the list it is handed. The user's hand-arranged
order is therefore **destroyed** by looking at a sorted list, and clearing the sort cannot restore it.

**Sort in memory.** `UiState::groups` is already a `Vec<GroupSummary>` fetched once per reload, and each
row already carries both keys the sort needs — `name` and `server_count` (the latter computed by
`GROUP_SELECT`'s `COUNT(s.id)`, so it is not even a stored column). Sorting is `O(n log n)` over a few
hundred in-memory rows with no I/O.

The second is chosen, and "стандартное … запомнить порядок до применения сортировки" then costs
nothing: `Original` *is* the database's order, untouched, so clearing the sort restores the arrangement
by not having disturbed it.

## Decision 1 — `GroupSort` is a view order with five modes in a ring

`GroupSort { Original, NameAsc, NameDesc, ServersAsc, ServersDesc }`, cycled by one key (`s` in the
modal) in exactly that order. Ascending before descending for each key, so the pair reads as one control
pressed twice rather than two unrelated modes: a user who wants the largest group first presses `s`
twice and watches the list flip.

The modal's title carries the active mode (` Groups · sort: name ↑ `), not only the flash — the flash
expires, and a list visibly in an order the user did not arrange needs to keep saying so.

## Decision 2 — the order is computed, never cached

`UiState::group_order() -> Vec<usize>` returns the permutation on demand. There is deliberately no
`group_order: Vec<usize>` field: `groups` is assigned from six places (bootstrap, reload, reorder,
delete, refresh, import) and a cached permutation would have to be invalidated at every one of them.
The failure mode of getting that wrong is a cursor that points at one row while `Enter` acts on another
— the exact class of bug the virtual entry's offset already had to be written out of the code once.

`sort_by` is stable, so rows that compare equal keep the database's relative order; without that, two
groups with the same server count would reshuffle on every keystroke and the cursor would appear to
wander. Name comparison is case-insensitive and allocation-free
(`flat_map(char::to_lowercase)`), because `str::cmp` is a byte comparison and would put every uppercase
name above every lowercase one.

## Decision 3 — `Default` is pinned inside the sorted part, and only there

`Default` — matched by name, case-insensitively, since the schema has no "this is the default group"
column — is placed first *within* the stored half whenever a sort is active. It is where a new user's
servers land and where an import goes unless a group is named, so a sort that buried it would hide the
one group that always has something in it.

`Original` does **not** pin it. There the user's own arrangement is the answer, and dragging a group by
hand is a statement about where they want it. The rule degrades honestly: a user who renames the group
un-pins it, which is the outcome of a rule this shallow and is preferable to pinning a row that is not
the default one.

The virtual `Zapret` entry needs no rule here. It is not a row in `groups` at all; `group_ref_at` places
it ahead of position 0 in every mode, which is why "sorted first" and "always first" are the same
statement for it.

## Decision 4 — every surface that numbers or walks the list reads the same permutation

`group_ref_at`, `group_ref_position`, `group_manager_rows` and the group bar's `i/n` all go through
`group_order()`. The bar reads `current_stored_group_position()` rather than `current_group_index()`,
and it has to: `]` steps through the sorted order, so a bar numbering the database's order would count
`3/40` and then `37/40` on the next press. The denominator stays the stored-group count, because the
virtual entry is named `Z` in the bar rather than numbered — folding the offset into a real group's
number would print `2/1` on a machine with one group and the tier armed.

Several call sites had to stop treating a `groups` index as a modal position, which is the bug this
decision surfaces rather than creates: `Action::GroupManager`'s opening cursor in `reducer.rs`, and
everywhere `app.rs` reopens or re-clamps the modal — after creating, editing, deleting or reloading a
group. They now convert through `group_manager_position` / `clamp_group_position`, and the clamp is
against `group_count()` (the walk order's length) rather than `groups.len()`.

## Decision 5 — a manual move is refused while a sort is active

`K`/`J`/`Shift+↑↓` write `groups.sort_order` through `reorder_groups`, which is exactly the order a
non-`Original` view is *not* showing. The move would land somewhere the user did not ask for, or appear
not to happen because the sort puts the row straight back. Refused, with the message naming the key that
clears the sort — "nothing happened" is the one answer that teaches nothing.

## Consequences

**Positive.** No database write, no `updated_at` churn, no invalidation of the hand-arranged order, and
no new query: the sort is a permutation of data already in memory. `Original` is exactly the previous
behaviour, so a user who never presses `s` sees no change at all. The `[`/`]` walk, the modal's
numbering and the bar's counter cannot disagree, because they read one function.

**Negative.** The sort mode is **session-only** — it is not persisted, so it resets to `Original` on the
next launch. That is a deliberate omission rather than an unfinished one (nothing asked for it, and
persisting it would mean a preference store or a schema column for a view state), but it is a real
difference from the stored group order and is recorded here so it is not mistaken for a bug. Second, a
sort cannot be combined with a manual arrangement: the two orders are the same storage, and only one can
win.

**Neutral.** A group's position in the sorted view has nothing to do with `sort_order`, so nothing else
in the product reads it — `set_current_group` addresses a `GroupId`, and `reorder_groups` is untouched.
The modal's `s` binding is documented in the modal's own hint line rather than in `action::BINDINGS`,
which is where `K`/`J`/`N`/`e`/`D`/`r` already live: `BINDINGS` is the registry for `map_key`'s actions
and the footer, and a modal-local key is neither.

## References

* `crates/neko-tui/src/state.rs` — `GroupSort`, `PINNED_GROUP_NAME`, `group_name_cmp`, `group_order`,
  `group_ref_at`, `group_ref_position`, `current_group_position`, `current_stored_group_position`.
* `crates/neko-tui/src/app.rs` — the `GroupManager` arm of `handle_modal_key`,
  `group_manager_position`, `clamp_group_position`, `move_group_transactional`.
* `crates/neko-tui/src/modal/mod.rs` — `group_manager_rows`, the modal's title and hint.
* `crates/neko-tui/src/render.rs` — the group bar's numerator.
* `crates/neko-store/src/actor.rs` — `reorder_groups` (unchanged), `GROUP_SELECT` (the `server_count`
  the sort reads).
