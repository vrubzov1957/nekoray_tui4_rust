-- zapret strategy catalog, content-addressed asset index and the single raw-tier engine slot.
-- Hand-edits are forbidden: `zapret_strategies.ir_json` is the persisted form of
-- `neko_domain::ZapretStrategySpec`, and `zapret_engine_state` is written by the runtime supervisor.
--
-- Invariants owned by this schema:
--   * a `GroupKind::Zapret` group contains `zapret_strategies` rows and never `servers` rows, and
--     no other group kind contains `zapret_strategies` rows — enforced inside `neko-store`
--     transactions, not only in the UI;
--   * exactly one strategy is active for the whole machine, never one per group: a raw-tier engine
--     is a single process/daemon per system (`WinDivert` filters globally, `zapretd` owns one pf
--     anchor).

-- ---------------------------------------------------------------------------------------------
-- 1. Widen the `groups.kind` CHECK constraint to admit 'zapret'.
--
-- SQLite cannot alter a CHECK constraint in place, so the table is rebuilt with the documented
-- create/copy/drop/rename sequence. Two things make this delicate, and `migrations::migrate`
-- handles both around this batch:
--   * `DROP TABLE groups` performs an implicit `DELETE FROM groups`; with foreign keys enabled the
--     `ON DELETE CASCADE` clauses on `servers`/`subscriptions` would take every row with it, so
--     enforcement is turned off for the duration;
--   * `DROP TABLE` also drops the table's indexes, so `idx_groups_sort_order` from `0002` is
--     recreated below.
-- ---------------------------------------------------------------------------------------------

CREATE TABLE groups_new (
    id                  TEXT PRIMARY KEY,
    name                TEXT NOT NULL,
    kind                TEXT NOT NULL CHECK(kind IN ('manual','subscription','zapret')),
    revision            INTEGER NOT NULL DEFAULT 1,
    traffic_up_total    INTEGER NOT NULL DEFAULT 0,
    traffic_down_total  INTEGER NOT NULL DEFAULT 0,
    created_at          INTEGER NOT NULL,
    updated_at          INTEGER NOT NULL,
    sort_order          INTEGER NOT NULL DEFAULT 0
) STRICT;

INSERT INTO groups_new(id,name,kind,revision,traffic_up_total,traffic_down_total,created_at,updated_at,sort_order)
    SELECT id,name,kind,revision,traffic_up_total,traffic_down_total,created_at,updated_at,sort_order
    FROM groups;

DROP TABLE groups;

ALTER TABLE groups_new RENAME TO groups;

CREATE INDEX IF NOT EXISTS idx_groups_sort_order ON groups(sort_order, id);

-- ---------------------------------------------------------------------------------------------
-- 2. The strategy catalog itself.
-- ---------------------------------------------------------------------------------------------

CREATE TABLE IF NOT EXISTS zapret_strategies (
    id                  TEXT PRIMARY KEY,
    group_id            TEXT NOT NULL REFERENCES groups(id) ON DELETE CASCADE,
    name                TEXT NOT NULL,
    tier                TEXT NOT NULL CHECK(tier IN ('proxy_only','raw_supported','raw_required')),
    platform_mask       INTEGER NOT NULL DEFAULT 0,
    active              INTEGER NOT NULL DEFAULT 0 CHECK(active IN (0,1)),
    test_outcome        TEXT NOT NULL DEFAULT 'unknown'
                            CHECK(test_outcome IN ('unknown','testing','reachable','unreachable','error')),
    last_test_at        INTEGER,
    sort_order          INTEGER NOT NULL,
    search_key          TEXT NOT NULL,
    update_rev          INTEGER NOT NULL DEFAULT 1,
    ir_schema_version   INTEGER NOT NULL,
    ir_json             TEXT NOT NULL,
    provenance_json     TEXT NOT NULL,
    created_at          INTEGER NOT NULL,
    updated_at          INTEGER NOT NULL
) STRICT;

CREATE INDEX IF NOT EXISTS idx_zapret_strategies_group_order
    ON zapret_strategies(group_id, sort_order, id);
CREATE INDEX IF NOT EXISTS idx_zapret_strategies_group_name
    ON zapret_strategies(group_id, name);
CREATE UNIQUE INDEX IF NOT EXISTS idx_zapret_strategies_one_active
    ON zapret_strategies(active) WHERE active = 1;

-- Index/metadata only: asset bytes live at <catalog_dir>/assets/<hex(sha256)>, never in SQLite.
-- Keeping them out of the database is what makes the content-addressed file store the natural
-- owner of the bytes, and it keeps the SQLite file from growing by hundreds of kilobytes per import.
CREATE TABLE IF NOT EXISTS zapret_assets (
    sha256          BLOB PRIMARY KEY,
    name            TEXT NOT NULL,
    size            INTEGER NOT NULL,
    kind            TEXT NOT NULL CHECK(kind IN ('hostlist','ipset','payload')),
    source          TEXT NOT NULL CHECK(source IN ('catalog_pack','custom_inline','imported')),
    created_at      INTEGER NOT NULL
) STRICT;

CREATE TABLE IF NOT EXISTS zapret_engine_state (
    id                  INTEGER PRIMARY KEY CHECK(id = 1),
    active_strategy_id  TEXT REFERENCES zapret_strategies(id) ON DELETE SET NULL,
    engine              TEXT CHECK(engine IN ('winws','nfqws','zapretd')),
    generation          INTEGER NOT NULL DEFAULT 0,
    pid                 INTEGER,
    status              TEXT NOT NULL DEFAULT 'idle'
                            CHECK(status IN ('idle','starting','running','stopping','failed')),
    last_error          TEXT,
    updated_at          INTEGER NOT NULL
) STRICT;
