-- One WARP profile, one SOCKS row (`ADR-0112`).
--
-- # What this step adds, and what it deliberately does not
--
-- Two nullable columns on `warp_profiles`, and nothing else:
--
--   * `server_id`    — the `servers` row this profile's sidecar is published as. NULL until the row
--                      has been created; a profile the user has never connected has no row yet.
--   * `sidecar_slot` — which port of the WARP block the profile's sidecar listens on, as a **slot
--                      index** rather than a port number.
--
-- The slot is an index and not a port on purpose: the port is derived (`ports::warp_port_at(base,
-- slot)`), so moving the whole block with `NEKOTUI_BASE_PORT` moves every sidecar with it — the rule
-- `ADR-0078` decision 8 states and §22.19 repeats. A stored absolute port would go stale the moment
-- the base moved, and a row whose address no longer resolves is the exact failure this subsystem must
-- not have. The slot is stored because it is **stable**: a profile keeps it for life, so adding or
-- removing another profile never renumbers a live row's address.
--
-- # Why this is the additive shape, and not a rebuild
--
-- The pivot to "a row per profile" needs no new constraint and drops none. In particular the partial
-- unique index on `is_active` **stays**: `is_active` answers "which profile does a bare `warp up`
-- start", which is a fact about the catalogue and is single by definition. It does **not** mean "which
-- profile's sidecar is running" — several sidecars run at once now, and that is a fact about the
-- engine, not about a column. Reading the two as one was the earlier analysis' error, and keeping the
-- index is what lets this migration be two `ALTER TABLE … ADD COLUMN` statements with no table
-- rebuild, no cascade to dodge and no `PRAGMA foreign_keys` toggle.
--
-- `server_id` has no foreign key, for the reason `0012` gives about `warp_state.warp_server_id`: the
-- user may delete the row, and the next `ensure` heals it. A foreign key would either refuse that
-- deletion or cascade a profile away because a row in another group disappeared.

ALTER TABLE warp_profiles ADD COLUMN server_id TEXT;
ALTER TABLE warp_profiles ADD COLUMN sidecar_slot INTEGER;

-- `server_id` is looked up by row on the connect path (is this server row a WARP sidecar, and for
-- which profile), so the reverse lookup is indexed. The partial index is over the non-NULL rows only:
-- a profile that has never been connected has no row and must not be in the index at all.
CREATE INDEX IF NOT EXISTS idx_warp_profiles_server
    ON warp_profiles(server_id) WHERE server_id IS NOT NULL;

-- A slot is unique among the profiles that have one, for the same reason a port is: two profiles on
-- one slot would publish two sidecars under one address. The database is the cheapest place to say so.
CREATE UNIQUE INDEX IF NOT EXISTS idx_warp_profiles_slot
    ON warp_profiles(sidecar_slot) WHERE sidecar_slot IS NOT NULL;
