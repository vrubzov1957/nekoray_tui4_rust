# ADR-0133 — a measurement through chain is marked by a constant flag on the result row (CD-14)

**Status:** Accepted (decision recorded in iteration 46; the tester's write path that sets it is deferred
to iteration 47)
**Date:** 2026-10-10
**Numbering:** the chain handbook reserves ADR-0124…0133 for chain decisions; this is the ADR-0133 the
handbook names for `CD-14`.
**Introduced by:** the chain implementation handbook §3.3, §5.3 and `CD-14`.

---

## Context

A chain measurement and a direct measurement of the same node can produce the same verdict and the same
numbers. Without a mark on the row, the result after a restart looks like any other result, and a user who
chose chain to hide their address sees a row that does not say whether chain was in the path (`ADR-0052`'s
class of defect).

The mark has to live where the result lives: the existing `servers`-summary row the tester already writes.
Introducing a second table or a second result shape is a new place for the same fact, which `R10` forbids
for a flag that is one bit of meaning.

## Decision

1. **One column, additive, default off.** Migration `0019` adds `measured_via_chain INTEGER NOT NULL DEFAULT
   0` (`servers` summary table). An ordinary measurement leaves it at `0`; a measurement whose plan carried
   an applied chain sets it to `1`. The column is additive and side-by-side (`foundation handbook 7.1,
   7.7`), so a pre-migration database reads every row as `0` — the correct answer for a database that never
   ran chain.
2. **The flag is a constant on the row.** The tester sets it to `1` when the measurement ran through a
   chain, and never to anything else. There is no per-measurement chain id, no chain start time, no chain
   topology in the row. The row says *through chain or not*, which is the question a reader has.
3. **The flag is set by the tester's write path.** The tester is where the result is written, and chain is
   a property of the plan that produced the test config. So the flag belongs to the tester's result write,
   not to the coordinator or the runtime.
4. **The tester's chain context is deferred to iteration 47.** The tester has no chain context today — it
   compiles a test config from a spec and a port, and chain is a property of the runtime plan, not of a
   single server spec. Building the `measured_via_chain` write into the tester needs the same
   `AppService` harness the handbook reserved for `chain_slice.rs`, which does not exist in
   `neko-control/tests/`. So the decision is recorded now (the column, the default, the meaning), and the
   write path is built in the iteration that gives the tester that harness.

## Consequences

- The result row after a chain measurement says, in one column, that chain was in the path. The UI and the
  API read the same column; neither invents it.
- A database that has not run migration `0019` reads every row as `0`. That is correct: before the migration
  no measurement could have been through chain, because chain did not mark its results.
- The flag is not a chain id, not a chain topology, not a timestamp. It is one bit. If a later iteration
  needs more (for example, which hop the measurement used), it adds that as a separate column, because this
  decision is only about *whether* chain was in the path.
- The tester's write path is the only place that sets it, so the flag cannot be set by a row edit, by an
  import, or by the fold. A chain measurement's flag survives exactly as long as the row does.

## Alternatives rejected

- **A second result table for chain measurements.** A second place for the same verdict and numbers; a
  reader that wants both has to join; and the chain result is the same measurement, just marked.
- **A chain id column naming which chain the measurement used.** The chain is not persisted as an object
  (ADR-0124); there is no chain id to store. The question a reader has is *through chain or not*, and that
  is the flag.
- **Deriving the flag from the runtime snapshot at read time.** The snapshot is in memory and transient;
  the result row persists across restarts. A persisted result must carry its own mark.
- **Setting the flag in the coordinator or the runtime.** The coordinator does not write results; the
  runtime does not know the measurement's verdict. The tester writes the result and is the place that knows
  whether chain was in the plan — once it has the harness to know it at all.

## Verification

- The migration `0019_chain_measured.sql` is the deferred artifact: it is not created in iteration 46, and
  the handbook's step 6 (documentation and release) lists the migration among the deferred items. When it is
  created, it is the next migration after `0018_warp_group_label_backfill.sql` and follows the foundation
  handbook's side-by-side rule.
- The tester's write path that sets `measured_via_chain = 1` is deferred to iteration 47. No test in
  iteration 46 asserts the flag, because no path sets it yet.

## Related records

- `CD-14` — the handbook decision: one column, additive, default 0, set by the tester.
- `ADR-0124` — the session is not persisted. The flag is not a session id; it is a mark on the result row.
- `ADR-0134` — the applied sidecars are supervised. A chain measurement's flag is independent of the
  supervisor; the supervisor restarts sidecars, it does not mark results.
- `chain_slice.rs` and the tester's chain context — the deferred harness that the write path needs.
