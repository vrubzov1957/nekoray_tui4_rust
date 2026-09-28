-- Widen the `zapret_engine_state.status` CHECK constraint to admit 'armed'.
--
-- `Armed` is the state the container placement created and the older five could not name: the tier is
-- enabled and its placement has been verified available, but no strategy is steering yet. On the main
-- path (ADR-0041/ADR-0044) there is no host-side engine process at all — each strategy runs in its own
-- container exit — so "the tier is on" and "an engine is running" stopped being the same fact, and
-- recording the first as `running` would be the claim ADR-0037 forbids.
--
-- SQLite cannot alter a CHECK constraint in place, so the table is rebuilt with the documented
-- create/copy/drop/rename sequence. This one is simpler than `0004`'s rebuild of `groups`, and the
-- difference is worth stating because it is the reason enforcement can stay on here:
--   * no table references `zapret_engine_state`, so the implicit `DELETE FROM zapret_engine_state`
--     that `DROP TABLE` performs has nothing to cascade into;
--   * it owns no indexes, so there is none to recreate after the drop;
--   * the outgoing `REFERENCES zapret_strategies(id)` is carried onto the new table verbatim, and the
--     copy below preserves the values it holds.
-- The `id INTEGER PRIMARY KEY CHECK(id = 1)` singleton constraint and the `STRICT` marker are part of
-- the table's contract, so both are restated rather than left to a default.
--
-- # The column list is the whole of this migration's risk
--
-- A rebuild's `CREATE TABLE` is a **complete restatement** of the table, not a patch: every column the
-- old table has must appear here and in the copy below, or the migration silently deletes it. This
-- file was first written from the schema as it stood *before* `0007`, and so dropped the
-- `last_strategy_id` column that `0007` had just added — which made every read of the engine slot
-- fail with `no such column: last_strategy_id`, taking the `z` control down with it. The value is not
-- decorative: it is the user's remembered strategy.
--
-- `last_strategy_id` therefore goes **last**, which is also where `0007`'s `ALTER TABLE … ADD COLUMN`
-- put it. Column order is not semantically load-bearing — every reader selects by name — but keeping
-- the two paths identical means a repaired database and a freshly created one have the same table,
-- which is the only way a `PRAGMA table_info` comparison is meaningful.
--
-- `0009` restores the column on the databases that ran the broken version of this file; a database
-- that runs *this* version already has it and `0009` skips it.

CREATE TABLE zapret_engine_state_new (
    id                  INTEGER PRIMARY KEY CHECK(id = 1),
    active_strategy_id  TEXT REFERENCES zapret_strategies(id) ON DELETE SET NULL,
    engine              TEXT CHECK(engine IN ('winws','nfqws','zapretd')),
    generation          INTEGER NOT NULL DEFAULT 0,
    pid                 INTEGER,
    status              TEXT NOT NULL DEFAULT 'idle'
                            CHECK(status IN ('idle','armed','starting','running','stopping','failed')),
    last_error          TEXT,
    updated_at          INTEGER NOT NULL,
    last_strategy_id    TEXT REFERENCES zapret_strategies(id) ON DELETE SET NULL
) STRICT;

INSERT INTO zapret_engine_state_new(
        id, active_strategy_id, engine, generation, pid, status, last_error, updated_at,
        last_strategy_id)
    SELECT id, active_strategy_id, engine, generation, pid, status, last_error, updated_at,
        last_strategy_id
    FROM zapret_engine_state;

DROP TABLE zapret_engine_state;

ALTER TABLE zapret_engine_state_new RENAME TO zapret_engine_state;
