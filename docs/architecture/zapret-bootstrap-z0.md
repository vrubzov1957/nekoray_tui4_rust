# neko-zapret — Bootstrap Z0 record (domain + storage)

**Status:** implemented, verified.
**Date:** 2026-09-25.
**Scope:** `docs/architecture/zaprs-implementation-foundation-handbook-v1.md` §4 «Bootstrap Z0 — домен и
хранилище». Nothing from Z1–Z6 is included; `neko-import`, `neko-runtime`, `neko-platform`, `neko-control`,
`neko-api` and `neko-tui` are untouched.

This document is the audit trail for Z0. It records three things the handbook does not state on its own:
the places where the §6.3 IR contract is **incomplete** against the pinned golden corpus, a schema gap in
§7.1 that had to be closed to make `GroupKind::Zapret` creatable at all, and the additive store commands
that §7.2 does not list. The code is the source of truth; this file records *why* it differs from the
literal text of the handbook.

---

## 1. Exit criterion

> **Выходной критерий Z0:** можно программно создать `GroupKind::Zapret`-группу, вставить
> `ZapretStrategySpec`, прочитать `ZapretStrategySummary`-список, удалить — всё через `neko-store` без
> runtime/import/UI.

Covered by `crates/neko-store/src/actor.rs::tests::zapret_catalog_round_trips_through_the_store`, which does
exactly that sequence against a real SQLite file and additionally asserts that the group revision bumps, that
`GroupSummary::zapret_strategy_count` reflects the catalog, and that the deleted strategy then reports
`ErrorCode::NotFound`.

---

## 2. §6.3 IR deviations, grounded in the pinned corpus

§1 п.10 fixes two golden sources: the Flowseal `zapret-discord-youtube` `general*.bat` corpus pinned at
release **`1.10.3`** (22 strategies, 33 distinct `--flags`) and the published `zapret-for-mac`
`strategies/*.toml` files at tag **`v0.2.0`** (22 files). Reading §6.3 against both showed the field list is
incomplete: knobs the corpus actually uses had nowhere to go, which would have made the §26 golden-parity
requirement unreachable. Every extension is **additive** — no §6.3 field was dropped — and the two widened
types are marked as such. The authoritative table lives in the module doc of
`crates/neko-domain/src/zapret.rs`; reproduced here so a reviewer does not have to read Rust to audit it.

| Extension | Evidence in the pinned corpus |
|---|---|
| `ZapretStrategySpec::window` | every one of the 22 `.bat` files opens `winws.exe` with `--wf-tcp=`/`--wf-udp=`, and every reference TOML carries a `[window]` table; §6.3 has no home for it |
| `FilterSet::l3` | `--filter-l3=ipv4` in `general (ALT5).bat` |
| `FilterSet::hostlist_exclude_domains` | `--hostlist-exclude-domains` in `general (EXP).bat` |
| `FakePayloads::unknown` | `--dpi-desync-fake-unknown` in 15 of 22 `.bat` files; the reference TOML schema has no key for it and drops it |
| `FakePayloads` scalar kinds widened to `Vec` | `general (ALT11).bat` passes `--dpi-desync-fake-tls` **twice** in one profile; the reference `batconv` collapses that to one value and admits it in a generated comment, so an `Option`-shaped IR would silently lose data the Windows argv backend must still emit |
| `Technique::Fake` `fooling`/`tls_mod`/`badseq_increment` | `--dpi-desync-fooling`, `--dpi-desync-fake-tls-mod`, `--dpi-desync-badseq-increment` all attach to `op = "fake"` in the reference TOML |
| `Technique::FakedSplit` `pattern`/`split_pos`/`fooling`/`badseq_increment`/`any_protocol` | `--dpi-desync-fakedsplit-pattern=0x00` and friends in `general (ALT).bat`; the reference TOML puts all five on `op = "fakedsplit"` |
| `Technique::SynData` `any_protocol` | `op = "syndata"` in the reference TOML always carries it |
| `Technique::Multisplit` `split_pos` as tokens | `--dpi-desync-split-pos` takes `1`, `2`, `midsld`, `sniext+1` — not a `u32` |
| `Proto::Any` | `proto = "any"` in one reference profile |

`cutoff` stays an opaque string and `host_mod` stays a raw knob value, exactly as §6.3 requires: the IR does
not invent semantics it cannot confirm by line-by-line reading of the source.

Two further decisions are recorded as regressions rather than prose, because they are the ones a later
"tidy-up" would break:

- **Absent ≠ default.** `repeats`, `seqovl`, `tls_mod`, `badseq_increment`, `pattern` and `last_test_at` are
  omitted from JSON when unset, so "the source did not say" stays distinguishable from "the source said
  zero". `optional_knobs_are_omitted_so_absent_and_default_stay_distinguishable` fails if a `#[serde(default)]`
  is dropped from a `skip_serializing_if` field.
- **Unknown options are preserved, never dropped.** `Technique::Unknown { key, value }` keeps an
  unrecognised `--dpi-desync-*` verbatim and is classified `RawRequired` — an option the IR cannot interpret
  cannot be proven safe on the degraded macOS `proxy` transport
  (`unknown_technique_is_conservatively_raw_required`).

---

## 3. §7.1 schema gap: `groups.kind` did not admit `zapret`

§6.2 requires `GroupKind::Zapret` and §7.1 supplies the `zapret_*` tables, but `groups.kind` was created by
`0001_initial.sql` as

```sql
kind TEXT NOT NULL CHECK(kind IN ('manual','subscription')),
```

and **§7.1 never widens it**. Taken literally, the Z0 exit criterion is unsatisfiable: creating a
`GroupKind::Zapret` group fails with `CHECK constraint failed: kind IN ('manual','subscription')`. This was
found by the Z0 acceptance test, not by inspection — `create_group` is the first statement of the criterion.

SQLite cannot alter a `CHECK` constraint in place, so `0004_zapret.sql` rebuilds the table with the
documented create/copy/drop/rename sequence and widens the constraint to
`('manual','subscription','zapret')`. Two hazards make this delicate, and both are handled explicitly in
`crates/neko-store/src/migrations.rs`:

1. **`DROP TABLE groups` cascades.** With foreign keys enabled, `DROP TABLE` performs an implicit
   `DELETE FROM groups`, and the `ON DELETE CASCADE` clauses on `servers` and `subscriptions` would delete
   the user's entire catalog. `migrate()` therefore disables enforcement around this migration — and
   re-enables it unconditionally afterwards, because `PRAGMA foreign_keys` is silently ignored inside a
   transaction and a connection left with enforcement off would skip every later referential check without
   reporting anything.
2. **`DROP TABLE` also drops the table's indexes**, so `idx_groups_sort_order` from `0002` is recreated.

After the rebuild the migration runs `PRAGMA foreign_key_check` and fails loudly on a dangling reference
rather than leaving a catalog whose rows point at groups that no longer exist.

`migrations::tests::upgrading_a_populated_v3_catalog_to_v4_preserves_every_row` is the regression: it builds
a real v3 database, seeds a subscription group with two servers plus the `profiles` and `app_state` rows that
also reference it (four referencing tables in total), migrates, and asserts every row survived and still
resolves. `the_v4_upgrade_restores_enforcement_and_widens_the_kind_check` covers the pragma restoration, the
recreated index, `foreign_key_check` cleanliness, acceptance of `kind = 'zapret'`, continued rejection of an
unknown kind, and idempotence of a second `migrate()`.

> **Note for the next executor.** `scripts/verify-static.py::check_sqlite_100k` applies every migration with
> `PRAGMA foreign_keys=ON`, but it does so on an **empty** database, so it cannot observe the cascade. Do not
> treat a green static run as coverage for this migration; the Rust regression above is the only thing that
> exercises it with data present.

---

## 4. Additive store commands beyond §7.2

§7.2 lists eight `DbHandle` methods. Z0 also adds `zapret_engine_state()` and `zapret_save_engine_state()`,
because §7.1 creates `zapret_engine_state` and §12.3 relies on it for diagnostics while §9.7 requires the
active-strategy slot to be cleared when the active strategy is deleted. Without a typed command pair the
runtime would have to reach into SQLite directly, which §3.1 forbids.

`zapret_engine_state.active_strategy_id` is a real foreign key, so the slot can only point at a strategy that
exists; `zapret_delete` clears it first, then deletes the row, in one transaction
(`zapret_delete_deactivates_the_active_strategy`).

Also tightened while implementing Z0, because the invariant is stated in §1 п.4 («группа содержит либо
серверы, либо стратегии») and was only enforced on the update path:

- `create_group` now rejects a `manual`/`zapret` group carrying a subscription URL instead of silently
  creating a `subscriptions` row for it, matching what `update_group` already did.
- `apply_import` refuses servers into a `zapret` group, and `update_group` refuses a kind change while the
  losing side is non-empty.
- `restore_config` fails closed with `"configuration backups do not carry zapret groups yet"` rather than
  dropping zapret groups from a backup.

---

## 5. Verification evidence

| Gate | Result |
|---|---|
| `cargo fmt --all -- --check` | clean |
| `cargo check --workspace --all-targets --all-features` | clean (2 pre-existing `unused Result` warnings in `neko-runtime` lib-test, unrelated) |
| `cargo clippy --workspace --all-targets --all-features --locked` | exit 0; **zero** warnings in `neko-domain/src/zapret.rs`, `neko-store/src/zapret.rs` and `neko-store/src/migrations.rs`; every remaining `actor.rs` warning maps to a pre-existing function or unchanged signature |
| `cargo test -p neko-domain` | 20 passed |
| `cargo test -p neko-store` | 18 passed |
| `cargo test --workspace --locked` | only failures are the 2 pre-existing `neko-tui::traffic` tests documented as known-broken before this work |
| `python3 scripts/verify-static.py` | 79 passed, 1 failed — the failure is the pre-existing «repository has no generated build caches» check (`target/`, `dist/`, `.git` exist in a working copy) |

Test inventory added by Z0:

- `neko-domain/src/zapret.rs` (17): lossless `spec_json` round trip, repeated `--dpi-desync-fake-tls`
  survival, absent-vs-default distinguishability, `PortSpec` acceptance/rejection, `PlatformMask` bit
  operations, `seqovl` flipping a `Multisplit` to `RawRequired`, conservative `Unknown` classification.
- `neko-store/src/zapret.rs` (3): the summary column list never reaches for `ir_json`/`provenance_json`,
  every enum encoding round-trips and matches its SQL `CHECK` list, `search_key` normalisation.
- `neko-store/src/actor.rs` (7): the Z0 exit criterion, insertion-order listing, exactly-one-active across
  two strategies plus `set_active(None)`, delete-deactivates, `record_test` bumping only `update_rev`,
  group-kind invariant rejection, assets + engine-state round trip.
- `neko-store/src/migrations.rs` (2): the v3→v4 upgrade with data, and pragma/index/CHECK restoration.

---

## 6. Explicitly not done

Z1–Z6 are untouched. In particular there is no `.bat` converter, no `zapret://` codec, no `IR → TOML` or
`IR → argv` compiler, no engine supervisor, no tester, no `neko-control`/`neko-api`/`neko-tui` surface and no
`upstream/zapret-*.toml` pin. `ADR-0027-zapret-raw-tier-planes.md` is required **before Z3** and
`ADR-0028-zapret-macos-vendored-daemon.md` **before Z4** (handbook §4, §25.1); neither is needed for Z0 and
neither was created.
