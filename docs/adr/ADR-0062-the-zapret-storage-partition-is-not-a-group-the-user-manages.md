# ADR-0062: The zapret storage partition is not a group the user manages

Status: Accepted
Date: 2026-09-30

Supersedes: **ADR-0060 decision 1** (a zapret group's row prints `{n} strategies` rather than `0 srv`).
That row no longer exists to print; decisions 2 and 3 of ADR-0060 stand, and are the store-side half of
the same rule this ADR states on the read side.

Relates to: **ADR-0036** (the `Zapret` group is a view in the navigation order). Its §4 spec — quoted
there — says the virtual group appears "**first in the group list, next to `default`**". That is the
entry the user is supposed to see. This ADR is about the *other* zapret entry, the stored one, and why
the list must hold exactly one of the two.

## Context

The user, for the second iteration running:

> the zapret group is again added by the zapret ecosystem install script into the list of groups as an
> ordinary group, it is empty, although the list says it has 22 strategies. The point is that the zapret
> group must **not** appear in the list of ordinary groups! It is a special **virtual** group which sits
> next to `default` and is virtual. Work this out properly, architecturally, and implement the correct
> addition and display.

`just zapret-ctr-setup` → `scripts/zapret-ctr.sh import` → `nekotui zapret import` →
`ZapretService::ensure_group` → `db.create_group("zapret", GroupKind::Zapret, None)`.

That row is **necessary**, and it is not a mistake by the import. `zapret_strategies.group_id` is a
`NOT NULL` foreign key into `groups(id)` (migration `0004_zapret.sql`), so the strategies need a parent
row to hang from, and the parent row is what makes `ON DELETE CASCADE` able to clean them up with it.
Call that row the raw tier's **storage partition**: it is a place strategies are stored, and it carries
no servers at all — `zapret_strategies` and `servers` are different tables, so its `server_count` is `0`
by construction.

The defect is not that the row exists. It is that the row was **listed** — `AppService::groups()` and
`AppService::bootstrap()` returned `db.list_groups()` verbatim, so the same catalog appeared twice in
the `G` modal:

* once as the stored row `zapret · Zapret · {n} srv` (ADR-0060 decision 1 had already changed this to
  `{n} strategies` — which made it *readable*, and therefore more convincing, not less), and
* once as the virtual entry `Zapret · Zapret · {n} strategies · virtual`, which ADR-0036 built and
  which is the entry §4 asks for.

Two entries for one catalog is a defect on its own terms: one of them is a row that looks manageable and
is not, and a user who acts on it is acting on a name that happens to be a storage detail. ADR-0060
decision 2 exists precisely because a user did act on it — believed the `0 srv`, deleted the row, and
`ON DELETE CASCADE` took the catalog with it. That guard stops the cascade; it does not stop the row
from being offered.

## Decision 1 — one predicate, and it is on the kind

`GroupKind::is_user_group()` is `matches!(self, Manual | Subscription)`. It is a `const fn` on the
domain type, so it is the one place the question "is this a group a user manages?" is answered, and
every layer asks that function rather than re-deriving the set.

The three variants are three different things, and the type should say so rather than leave it to each
caller:

| kind | what it is | who creates it |
| --- | --- | --- |
| `Manual` | a group the user made, names, sorts and deletes | the group form / `POST /v1/groups` |
| `Subscription` | the same, with a refresh source | the group form |
| `Zapret` | the raw tier's **storage partition** — a `NOT NULL` FK target, never a server holder | `ZapretService::ensure_group`, from the import |

## Decision 2 — the boundary is `AppService`, not the store and not a view

`AppService` is where "what a group is" is decided for every consumer at once: the `G` modal, the
`[`/`]` walk, the group bar's `i/n`, `nekotui`, and `GET /v1/groups` / `GET /v1/bootstrap`. So the filter
goes there:

* `AppService::groups()` → `crate::groups::user_groups(db.list_groups())`.
* `AppService::bootstrap()` → the same. **This is the load-bearing one**: the bootstrap is how the TUI
  gets its very first list, so a partition left in it would be a row the modal renders before any reload
  could take it away.

The two alternatives were rejected for reasons that are structural, not stylistic:

* **Not in `neko-store`.** `list_groups` is a raw listing, and the store's own callers need the
  partitions: `ZapretService::catalog` walks them to build the virtual view, and `ensure_group` looks one
  up by name to find the partition to import into. A store that hid them would have to grow a second,
  unfiltered accessor — the same rule in two shapes, one of which would eventually be missed.
  `export_json_v1` and `legacy_backup` need the partitions for the opposite reason: a backup that
  dropped them would not be lossless.
* **Not in `neko-tui`.** A view that filters is a view that can disagree with the walk. The `G` modal's
  cursor, the `[`/`]` order and the bar's `i/n` all read one permutation, and a row list computed in one
  place while the cursor is computed in another is exactly the drift `group_manager_rows`' own
  documentation warns about.

## Decision 3 — the TUI asserts the invariant on the way in

`UiState::groups` is documented as holding **only** groups the user manages, and the invariant is
enforced by a single funnel: `UiState::set_groups`, which every assignment goes through — the bootstrap
(`from_bootstrap` fills the field as `Vec::new()` and then calls the funnel, so the one place a filter is
easy to forget is the one place it cannot be), a reload, a reorder, a refresh and an import.

It calls `neko_control::user_groups`, the same function `AppService::groups` uses. Two halves of one
rule: a daemon that already hid the partition and a TUI that filters it again reach the same list, and a
TUI talking to a daemon of an older build is corrected here rather than showing the row until the next
upgrade.

With the invariant stated, `group_manager_rows` needs no branch on `GroupKind::Zapret` at all: the
strategies appear exactly once, under the virtual entry the raw tier owns, and a managed row's contents
are always `{n} srv`. ADR-0060 decision 1's `match` is deleted rather than kept as a safety net — the
net it would catch is the invariant, and a net that catches an invariant violation by rendering it
*legibly* is how the reported defect survived one iteration in the first place.

The funnel does one thing beyond the filter, and it is the same argument one layer down:
`TrafficConnectionMeta::group_label` is the group's **name** looked up in `groups`, falling back to the
raw `group_id` when the lookup misses. A list that changes without the label following is a header that
shows a UUID where it used to show a name — a failure that renders perfectly and is simply wrong, which
is the worst kind. So `set_groups` re-derives it. That also makes the *order* of `from_bootstrap`'s two
derivations non-load-bearing: whichever runs second, the label ends up naming the group.

## Decision 4 — a reorder of the visible list is completed with the partitions

`neko-store::reorder_groups` numbers rows from the list it is handed and refuses a list that is not
*every* group exactly once — a contract worth keeping, because a partial list would renumber the rows it
names and leave the rest interleaved at whatever values they happened to hold.

But the caller can only see `user_groups`. `crate::groups::complete_group_reorder` completes the visible
permutation with the partitions, **appended in their stored order**. Their absolute position is
deliberately not preserved: nothing a user sees depends on where a partition sits, and the only thing
that does — the order the virtual view lists them in — is their order *relative to each other*, which
appending leaves untouched.

A reorder that names a group the list would not have shown, or names one twice, is refused with
`InvalidArgument` rather than repaired: that is a caller that has drifted from the boundary, and
renumbering from it would scramble the order the user arranged.

## Decision 5 — the mutations refuse a partition, and say how to reach one

`create_group` and `update_group` refuse `kind` values that are not user groups; `rename_group`,
`update_group` and `delete_group` refuse a target that is one. All five raise one error, built by one
constructor (`not_a_user_group`), whose detail names the route that legitimately owns partitions —
`nekotui zapret` — because a user who reached this from the HTTP API is asking "then how do I add a
strategy", and that answer is not in the error's title.

The rule holds even though the list already hides the row, because the HTTP API addresses a group by id:
a rule that holds only because a list happens not to show a row lasts until the next client.

## Consequences

**Positive.** The reported defect cannot recur, and it cannot recur *silently*: the group list is one
list, with one zapret entry in it, and that entry is the virtual one §4 specifies. ADR-0060's cascade
guard is now the second line of defence rather than the only one.

**Positive.** No schema change and no migration. `GroupKind::Zapret` keeps its meaning and
`zapret_strategies.group_id` keeps its `NOT NULL` FK; what changed is who is allowed to *see* the row.
`CURRENT_SCHEMA_VERSION` does not move.

**Positive.** The rule is one predicate in one place, so a future kind — a rule-set group, a
per-interface group — is added to `is_user_group` or not, once, and every surface follows.

**Negative.** `nekotui zapret catalog` still lists the partitions, and `nekotui doctor` still counts
them in its `{n} groups` line. That is deliberate for the first — it is the raw tier's own surface, and
hiding its storage from it would hide the thing it operates on — and left as a known cosmetic
inconsistency for the second, which is an offline diagnostic that reads the database directly rather
than through `AppService`.

**Neutral.** `GroupSummary::zapret_strategy_count` stays on the type and stays `0` for every group the
user can see. It is still what the virtual view is built from; it simply has no row of its own to be
printed on.

## References

* `crates/neko-control/src/groups.rs` — `user_groups`, `complete_group_reorder`, and the five tests.
* `crates/neko-control/src/app.rs` — `AppService::groups` (the argument for the boundary),
  `AppService::bootstrap` (the load-bearing call), `require_user_group`, `not_a_user_group`.
* `crates/neko-domain/src/group.rs` — `GroupKind::is_user_group` and
  `only_the_manual_and_subscription_kinds_are_user_groups`.
* `crates/neko-tui/src/state.rs` — `UiState::groups` (the invariant), `UiState::set_groups` (the
  funnel), and `group_partition_tests`.
* `crates/neko-tui/src/modal/mod.rs` — `group_manager_rows` and
  `the_stored_zapret_partition_is_not_a_row_of_the_modal`.
* `crates/neko-control/src/zapret.rs` — `DEFAULT_GROUP`, `ensure_group`, `catalog`.
* `crates/neko-store/migrations/0004_zapret.sql` — `zapret_strategies.group_id ON DELETE CASCADE`.
* `docs/architecture/zapret-open-work.md` §4 (the spec), ADR-0036 (the virtual entry), ADR-0060 (the
  cascade guard, whose decision 1 this supersedes).
