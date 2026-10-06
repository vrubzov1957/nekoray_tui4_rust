# ADR-0085 — The strategy's `name` is a display name; its slug is its identity

**Status:** Accepted
**Date:** 2026-10-06
**Supersedes:** nothing. **Amends:** `ADR-0081` decision 1 (which made the spec's `name` *be* the slug),
handbook §10.5 (slug identity), §8.1 rule 2 (the engine column).
**Introduced by:** the iteration-29 strategy-list rename.
**Rules invoked:** §22.8 (`pack install` reconciles by `provenance.slug` and never touches a non-`Pack`
row), §22.7 (the pack is a reproducible artifact).

---

## Context

`ADR-0081` decision 1 answered «what do we call a vendored strategy» with one string, and used it for
everything: the spec's `name`, the pack record's `name`, the vendored file name and the `slug` inside
`provenance`. The maintainer, looking at the strategy list, asked for two changes that one string
cannot serve at once:

1. «write `general [flowseal]`, not `flowseal-z2-general`» — the list showed the slug, so every row
   began with the source and the engine and the upstream name came last, which is the order a reader
   does not scan for.
2. «do not put the engine version in the name, the column already shows it» — §8.1 rule 2 renders
   `engine_family` as its own column, and `crates/neko-tui/src/table.rs` prints `<badge> <name>`, so a
   name carrying `z2` states the engine twice.

Both are complaints about **display**, and neither is a complaint about **identity**. The slug is what
`pack install` reconciles against (§22.8): it is stored in `provenance_json`, it is the key an install
matches a stored row by, and moving it would turn every existing row into a new strategy and orphan the
old one. So the two halves have to be separated, not re-spelled.

## The decision

**1. `ZapretStrategySpec::name` is the display name `<upstream name> [<source>]`.** Examples:
`general ALT11 [flowseal]`, `general FAKE TLS AUTO v2 [flowseal]`.

*Why the upstream name first:* it is what the user searches for. `general ALT11` is the name of the
upstream file, and a list of nineteen strategies is scanned by the part that differs most.

*Why the source in brackets:* it answers the one question the upstream name cannot — «who wrote this» —
and two lineages ship strategies that differ only by source. Brackets, not a prefix or a hyphen,
because upstream names already contain spaces and their own tokens (`ALT11`, `FAKE TLS AUTO v2`);
a suffix that is not visually separable reads as part of the name.

*Why the engine is absent:* §8.1 rule 2 gives it a column and the table prints a badge beside the name.
A name that encodes the engine cannot survive an engine upgrade without rewriting every row and every
user's muscle memory — `ADR-0081` already argued this for the slug and the same argument applies here
with more force, because the name is what a user reads aloud.

**2. The slug is unchanged and stays `<source>-<engine>-<slugified upstream name>`.**
`flowseal-z2-general-alt11` is still the pack identity, the vendored file name, the `ir/` file stem and
the reconciliation key. The `name` field of a pack record is read back out of the spec
(`PackStrategy.name = spec.name`), so the record and the spec cannot drift apart; `curated.toml`'s
`name` stays the **upstream** name the slug is derived from and is not a display string.

**3. A re-install of the pack renames existing rows.** `zapret_pack_install` compares a stored row
against the incoming spec with the strategy `id` normalised away, so a changed `name` classifies the
row as `replaced` rather than `unchanged`, rewrites `ir_json` and resets `test_outcome` to `unknown`
and `last_test_at` to `NULL`. That reset is correct here and is worth stating: a row whose content
changed has not been measured since the change.

## Consequences

* All 19 packed strategies read `general … [flowseal]`. Their slugs, their `ir/` file names and every
  existing `provenance.slug` in a user's database are untouched, so an install upgrades in place.
* The display name is derived, not stored twice: `PresetSource::display_name()` is the one place that
  builds it, and the pack reads it back from the spec.
* A future source does not need a naming decision: it is bracketed the same way, and only a strategy
  whose *upstream* name collides across sources needs anything more.
* The `z1` corpus is unaffected — it is imported from `.bat` files and named by the importer, which
  already uses the upstream name.
