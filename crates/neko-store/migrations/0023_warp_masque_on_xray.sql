-- `masque + xray` becomes a legal profile: a `usque`-free MASQUE (`ADR-0203`, iteration 74).
--
-- # What was wrong
--
-- `0015_warp_profiles.sql` pinned the engine to the transport with
--
--     CHECK ((transport = 'wireguard' AND engine = 'xray')
--         OR (transport = 'masque' AND engine = 'usque'))
--
-- which was true while `usque` was the only MASQUE renderer. Iteration 74 moves MASQUE onto the Xray
-- sidecar (`masqueSettings.warp`), and `0015` is still in force: a row that says `masque` + `xray`
-- — exactly what the new acquire path wants to write — is refused by the database. The refusal is
-- silent from the caller's side (a constraint violation), so the migration is needed even though
-- the catalogue table is no longer the primary store (`ADR-0117` kept it for the one-shot fold and
-- the explicit drop).
--
-- # Why the table is rebuilt rather than edited
--
-- SQLite cannot alter a CHECK constraint in place. The alternative — leaving the old condition and
-- never writing the table again — was rejected: the fold still reads the table, and a legacy row
-- copied forward by a user action must be able to name the engine it will actually run on. A rebuild
-- is the only way to change the condition; the copy below is the standard create-new / copy / drop /
-- rename sequence, and it names every column `0015` and `0016` created so a rebuild cannot silently
-- lose one.
--
-- # What this step does not do
--
-- * No existing row changes. The copy is a `SELECT` of the same columns in the same order; the only
--   thing that changes is which `engine` values the condition accepts.
-- * `usque` is still accepted. It is the transitional flag's value for one release
--   (`AppConfig.warp_masque_engine`), and an old row must keep reading as the engine it was written
--   with. The guide asked for `engine IN ('xray', 'usque')`; that is what the condition says.
-- * No index or column is lost: `server_id` and `sidecar_slot` from `0016` are part of the rebuilt
--   table, and all four indexes (`0015`'s two plus `0016`'s two) are recreated with their original
--   names after the rename. They are rebuilt rather than carried over because `DROP TABLE` drops the
--   old table's indexes with it.
--
-- # The table may already be gone
--
-- `ADR-0117` retires the catalogue after the one-shot fold, and the runtime drops it. On a machine
-- that has already folded, this version arrives with no `warp_profiles` at all — the finished state,
-- not a missing prerequisite. The migration runner therefore executes this file only when the table
-- exists and records version 23 either way; running it unconditionally is what produced
-- `no such table: warp_profiles` on the first packaged 0.1.74 launch. This file is never the place
-- that recreates the retired catalogue.
CREATE TABLE warp_profiles_rebuilt (
    id                  TEXT PRIMARY KEY,
    name                TEXT NOT NULL,
    source              TEXT NOT NULL CHECK(source IN ('generated', 'imported')),
    transport           TEXT NOT NULL CHECK(transport IN ('wireguard', 'masque')),
    engine              TEXT NOT NULL CHECK(engine IN ('xray', 'usque')),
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
    -- The transport still decides the engine, but MASQUE now has two renderers: Xray for new rows
    -- and `usque` for the transitional flag and for rows written before this step.
    CHECK ((transport = 'wireguard' AND engine = 'xray')
        OR (transport = 'masque'  AND engine IN ('xray', 'usque')))
) STRICT;

INSERT INTO warp_profiles_rebuilt (
    id, name, source, transport, engine, endpoint, decoy,
    has_client_id, third_party_key, created_at_ms, last_ok_at_ms, last_ok_variant,
    verdict, is_active, updated_at, server_id, sidecar_slot
)
SELECT
    id, name, source, transport, engine, endpoint, decoy,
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
