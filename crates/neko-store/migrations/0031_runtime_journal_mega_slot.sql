-- Admit the third-level runtime plane, and give the journal room for more than one row per slot
-- (`ADR-0240`).
--
-- Two changes, and they belong together:
--
-- * `slot` gains `mega`. A third-level chain (`Primary → AUX → AUXM`) is its own `sing-box` process,
--   so it needs the same crash-recovery treatment as Primary/TUN/AUX: without a journal row, a
--   process orphaned by a crash keeps its public `308n` port bound and the next start cannot take it.
-- * the primary key becomes `(slot, plan_hash)`. The third level may hold up to fifteen chains at
--   once, and they all share the slot name; the old `slot`-only key could store one of them. The
--   semantic hash is already unique per compiled process (it covers the listener, the controller and
--   the hop target), so it is the natural discriminator and needs no new column.
--
-- SQLite cannot widen a CHECK constraint or replace a primary key in place, so the table is rebuilt
-- with the documented create/copy/drop/rename sequence. As in `0005`, nothing references
-- `runtime_journal` and it references nothing, so the implicit `DELETE FROM runtime_journal` that
-- `DROP TABLE` performs cannot cascade anywhere.

CREATE TABLE runtime_journal_new (
    slot                TEXT NOT NULL CHECK(slot IN ('primary','tun','aux','mega','zapret')),
    plan_hash           TEXT NOT NULL,
    generation          INTEGER NOT NULL,
    owner_instance_id   TEXT NOT NULL,
    pid                 INTEGER,
    process_start_id    TEXT,
    config_path         TEXT,
    privileged          INTEGER NOT NULL DEFAULT 0 CHECK(privileged IN (0,1)),
    status              TEXT NOT NULL,
    updated_at          INTEGER NOT NULL,
    PRIMARY KEY(slot, plan_hash)
) STRICT;

INSERT INTO runtime_journal_new(slot,plan_hash,generation,owner_instance_id,pid,process_start_id,config_path,privileged,status,updated_at)
    SELECT slot,plan_hash,generation,owner_instance_id,pid,process_start_id,config_path,privileged,status,updated_at
    FROM runtime_journal;

DROP TABLE runtime_journal;

ALTER TABLE runtime_journal_new RENAME TO runtime_journal;
