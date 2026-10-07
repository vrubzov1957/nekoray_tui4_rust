-- Widen the `test_outcome` vocabulary to the two verdicts the tester can now reach:
-- `harmful` (ADR-0095) and `unusable` (ADR-0094).
--
-- This is a **repair** of a step that was written but never applied, and it is worth saying so,
-- because the failure it fixes was silent in the worst way. `0004` created the column with
-- `CHECK(test_outcome IN ('unknown','testing','reachable','unreachable','error'))`, and no later
-- migration touched it. When `unusable` was added to `neko_domain::TestOutcome` the encoder in
-- `neko-store` gained a `"unusable"` arm — and the arm was never exercised, because the only writer
-- (`zapret_record_test`) is reached from a sweep that stopped before it, on the very bug that
-- `Unusable` exists to report. So the mismatch sat there: the first strategy a build could not run
-- would have failed its write with `CHECK constraint failed: test_outcome IN (...)`, turning the
-- observation that was supposed to *end* the stopping-sweep problem into a new one.
--
-- Verified against the shipped database before writing this: an `UPDATE … SET test_outcome='unusable'`
-- on the real catalog returns `CHECK constraint failed` (rc 19), and so does `'harmful'`.
--
-- # Why this is a rebuild and not an `ALTER TABLE`
--
-- SQLite cannot alter a `CHECK` constraint in place — there is no `DROP CONSTRAINT` and no way to
-- redefine one — so the table is rebuilt with the documented create/copy/drop/rename sequence, the
-- same shape `0004` used for `groups.kind` and `0008` for `zapret_engine_state.status`.
--
-- It needs `0004`'s care rather than `0008`'s, and the difference is the incoming reference:
-- `zapret_engine_state.active_strategy_id` has `REFERENCES zapret_strategies(id) ON DELETE SET NULL`,
-- so with enforcement on the `DROP TABLE` below would run an implicit `DELETE FROM
-- zapret_strategies` and **clear the active strategy** — a user's selection silently lost by a schema
-- step. Enforcement is therefore turned off around this batch by the caller and `PRAGMA
-- foreign_key_check` is run afterwards, exactly as `apply_zapret_migration` does for `0004`.
--
-- # Why every column is restated
--
-- A rebuild restates the schema in full, which means a column omitted here is a column **dropped**
-- silently — this project has already paid for that once (`0008` lost `last_strategy_id`, repaired by
-- `0009`). The column list below was diffed against `PRAGMA table_info(zapret_strategies)` on a
-- database at version 13 and matches it in name, order and declared type, and a guard test in
-- `migrations::tests` re-checks that the rebuilt table's `PRAGMA table_info` equals the pre-rebuild
-- one. The copy names its columns explicitly for the same reason: `INSERT … SELECT *` would depend on
-- the two tables' orders staying in step, which is precisely the assumption a rebuild cannot make.
--
-- The three indexes the table owns are dropped with it and recreated verbatim.

CREATE TABLE zapret_strategies_new (
    id                  TEXT PRIMARY KEY,
    group_id            TEXT NOT NULL REFERENCES groups(id) ON DELETE CASCADE,
    name                TEXT NOT NULL,
    tier                TEXT NOT NULL CHECK(tier IN ('proxy_only','raw_supported','raw_required')),
    platform_mask       INTEGER NOT NULL DEFAULT 0,
    active              INTEGER NOT NULL DEFAULT 0 CHECK(active IN (0,1)),
    test_outcome        TEXT NOT NULL DEFAULT 'unknown'
                            CHECK(test_outcome IN ('unknown','testing','reachable','unreachable','harmful','error','unusable')),
    last_test_at        INTEGER,
    sort_order          INTEGER NOT NULL,
    search_key          TEXT NOT NULL,
    update_rev          INTEGER NOT NULL DEFAULT 1,
    ir_schema_version   INTEGER NOT NULL,
    ir_json             TEXT NOT NULL,
    provenance_json     TEXT NOT NULL,
    created_at          INTEGER NOT NULL,
    updated_at          INTEGER NOT NULL,
    test_answered       INTEGER NOT NULL DEFAULT 0,
    test_total          INTEGER NOT NULL DEFAULT 0,
    test_clear_groups   TEXT NOT NULL DEFAULT '',
    engine_family       TEXT NOT NULL DEFAULT 'nfqws1'
                            CHECK(engine_family IN ('nfqws1','nfqws2')),
    test_partial_groups TEXT NOT NULL DEFAULT ''
) STRICT;

INSERT INTO zapret_strategies_new(
        id, group_id, name, tier, platform_mask, active, test_outcome, last_test_at,
        sort_order, search_key, update_rev, ir_schema_version, ir_json, provenance_json,
        created_at, updated_at, test_answered, test_total, test_clear_groups, engine_family,
        test_partial_groups)
    SELECT id, group_id, name, tier, platform_mask, active, test_outcome, last_test_at,
           sort_order, search_key, update_rev, ir_schema_version, ir_json, provenance_json,
           created_at, updated_at, test_answered, test_total, test_clear_groups, engine_family,
           test_partial_groups
    FROM zapret_strategies;

DROP TABLE zapret_strategies;

ALTER TABLE zapret_strategies_new RENAME TO zapret_strategies;

CREATE INDEX IF NOT EXISTS idx_zapret_strategies_group_order
    ON zapret_strategies(group_id, sort_order, id);
CREATE INDEX IF NOT EXISTS idx_zapret_strategies_group_name
    ON zapret_strategies(group_id, name);
CREATE UNIQUE INDEX IF NOT EXISTS idx_zapret_strategies_one_active
    ON zapret_strategies(active) WHERE active = 1;
