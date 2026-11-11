# ADR-0198 — near-duplicates are documented, not filtered

**Status:** Accepted (iteration 70).
**Date:** 2026-11-11
**Related:** `ADR-0081` (a vendored strategy is named by source, engine and upstream name),
`ADR-0188` (`known-bad.toml` is a seeding filter), `ADR-0189` (a name held on two engines carries its
engine), `packaging/zapret-pack/known-duplicates.toml`,
`crates/neko-import/src/zapret/known_duplicates.rs`, iteration 26 report §26, iteration 31 report §9.

---

## Context

The `zapretgui` supplier ships 140 nfqws1 rows and 2 nfqws2 rows; Flowseal ships 22 z1 plus 19 z2
ports, and `bobr` one z2 row. The maintainer's note was that the zapretgui rows are "different
versions of Flowseal under different masks", and the request was to record the near-duplicates in a
`known-duplicates.toml` analogous to `known-bad.toml` — **without ignoring them yet**.

Command-line comparison does not support the note as stated:

* the best raw argv-line Jaccard against any Flowseal preset is 0.681, and the overlap is boilerplate
  (`--blob=`, `--lua-init`, `--wf-*`): only 2 of 19 `--lua-desync` lines are shared;
* IR token Jaccard over all 140×22 z1 and 2×19 z2 pairs peaks at 0.349;
* the 21 `general … 1.9.9a game filter` rows carry a roughly 40-profile game-filter preamble the
  Flowseal originals do not have (48 `--new` markers against 8), so "same family" is supportable but
  "copy" is not;
* the one **strict** near-duplicate is inside zapretgui: z2 `general ALT9 1.9.4` and `1.9.5` are both
  241 lines and differ in 16 — one header and fifteen identical `hostfakesplit` substitutions.

A `known-bad.toml`-shaped file is dangerous by association: an entry there removes a row at seeding.
Duplicating that mechanism for a *documentation* question would silently delete strategies on the
strength of a name resemblance.

## Decision

**1. `known-duplicates.toml` is a documentation-only registry.**

`[[duplicate]]` rows carry both coordinates of a pair (`source`/`engine`/`name` and the three
`analogue_*` fields), a `relationship`, the `differences` and the `evidence`. It is not read by the
importer, the pack builder, the catalog or `SeedFilter`. No row is skipped, hidden, merged or renamed.

**2. `relationship` is a closed set of three values.**

`strict-near-duplicate` (same mechanism, parameter/cosmetic edits), `same-lineage` (shared ancestry,
meaningful functional differences), and `name-only` — which means **not a duplicate**, recorded so a
future pass does not promote a pair on the strength of a shared token. A free-text relationship would
let an opinion become a classification. The file lists only pairs with a file-level comparison; the
21-row family is described in the header rather than asserted one entry at a time.

**3. A validation-only loader keeps the file honest, and a guard keeps it inert.**

`neko_import::zapret::known_duplicates` embeds the TOML at build time, parses it (closed engine and
relationship sets, non-empty differences/evidence, no repeated pair) and exposes the entries. It has
**no production caller** — the analogue of `known_bad.rs` stops before `find`, `Verdict` and
`SeedFilter`. A test in `neko-control` asserts with a mutation probe that a synthetic one-entry
`known-bad` list naming a registry row *would* skip it, while the committed list skips none. The guard
is non-vacuous and will fire the day someone starts filtering duplicates without an explicit decision.

**4. `ADR-0194`'s corpus claim is refined, not reversed.**

`docs/zapret-z1-to-z2-adaptation.md` says zapretgui is the only supplier shipping zapret2 presets of
its own. That is about authorship (its eight Lua modules, prose `--name` lines and
`BuiltinVersion: 2.25`), not about being unrelated: the two presets are ALT9 lineage. The paragraph now
points at the registry; no strategy in the shipped catalogue is a strict near-duplicate of a Flowseal
one.

## Consequences

* The maintainer's question has an answer with evidence, and the answer is "lineage, not copies".
* Both z2 ALT9 rows stay installed and keep their own verdicts; both measured `reachable 9/9` after
  the iteration 70 re-seed. Nothing is deduplicated.
* A future decision to ignore a pair is now a deliberate, visible change: it requires an entry in
  `known-bad.toml` (with the engine's refusal and a measurement) and an update to the guard.
* Adding a new pair costs one TOML table with differences and evidence; a malformed one fails the
  gates instead of rotting in a comment.

## Alternatives considered

* **Reuse `known-bad.toml` with a `duplicate` verdict.** One file where an entry means two different
  things, and a typo could de-install a working strategy.
* **Generate the registry from a similarity threshold.** A threshold would have to be chosen above
  boilerplate, and 0.349 would be presented as a duplicate. Provenance and mechanism are judgements,
  not a number.
* **A Markdown note with no loader.** Cheaper, and silently wrong the first time a name changes — the
  exact failure `ADR-0081`'s key exists to prevent.
