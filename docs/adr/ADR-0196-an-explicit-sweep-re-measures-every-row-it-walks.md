# ADR-0196 — an explicit `l` sweep re-measures every row it walks

**Status:** Accepted (iteration 70).
**Date:** 2026-11-11
**Related:** handbook §9.4 (`zaprs-implementation-foundation-handbook-v1.md:733-747`), `ADR-0040`
(the strategy sweep), `ADR-0044` (the exit is the probe's path), `ADR-0187` (a full house is measured
twice), `crates/neko-control/src/zapret.rs`, `crates/neko-control/src/app.rs`.

---

## Context

`ZapretService::sweep_step` called `test(&id, false, …)`. The `false` was written down as deliberate:
"§9.4's rate-limit is not a UI hint that a sweep may bypass". Since the rate-limit began seeding
itself from the database row, that decision acquired a second meaning it did not have when it was
made. A row measured by a previous sweep inside the 60-second window is answered from the persisted
observation with **no network I/O**, so the step returns in the same tick as its `testing…`
announcement and the row settles immediately on the verdict it already had.

The maintainer's report: pressing `l` "skips past the rows that were tested" instead of walking them
one by one. The selector list is not the culprit — `zapret_sweep_selectors` takes every id from the
cursor down and was never filtered — but a walk whose rows resolve instantly is indistinguishable
from one that skipped them. Iteration 68/69 made each step slower (the h2 second pass and the
baseline), so a cached row became a visible discontinuity.

Two readings of §9.4 were possible. The handbook says the window must not be bypassed by **repeated
pressing** of `Test`, and the protection lives in the service, not the UI. It also says the window
exists so a *process* does not re-probe the same strategy inside a minute. An explicit sweep is a
different command: one operation, walking a list of distinct strategies once each.

## Decision

**1. `sweep_step` passes `refresh = true`.**

Each row the sweep walks is measured again, in catalog order, including rows that already carry a
verdict. `refresh` already existed as the service's bypass (`just zapret-dev-test --refresh`); the
sweep now uses the same path rather than growing a second rule. It forgets the in-memory observation
and skips the database seeding, so neither half of the window can answer the step.

**2. §9.4's 60-second window is unchanged for every other caller.**

`ZapretService::test(selector, false, …)` still returns the persisted observation with no I/O, across
processes. The tester still owns the rule. No interval was shortened, no jitter was removed, and no
UI-side bypass was added. `ADR-0187`'s second h1/h2 pass still runs only on a full house.

**3. Repeated pressing is still not a bypass, for a structural reason.**

`begin_test` refuses a second `OperationKind::ZapretTest` on the `zapret:sweep` scope, and the TUI's
`l` cancels a running sweep rather than starting another. One sweep therefore issues exactly one
measurement per strategy. Double-pressing `l` cannot produce a second probe — which is the guarantee
§9.4 actually asks for.

**4. The selector list stays unfiltered.**

`a_sweep_keeps_rows_that_were_already_tested` pins that a row with a verdict, a timestamp and a
degree is still walked. A filter here would be a second, quieter way to skip, and would drift from the
operation's own "N strategies from the cursor down" message.

## Consequences

* `l` costs one real measurement per row again. A 193-row sweep is no longer cheap when pressed twice
  in a minute — but the second press cancels the first, so the cost is bounded by one sweep.
* `ZapretSweepStep::from_cache` is `false` for sweep steps. The field remains for the single-strategy
  `test` path and for a cancellation, which still produces no observation.
* `emit_zapret_step` still re-reads the row rather than trusting the report, so the event names the
  revision the store actually wrote.
* The handbook's sentence about repeated pressing is **not** contradicted; this ADR is the record of
  why a sweep is not a repeated press. A future change that weakens the interval itself still needs
  its own ADR, as §9.4 requires.

## Alternatives considered

* **Keep the cache and make cached rows visibly stepped.** A UI animation cannot turn a suppressed
  measurement into an observation; the maintainer asked for the rows to be tested, not merely shown.
* **Bypass the window only for rows not tested in *this* sweep.** Two definitions of "recent" in one
  operation, and the extra state would have to live outside the tester that owns the rule.
* **Raise `min_interval_per_strategy` so nothing is ever cached.** That weakens the guarantee for
  every caller to fix one command.
