# ADR-0249: a chain without its carrier is not a chain, and a boot keeps trying

**Status:** accepted
**Date:** 2026-11-24
**Iteration:** 96
**Amends:** `ADR-0166` (a start restores what the daemon last saw) — the boot restore gains a
fail-closed carrier rule and a lazy retry.

## Context

**The report.** After a router reboot and a Windows reboot, the machine came up while the provider
was still down. `nekotuid` started, the TUI showed a green header a few minutes later, and the
connection was **not** the chain: the AUX channel was up on its own, outside the chain, and the
Primary (a WARP node) never came up — not after minutes, not after hours. A manual connect was the
only cure. With the network available at boot, the same snapshot restored correctly.

**What the code did.** `run_restore` T5½ asks each member's sidecar to start before the apply. A
WARP sidecar proves it carries traffic (`up_warp` → `up_inner`), so on a machine with no network every
attempt inside the start-up budget fails. The transaction then

1. dropped the failed member (`plan_without_unserved`),
2. wrote `plan.chain = Off` when the dropped member was the Primary,
3. applied the remaining AUX members — **each dialling its own node directly**,
4. persisted that degraded plan (`save_runtime_desired`), and
5. let the observation loop capture it.

So the snapshot the user wanted (a chain) was replaced, on disk, by a different topology (independent
channels). Nothing retried the carrier: the sidecar and upstream supervisors watch the **applied**
plan, which no longer contained the Primary, and `run_startup_restore` restores exactly once.

The fail-closed rule was already the product's on the gesture path: `toggle_aux` refuses with
`ChainRequiresPrimary` rather than running an AUX outside the chain. The restore was the one path that
violated it.

## Decision

**1. The restore fails closed when the chain's carrier cannot be started.**

If the snapshot's chain is `On` and the member that failed is the **Primary**, the transaction applies
nothing, restores the zapret exits it stopped, keeps the snapshot, and ends with the new code
`ErrorCode::ChainCarrierUnavailable`. It is logged at `warn`, once, in the sentence the user needs:
the chain's primary did not come up, the snapshot was kept, and nothing was applied outside the chain.

A failed AUX or third-level sidecar keeps its existing behaviour (the member is skipped, the rest of
the chain applies): those members are leaves, and a chain without a leaf is still a chain. Only the
carrier decides the topology.

**2. A boot restore retries lazily, with backoff, for as long as the intent stands.**

`spawn_startup_restore` watches the transaction it began. When the outcome is
`ChainCarrierUnavailable` **and** the snapshot had a chain, it spawns `retry_restore_until_up`:

- the ladder is `10, 20, 30, 60, 120, 180, 300` seconds and then a steady five minutes — a machine
  that is offline for hours costs one attempt per five minutes;
- one attempt is one ordinary restore transaction from the same row: it re-plans, re-asks every
  sidecar (the Primary included), and applies only if the carrier came up;
- the loop ends when the restore succeeds, when an applied plan exists (`desired.is_some()` — the
  user, or a later operation, owns the runtime), or when the auto row is gone or no longer the one the
  boot read. A failure for any other reason ends it too: a refusal does not become a success by
  waiting.

The retry is not capped in total, deliberately: abandoning a wanted restore because an outage outlasted
a constant is the same defect one layer up. It writes no row and holds no gate between attempts.

**3. Nothing else changes about the observation.**

A failed attempt applies nothing, so no non-empty observation is written and the row keeps the chain
for the next attempt and the next boot. A successful retry is captured like any other apply.

## Alternatives

- **Keep the degraded apply and warn.** It is what the product did, and it is what produced the
  report: a green header over a connection the user explicitly did not ask for. Fail-closed is the
  rule everywhere else in chain mode.
- **Roll the whole boot restore back and leave it to the user.** Correct but not the request: the
  maintainer asked for the carrier to keep trying by itself, and a boot is exactly when nobody is
  watching.
- **Retry inside the transaction (a loop in T5½).** It would hold the layer gate, the zapret exits and
  the operation for the whole outage — minutes to hours — and the interface would see a snapshot
  operation that never finishes. The retry belongs after the transaction, where each attempt is a
  complete, inspectable operation.
- **Bound the retry to N minutes.** The interesting outage is the one longer than any constant chosen
  in advance; the ladder's cost is one sidecar attempt per five minutes.
- **Retry on any failure.** A refused or malformed snapshot would then re-open a transaction every
  five minutes forever, and the reason for the refusal would be buried in noise.

## Consequences

- Easier: an offline boot ends in the **empty** state, which is honest, and heals by itself when the
  network arrives — no manual connect, no topology the user did not ask for.
- Easier: the same rule now covers the gesture path and the restore path: an AUX is never dialled
  outside its chain.
- Harder: a boot on a machine whose provider is down shows nothing connected for as long as the
  outage lasts. That is the intended reading of a chain: "connected" must mean "connected through the
  chain".
- Must be maintained: a second writer that applies a plan during the retry window would make the loop
  stop (`desired.is_some()`), which is the contract — the user's action wins.
- Verified by: `layer_slice::a_chain_restore_whose_carrier_is_down_applies_nothing` (a chain whose
  Primary's engine is unavailable leaves `applied.connections` empty and `applied.chain` off, with
  `ChainCarrierUnavailable` on the operation) and
  `auto_layer::tests::only_a_carrier_failure_on_a_chain_snapshot_is_retried` (the pure decision).
- Not verified live in this iteration: a real boot with the provider down. The state machine is what
  the tests pin; the manual step is in the report.
