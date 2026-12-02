# ADR-0264 — The sidecar actor has two lanes, stops a batch at once, and cancels queued starts

**Status:** Accepted (iteration 106)
**Date:** 2026-12-02
**Related:** `ADR-0118` (OS-chosen sidecar ports), `ADR-0144` (a silent sidecar is stopped by key),
`ADR-0244` (a probe releases its engine), `ADR-0262` (the measurement budget), `ADR-0263` (the sweep
guard), `crates/neko-control/src/warp.rs` (`WarpEngineHandle`, `stop_keys`),
`crates/neko-runtime/src/sidecar/process.rs`.

---

## Context

`WarpEngineHandle` was one `mpsc::channel(8)` into one actor task. The actor starts a sidecar
(`up_spec`), probes it, and stops it; a WARP start may spend up to `UP_BUDGET = 40 s` over variants.
The same task also served every test start and every `retain`.

Three properties combined badly:

1. **One lane.** A latency sweep issued its `UpSpec`s in one millisecond; the surplus waited on a
   180 s `send_waiting`. A user's `Enter` queued behind exactly the same batch, so switching appeared
   frozen while the footer still counted.
2. **Serial stops.** `stop_keys` called `RunningSidecar::stop().await` per process: `SIGTERM`, up to
   `STOP_GRACE = 2 s`, `SIGKILL`. A `retain` over N finished measurement engines cost N × 2 s on the
   actor; the observed 22-engine release is ~44 s, and every connect waited through it.
3. **No cancellation of a queued start.** When a sweep was cancelled or ended abnormally, its
   `UpSpec`s stayed in the queue. The actor then spent a full WARP budget starting engines that
   nobody would measure, and the sweep's closing `Retain` was queued behind them.

Additionally, `RunningSidecar::Drop` removed the files but deliberately left the child running. That
is how a panicked sweep's engines outlived their owner for the life of the application.

## Decision

**Two lanes**, `SidecarLane::Interactive` (`mpsc::channel(8)`) and `SidecarLane::Bulk`
(`mpsc::channel(64)`). The actor uses `tokio::select! { biased; ... }` and polls interactive first
on every iteration. A user connect uses `up_spec`; a measurement uses `up_spec_bulk`. The waits are
15 s for interactive and 180 s for bulk.

**A batch stop signals every process before waiting for any.** `RunningSidecar::begin_kill` sends
`SIGKILL` synchronously to every doomed child; `wait_killed` waits with one `STOP_GRACE` across the
batch (the futures run concurrently). N stops cost one grace, not N. These are ephemeral engines
with no state to flush; the config is swept after the wait either way.

**A bulk start carries the sweep's `CancellationToken`.** The actor checks it before starting, and
`RunningSidecar::start` checks it while waiting for the port. When the sweep ends abnormally,
`SweepGuard` cancels the token, so queued starts answer `Cancelled` immediately and an in-progress
start stops instead of spending the rest of its budget. The sweep's closing `Retain` now runs after
a short drain instead of after sixteen full starts.

**A dropped owner kills its child.** `RunningSidecar::Drop` now calls `start_kill` before aborting
its log tasks; `RunningTestProxy::Drop` does the same for the test proxy. `start_kill` is
synchronous, and tokio's orphan queue reaps the child once it exits.

## Alternatives

- Run the actor on multiple tasks: the registry and the process table are one owner by design;
  concurrent starts would need a lock around both and a second liveness story.
- Keep one queue and simply enlarge it: makes the interactive wait longer, not shorter.
- Give every command a priority number: a second queue is the smallest shape that guarantees the
  bias, and `select!` already provides it.
- Let `Drop` only mark the child for a later sweep: that is the leak this ADR removes.

## Consequences

- Easier: a switch waits at most one sidecar attempt, not a batch; a cancelled sweep drains in
  seconds; a dropped engine cannot keep tunnelling.
- Harder: two queues must stay in step about which commands are interactive; the test paths must
  pass the sweep's token or cancellation quietly degrades to "wait for the budget".
- What must be maintained: `stop_keys` is the one stop loop and must stay batch-shaped; new
  `Command::UpSpec` callers choose a lane deliberately, not by default.
- Verified: `cargo test -p neko-control` covers the scheduler and the store contract; the actor
  timing is a manual check (see the iteration report).
