-- `engine` has one value: the legacy transitional engine is gone (`ADR-0207`, iteration 76).
--
-- # What changed
--
-- `0023` widened the CHECK to `engine IN ('xray', 'usque')` so a `masque + xray` row was legal while
-- the previous engine was still reachable behind `warp_masque_engine = "usque"`. Iteration 76 removed
-- that engine, its renderer, its binary and the setting, so no build can run a row that names it and
-- no build should store one.
--
-- # Why rows are converted instead of deleted
--
-- A `usque` row's **secrets** are an ordinary MASQUE account — the same ten fields the Xray `masque`
-- outbound renders. The engine that consumed them changed; the account did not. Deleting the row
-- would throw away a registration the user may still be using, so every `engine = 'usque'` becomes
-- `engine = 'xray'` and the row keeps its id, name, endpoint, decoy, verdict and slot. The transport
-- already decides the rest: `masque + xray` is the product's pair since `ADR-0203`.
--
-- # Why the table is rebuilt rather than updated
--
-- SQLite cannot alter a CHECK constraint in place. The copy is therefore a rebuild with the condition
-- narrowed to `engine = 'xray'`, naming every column `0015`/`0016` created, and recreating all four
-- indexes with their original names. `DROP TABLE` takes the old indexes with it; they are recreated
-- after the rename.
--
-- # The table may already be gone
--
-- `ADR-0117` retires the catalogue after the one-shot fold, and the runtime drops it. A machine that
-- has already folded arrives at this version with no `warp_profiles` at all — the finished state, not
-- a missing prerequisite. The runner executes this file only when the table exists and records the
-- version either way. Nothing here recreates the retired catalogue.
CREATE TABLE warp_profiles_rebuilt (
    id                  TEXT PRIMARY KEY,
    name                TEXT NOT NULL,
    source              TEXT NOT NULL CHECK(source IN ('generated', 'imported')),
    transport           TEXT NOT NULL CHECK(transport IN ('wireguard', 'masque')),
    engine              TEXT NOT NULL CHECK(engine = 'xray'),
    endpoint            TEXT,
    decoy               TEXT,
    has_client_id       INTEGER NOT NULL DEFAULT 0 CHECK(has_client_id IN (0, 1)),
    third_party_key     INTEGER NOT NULL DEFAULT 0 CHECK(third_party_key IN (0, 1)),
    created_at_ms       INTEGER NOT NULL,
    last_ok_at_ms       INTEGER,
    last_ok_variant     TEXT,
    verdict             TEXT CHECK(verdict IS NULL OR verdict IN ('on', 'plus', 'off', 'unreachable', 'error')),
    is_active           INTEGER NOT NULL DEFAULT 0 CHECK(is_active IN (0, 1)),
    updated_at          INTEGER NOT NULL,
    -- Added by `0016`: the `servers` row the profile's sidecar is published as, and the stable slot
    -- its port is derived from.
    server_id           TEXT,
    sidecar_slot        INTEGER,
    -- The transport still decides what is rendered, but there is one engine for both transports.
    CHECK (transport IN ('wireguard', 'masque') AND engine = 'xray')
) STRICT;

INSERT INTO warp_profiles_rebuilt (
    id, name, source, transport, engine, endpoint, decoy,
    has_client_id, third_party_key, created_at_ms, last_ok_at_ms, last_ok_variant,
    verdict, is_active, updated_at, server_id, sidecar_slot
)
SELECT
    id, name, source, transport,
    -- The one conversion this step exists for. Every other column is copied verbatim.
    CASE engine WHEN 'usque' THEN 'xray' ELSE engine END,
    endpoint, decoy,
    has_client_id, third_party_key, created_at_ms, last_ok_at_ms, last_ok_variant,
    verdict, is_active, updated_at, server_id, sidecar_slot
FROM warp_profiles;

DROP TABLE warp_profiles;
ALTER TABLE warp_profiles_rebuilt RENAME TO warp_profiles;

CREATE UNIQUE INDEX IF NOT EXISTS idx_warp_profiles_active
    ON warp_profiles(is_active) WHERE is_active = 1;

CREATE INDEX IF NOT EXISTS idx_warp_profiles_created ON warp_profiles(created_at_ms);

CREATE INDEX IF NOT EXISTS idx_warp_profiles_server
    ON warp_profiles(server_id) WHERE server_id IS NOT NULL;

CREATE UNIQUE INDEX IF NOT EXISTS idx_warp_profiles_slot
    ON warp_profiles(sidecar_slot) WHERE sidecar_slot IS NOT NULL;
