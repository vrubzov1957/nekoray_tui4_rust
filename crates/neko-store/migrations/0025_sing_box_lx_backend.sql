-- A node can name a third engine: `sing_box_lx` (`ADR-0209`, iteration 78).
--
-- # What changed
--
-- `0003` created `servers.runtime_backend` with `CHECK(runtime_backend IN ('sing_box','xray'))`
-- because those were the two binaries a plan could name. Iteration 78 adds a third: the
-- `sing-box-lx` build, which is the only engine that speaks AmneziaWG (stock sing-box cannot, and
-- Xray's `wireguard` outbound has no field for the obfuscation parameters). An `Awg` row needs to
-- store that fact in the summary column the TUI reads — the badge and the engine lookup both ask
-- the column, never the spec, and the spec is not in the compact row.
--
-- # Why rows are not converted
--
-- No existing row names the new engine and none should. A stored `sing_box`/`xray` row keeps its
-- exact meaning, and an old build reading this database still understands every value it can
-- encounter: this step only widens what is *legal*, it does not change what any row says. That is
-- the whole migration; there is no data step.
--
-- # Why the table is rebuilt rather than updated
--
-- SQLite cannot alter a CHECK constraint in place, so the condition can only change by restating
-- the table. The copy names every column `0001`…`0021` created — including the `port` CHECK, the
-- defaults (`runtime_backend`, `test_status`, `dedupe_schema`, both traffic totals, `update_rev`,
-- `measured_via_chain`) and `STRICT` — and recreates all three indexes with their original names,
-- because `DROP TABLE` takes the old table's indexes with it.
--
-- # Why enforcement is toggled by the caller
--
-- `profiles.selected_server_id` references `servers(id) ON DELETE SET NULL`. With foreign keys
-- enforced, `DROP TABLE servers` performs an implicit `DELETE FROM servers` first, and that
-- `SET NULL` would blank the user's current selection on every machine that upgrades — a data loss
-- invisible to any schema check. `PRAGMA foreign_keys` is silently ignored inside a transaction, so
-- `migrations.rs` toggles it **around** the transaction and runs `PRAGMA foreign_key_check`
-- afterwards, exactly as `0004` did when it rebuilt `groups`. Nothing here can do that itself.
CREATE TABLE servers_rebuilt (
    id                  TEXT PRIMARY KEY,
    group_id            TEXT NOT NULL REFERENCES groups(id) ON DELETE CASCADE,
    protocol            TEXT NOT NULL,
    address             TEXT NOT NULL,
    port                INTEGER NOT NULL CHECK(port BETWEEN 1 AND 65535),
    name                TEXT NOT NULL,
    geo_country_code    TEXT,
    geo_city            TEXT,
    dedupe_schema       INTEGER NOT NULL DEFAULT 1,
    dedupe_key          TEXT NOT NULL,
    sort_order          INTEGER NOT NULL,
    test_status         TEXT NOT NULL DEFAULT 'unknown',
    latency_ms          INTEGER,
    speed_down_mbps     REAL,
    speed_up_mbps       REAL,
    last_test_at        INTEGER,
    traffic_up_total    INTEGER NOT NULL DEFAULT 0,
    traffic_down_total  INTEGER NOT NULL DEFAULT 0,
    search_key          TEXT NOT NULL,
    update_rev          INTEGER NOT NULL DEFAULT 1,
    spec_schema_version INTEGER NOT NULL,
    spec_json           TEXT NOT NULL,
    canonical_uri       TEXT,
    raw_uri             TEXT,
    source_meta_json    TEXT,
    created_at          INTEGER NOT NULL,
    updated_at          INTEGER NOT NULL,
    -- Added by `0003`; the one condition this step exists to widen. The spelling matches
    -- `RequiredBackend::SingBoxLx`'s database name (`backend_to_db`), not its badge.
    runtime_backend     TEXT NOT NULL DEFAULT 'sing_box'
        CHECK(runtime_backend IN ('sing_box','xray','sing_box_lx')),
    -- Added by `0019`.
    measured_via_chain  INTEGER NOT NULL DEFAULT 0
) STRICT;

INSERT INTO servers_rebuilt (
    id, group_id, protocol, address, port, name, geo_country_code, geo_city, dedupe_schema,
    dedupe_key, sort_order, test_status, latency_ms, speed_down_mbps, speed_up_mbps, last_test_at,
    traffic_up_total, traffic_down_total, search_key, update_rev, spec_schema_version, spec_json,
    canonical_uri, raw_uri, source_meta_json, created_at, updated_at, runtime_backend,
    measured_via_chain
)
SELECT
    id, group_id, protocol, address, port, name, geo_country_code, geo_city, dedupe_schema,
    dedupe_key, sort_order, test_status, latency_ms, speed_down_mbps, speed_up_mbps, last_test_at,
    traffic_up_total, traffic_down_total, search_key, update_rev, spec_schema_version, spec_json,
    canonical_uri, raw_uri, source_meta_json, created_at, updated_at, runtime_backend,
    measured_via_chain
FROM servers;

DROP TABLE servers;
ALTER TABLE servers_rebuilt RENAME TO servers;

CREATE INDEX idx_servers_group_order ON servers(group_id, sort_order, id);
CREATE UNIQUE INDEX idx_servers_group_dedupe ON servers(group_id, dedupe_key);
CREATE INDEX idx_servers_group_name ON servers(group_id, name);
