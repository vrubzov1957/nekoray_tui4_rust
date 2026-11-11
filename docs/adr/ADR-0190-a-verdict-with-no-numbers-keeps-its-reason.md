# ADR-0190 — a verdict with no numbers keeps its reason in the row

**Status:** Accepted (iteration 69); decisions 1 and 4 **amended** by `ADR-0195` (iteration 70), which
extends the reason to verdicts a run decides rather than only to `unusable`.
**Date:** 2026-11-11
**Related:** `ADR-0092` (a run that reached no endpoint is not a verdict), `ADR-0094` (a strategy that
cannot be run is an observation), `ADR-0095` (a run cannot decide "harmful" by itself),
`zapret-strategy-audit-2026-11-11.md` §4.3 and §4.4, `docs/working/nekotui-rs-iteration-69-working.md`.

---

## Context

`unusable` and `harmful` are the two verdicts whose explanation is not a number. `degree()` returns an
empty degree for both on purpose (`ADR-0092`): `0/9` beside `unusable` would read as "unblocks nothing"
where the finding is "cannot be run at all", and beside `harmful` as "unblocks nothing" where the
finding is "breaks everything".

The cost of that decision was recorded by the audit and is the user's own report — "the results did not
update":

* the row shows one word and nothing else, so **a re-run that reached the same verdict looks identical
  to the previous run**; the only way to tell a fresh verdict from a stale one is the timestamp;
* the reason lived only in a `tracing::warn!` and in the text of one CLI invocation, and the daemon's
  log rotates at 10 MB — a run from the day before yesterday is already outside `nekotuid.log.4`.

So the observation was being *made* and then thrown away, which is the same failure `ADR-0094` fixed
for the verdict itself.

## Decision

**1. The report carries `reason: Option<String>`, and only `unusable` sets it.**

The refusal's own words — `could not mod tls`, `could not read bin/tls_clienthello_1.bin`, a bundle
that will not compile. On the report rather than in the caller's `PublicError`, because the caller is
about to **swallow** that error: a sweep must walk past a strategy it cannot run, and a reason left on
the error object is a reason written to a log that expires.

**2. The store keeps it in `zapret_strategies.test_reason` (`migration 0022`).**

One additive `ALTER TABLE … ADD COLUMN … NOT NULL DEFAULT ''`, the same shape `0006`/`0007`, `0011`,
`0013` and `0019` used. `''` rather than `NULL`, so a reader never has to distinguish "no reason
recorded" from "recorded as none".

**3. The column is written on every observation, `''` included.**

That is what makes a stale reason impossible: a strategy that was `unusable` yesterday and answers nine
of nine today must not still carry yesterday's refusal text beside today's green row. A conditional
write would have produced exactly that.

**4. The TUI does not show it. The CLI prints it. `sqlite3` reads it.**

The row stays one word — `ADR-0092`'s display decision is untouched — and this column exists so the
reason survives in the database. The CLI prints it under a `why` line in the `unusable` branch, because
the CLI is already the surface that prints a whole report. A future surface that wants to show it has
it; nothing today is obliged to.

## Consequences

* The reason outlives the log rotation, and a support question ("why is this row one word?") has an
  answer in the database rather than in a rotated file.
* A re-run that reaches the same verdict now differs from the previous one in `update_rev` **and** in a
  readable field.
* The schema version moves to 22, and the two additivity guards were repointed: `0022` is the first
  step to change an **existing** table, so `migration_20_is_additive`/`migration_21_is_additive` now
  undo it in their rewind and compare the altered table by **column superset** rather than by byte
  equality — no column may disappear, which is the property the handbook's rebuild warning is about.
* The audit's companion item — writing `answered = 0, total = probes.len()` for `harmful` and
  suppressing the number in the display — was **not** taken. It would put a `0/9` in the database for a
  verdict whose whole content is "both controls answered and none of the strategy's endpoints did",
  and the display suppression it relies on is a second place for the same rule. `test_reason` answers
  the question the audit was really asking ("what does this row mean?"), and `degree()` keeps one
  reader.

## Alternatives considered

* **A `cause` enum with the four known values.** A second vocabulary to keep in step with the engine's
  and the packer's, for text that is diagnostic rather than classified. The values come from whatever
  refused, and a new refusal would be an unclassified row.
* **Showing it in the TUI row.** The maintainer's constraint for this iteration, and the row is one
  cell wide: a 40-character engine message would take the space the numbers need.
* **Keeping the reason in the daemon's log and rotating it less.** Logs are for operations, not for
  state a UI renders; and the fix would have to grow the log's retention for one field.
