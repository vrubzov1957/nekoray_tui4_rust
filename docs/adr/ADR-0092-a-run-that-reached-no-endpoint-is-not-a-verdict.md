# ADR-0092 — A run that reached no endpoint is not a verdict, and its degree is empty

**Status:** Accepted
**Date:** 2026-10-07
**Introduced by:** iteration 32. `tests4.png` was read as "zapret2 has been broken" because one row in
it showed `0/9`; that row's stored verdict was `error`, and the number was a count of probes that never
reached an endpoint.
**Rules invoked:** §22 п.26 (an unconfirmed thing is marked explicitly), §6.1 (the verdict vocabulary
is a contract), §22 п.9 (the tester's rate-limit is not weakened — unchanged here).

---

## Context

`TestOutcome` and `ZapretTestDegree` answer two different questions, and the split is deliberate
(`neko-domain::ZapretTestDegree`'s own doc says so): the verdict is a four-value judgement, the degree
is the measurement the judgement was made from. `overall_outcome` (tester.rs) draws the verdict from
the per-endpoint outcomes:

* **every** endpoint answered → `Reachable`;
* **no** endpoint answered and at least one was cut → `Unreachable`;
* **no** endpoint answered and **none** was cut → `Error`.

The third case is the one that matters here. It is reached only when every probe failed *without a
connection being cut* — DNS, connect, or another transport failure — which is the machine having no
usable network, not the strategy failing at its job.

`ZapretTestReport::degree()` computed `answered`/`total`/`clear_groups` from the probes
**unconditionally**, with no reference to the verdict. For the third case that produced
`{ answered: 0, total: 9, clear_groups: [] }` — which is arithmetically true and semantically false.
`total: 9` claims nine endpoints were exercised against the strategy; what happened is that none of
them was reached.

The two halves then disagreed in the UI, and the UI preferred the wrong one. `zapret_test_display`
renders the degree when it is non-empty and the verdict only when it is empty or absent, so an `Error`
row was painted `0/9` in grey (`zapret_degree_color`: `≤2` is `MUTED`) — the same cell a genuinely
all-cut strategy gets. In `tests4.png` that row stood first in the zapret2 block, and the whole engine
was read as broken on the strength of it.

## The finding

The degree was the only place in the subsystem where the verdict was not consulted. Everything
downstream already treats "no measurement happened" as a real state and handles it correctly:

* `neko-store`'s `row_zapret_summary` reads `test_total` as the discriminator and maps `0` to
  `last_test_degree: None`, with the comment that "a zero total is what the column *means*";
* `zapret_test_display` falls back to the verdict when the degree is absent;
* `probe_and_record` already skips the write for a cached report, whose degree is empty by
  construction.

So the fix is not a new state, a new column or a new rendering path: it is `degree()` honouring the
rule the rest of the subsystem was already built on.

## Decision

**A report whose verdict is `TestOutcome::Error` has an empty degree, whatever its probes counted.**

1. **`ZapretTestReport::degree()` returns `ZapretTestDegree { answered: 0, total: 0, clear_groups: [] }`
   for `TestOutcome::Error`.** The early return is the whole change; the counting path below it is
   untouched.
2. **The store, the TUI and the event carry no change**, because `test_total == 0` already means "no
   observation" everywhere it is read. An `Error` row therefore loses its numbers and renders its
   verdict, which is `error`.
3. **`nekotui zapret test` says so in words.** For an `Error` report the CLI prints
   `no verdict: none of the N probes reached an endpoint (0 answered, 0 cut) — nothing here is a
   measurement of the strategy` instead of `0/9 endpoints answered`. The per-probe lines are unchanged,
   so the `detail` that says *which* failure it was is still on screen.
4. **`0/9` keeps its old meaning and is not suppressed.** It now means exactly what it says: nine
   endpoints probed, none answered, at least one cut — a strategy that did not do its job. That is a
   verdict, and it is one a user must keep seeing.

## Measured result

- **Guard test** `an_error_has_no_degree_where_an_all_cut_run_has_a_zero_one` (`neko-runtime`): a
  target set that all fails with `Dns`, and one that all fails with `Connect`, both yield
  `TestOutcome::Error` from `overall_outcome` and an **empty** degree; a set that is all `Cut` yields
  `Unreachable` and `0/9`. The verdict is taken from `overall_outcome` rather than passed in, so the
  test fails if either half of the pair moves.
- **The row that started this** was confirmed to be `error` in the catalog, and the only such row out
  of 192 (`SELECT test_outcome, count(*) … GROUP BY 1` → `error|1`).
- **The regression itself does not exist.** Recorded in the iteration-32 working doc as F1–F9: the IR,
  the compiled argv, `rule.nft`, `singbox.json`, every staged asset byte and the exit image are all
  identical between the state `tests3.png` was taken from and the current tree, and a live re-run
  reproduces `tests3`'s numbers rather than `tests4`'s. What `tests4` shows is one run that landed on
  the slow branch of a single unstable endpoint (`youtube-video-redirect`, 167–427 ms when it answers,
  5001 ms — the whole budget — when it does not) plus this one `Error` row. `clear_groups` requires
  **all four** YouTube endpoints, so one timeout is enough to drop the `Y` badge for the whole row,
  which is what read as "YouTube does not open".

## Alternatives considered

**Keep storing `0/9` and fix only the colour.** Rejected: the colour was not the misleading part. The
number is what a user reads, it is what the column means everywhere else, and `0/9` in grey is exactly
what a genuinely all-cut strategy gets. A palette that distinguished the two would be a second encoding
of the verdict in the view — the thing `clear_groups` was deliberately moved out of the view to avoid.

**Add a `TestOutcome` variant for "did not measure".** Rejected: `Error` already is that variant, its
documented meaning is "no endpoint answered and nothing was cut", and `Unknown` already covers "never
tested". A sixth value would be a rename with a migration attached.

**Store the failure reason (`detail`) so `error` is diagnosable from the row.** Deferred, not rejected:
it is a schema change plus a migration, and it answers a different question ("why did the probe not
arrive") than the one this ADR settles ("is `0/9` a verdict"). The iteration-32 working doc carries it
as open work.

**Suppress the degree for any run with `answered == 0`.** Rejected: that would erase the all-cut case,
which is a real measurement and the single most common shape in this catalog — nine of the nineteen
z2 flowseal rows are all-cut, and calling them "no measurement" would hide the finding that a wide
profile with only a negative filter matches unblocked traffic too (ADR-0089).

## Consequences

- **`0/9` and `error` are no longer the same cell.** The first is a strategy that failed; the second is
  a run that failed to measure one. A reader can now tell them apart without opening the database.
- **The rule is now in two places and they cannot drift**: `overall_outcome` decides the verdict, and
  `degree()` reads it. The guard test pins the pair.
- **A stored `error` row loses its numbers on the next write.** Existing rows written before this ADR
  keep their `test_answered`/`test_total` until re-tested — the degree is a stored column, and this
  change does not rewrite history. A catalog with one such row shows `error` for it after the next
  `zapret test`.
- **The failure reason is still not persisted.** The CLI shows it, the TUI cannot. That remains open
  work, and it is now the only thing standing between a user and the reason a row says `error`.
