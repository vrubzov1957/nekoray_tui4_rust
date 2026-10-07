-- The WARP profile catalogue (supplement v2 D4/C6; `ADR-0100`).
--
-- # No secrets, by construction — the same argument `0012` makes, one table over
--
-- A profile is **two** things and they live in two places on purpose. Its **row** is here: a name, a
-- source, a transport, an endpoint, a verdict — everything a catalogue, a backup, an export and the
-- API may see. Its **secrets** are in `<data_dir>/warp/profiles/<id>.json` at mode `0600`, one file
-- per profile, and they reach neither this table, nor a backup, nor an export, nor the journal, nor an
-- API response (rules §22.11/§22.12). The split is not tidiness: `backup.rs` copies every ordinary
-- table and `export` walks the database, so a secret that lived in a column would be a secret in a
-- file the user mails to somebody. A file that is never a column cannot be.
--
-- `decoy` is a **label** ("quic", "sip", "custom"), not the chain's bytes. The bytes are part of the
-- recipe and therefore part of the profile's secrets file — and they are the one field a reader might
-- reasonably expect to be inert, which is exactly why the column's name says what it holds.
--
-- # Why `is_active` is a column and not a row in `warp_state`
--
-- "Which profile is in use" is a fact about the catalogue, and putting it in `warp_state` would make
-- two tables agree about one thing — the same drift `0012` avoided by keeping `previous_primary`
-- beside `warp_server_id`. The partial unique index below is what makes "at most one" true in the
-- database itself rather than in a comment: a second `UPDATE … SET is_active = 1` is a constraint
-- violation, not a silently ambiguous state.
--
-- # Why there is no foreign key anywhere here
--
-- Nothing in the catalog references a profile: a profile is not a `servers` row (there is no
-- `ServerSpec::Warp`, rule §22.16) and deleting one cannot orphan anything else. `last_ok_variant` is
-- a bare string for the reason `warp_state.preferred_variant` is: it names something inside the
-- profile's own attempt space (`h3`, `h2`, `wg:<address>:<port>`), and a foreign key to a table that
-- does not exist would be a lie about what the value is.
CREATE TABLE IF NOT EXISTS warp_profiles (
    id                  TEXT PRIMARY KEY,
    name                TEXT NOT NULL,
    source              TEXT NOT NULL CHECK(source IN ('generated', 'imported')),
    transport           TEXT NOT NULL CHECK(transport IN ('wireguard', 'masque')),
    engine              TEXT NOT NULL CHECK(engine IN ('xray', 'usque')),
    -- The `IP:port` the profile dials, NULL when the sweep has not chosen one yet. Never a host
    -- name: `engage.cloudflareclient.com` is not resolvable on the network this was built for
    -- (iteration 35, `warp-w0-findings.md` §12).
    endpoint            TEXT,
    -- A label for the decoy chain, never its bytes.
    decoy               TEXT,
    has_client_id       INTEGER NOT NULL DEFAULT 0 CHECK(has_client_id IN (0, 1)),
    -- The key was made somewhere other than this product — "its creator may still know it".
    third_party_key     INTEGER NOT NULL DEFAULT 0 CHECK(third_party_key IN (0, 1)),
    created_at_ms       INTEGER NOT NULL,
    last_ok_at_ms       INTEGER,
    last_ok_variant     TEXT,
    verdict             TEXT CHECK(verdict IS NULL OR verdict IN ('on', 'plus', 'off', 'unreachable', 'error')),
    is_active           INTEGER NOT NULL DEFAULT 0 CHECK(is_active IN (0, 1)),
    updated_at          INTEGER NOT NULL,
    -- The transport decides the engine, and the pair is checked here rather than trusted from a
    -- caller: a row that could say `masque` + `xray` is a row the launcher cannot start, and the
    -- database refusing it is cheaper than the tunnel failing at connect time.
    CHECK ((transport = 'wireguard' AND engine = 'xray') OR (transport = 'masque' AND engine = 'usque'))
) STRICT;

-- At most one active profile, enforced by the database.
CREATE UNIQUE INDEX IF NOT EXISTS idx_warp_profiles_active
    ON warp_profiles(is_active) WHERE is_active = 1;

-- The catalogue is listed oldest-first, which is also creation order.
CREATE INDEX IF NOT EXISTS idx_warp_profiles_created ON warp_profiles(created_at_ms);
