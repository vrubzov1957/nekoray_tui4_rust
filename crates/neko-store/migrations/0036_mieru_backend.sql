-- A node can name a fourth engine: `mieru` (`ADR-0251`).
--
-- # What changed
--
-- `0025` widened `servers.runtime_backend` to the three engines a plan could name. Iteration 98
-- adds a fourth: the `mieru` client, which is a loopback SOCKS5 process speaking its own protocol.
-- The stored value is what the resolver, the badge and a restore read — the TUI never sees the spec
-- — so a `Mieru` row has to be able to say `mieru` in the column.
--
-- # Why rows are not converted
--
-- No existing row names the new engine and none should. A stored `sing_box`/`xray`/`sing_box_lx` row
-- keeps its exact meaning, and an older build reading this database still understands every value it
-- can encounter: this step only widens what is *legal*, it does not change what any row says.
--
-- # Why the table is rebuilt rather than updated
--
-- SQLite cannot alter a CHECK constraint in place. The copy is `0025`'s with one more admitted value;
-- every column, default, index and `STRICT` marker is restated, because `DROP TABLE` takes the old
-- table's indexes with it.
--
-- # Why enforcement is toggled by the caller
--
-- `profiles.selected_server_id` references `servers(id) ON DELETE SET NULL`. With foreign keys
-- enforced, `DROP TABLE servers` performs an implicit delete and would blank the user's current
-- selection on upgrade. `migrations.rs` toggles `PRAGMA foreign_keys` around the transaction and runs
-- `foreign_key_check` afterwards, exactly as `0004` and `0025` do.
CREATE TABLE servers_rebuilt (
    id                  TEXT PRIMARY KEY,
    group_id            TEXT NOT NULL REFERENCES groups(id) ON DELETE CASCADE,
    protocol            TEXT NOT NULL,
    address             TEXT NOT NULL,
    port                INTEGER NOT NULL CHECK(port BETWEEN 1 AND 65535),
    name                TEXT NOT NULL,
    geo_country_code    TEXT,
    geo_city            TEXT,
    -- Added by `0027`–`0029`; a rebuild that forgot one of these would silently drop a column the
    -- summary query and the WARP badge read.
    unencrypted         INTEGER NOT NULL DEFAULT 0,
    test_answered       INTEGER NOT NULL DEFAULT 0,
    test_total          INTEGER NOT NULL DEFAULT 0,
    test_clear_groups   TEXT NOT NULL DEFAULT '',
    test_partial_groups TEXT NOT NULL DEFAULT '',
    colo                TEXT,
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
        CHECK(runtime_backend IN ('sing_box','xray','sing_box_lx','mieru')),
    -- Added by `0019`.
    measured_via_chain  INTEGER NOT NULL DEFAULT 0
) STRICT;

INSERT INTO servers_rebuilt (
    id, group_id, protocol, address, port, name, geo_country_code, geo_city, unencrypted,
    test_answered, test_total, test_clear_groups, test_partial_groups, colo, dedupe_schema,
    dedupe_key, sort_order, test_status, latency_ms, speed_down_mbps, speed_up_mbps, last_test_at,
    traffic_up_total, traffic_down_total, search_key, update_rev, spec_schema_version, spec_json,
    canonical_uri, raw_uri, source_meta_json, created_at, updated_at, runtime_backend,
    measured_via_chain
)
SELECT
    id, group_id, protocol, address, port, name, geo_country_code, geo_city, unencrypted,
    test_answered, test_total, test_clear_groups, test_partial_groups, colo, dedupe_schema,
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
