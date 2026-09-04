CREATE TABLE IF NOT EXISTS schema_migrations (
    version     INTEGER PRIMARY KEY,
    applied_at  INTEGER NOT NULL
) STRICT;

CREATE TABLE IF NOT EXISTS groups (
    id                  TEXT PRIMARY KEY,
    name                TEXT NOT NULL,
    kind                TEXT NOT NULL CHECK(kind IN ('manual','subscription')),
    revision            INTEGER NOT NULL DEFAULT 1,
    traffic_up_total    INTEGER NOT NULL DEFAULT 0,
    traffic_down_total  INTEGER NOT NULL DEFAULT 0,
    created_at          INTEGER NOT NULL,
    updated_at          INTEGER NOT NULL
) STRICT;

CREATE TABLE IF NOT EXISTS subscriptions (
    id              TEXT PRIMARY KEY,
    group_id        TEXT NOT NULL UNIQUE REFERENCES groups(id) ON DELETE CASCADE,
    url             TEXT NOT NULL,
    source_type     TEXT NOT NULL DEFAULT 'auto',
    enabled         INTEGER NOT NULL DEFAULT 1 CHECK(enabled IN (0,1)),
    user_agent      TEXT,
    etag            TEXT,
    last_modified   TEXT,
    source_rev      INTEGER NOT NULL DEFAULT 1,
    last_update_at  INTEGER,
    last_error      TEXT,
    created_at      INTEGER NOT NULL,
    updated_at      INTEGER NOT NULL
) STRICT;

CREATE TABLE IF NOT EXISTS servers (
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
    updated_at          INTEGER NOT NULL
) STRICT;

CREATE INDEX IF NOT EXISTS idx_servers_group_order
    ON servers(group_id, sort_order, id);
CREATE UNIQUE INDEX IF NOT EXISTS idx_servers_group_dedupe
    ON servers(group_id, dedupe_key);
CREATE INDEX IF NOT EXISTS idx_servers_group_name
    ON servers(group_id, name);

CREATE TABLE IF NOT EXISTS profiles (
    id                  TEXT PRIMARY KEY,
    name                TEXT NOT NULL,
    mode                TEXT NOT NULL,
    selected_group_id   TEXT REFERENCES groups(id) ON DELETE SET NULL,
    selected_server_id  TEXT REFERENCES servers(id) ON DELETE SET NULL,
    final_outbound      TEXT NOT NULL DEFAULT 'proxy',
    active              INTEGER NOT NULL DEFAULT 0 CHECK(active IN (0,1)),
    created_at          INTEGER NOT NULL,
    updated_at          INTEGER NOT NULL
) STRICT;

CREATE UNIQUE INDEX IF NOT EXISTS idx_profiles_one_active
    ON profiles(active) WHERE active = 1;

CREATE TABLE IF NOT EXISTS split_rules (
    id          TEXT PRIMARY KEY,
    profile_id  TEXT NOT NULL REFERENCES profiles(id) ON DELETE CASCADE,
    action      TEXT NOT NULL,
    kind        TEXT NOT NULL,
    value       TEXT NOT NULL,
    enabled     INTEGER NOT NULL DEFAULT 1 CHECK(enabled IN (0,1)),
    sort_order  INTEGER NOT NULL,
    created_at  INTEGER NOT NULL,
    updated_at  INTEGER NOT NULL
) STRICT;
CREATE INDEX IF NOT EXISTS idx_split_rules_profile_order
    ON split_rules(profile_id, sort_order, id);

CREATE TABLE IF NOT EXISTS app_state (
    id                  INTEGER PRIMARY KEY CHECK(id = 1),
    current_group_id    TEXT REFERENCES groups(id) ON DELETE SET NULL,
    current_profile_id  TEXT REFERENCES profiles(id) ON DELETE SET NULL,
    updated_at          INTEGER NOT NULL
) STRICT;

CREATE TABLE IF NOT EXISTS runtime_state (
    id                  INTEGER PRIMARY KEY CHECK(id = 1),
    desired_generation  INTEGER NOT NULL DEFAULT 0,
    desired_json        TEXT NOT NULL,
    last_apply_error    TEXT,
    updated_at          INTEGER NOT NULL
) STRICT;

CREATE TABLE IF NOT EXISTS runtime_journal (
    slot                TEXT PRIMARY KEY CHECK(slot IN ('primary','tun','aux')),
    generation          INTEGER NOT NULL,
    plan_hash           TEXT NOT NULL,
    owner_instance_id   TEXT NOT NULL,
    pid                 INTEGER,
    process_start_id    TEXT,
    config_path         TEXT,
    privileged          INTEGER NOT NULL DEFAULT 0 CHECK(privileged IN (0,1)),
    status              TEXT NOT NULL,
    updated_at          INTEGER NOT NULL
) STRICT;

CREATE TABLE IF NOT EXISTS system_proxy_journal (
    id                    INTEGER PRIMARY KEY CHECK(id = 1),
    generation            INTEGER NOT NULL DEFAULT 0,
    backend               TEXT,
    enabled_by_us         INTEGER NOT NULL DEFAULT 0 CHECK(enabled_by_us IN (0,1)),
    snapshot_json         TEXT,
    applied_state_json    TEXT,
    ownership_fingerprint TEXT,
    status                TEXT NOT NULL DEFAULT 'idle',
    updated_at            INTEGER NOT NULL
) STRICT;
