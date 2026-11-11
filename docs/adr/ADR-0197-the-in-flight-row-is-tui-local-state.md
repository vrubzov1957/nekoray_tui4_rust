# ADR-0197 — the in-flight row is TUI-local state, not a store row

**Status:** Accepted (iteration 70).
**Date:** 2026-11-11
**Related:** `ADR-0037` (one surface, one authority), `ADR-0092` (the one-word row), `ADR-0196` (a
sweep re-measures), `crates/neko-tui/src/state.rs`, `crates/neko-tui/src/app.rs`,
`crates/neko-control/src/app.rs`.

---

## Context

A sweep announces the row it is about to measure with `Event::ZapretStrategyChanged` carrying
`TestOutcome::Testing` at the row's **current** `update_rev`. Nothing is written: `announce_zapret_test`
is explicit that the event is a statement about what this process is doing, not an observation. The
store has never persisted `Testing`.

That made the status fragile. `zapret_catalog` is replaced wholesale in three places — on an
`OperationFinished` of kind `ZapretTest`, on a `LayerRestore`, and when a late `PendingZapret` read
lands after the view opened — and each replacement came from a catalog read that cannot contain a
verdict no store wrote. During a sweep, a restore or a late read therefore dropped `testing…` while
the probe was still running. The maintainer's report: "the testing status disappears when something
else takes over". It was not the sweep; the sweep's own step patch was still in flight.

The tempting fix — persist `Testing` in `zapret_strategies` — would put a transient process state in
the database, bump `update_rev` for a value nobody measured, and leave a stuck `testing…` row after a
crash. It would also contradict `ADR-0190`'s model of what that table holds.

## Decision

**1. `UiState` remembers the in-flight strategy id, and nothing else.**

`zapret_in_flight: Option<ZapretStrategyId>` is TUI-local, never persisted, never sent to the daemon.
`apply_zapret_strategy_patch` is its **one writer**: an accepted `Testing` patch sets it, any later
observation of that row clears it. A refused patch (the revision guard) returns before touching it.

**2. All catalog replacements go through `UiState::replace_zapret_catalog`.**

The three `state.zapret_catalog = catalog` assignments were replaced by one funnel. It assigns the
fresh catalog and re-applies `Testing` plus an empty degree to the in-flight row, at that row's **own**
revision — no revision is invented for a value the store never wrote. The step's later patch arrives
with the bumped revision and replaces it through the normal guard. If the replacement no longer holds
the row (it was deleted), the marker is dropped rather than re-applied forever.

**3. `OperationFinished` for `ZapretTest` clears the marker before the read-back.**

A cancelled or failed sweep can end between the announcement and the step that would have replaced it.
Clearing first means a finished sweep cannot leave a `testing…` that no future event will clear.

**4. The store and the daemon are unchanged.**

`zapret_record_test` still never sees `Testing`; `zapret_testing_patch` still emits it at the row's
current revision with the degree cleared. The overlay repairs only the local copy of a fact whose
authority is the running operation.

## Consequences

* A catalog refresh, a restore or a late read can no longer make `testing…` vanish mid-probe.
* One writer and one replacement funnel: no second place decides which row is in flight, and no second
  place decides what a full re-read does to it.
* The three state tests cover the failure modes: the overlay survives a replacement, a finished sweep
  clears it, and a replacement that removes the row ends the in-flight state.
* A crash still leaves the database clean — there is no `Testing` row to clean up.

## Alternatives considered

* **Persist `Testing` in the store.** Rejected above: a transient UI state in a measured table, with a
  stuck-row failure mode.
* **Re-emit the announcement from the daemon on every catalog read.** The daemon does not know which
  row a TUI is watching, and a periodic re-emit is a second writer of the same fact.
* **Suppress catalog replacements while a sweep runs.** A stale catalog for the whole sweep, and a
  restore's truth would be withheld from the user for minutes.
