# ADR-0201 — One pack carries one provenance, and the vendoring inputs are not the seeding inputs

**Status:** accepted (iteration 72, 2026-11-12)
**Context:** `packaging/zapret-pack/` and `fixtures/zapret/` had grown around a ZapretGUI installer
dump: one flat `winws1` corpus mixed two authors, two packs claimed overlapping sort bands, and the
Flowseal `ALT9` port was shipped from the ZapretGUI pack because an earlier naming rule had excluded
it. The result was a tree in which the same strategy could be found under a supplier that did not
write it, and in which an untrusted host was both a manifest URL and a preset's own `--name`.

## Decision

1. **A pack is the unit of provenance.** `packaging/zapret-pack/flowseal/` holds the Flowseal ports
   (`curated.toml` + `pack-v1.jsonl.deflate`, embedded in the binary). `packaging/zapret-pack/bobr/`
   holds the one Flowseal-plus-local-Lua strategy (`curated.toml` + `bobr-v1.jsonl.deflate`,
   installed with `--file`). A strategy never lives in another supplier's pack to dodge a name
   collision.
2. **Vendoring inputs, seeding inputs and built artifacts are separate directories by role.**
   `fixtures/zapret/bat/` is the Flowseal z1 corpus; `fixtures/zapret2/presets/` is the zapret2 text;
   `fixtures/zapret/profile/<supplier>/` is the hand-picked community set; `packaging/` is what gets
   installed. An installer dump is not a seeding input.
3. **The source of truth for the Flowseal zapret2 ports is this repository.** The upstream manifest
   (`upstream/flowseal-z2.toml`) names Flowseal's official zapret1 repository **for reference only**
   and records a local revision marker, not a commit. Nothing fetches, refreshes or replaces a preset
   from the network at build or install time.
4. **One name, one strategy.** `general ALT9` is a Flowseal zapret2 entry. The 1.9.4/1.9.5 pair was a
   version suffix on one body, not two strategies.
5. **A preset is kept from another supplier only for a mechanism Flowseal does not carry, measured.**
   The bar is a new recipe (syndata/dup, `fake,tamper` for Discord voice, `padencap`, `wssize`) plus
   an availability measurement, not a different window or a renamed copy.

## Consequences

- The seed pipeline is `import` → `pack-install` → `pack-install-bobr` → `import-suppliers`, and the
  bands are `0–999`, `1000–1199`, `1200–1299`, appended. `pack-install-zapretgui` does not exist.
- A pack install can no longer mark another pack's rows stale because the two share a supplier name;
  `provenance.slug` is scoped to one pack.
- The correction tables in `flowseal/curated.toml` remain the only place a measured deviation from a
  Flowseal body is recorded.
- `known-bad.toml` and `known-duplicates.toml` are **not** updated by this ADR. They were written
  under the old assumption and are intentionally left for a later pass.
