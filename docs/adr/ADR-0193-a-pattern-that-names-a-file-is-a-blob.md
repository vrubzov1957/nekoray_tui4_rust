# ADR-0193 — a pattern that names a file is a blob, not a string

**Status:** Accepted (iteration 70).
**Date:** 2026-11-11
**Related:** `ADR-0191`, `ADR-0192`, `ADR-0029` §2 (asset rebasing), `docs/zapret-z1-to-z2-adaptation.md` §3,
`docs/working/nekotui-rs-iteration-70-working.md`.

---

## Context

`Technique::FakedSplit` carried `pattern: Option<String>` — the raw value of
`--dpi-desync-fakedsplit-pattern`. Two facts were lost by that type, and both cost a strategy.

**The flag reads a file or a literal, and a `String` cannot say which.** The engine loads it through
`load_file_or_exit` (`nfq/nfqws.c:2930`), the same function every `--dpi-desync-fake-*` goes through:
`0x…` is bytes, anything else is a **file name**. `Multisplit::seqovl_pattern` next door is an
`AssetRef` and works; `FakedSplit::pattern` was not, and so:

* the corpus's `bin/tls_clienthello_5.bin` kept its `bin/` prefix all the way into the argv, and the
  engine exited with `could not read bin/tls_clienthello_5.bin`;
* the file was never registered in `ProfileFlags::asset_names`, so it was never resolved into the asset
  store, never entered the strategy's `payloads` manifest, and never staged into the export bundle. Even
  with the prefix stripped the engine would have found nothing.

`AssetRef` alone would not have been enough either: `general (ALT).bat` spells the same flag `0x00`, and
a literal has no digest to store.

## Decision

**1. `pattern` becomes `Option<FakePayload>`.**

`FakePayload` already models exactly the three spellings the engine accepts for a blob — `BuiltIn`,
`Literal { bytes }`, `Asset { asset }` — and `Multisplit`'s sibling field is the only reason it was
missing here. The change is the same shape as `seqovl_pattern`'s, with the literal case kept.

**2. The importer parses it with the blob parser, and refuses `!`.**

`pattern_ref` reuses `blob_ref` and rejects `BlobRef::BuiltIn`, because `!` is special-cased only for
`--dpi-desync-fake-tls` (`nfq/nfqws.c:3024`); for this flag it would be a file called `!` and the engine
would fail to open it. A file spelling now registers in `asset_names`, which is what puts it in the
manifest.

**3. The asset walk collects it.**

`collect_op_assets` gained a `FakedSplit` arm. Without it the compiler would emit a name nothing stages —
the second half of the same defect, and the one that would have survived a fix to the first.

**4. `IR_SCHEMA_VERSION` stays 1.**

The field's wire form changes (`"pattern": "0x00"` becomes
`"pattern": {"source": "literal", "bytes": "0x00"}`), so a spec persisted by an older build does not
deserialize. That is accepted rather than versioned because the only specs it breaks are the three rows
this ADR exists to fix, and the seed rewrites `ir_json` for every row it reconciles — the next start
replaces them. A `zapret://` link minted by an older build and carrying one of those three is refused
with the schema-version message it already has, which is the right outcome for a strategy that could
never run.

## Consequences

* `bystro292_2`, `ytdisbystro-31-2` and `bystro292_1` start: measured in the exit image, the old argv
  dies with `could not read bin/…`, the new one reaches `setpcap`.
* `--dpi-desync-fakedsplit-pattern=0x00` is unchanged in the argv — 43 of 46 occurrences in the exported
  corpus.
* The TOML backend needed no new code: `op.pattern` was already treated as fake-shaped by
  `rebase_assets`, and it now renders through `fake_value`, so `0x…` and `!` keep their meaning there too.
* A future corpus that spells this flag `!` is refused with a diagnostic instead of producing a strategy
  that cannot open a file named `!`.

## Alternatives rejected

* **Keep `String`, strip the prefix in the importer.** Fixes the argv but leaves the file unstaged, and
  re-derives "is this a file?" by looking at the string — the same guess that produced the defect.
* **`Option<AssetRef>`.** Loses `0x00`, which 43 occurrences of the corpus use.
* **Bump `IR_SCHEMA_VERSION` and write a migration.** The migration would rewrite three rows that the
  seed rewrites anyway, and the version bump would refuse every `zapret://` link minted before it.
