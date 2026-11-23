# ADR-0241 — The third level starts after the AUX and fails on its own

**Status:** Accepted (iteration 90).
**Date:** 2026-11-23
**Related:** `ADR-0240` (one process per chain), `ADR-0169` (the TUN names a channel by port),
`crates/neko-runtime/src/coordinator.rs::{apply, apply_mega, detect_runtime_exit, mega_status}`,
`crates/neko-domain/src/runtime.rs::{RuntimeSlot::Mega, SlotStates::mega}`,
`crates/neko-domain/src/chain.rs::ChainSnapshot`.

---

## Context

The runtime has an order: Primary, then AUX, then TUN. A TUN that starts before the channel it dials
is a capture whose exit has no listener, which is why the existing code applies them in dependency
order and reports the TUN's failure as the apply's failure.

The third level sits between the AUX and the TUN:

- it dials the AUX's internal `mega-in` listener, so it cannot start before the AUX;
- a TUN may be pointed at its public `308n` channel, so it must start before the TUN.

It is also **optional**. The user connected a chain; the third level is an extension of it. Treating
a child's failure like the AUX's failure would undo a working two-level runtime for a feature the
user can live without, and would make the failure look like a full disconnect.

## Decision

**1. The order is Primary → AUX → each mega → TUN.** The AUX's `mega-in` listeners are part of its
config and its readiness, so the AUX is fully up before a child is started.

**2. A failed child is local.** `apply_mega` prevalidates and starts each child independently. A child
that fails is absent from the applied set; its siblings and the two-level runtime are untouched. The
apply returns **success** with:

- `AppliedRuntime.status = Degraded`,
- `SlotStates.mega` = `Running` when all planned chains run, `Degraded` when some do, `Failed` when
  none does, `Stopped` when none was planned,
- `AppliedRuntime.last_error` naming the failure,
- a `chain.mega_failed` log record,
- `ChainSnapshot.mega` listing **only** the chains that run.

**3. The TUN follows its channel.** If `tun_aux_port` names a third-level channel that did not start,
the TUN is not started (and a TUN from the previous plan is stopped), with an error that names the
reason. This is the same rule an AUX target already has: a green TUN over a dead exit is the state
the interface must not claim.

**4. Dependents go down with their dependency.** If the AUX exits, every child is stopped (its entry
lived in the AUX). If the Primary exits, the chain is gone and the children go with it. If a child
exits, only that child is removed, `ChainSnapshot.mega` loses it, the slot state becomes `Degraded`,
and a TUN pointed at it is stopped.

**5. No applied chain, no child.** With intent on but no applied chain there is no `chain-in` for the
AUX to hop through; children are stopped rather than started into a chain that is not there (`S-A`).

## Consequences

- Easier: the footer and the map can count applied chains (`ChainSnapshot.mega.len()`) rather than
  intended ones, which is what `(N+M)` needs in iteration 92.
- Easier: an operator reading `applied.last_error` sees why the third level is missing without the
  two-level chain looking broken.
- Harder: `apply` now has two failure grades — fatal (Primary, AUX, TUN) and degraded (third level) —
  and a caller that treats every non-`Ok` as "the runtime is down" must read the snapshot, not just
  the error.
- Harder: the health poll must poll several processes instead of one slot.
- Must be maintained: the `Mega` slot state is an aggregate, so a consumer that needs per-chain state
  reads `ChainSnapshot.mega`; the slot helper only answers "all of them" (`runtime_slot_ready`).
- Not decided here: whether a child should be retried automatically when its parent's internal port
  changes. The next apply rebuilds it (the hash covers the hop target); no loop was added.

## Alternatives considered

- **Roll back the whole apply when a child fails.** The user loses a working AUX for an optional
  third level, and the failure reads as a full disconnect.
- **Start the children before the AUX and let them reconnect.** A SOCKS hop to a listener that does
  not exist yet fails at start and reports an error for an ordering the product can simply get right.
- **Start the TUN anyway.** It would be a green capture over a dead exit — the exact claim the TUN's
  readiness rule exists to prevent.
- **Let the AUX's exit take the children down implicitly.** The processes would keep public ports and
  log reconnects against a hop that is gone; stopping them is the honest state.
