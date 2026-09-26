-- Widen `runtime_journal.slot` to admit the fifth runtime plane (zapret handbook §11.1).
--
-- Why the raw-tier engine is journalled at all, when §12.2 puts its *firewall* side effects in
-- `zapret_engine_state`: the journal is the only mechanism that can reap a process orphaned by a
-- crash. `recover_runtime_journal` reaps a recorded PID only after matching its process-start
-- identity, and a raw-tier engine is a root-owned process holding an NFQUEUE. Leaving one behind is
-- not a cosmetic leak — it keeps capturing packets after the user asked for it to stop — so the slot
-- belongs in the same durable journal as Primary/TUN/AUX rather than only in the runtime snapshot.
--
-- SQLite cannot widen a CHECK constraint in place, so the table is rebuilt with the documented
-- create/copy/drop/rename sequence. Unlike `0004_zapret.sql` this needs no `PRAGMA foreign_keys`
-- dance: nothing references `runtime_journal` and it references nothing, so the implicit
-- `DELETE FROM runtime_journal` that `DROP TABLE` performs cannot cascade anywhere. `migrate` runs
-- this inside a plain transaction for that reason.
--
-- `runtime_journal` carries no index in `0001_initial.sql` (the PRIMARY KEY is the only index), so
-- unlike `0004` there is nothing to recreate after the drop.

CREATE TABLE runtime_journal_new (
    slot                TEXT PRIMARY KEY CHECK(slot IN ('primary','tun','aux','zapret')),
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

INSERT INTO runtime_journal_new(slot,generation,plan_hash,owner_instance_id,pid,process_start_id,config_path,privileged,status,updated_at)
    SELECT slot,generation,plan_hash,owner_instance_id,pid,process_start_id,config_path,privileged,status,updated_at
    FROM runtime_journal;

DROP TABLE runtime_journal;

ALTER TABLE runtime_journal_new RENAME TO runtime_journal;
