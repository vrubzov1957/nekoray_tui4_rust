# ADR-0263 — A sweep always reaches a terminal state and takes its transient status back

**Status:** Accepted (iteration 106)
**Date:** 2026-12-02
**Related:** `ADR-0244` (a probe releases its engine), `ADR-0262` (the process-wide budget),
`ADR-0264` (the actor's cancellation and lanes), `crates/neko-control/src/app.rs`
(`SweepGuard`, `end_interrupted_sweep`, `TEST_STALL_TIMEOUT`), `crates/neko-store/src/actor.rs`
(`clear_running_tests`, `reset_running_tests`).

---

## Context

A latency or speed sweep writes `TestStatus::Running` to each row before it measures it. That value
is a statement about **this process**, not a measurement. The sweep drivers left their loop with
`return` on three paths:

```text
if cancellation.is_cancelled() { return; }
```

The normal end published the final progress, called `operations::finish` and retained the sidecars.
The early returns did none of those things, and a panic in the task did not either. The futures in
`buffer_unordered` were then dropped: `RunningTestProxy` had no `Drop`, so its `sing-box` kept
running, and `RunningSidecar::Drop` deliberately did not kill its child.

On 2026-12-02 the live process was found with:

- 52 rows persisted as `running` (they had no operation behind them after the task stopped);
- 32 test `sing-box` processes and 22 `sing-box-lx` sidecars still alive;
- one zombie child, which is what a dropped and unreaped child looks like;
- a footer that stayed at `0` because the operation was never moved to a terminal state.

The rows also survived a restart: nothing reset `running` at startup, so "testing…" was permanent.

## Decision

**One guard per sweep** (`SweepGuard`) owns the terminal obligations. The sweep disarms it on its
own normal end; otherwise its `Drop` cancels the sweep's token and spawns
`AppService::end_interrupted_sweep`, which:

1. clears `running` on the sweep's rows **only** in the database, publishes the new revision through
   the catalogue and `ServerPatched` so the table leaves `testing…` without a reload;
2. finishes the operation with an "interrupted" message, so the footer stops claiming progress;
3. retains the plan plus every node another live sweep still measures.

Count surgery is deliberately **not** part of this: a probe's `ProbeLease` gives its own count back
when its future is dropped, and clearing another sweep's count would stop that sweep's sidecar
mid-measurement.

**A stall watchdog** wraps `probes.next()` with `TEST_STALL_TIMEOUT = 150 s`. Every probe has its own
budget, but a dependency can still park a future; the watchdog turns that into the interrupted path
instead of an indefinite `0`.

**Startup repairs the past.** `AppService::new` calls `DbHandle::reset_running_tests()` once, before
the catalogue is loaded. A measurement does not survive the process making it, so `unknown` is the
only honest status for a row left `running` by a crash or force-quit.

**The one-shot path repairs its own rows.** `latency_current` / `latency_all` have no operation strip,
so they do not take a `SweepGuard`; their watchdog drops the in-flight probe stream first and then
calls `clear_running_rows` on the ids it was given. Dropping the probes before the repair matters: a
probe between its `running` write and its verdict must not write after the repair.

## Alternatives

- Do not persist `running` at all; derive the badge from an in-flight event. Correct, but a much
  larger change to the catalogue and every client, and the row's own last verdict is useful beside
  the transient badge.
- Rely on the process exit to clear the rows: it does not — the values are in SQLite.
- A longer per-probe timeout: does not help a dropped future or a panic, and hides the cause.

## Consequences

- Easier: every visible "testing…" has an operation behind it or is cleared within one startup;
  a cancelled sweep no longer leaves engines or a busy footer.
- Harder: a sweep finalises its rows through a store write on the abnormal path; that write is one
  statement per row and runs once per sweep, not per probe.
- What must be maintained: any new sweep-shaped loop must create a `SweepGuard` and wrap its
  `next()` with the watchdog. The guard's message is the user-visible reason, so it must name the
  tester (`latency`/`speed`), not the internals.
- Known limitation: if latency and speed measure the **same** row concurrently, one sweep's
  interruption clears the other's `running` badge; the other probe re-marks it when it starts. The
  verdicts themselves are unaffected.
