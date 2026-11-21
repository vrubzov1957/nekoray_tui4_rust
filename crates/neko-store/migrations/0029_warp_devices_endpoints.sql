-- 0029 — WARP devices and endpoints are two catalogues, and a row says which colo it exits
-- (`ADR-0217`).
--
-- A WARP node stays a self-contained snapshot (`ADR-0117`): `servers.spec_json` keeps the keys it
-- was created from, and nothing points at these tables. They are acquisition templates — what the
-- acquire panel lists, measures and combines — which is why deleting a device never touches a node.
--
-- `warp_devices.account_json` and `warp_endpoints` are the two halves the laboratory measured as
-- separable: one registered device works through another profile's endpoint, and the endpoint
-- decides the colo. Keeping them in one table would make "the same device on four endpoints" four
-- accounts; keeping the endpoint only in a node would make a rescan impossible after the node is
-- deleted.
--
-- `warp_endpoints` is keyed by Cloudflare's `device_id`, not by `warp_devices.id`: the identity the
-- measurement belongs to is the device Cloudflare knows, and re-creating this product's row from
-- the same registration must not throw the measurements away. `latency_ms` is nullable because a row
-- that did not answer is not stored at all; `colo` is nullable because an edge may answer a trace
-- without naming its colo.
--
-- `servers.colo` is the same fact for a node, written by the speed and latency tests. It is one
-- nullable text column rather than a join: the table renders a compact row and must not start
-- carrying a second table (`DB-perf`).

CREATE TABLE warp_devices (
  id              TEXT PRIMARY KEY,
  name            TEXT NOT NULL,
  kind            TEXT NOT NULL CHECK (kind IN ('wireguard', 'masque')),
  device_id       TEXT NOT NULL UNIQUE,       -- Cloudflare's public id, one row per registration
  account_json    TEXT NOT NULL,
  decoy_json      TEXT NOT NULL DEFAULT '{}',
  created_at_ms   INTEGER NOT NULL,
  last_used_at_ms INTEGER
);

CREATE INDEX idx_warp_devices_kind ON warp_devices(kind);
CREATE INDEX idx_warp_devices_device ON warp_devices(device_id);

CREATE TABLE warp_endpoints (
  id             TEXT PRIMARY KEY,
  device_id      TEXT NOT NULL,
  address        TEXT NOT NULL,
  port           INTEGER NOT NULL,
  colo           TEXT,
  latency_ms     INTEGER,
  measured_at_ms INTEGER NOT NULL,
  seed           TEXT,
  UNIQUE(device_id, address, port)
);

CREATE INDEX idx_warp_endpoints_device ON warp_endpoints(device_id, latency_ms);

ALTER TABLE servers ADD COLUMN colo TEXT;
