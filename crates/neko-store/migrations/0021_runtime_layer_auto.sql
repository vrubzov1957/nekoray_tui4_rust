-- The **auto** snapshot: what was live when the daemon last settled, written by the daemon itself and
-- read only by a start that is bringing the previous runtime back (iteration 63).
--
-- # Why a second table rather than a second row
--
-- `runtime_layer` is `CHECK (id = 1)`: one snapshot, the one a person took with `F`. Giving it a
-- second row means rebuilding it — `ALTER TABLE` cannot drop a `CHECK` — and a rebuild restates the
-- schema in full, which is how a column gets dropped silently. The table holds the user's only
-- deliberate snapshot; a schema step that recreates it to gain a column would risk the one thing
-- this feature is not allowed to lose.
--
-- So the auto snapshot is a second table with the same four columns, read by its own three queries.
-- The *shape* of what is stored is not duplicated: both rows are a `neko_domain::RuntimeLayer`, and
-- both are planned by `neko_domain::plan_restore`.
--
-- # Why the two must never meet
--
-- The manual snapshot is a decision ("this is the state I want to come back to"); the auto snapshot is
-- an observation ("this is what was running a moment ago"). A capture of one must never overwrite the
-- other, which is why they do not share a row, a query or a writer.
--
-- # Additive
--
-- A new table, no `ALTER`, nothing existing touched — the same contract `0020` was written under,
-- because `migrate` does not refuse a *newer* schema and an older binary must find every table it
-- knows exactly as it left it. `migration_21_is_additive` is the guard.
CREATE TABLE IF NOT EXISTS runtime_layer_auto (
    id             INTEGER PRIMARY KEY CHECK (id = 1),
    schema_version INTEGER NOT NULL,
    saved_at_ms    INTEGER NOT NULL,
    payload_json   TEXT    NOT NULL
) STRICT;
