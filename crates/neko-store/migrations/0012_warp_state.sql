-- State of the WARP subsystem (handbook `nekors-zapret2-implementation-foundation-handbook-v1`
-- §8.2; `ADR-0080`).
--
-- **No secrets, by construction.** The account lives in `<data_dir>/warp/account.json` at mode 0600
-- and reaches neither this table, nor a backup, nor an export, nor the journal, nor the API (rules
-- §22.11/§22.12). `device_id` is the one device field kept here on purpose: it is the non-secret half
-- that `doctor` and `forget` need to name what is registered, and the token that would let anybody use
-- that device is not in this file.
--
-- `id INTEGER PRIMARY KEY CHECK(id = 1)` is the whole row model, exactly like `dns_journal`
-- (schema 10): the subsystem is a singleton, so the row is read and written whole. The pair
-- (`warp_server_id`, `previous_primary`) is one write because §7.3 п.4 is write-ahead — the previous
-- Primary is recorded *before* the switch, and two writes would leave a window in which Primary is the
-- WARP row and there is nothing to go back to.
--
-- There is no foreign key on `warp_server_id` or `previous_primary`, and that is deliberate for the
-- reason §8.2 gives: the user may delete the WARP SOCKS row, and a foreign key would either refuse the
-- deletion or cascade a subsystem's state away because a row in another group disappeared. The next
-- `warp up` heals the row (`ensure_row`), and `previous_primary` is checked against the live catalog
-- before it is restored.
--
-- `registered_at` is **справочно** (§8.2): it does not decide the phase. `WarpPhase::Absent` is derived
-- from whether `account.json` exists and parses, so a backup restored onto another machine carries a
-- `registered_at` and is still `Absent` — which is correct, and which the domain type says out loud
-- (`WarpSnapshot::is_absent_without_account`).
CREATE TABLE IF NOT EXISTS warp_state (
    id                  INTEGER PRIMARY KEY CHECK(id = 1),
    generation          INTEGER NOT NULL DEFAULT 0,
    tos_accepted_at     INTEGER,
    registered_at       INTEGER,
    device_id           TEXT,
    preferred_variant   TEXT,
    last_ok_variant     TEXT,
    last_probe_json     TEXT,
    warp_server_id      TEXT,
    previous_primary    TEXT,
    updated_at          INTEGER NOT NULL
) STRICT;

-- Seeded with the table, so a database that reaches v12 by any route is in one shape: no caller ever
-- has to handle "the row does not exist yet", and there is no INSERT-or-retry branch at every read.
INSERT OR IGNORE INTO warp_state(id, updated_at) VALUES (1, 0);