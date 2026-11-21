# ADR-0216 — Turning chain mode off releases its AUX channels, and the policy is one constant

**Status:** Accepted (iteration 80).
**Date:** 2026-11-21
**Related:** `ADR-0133` (`measured_via_chain`), `ADR-0169` (the TUN's AUX target),
`snapshot handbook §5.2`, `CD-01`, `CD-14`, `R2`.

---

## Context

Chain mode is a promise about **where traffic goes** (`R2`): an AUX channel added while the mode is on
exists to run behind the Primary's hop. Turning the mode off used to drop only `desired.chain`; every
AUX connection stayed in the plan. The listeners were still up, their generated configs had no hop in
them, and they silently became **direct** channels — the exact outcome chain mode exists to prevent,
arrived at by *leaving* the mode.

The opposite reading is defensible too: a user who turns the hop off may want the channels they had,
now direct, rather than losing them. The maintainer had not settled which is right, and asked for the
decision to live in a named constant rather than in a call site, with the current value releasing every
AUX.

There is a second, quieter state: a TUN that exited through an AUX (`ADR-0169`,
`tun_aux_port`). If the channel goes, the capture has no listener behind it.

## Decision

**1. The policy is a constant.** `neko_control::chain::RELEASE_AUX_ON_CHAIN_OFF: bool = true` owns the
answer. Its documentation states what `false` would mean (keep the channels and let them come up
independently), so flipping the product decision is one edit and nothing in `set_chain` restates it.

**2. The decision is a pure function.** `connections_after_chain_off(Vec<RuntimeConnection>) ->
Vec<RuntimeConnection>` reads the constant. With `true` it keeps only the Primary; with `false` it
returns the plan untouched. The Primary is kept in both readings: chain mode is a statement about the
AUX channels, and dropping the connection the user pressed `Enter` on would be a second, unasked-for
action. An AUX-only plan therefore releases everything, and the empty result is the honest answer —
not an invented Primary.

**3. `set_chain(false)` applies it once, then derives the rest.** It filters the plan through the
function, counts what was released, and recomputes `socks_enabled = !connections.is_empty()` from what
is left. That derivation is required: `DesiredRuntime::normalize` refuses `socks_enabled` beside an
empty connection list, so a release of every channel must also publish "no local listener".

**4. The TUN follows through the model, not through a second rule.** `normalize` already clears
`tun_aux_port` — and takes the TUN down — when no non-Primary member holds the port. `set_chain` does
not touch ports; the composition is pinned by a test so the reliance is visible.

**5. The log line says what the gesture cost.** One `chain.intent_changed` event carries
`enabled`, `generation` and `released` (the number of connections this call removed). It is emitted
after the branch, so a pre-flight refusal or a port failure logs nothing: the intent did not change.

## Consequences

- Turning chain off cannot leave a direct AUX listener behind. A user who wanted those channels back
  reconnects them with the mode off, deliberately.
- An AUX-only plan becomes empty and SOCKS is disabled in the same apply, which is a valid state
  (nothing connected) rather than an `InvalidArgument` from `normalize`.
- A TUN that was exiting through a released AUX comes down with it; the Primary TUN is unaffected.
- `released` makes the cost of the gesture visible in the log, so a "where did my channels go" report
  has an answer.
- Flipping `RELEASE_AUX_ON_CHAIN_OFF` to `false` changes only what survives; the log, the TUN
  behaviour and the plan validation are all downstream of the same list.

## Alternatives considered

- **Drop only the chain session and leave the plan alone.** Today's behaviour and the defect: the
  AUX listeners keep running with no hop, which is `R2` violated by omission.
- **Release in the runtime layer instead.** The runtime applies a plan; it does not own the product
  decision about what a plan means when an intent is removed. The intent is edited in `set_chain`,
  so the plan it publishes is complete there.
- **Always release, no constant.** The maintainer explicitly left the product question open; a
  constant is the smallest thing that keeps the answer reviewable and testable.
- **Keep the AUX but rewrite their configs to drop the hop.** That is the same direct channel with
  more machinery, and it leaves listeners running that no user asked to keep.
