-- The runtime snapshot layer: one saved runtime state, restored as one transaction (snapshot
-- handbook §6.1).
--
-- # Why a table of its own
--
-- The layer is deliberately **not** `runtime_state.desired_json` and **not** a config backup. The
-- intent row is the *live* plan, rewritten by every apply; the layer is a *saved* state that
-- outlives the plan it was taken from and must not move when the plan does. A config backup is a
-- different thing again: it carries secrets and is meant to move between installations, while the
-- layer carries none (`ADR-0124`, `R11`) and is local by design.
--
-- # The singleton row
--
-- `CHECK (id = 1)` — there is exactly one snapshot, because v1 has no named slots (§2, non-goals).
-- A capture is an upsert on that row, which is also what makes "replace" a single statement.
--
-- # Why this must stay additive
--
-- `migrations.rs` returns early when the database is **at or above** `CURRENT_SCHEMA_VERSION` and
-- does not refuse a *newer* schema. So an older binary can open a database that a newer build
-- migrated, and it will ignore a table it does not know — which is only safe while every step is
-- additive. This step is: a new table, no `ALTER`, no rebuild, nothing existing touched. The test
-- `migration_20_is_additive` is the guard.
--
-- `schema_version` and `saved_at_ms` are duplicated between their columns and the payload on
-- purpose: the read uses the **columns**, so a row written by a newer build can be refused
-- (`UnknownSchema`) without parsing a payload this build may not understand.
CREATE TABLE IF NOT EXISTS runtime_layer (
    id             INTEGER PRIMARY KEY CHECK (id = 1),
    schema_version INTEGER NOT NULL,
    saved_at_ms    INTEGER NOT NULL,
    payload_json   TEXT    NOT NULL
) STRICT;
