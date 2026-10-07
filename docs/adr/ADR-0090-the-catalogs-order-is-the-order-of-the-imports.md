# ADR-0090 — The catalog's order is the order of the imports; Flowseal comes first by sequencing

**Status:** Accepted
**Date:** 2026-10-07
**Introduced by:** iteration 31 — the second z1 corpus (an `nfqws` profile file rather than a `.bat`
script), which is the first time the catalog holds z1 rows from more than one supplier.
**Rules invoked:** §2.1 Z4 (the `sort_order` fence posts are data, shared by the whole list),
§10.3 G8 (an allowlist may not silently lose a record).

---

## Context

Iteration 31 taught the importer a second z1 input format: a `nfqws` profile file, one `--flag=value`
per line, as shipped in `ZapretGUI`'s installer. The z1 tier therefore stopped being one corpus. A
home can now hold:

| Rows | Supplier | Imported by |
|---|---|---|
| 22 | Flowseal (`general*.bat`) | `zapret-ctr.sh import` |
| 19 | Flowseal ports on `nfqws2` | `zapret-ctr.sh pack-install` |
| 2 | `bolvan`, `zapretgui` | `zapret-ctr.sh import-suppliers` |

The requirement was an explicit order — «flowseal поставщик у нас должны быть первыми если можно
(сначала запрет 1 потом запрет 2 его, потом запрет 1 другого поставщика и запрет 2 его)» — so the
question this record answers is **what produces that order**.

## The finding

`sort_order` is not derived from the supplier, and it cannot be, because **the supplier is not
persisted as data for a converted row**. `StrategyProvenance::BatConvert` and `::ProfileConvert`
carry `source_file` and `upstream_tag` and nothing else; the supplier reaches the catalog only as the
`[supplier]` suffix of the display name (ADR-0086). Only `::Pack` carries a `source`.

What actually assigns the order is `zapret_insert` (`neko-store/src/actor.rs`), which for a row it has
not seen before computes:

```sql
SELECT COALESCE(MAX(sort_order), -10) + 10 FROM zapret_strategies WHERE group_id = ?1
```

So an imported row **appends**, and the catalog is ordered by *when each corpus was imported*. The
bands in `packaging/zapret-pack/curated.toml` (`flowseal-z1` 0–999, `flowseal-z2` 1000–1999,
`curated-z2` 2000–2999, user/imported 3000+) are checked **for pack entries only**, because the pack
writes its own values; they do not constrain the importer.

This was measured rather than reasoned: importing the profile corpus from inside `import` placed the
two new rows at `sort_order` 0 and 10 — **above all 22 Flowseal rows**.

## Decision

**The pipeline's call order is the catalog's order, and the pipeline is sequenced to produce the
requested one.**

`import` (Flowseal z1) → `pack-install` (Flowseal z2 and the curated band, which carry their own
`sort_order`) → `import-suppliers` (every other supplier's z1, appended after).

The third step is a command of its own rather than a second half of `import` precisely so that it can
run *after* `pack-install`. `just zapret-ctr-import`, `zapret-ctr-import-app` and `zapret-ctr-setup`
all run the three in that order; `just zapret-ctr-import-suppliers` is the third on its own.

## Measured result

A fresh home, the three steps in order, 43 rows:

| `sort_order` | engine | name |
|---:|---|---|
| 0 … 230 | `nfqws1` | `general ALT … general ALT12 [flowseal]` (22 rows) |
| 1000 … 1190 | `nfqws2` | the 19 pack rows, `[flowseal]` |
| 1200 | `nfqws1` | `original_bolvan_v2_badsum_test [bolvan]` |
| 1210 | `nfqws1` | `discord_voice_dtls [zapretgui]` |

Which is the requested order: Flowseal's z1, then Flowseal's z2, then another supplier's z1.

## Alternatives considered

**A band-aware insert.** Give `zapret_insert` a band and compute `MAX(sort_order) + 10` *inside* it,
so the order stops depending on call order. Rejected for now, and the reason is the finding above:
the store has no supplier to band by. Doing it properly means adding the supplier to
`BatConvert`/`ProfileConvert` — a schema-visible change to a persisted type, with a migration story
for rows already written — and it would need the band table extended past `curated-z2` (a second
supplier's z2 has no band at all today). That is a larger change than this iteration's requirement,
which the sequencing satisfies exactly. **If the ordering is ever wanted to survive a re-import in a
different order, this is the change to make, and the supplier must become provenance data first.**

**Reusing the `user/imported` band (3000+).** The two new rows do land above the pack's bands, which
is the requested position, but by appending rather than by being placed in a band — they currently
sit at 1200/1210, inside `flowseal-z2`'s 1000–1999 range. Nothing reads those bands for imported
rows, so this is not a live defect; it is the reason the bands are described as a pack-only check.

## Consequences

- The order is **not idempotent under re-import in a different order.** Running `import-suppliers`
  before `pack-install` re-orders nothing on a fresh home (the rows append), but on a home that
  already holds the pack the same rows land after it either way; a *re-import* of the `.bat` corpus
  replaces its rows in place and keeps their `sort_order`. The recipes are the contract.
- `import-suppliers` takes no directory by default beyond `fixtures/zapret/profile/`, and walks one
  level down. A corpus that is not committed leaves the loop empty rather than failing, so the
  command stays safe on every setup.
- The supplier is still only a display-name suffix. Any future feature that must *group* or *filter*
  by supplier has to start by persisting it.
