# ADR-0195 — a `harmful` verdict carries the comparison that decided it

**Status:** Accepted (iteration 70). Amends decisions 1 and 4 of `ADR-0190`.
**Date:** 2026-11-11
**Related:** `ADR-0092` (an empty degree is not a measurement), `ADR-0095` (a run cannot decide
"harmful" by itself), `ADR-0190` (the `test_reason` column), `migration 0022`,
`crates/neko-runtime/src/zapret/tester.rs`, `bins/nekotui/src/zapret.rs`.

---

## Context

Iteration 69 added `zapret_strategies.test_reason` and wired **one** constructor to it:
`ZapretTester::unusable_report`, the engine's own refusal. Everything a real run decided kept
`reason: None`, on the argument that a numeric verdict explains itself with its numbers.

That argument is right for `reachable` and `unreachable` and wrong for the two verdicts a run decides
*without* numbers. `degree()` returns an empty degree for `Error` and `Harmful` on purpose, so the
database row for either says one word, `0/0`, an empty `test_reason` and a timestamp. After iteration
70's live re-seed the maintainer's report was exactly that: seven `harmful` rows — including
`general ALT11 [flowseal]` on **zapret1**, which had looked fine before the re-seed — and no way to
tell a genuine measurement from a stale or broken one. All seven had `test_reason = ''`.

`Harmful` is not a property the run can read off its own probes. It is a **comparison**: none of the
nine endpoints answered through the strategy, while the control endpoints answered on the machine's
own path moments later (`ADR-0095`). The baseline probes are on the report but were never persisted;
`test_reason` was the one column that could hold the second half, and it was blank.

## Decision

**1. A run attaches a reason to `Harmful` and `Error`.**

`verdict_reason(probes, baseline, outcome)` builds the sentence from the same probe lists
`overall_outcome` read, with the counts the empty degree no longer shows. For `Harmful` it names both
halves — `0/9 endpoints answered through the strategy, while 2/2 control endpoints answered on the
machine's own path` — and cites `ADR-0095`. For `Error` it says that no probe reached an endpoint and
therefore nothing about the strategy was measured. Numeric verdicts still return `None`, so an
ordinary run clears yesterday's reason exactly as `ADR-0190` requires.

**2. `Unusable` keeps its own constructor.**

A refusal decided before any probe is issued has no counts to quote; its reason is the engine's words.
One fact, one writer: the run's constructor never invents a refusal, and `unusable_report` never
invents a measurement.

**3. The CLI prints `why` for every verdict that has a reason.**

Previously the `why` line sat inside the `unusable` branch. It moved below the verdict branch so
`harmful` and `error` read the same text the store keeps. The TUI still shows one word (`ADR-0092`);
`sqlite3` and the CLI are the surfaces that read the column.

**4. The seven pre-existing rows are re-measured, not backfilled.**

A reason built from a verdict alone would quote counts nobody measured. The rows in the live catalog
were produced on 2026-11-11 17:36–17:45, **before** the `tcp_ts_up` correction to
`general FAKE TLS AUTO v2` was packed, so their verdicts describe an argv the catalog no longer
holds. Re-running those strategies with `--refresh` replaces both the verdict and the reason with a
fresh observation. No row is edited by hand.

## Consequences

* `test_reason` is now populated for three verdicts instead of one, and a `harmful` row can be checked
  against the reference that licensed it instead of being taken on faith.
* The store's unconditional write (`ADR-0190` §3) remains: a cached answer is never recorded, so it
  cannot overwrite the reason of the run it came from.
* `ADR-0190`'s "only `unusable` sets it" and "the CLI prints it under a `why` line in the `unusable`
  branch" are superseded; its column, its unconditional write and its TUI decision are unchanged.
* A verdict is still a measurement of this network on this day. The reason explains the measurement;
  it does not turn `harmful` into a property of the strategy, and no verdict is rewritten to look
  better than what was observed.

## Alternatives considered

* **Store `answered = 0, total = 9` for `harmful` and suppress the number in the display.** Rejected
  in `ADR-0190` already: it puts `0/9` in the database for a finding that is "breaks everything", and
  the suppression is a second place for the same rule.
* **Persist the whole `baseline` as JSON.** A schema change for two endpoints whose only consumer is
  a sentence; the column already exists and answers the question a reader asks.
* **Backfill the seven rows with the verdict's definition.** Cheap, but it would put prose in a
  measurement column with no measurement behind it — the same mistake `ADR-0190` was written to stop.
