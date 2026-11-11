# ADR-0188 — a strategy measured bad is filtered at seeding, not deleted from the corpus

**Status:** Accepted (iteration 69).
**Date:** 2026-11-11
**Related:** `ADR-0081` (the pack is a reproducible artifact), `ADR-0094` (a strategy that cannot be run
is an observation, not an error), `ADR-0096` (the class-B packing defects),
`zapret-strategy-audit-2026-11-11.md` §4.2 and §5, `docs/working/nekotui-rs-iteration-69-working.md`.

---

## Context

The audit re-measured twenty of the catalog's `unusable`/`harmful` rows and found all seven it sampled
still reproducing, and it separated them into three classes that need three different answers:

* **Class A — the strategy really is incompatible with this engine.** `could not mod tls`: the
  strategy declares `--dpi-desync-fake-tls-mod=rnd,dupsid` on a 4-byte literal, and `nfqws1` refuses
  the whole command line because `fake-tls-mod` needs a real `ClientHello`. Five of the seven.
* **Class B — our packing is at fault.** `could not read bin/tls_clienthello_1.bin`: the blob never
  materialised. `bystro292_1 [zapretgui]` is the one remaining confirmed case. A strategy in this class
  may work once the packing is fixed, so it must not be written off.
* **Class C — the strategy breaks everything.** `harmful`: zero endpoints answered *and* both control
  endpoints answered on the machine's own path. Six `nfqws2` rows, one family, one date.

Two of the three must not be "fixed" by deleting them from the corpus: the corpus is a vendored copy of
upstream (`ADR-0081`), and a deleted file is a divergence nobody can see. The catalog, on the other
hand, should not carry a row that is known to break every connection — the user's own complaint was
"9/9, but it does not work", and a `harmful` row is worse than that.

## Decision

**1. The list is a file, not a code path: `packaging/zapret-pack/known-bad.toml`.**

Seven measured entries, each with `source`, `name`, `engine`, a `verdict` and the `evidence` that
produced it. `Verdict` is a three-value enum — `unusable`, `harmful`, `broken-by-conversion` — because
the three classes need three different readings: one is a fact about the strategy, one about the
engine's behaviour, and one about **our** packing. Collapsing them into `unusable` is what made
`bystro292_1` look like a strategy to write off when it is a defect to fix.

**2. The filter runs at the seed boundary, and it is one predicate with two callers.**

`SeedFilter { known, include_skipped }` in `neko-control` is consulted by `import_directory` (before
`import`) and by `pack_install` (through `pack_install_filtered`). One predicate, because a filter
wired into the importer and forgotten in the pack path would install exactly the row the audit
measured as harmful — which is why the pack path has its own test.

**3. A skip is reported, never silent.**

`ZapretSkip { source_file, name, engine, verdict, reason, evidence }` rides on both reports
(`ZapretBatchOutcome.skipped`, `ZapretPackInstallReport.skipped`) and counts toward the total, so
"149 total, 144 imported, 5 skipped" is a statement the CLI can print. A silent filter would be the
same defect as a silent drop in the preset parser.

**4. `--include-skipped` is the override, and it is per-invocation.**

The list is a *seeding* default, not a property of the corpus: one flag puts the row back without
touching a committed file. That is the difference between a filter and an edit, and it is asserted —
the pack test installs the whole allowlist with the flag and expects exactly one row to appear.

## Consequences

* A fresh seed of the supplier corpus reports **149 total, 144 imported, 5 skipped**; the pack path
  reports **18 added, 1 skipped** (`general ALT11 [flowseal·z2]`). Both measured through the real CLI
  on a throwaway home, and both pinned by tests.
* The corpus keeps every file it had. A strategy that is filtered today can be re-checked tomorrow,
  and the entry's `evidence` says what to re-check.
* `broken-by-conversion` is a verdict the product can act on later: the class-B entry names the missing
  blob, which is the input a future fix needs.
* A wrong entry is a one-line edit to a data file with a reason beside it, not a code change.

## Alternatives considered

* **Delete the bad rows from the corpus and the packs.** Hides the divergence from upstream and throws
  away the evidence; a deleted strategy cannot be re-measured.
* **Filter inside `neko-import`.** The importer is a pure parser; it does not know which catalogue the
  caller is building, and a filter there would also apply to the golden-IR fixtures.
* **Mark the row `harmful` in the database and let the TUI dim it.** The row still exists, so a sweep
  still probes it, and `plan_test_route` still starts a container for it — nine timeouts and one
  container, per sweep, to re-learn what the audit measured.
