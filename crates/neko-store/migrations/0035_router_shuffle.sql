-- `ADR-0247`: the profile becomes a **router-shuffle** table, and nothing else.
--
-- A shuffle rule is one condition and one destination: "this domain (or every domain except it)
-- leaves through :2081". There is no mode, no fallback target and no rule kind. `yandex.ru` covers
-- the domain and its subdomains, `.yandex.ru` covers only subdomains, and a bare `ru`/`.ru` covers
-- every `.ru` name; the choice between those three is encoded in the stored suffix itself, so the
-- old `kind` column has nothing left to say. `action` (direct/proxy/block) and `final_outbound` are
-- gone for the same reason: every rule now names a local channel, and a non-matching flow keeps the
-- channel it dialled.
--
-- A rule with no `target_port` cannot be expressed in this model. Those rows belong to the previous
-- mode/action design (including every pre-0033 row); they are dropped rather than silently turned
-- into a rule pointing at port 0. Profiles, their port sets, their remembered node and their active
-- flag are all preserved.

CREATE TABLE split_rules_rebuilt (
    id          TEXT PRIMARY KEY,
    profile_id  TEXT NOT NULL REFERENCES profiles(id) ON DELETE CASCADE,
    value       TEXT NOT NULL,
    negate      INTEGER NOT NULL DEFAULT 0 CHECK(negate IN (0,1)),
    enabled     INTEGER NOT NULL DEFAULT 1 CHECK(enabled IN (0,1)),
    sort_order  INTEGER NOT NULL,
    target_port INTEGER NOT NULL,
    created_at  INTEGER NOT NULL,
    updated_at  INTEGER NOT NULL
) STRICT;

INSERT INTO split_rules_rebuilt (
    id, profile_id, value, negate, enabled, sort_order, target_port, created_at, updated_at
)
SELECT id, profile_id, value, 0, enabled, sort_order, target_port, created_at, updated_at
FROM split_rules
WHERE target_port IS NOT NULL;

DROP TABLE split_rules;
ALTER TABLE split_rules_rebuilt RENAME TO split_rules;
CREATE INDEX IF NOT EXISTS idx_split_rules_profile_order
    ON split_rules(profile_id, sort_order, id);

-- The three profile columns the shuffle model does not read. `mode` and `final_outbound` were part
-- of the original profile design; `final_port` was added by 0033 and is exactly the fallback target
-- this iteration removes. `ports` stays: it is the inbound set.
ALTER TABLE profiles DROP COLUMN mode;
ALTER TABLE profiles DROP COLUMN final_outbound;
ALTER TABLE profiles DROP COLUMN final_port;
