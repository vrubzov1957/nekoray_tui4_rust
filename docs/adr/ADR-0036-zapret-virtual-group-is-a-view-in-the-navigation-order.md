# ADR-0036: The `Zapret` group is a view in the navigation order, not a row in the catalog

Status: Accepted
Date: 2026-09-28

Extends: ADR-0035 decision 4 (the interim strategy selector this replaces), ADR-0032 (the catalog
the view reads)

## Context

`zapret-open-work.md` §4 specifies the TUI half of the raw tier:

> `z` **enables**: … and make a **virtual group `Zapret`** appear **first in the group list, next to
> `default`**. Inside it: the installed strategies. **`Enter` on a strategy activates it.** `Enter` on
> the active one disables it. `Enter` on another **switches atomically** — never "stop, then maybe
> start". `z` again **tears everything down**: strategies off, daemon off, the virtual group
> disappears, and if it held the focus the focus moves to its neighbour.

§4.2 then says why the obvious implementation is wrong, and the constraint is structural rather
than stylistic: `UiState::groups` is a `Vec<GroupSummary>` and roughly 60 call sites index into it —
`current_group_index()`, `switch_group`, the group bar's `i/n` counter, the group-manager modal, and
`[`/`]`. Fabricating a `GroupSummary` for the virtual member would give it a `GroupId` that no
`groups` row backs, which is exactly the collision the catalog's "a `zapret` group holds strategies
and must not be confused with a view of them" rule exists to prevent. It would also be *written*:
a `groups` row survives a `z` toggle and lands on top of the importer's own `zapret` group.

So the group had to be added to the navigation order without being added to the catalog. This ADR
records the shape that took, and the two places where the implementation deliberately departs from
§4's literal wording.

## Decision 1 — the navigation order becomes `GroupRef`, derived, with the virtual entry first

`UiState::group_count()` / `group_ref_at(position)` / `group_ref_position(reference)` /
`current_group_ref()` define one order — `[Zapret] + groups` — and `[`/`]`, the group bar's `i/n`
counter and the header's position read **that** order instead of indexing `groups` directly. The
order is *derived*, never stored, so the virtual member cannot drift out of sync with `groups`, and
`GroupRef::Zapret` carries no id at all: it is `enum GroupRef { Zapret, Real(usize) }`, where the
`Real` arm is an index into `groups` exactly as before.

`group_ref_at(0)` answers `Some(GroupRef::Zapret)` whether or not any real group exists — a fresh
install has one entry, not zero — and the round trip `group_ref_at` ⇄ `group_ref_position` is
asserted for every position, because the two directions disagreeing would move `[`/`]` and the bar's
counter to different places.

## Decision 2 — it is a *view*, entered and left with no API call and no persisted state

`UiState::zapret_view: bool` is the whole of the state. Entering sets it and refreshes the engine
snapshot; leaving clears it. In particular:

* `status.current_group_id` is **not** touched, so leaving the view restores the server catalog with
  no round trip and no fabricated `GroupId`;
* nothing is written to `catalog-v1.sqlite3`, so the entry cannot survive a restart or collide with
  the `zapret` group `zapret import` creates;
* selecting any real group clears the flag, because the two are different tables and leaving the
  flag set would render servers under a `Zapret` header.

This is why `enter_zapret_view` is deliberately *not* a `set_current_group` call.

### The entry is always in the order — a departure from §4's "appears when enabled"

§4 makes the group's **presence** conditional on the subsystem being live ("`z` enables … a virtual
group appear", "`z` again … the virtual group disappears"). It is not: `group_count()` is
`groups.len() + 1` unconditionally.

The reason is that presence would otherwise be a function of *runtime* state, and every reader of
the order is a position within it. If the entry vanished when the plane stopped, the same keypress
would land on a different group a moment later, the bar's `i/n` would change under the user, and a
`z`-off performed while the view held focus would silently move them somewhere else — which is
precisely the class of "the UI changed what it is showing without the user asking" this track has
been fixing (ADR-0034 decision 2, ADR-0035 decision 2). Presence is a property of the *view*, not
of the engine: with zapret off the strategies are still there to be inspected, chosen and tested,
and the off state is already reported where it belongs — the `z` control stops glowing purple and
the group bar's `engine:` field says `off`.

The consequence §4 asks for — "the virtual group disappears" and "the focus moves to its
neighbour" — is therefore **not** implemented as written. What `z`-off does is tear the plane down
(`zapret_disable`, which sends `stop` on every stop); the view stays where it is. Recorded here
rather than left to be discovered: it is a deliberate deviation, and reversing it is a decision
about the navigation model, not a bug fix.

## Decision 3 — two cursors, two viewports, one set of key bindings

The view has its own `zapret_cursor: Option<ZapretStrategyId>` and `zapret_viewport_start`,
separate from `cursor_id`/`viewport_start`. Sharing the server cursor would move the user's place
in the real group every time they glanced at the strategies, so overwriting it is the failure, not
the convenience.

What is shared is the *behaviour*: `reducer::row_count()` counts the table the user is actually on,
so `Up`/`Down`/`Home`/`End`/`PageUp`/`PageDown` and the wrap-around all work identically in both,
and `ensure_visible` now takes the viewport as a parameter so the same rule drives two windows.
Rendering follows the same contract — `table::zapret_table` is a **sibling** of `server_table`, not
branches inside it, sharing the viewport window, the cursor/marker columns and the rule that only
the cursor row is painted with the selection colour.

Server-row actions (`e` details, `Space` toggle, latency, speed, dedupe, …) are **inert while the
view is current**, and they say so with a notice instead of being dropped: in that view the row
under the cursor is a strategy while `cursor_id` still points at a server the user cannot see, so
firing one would act on an invisible row.

The group bar keeps its shape (`G:Zapret  i/n · …`) and counts the virtual entry in `i/n`, so the
bar and `[`/`]` are reading the same order; the two fields that mean nothing behind a view —
subscription and per-group traffic — are replaced by the engine's own status. The header's title,
counter and unit branch on the view for the same reason: one branch so the title and the table below
it cannot disagree about what is being counted.

## Decision 4 — `Enter` is activate / switch / stop-only-if-this-row

`zapret_row_select` turns on the plane unless the row under the cursor **is** the strategy already
running, in which case it turns it off. The middle case — a different strategy running — is an
*enable*, not a stop-then-start: `ZapretEngineSlot::start` replaces the running configuration as one
operation and rolls back if the replacement fails, which is the atomicity §4 demands and what a
"stop, then maybe start" pair would not have.

The predicate is deliberately `zapret_active() && running` rather than `running` alone, for the same
cache-versus-authority reason as ADR-0035 decision 2: the engine snapshot can say `Running` while a
fresh runtime's slot has not caught up, and the button must not claim a plane it does not hold.

## Decision 5 — the interim selector yields to the cursor *inside the view only*

ADR-0035 decision 4 defined `active_zapret_selector()` as "the persisted active strategy, else the
first in the catalog", and recorded that it was scheduled to be replaced by the group's own
selection. It now is, but only where the group *is* the selection: while `zapret_view` is current
the cursor wins, and outside the view the old rule still applies — there is no cursor in the view to
consult, so the persisted choice (and, with nothing chosen, the first strategy) remains the least
surprising default for the bare `z` toggle.

A cursor pointing at a strategy that has since been re-imported under a new id is **ignored** and
falls back, rather than being handed to the engine as a selector — `zapret_insert` mints a fresh id
per conversion (ADR-0032), so a stale cursor is a reachable state and not a theoretical one.

## Consequences

* The catalog is untouched by the view in both directions: no `GroupId` is minted, no row is written,
  and `status.current_group_id` never names the virtual entry. The importer's `zapret` group and the
  TUI's `Zapret` entry cannot collide because only one of them is a row.
* Every position-bearing reader now goes through `GroupRef`. Any future virtual member (a profile
  picker, a system-proxy view) is another `GroupRef` arm rather than another fabricated summary.
* The navigation order is stable across `z` on/off, which is what makes the bar's `i/n`, `[`/`]` and
  the header counter trustworthy — at the cost of §4's "disappears" clause (decision 2).
* `z`-off still leaves the view current and does not move focus; §4's focus-handoff clause is
  **unimplemented** and is recorded as remaining in the work notes rather than implied.
* The two cursors mean the view can hold a selection while nothing is running, and the server table
  can hold one while the view is open. Neither is visible to the user, and neither is persisted —
  both are in-memory positions, reset with the rest of `UiState`.
* Still not built in this slice: the group-list **badge** (`GroupSummary::zapret_strategy_count` is
  not populated by the view), a strategy **details** modal, and an SSE event for zapret changes —
  the TUI polls `GET /v1/zapret/catalog` and `GET /v1/zapret/engine` until §13.3's event exists.

## References

* `docs/architecture/zapret-open-work.md` §4 (the spec, quoted above) and §4.2 (why it is a slice).
* `docs/architecture/zapret-embed-tui-work-notes.md` — slice S5, the S5 skeleton in §8.1, and D3
  (scope: the virtual group may land as a skeleton).
* ADR-0035 decision 4 (the interim selector superseded here), decision 2 (why "live" is
  engine-plus-slot, reused in decision 4), ADR-0034 decision 2 (the switch modal the view shares with
  the `z` control), ADR-0032 (the catalog the view reads, and why a re-import mints a new id).
