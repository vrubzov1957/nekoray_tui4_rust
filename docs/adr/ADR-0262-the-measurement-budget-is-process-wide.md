# ADR-0262 — The measurement budget is process-wide, and a probe owns its node

**Status:** Accepted (iteration 106)
**Date:** 2026-12-02
**Related:** `ADR-0117` (the sidecar is a loopback prerequisite), `ADR-0118` (OS-chosen sidecar
ports), `ADR-0244` (a probe releases its engine), `ADR-0263` (a sweep always reaches a terminal
state), `ADR-0264` (the sidecar actor's lanes), `crates/neko-control/src/test_scheduler.rs`,
`crates/neko-control/src/app.rs` (`ProbeLease`), `crates/neko-control/src/warp/app.rs`
(`release_probe_sidecar`).

---

## Context

Two independent knobs decided how many engines a test run could open:

- `LATENCY_TEST_PARALLELISM = 32` was applied **per sweep** through `buffer_unordered(32)`;
- a group's scope is its own key in `OperationRegistry`, so the interface can start a latency sweep
  for one group, another for a second group and a speed sweep for a third.

On 2026-12-02 the user ran three latency sweeps and three speed sweeps at once. The product opened
one sidecar and one test proxy per probe; three latency scopes alone could ask for 96 probes. The
next `xray` spawn answered `Too many open files (os error 24)`, and the failure was attributed to a
node's row.

The limit that matters is a property of the **machine** — descriptors, child processes, provider
tolerance — not of a group. A per-sweep constant cannot enforce it, and a second constant for "how
many sweeps" would only move the multiplication into configuration.

The old release path also computed a keep-set from **one sweep's** in-flight set
(`TestInFlight::keys`). With concurrent sweeps, sweep A's `retain` stopped the sidecars sweep B was
dialling.

## Decision

**One `TestScheduler` per process** (`crates/neko-control/src/test_scheduler.rs`), held by
`AppService`'s `Inner`:

- a `Semaphore` of `DEFAULT_CONCURRENCY = 16` permits, acquired by every probe — latency, speed and
  the one-shot CLI path — before the row is painted `testing…`;
- a per-node **refcount** (`enter`/`leave`) rather than a set, because latency and speed may measure
  the same row at the same time;
- `active_ids()` is the union every sweep-end retain must keep.

**A probe owns a node through `ProbeLease`.** The lease holds the semaphore permit and the node's
refcount for the whole probe (sidecar start, test proxy, measurement). Dropping it gives the slot
back and, when it was the **last** owner, calls `AppService::release_probe_sidecar(id)`. That call
stops exactly that node's sidecar, unless the node is in the plan. The per-completion `retain` and
its per-sweep keep-set are gone.

**An interactive connect pins its engine until the plan names it.** `connect_primary` and
`toggle_aux_locked` start a WARP sidecar *before* they publish the `desired` plan, because the apply
dials the row and needs the listener. A probe finishing in that window would see the node outside
the plan and stop the engine the connect is about to use. `SidecarPin` is a refcounted RAII claim
held across the preparation; `plan_sidecar_keys` is the plan **plus** the pins, so both the per-probe
release and every sweep-end retain keep that engine. The pin is dropped on success and on every
refusal, so it cannot outlive its connect.

Sixteen is chosen against the descriptor budget: one probe holds a sidecar (a child and a stderr
pipe) and a test proxy (a child and two pipes) plus its own sockets — roughly five descriptors — so
sixteen probes stay near a hundred beside the plan and the database, under the 256 a launchd-style
process receives.

## Alternatives

- Keep 32 per sweep and lower it: still per sweep; three scopes would multiply it.
- A machine-wide `retain` after each completion: O(N) stops on the single actor, and it still needs a
  process-wide keep-set to be correct.
- A configuration knob: the user did not ask for a speed limit, and a wrong value fails at the
  descriptor table rather than in the setting's help text.

## Consequences

- Easier: the number of live engines is bounded by one constant regardless of how many groups the
  user starts; a released node cannot kill another sweep's engine or a connect that is starting one.
- Harder: a single sweep starts at 16 concurrent probes rather than 32; the batch barrier remains,
  so the wall-clock for one large group is longer. That is the price of not exhausting the machine.
- What must be maintained: any new measurement path must acquire a `ProbeLease`; any interactive
  path that starts a sidecar before its plan is published must hold a `SidecarPin` across that
  window; `DEFAULT_CONCURRENCY` is reviewed with the descriptor budget, not with benchmark results
  alone.
