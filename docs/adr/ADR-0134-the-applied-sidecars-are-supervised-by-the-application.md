# ADR-0134 — the sidecars of the applied plan are supervised by the application

**Status:** Accepted (implemented in iteration 43)
**Date:** 2026-10-10
**Amends:** the rule stated in the doc of `neko-control/src/warp.rs` `up_spec` that there is "no
health tick". That rule is replaced by this one. The per-connect check remains.
**Numbering:** the chain handbook reserves ADR-0124…0133 for chain decisions. This decision takes the
next free number after that reserve so the reserve keeps its meaning.
**Introduced by:** iteration 43, the maintainer's report that WGx stops passing traffic after hours
of use and only restarting the whole application helps.

---

## Context

A WARP node's sidecar is the peer that the plan dials. Its process lives in the WARP actor. The
coordinator supervises the Xray primary (`primary_xray`) and, when that process exits, stops the
whole runtime and marks it failed (`detect_runtime_exit`). It does not know that a WARP sidecar exists.

So when a WARP sidecar exits while the plan is applied, nothing notices. Its `poll_exit` runs only
inside `up_spec`, that is, on the next connect of that node. Until then every connection through
the node is dead and the snapshot still reports the plan as applied. The symptom matches the
report exactly: traffic stops after a long session, and restarting the application restores it.

The fix is not in the actor. The actor cannot re-apply a plan it does not own, and the apply path
already restarts a dead sidecar when it is asked (`load_runtime_specs` calls `ensure_sidecar_for`
for every connection).

## Decision

1. `AppService` runs a supervisor every 2 seconds (`SIDECAR_SUPERVISOR_TICK`). It asks the WARP
   actor which of the **applied** plan's node sidecars have exited (`WarpEngineHandle::exited`).
2. If any have, and their cooldown has passed, it re-applies the plan with the same connections and
   `generation = applied.generation + 1`. The apply restarts the dead sidecars through the normal
   `ensure_sidecar_for` path and recompiles the plan with the port each new sidecar binds.
3. The cooldown is 15 seconds per node (`SIDECAR_HEAL_COOLDOWN`). A sidecar that dies at once after
   a restart does not cause a restart loop.
4. The supervisor reads the **applied** plan, not the desired one. If the runtime is failed, for
   example after the Primary exited, its connections are no longer applied and the supervisor does
   not revive them. Reviving a failed runtime is an explicit user action.
5. The supervisor's question is answered from the actor's own table. A busy actor (`RuntimeBusy`)
   means "ask again next tick", never "dead".
6. The user sees a `warn` event: "a WARP sidecar exited; restarting the connections that use it".

## Consequences

- A sidecar that dies mid-session is noticed within about two seconds and restarted, and the plan
  is rebuilt on the new port. The connections are interrupted once, which is the cost of a restart
  that was needed anyway.
- The apply uses generation `applied + 1`. A user action that lands in the same window produces a
  `Conflict`, which is logged as an error and reconsidered on the next tick.
- What this does **not** cover: a sidecar whose process is alive but whose tunnel is dead. The
  supervisor sees only process exit. Detecting a dead tunnel with a live process needs a bounded
  probe, which costs a request per tick and is a separate decision (see the working doc, open
  questions).

## Alternatives rejected

- **Supervise inside the coordinator.** The coordinator does not own WARP sidecars, and giving it
  the handles would couple the two actors.
- **Restart the sidecar inside the actor on exit.** The actor cannot rebuild the primary's config,
  and a restart that does not recompile the plan would leave the new port unused.
- **Probe the tunnel every tick.** Each probe is a real request through the tunnel. Done every two
  seconds it would be traffic the user did not ask for.
- **Keep "no health tick" and accept the failure.** That is the reported defect.
