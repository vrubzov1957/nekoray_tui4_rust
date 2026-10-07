# ADR-0086 — A z1 strategy is named like its z2 twin, and a name is identity *within an engine*

**Status:** Accepted
**Date:** 2026-10-06
**Supersedes:** nothing. **Amends:** `ADR-0085` (which applied the display-name rule to the pack only
and claimed «the `z1` corpus is unaffected»), `ADR-0081` decision 1 (identity), the importer's
documented contract «a group holds at most one strategy of a given name».
**Introduced by:** the iteration-30 strategy-list rename.
**Rules invoked:** §22.8 (a pack install touches only `Pack` rows), §22.7 (an artifact is rebuilt, not
edited), the iteration-29 measurement that the list is scanned by the part of a name that differs.

---

## Context

Iteration 29 gave the 19 packed zapret2 strategies a display name (`general ALT11 [flowseal]`) and
left the 22 imported zapret1 strategies named by the old formula — the slug of their source file
(`general-alt11`). The maintainer, looking at the same list, asked for the rule to hold for z1 too:
«write `general [flowseal]`, and do not put the engine version in the name, the column already shows
it — сейчас только для zapret2 это реализовано, нужно ещё для zapret1».

Applying the rule mechanically is not enough, because the two lineages share upstream names: z1's
`general (ALT11).bat` and z2's `general ALT11.txt` are the same strategy *name* under two engines,
and both engines install into **one** group (`DEFAULT_GROUP == PACK_GROUP == "zapret"`). The importer's
idempotency rule — match by name, rewrite in place — would then have the z1 import rewrite the pack's
row (the pack's row sorts first) and the pack install add a second row of the same name on top, on
**every** `just zapret-ctr-setup`. The rule and the display requirement cannot both stand as written.

Two smaller facts belong to the same decision:

* the **legacy-name transition**: rows already in a user's catalog are called `general-alt11`, and a
  rename that the importer cannot match leaves them behind as duplicates — the exact failure the
  idempotency rule exists to prevent («44 rows holding 22 strategies»);
* the **pack's rename path was not wired**: `zapret_pack_install`'s UPDATE wrote `ir_json` but never
  the `name` column, so `ADR-0085` promise 3 («a re-install renames existing rows») held for the IR
  and not for the list, which reads the column.

## The decision

**1. The z1 display name is `<upstream name> [flowseal]`, same rule as z2.**
`batconv::display_name()` reads the upstream file name from the `:: File:` provenance header when
the source carries one (both fixture corpora do) and falls back to the file name otherwise (a real
Flowseal checkout has none, and its file name *is* the upstream name). Then: strip `.bat`, drop
upstream's grouping parentheses, collapse whitespace, bracket the source token.

Examples: `general (ALT11).bat` → `general ALT11 [flowseal]`; `general.bat` → `general [flowseal]`;
`general (EXP).bat` → `general EXP [flowseal]`. Case is upstream's own. The engine appears nowhere —
it has a column and a badge (ADR-0085).

**2. A name is identity within `(group, engine)`.** `zapret_insert` matches `name` **and**
`engine_family`, so `general ALT11 [flowseal]` may exist once per engine in the `zapret` group. The
pack path is untouched: it reconciles by `provenance.slug` and never matches a name, so with scoping
neither import can rewrite the other's rows. `ZapretCatalog::duplicated_names` counts per
`(name, engine)` for the same reason: a name held by two engines is the design, a name held twice by
one engine is the unselectable state it exists to report.

*Why not make the names different instead* (upstream's parentheses kept in z1): the maintainer chose
the subsystem-scoped reading — «уникальность не только по имени, но и с учётом подсистемы (запрет1
или запрет2), за пределами подсистемы могут быть другие имена» — and two lineages reading
`general (ALT11)` vs `general ALT11` differ by punctuation a reader does not scan, while the badge
already carries the distinction.

**3. A legacy slug is a fallback match, not a second identity.** The importer passes
`batconv::legacy_name(source_file)` (the old formula) as an `aliases` list; a row found under an
alias — same group, same engine — is renamed in place, keeping its id, its active flag and its
engine, exactly like a name match. Content changed ⇒ `test_outcome` resets to `unknown`, the same
consequence `ADR-0085` accepted: a row that changed has not been measured since. The alias is
transitional in spirit but permanent in code, because there is no migration that can compute a
display name (the upstream file name is in the `.bat`, not in the row).

**4. `resolve` gains an engine-qualified selector.** `nfqws2:general ALT11 [flowseal]` (also
`2:`, `z2:`, `nfqws1:`, `1:`, `z1:`) picks one engine's row; an unqualified ambiguous name still
refuses, now listing each candidate with its engine and saying the prefix exists. Only a prefix that
*is* an engine qualifies — a colon inside a name stays a literal match. The TUI is unaffected: it
addresses rows by id.

**5. The pack's UPDATE writes `name` and `search_key`.** This is `ADR-0085` promise 3 made true;
without it a rebuilt pack would change the IR and leave the list reading the old string forever.

## Consequences

* The list reads `1 general ALT11 [flowseal]` and `2 general ALT11 [flowseal]` — same lineage name,
  distinguished by the badge, which is what `Z3`/`§8.1` designed.
* A re-import of the corpus over an existing catalog renames rows in place: one `zapret-ctr-setup`
  moves a pre-30 catalog to the new names with no duplicates and no orphaned ids (covered by
  `a_name_is_identity_within_an_engine_and_a_legacy_slug_renames_in_place`).
* `enable general-alt9` (old name) no longer resolves — there was never a stable selector contract
  for names (`ADR-0085` already moved slugs out of `resolve`), and the error now lists the
  candidates, their engines and the qualified form.
* `legacy_name` remains in `batconv` as the one place the pre-0086 formula lives; if a future
  decision changes the display rule again, it grows a second alias rather than a second mechanism.
* The golden parity test redacts `name` alongside `description`: the reference converter stamps the
  slug, we stamp the display name, and that divergence is deliberate — `the_strategy_upstream_
  never_published_still_compiles` pins the new value so the redaction cannot hide its loss.
