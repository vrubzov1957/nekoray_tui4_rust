# ADR-0220 — A long move is a task, and the keys are never behind it

**Status:** Accepted (iteration 83).
**Date:** 2026-11-22
**Related:** `ADR-0158` (a keystroke never waits), `ADR-0057` (a child never inherits the terminal),
`ADR-0166` (deferred plane transitions), the `PendingWork` slots in `crates/neko-tui/src/app.rs`.

---

## Context

Every long backend transition already had a `PendingWork` slot: imports, plane switches, connects,
container-router probes, zapret exits, layer captures and WARP acquire/test. The chain toggle was the
last one still written as `rt.block_on(client.set_chain(..))` inside the modal's confirm handler.

That call takes the runtime's `move_gate` and then applies the plan. A WARP speed/latency sweep can
hold the same gate for minutes, so the reported sequence — `l`, `l`, `Shift+C` — froze the event
thread for the whole wait. Because the freeze is synchronous, `q` and `Ctrl+C` were queued but never
read: the interface looked dead, then processed the queued exits after the backend answered.

## Decision

1. **The chain confirmation spawns a task.** `PendingChain` holds the `JoinHandle` and the requested
   direction; the handler sets a notice and returns. The event loop polls `is_finished()` in the same
   place as every other slot and applies the result through `apply_pending_chain`.
2. **The slot is a move, so it is refused like one.** `refuse_while_switching` reports a chain change
   in flight, and a second `Shift+C` cannot race the plan the first is about to replace.
3. **Leaving is bounded.** On an embedded exit the event loop aborts any in-flight chain task user
   asked to leave and gives `stop_runtime` ten seconds; a stop that exceeds it is logged and the
   process leaves. The next start reconciles from the persisted journal.

## Consequences

- The event thread does no backend I/O for the chain toggle. The freeze class is closed for every
  move that has a slot; a future move is expected to add one rather than call `block_on`.
- A `q` pressed during the wait leaves promptly, at the cost of cancelling a half-applied move. The
  alternative — finishing the move first — is exactly the reported behaviour.
- `set_chain` itself is unchanged. This is a placement decision, not a second transaction.
