-- The DNS subsystem's journal: what the guard reads to put the machine back (DNS plan §D7/D8).
--
-- Why a table rather than the in-memory state the saga already keeps: the failure this exists for is
-- the process dying. The resolver of every network service has been pointed at a loopback port that
-- only our container answers on, so a crash that left no durable record would leave a machine whose
-- DNS does not work, with the snapshot that could restore it gone with the process. The row is written
-- *before* the OS is touched and cleared *after* it is restored, so a journal row that says
-- `enabled_by_us` is always a claim the guard can act on.
--
-- The shape is `system_proxy_journal`'s, deliberately and almost exactly. The two are the same kind of
-- thing — a change to the host's own configuration, made by us, that has to be undoable after a crash —
-- and they are read by the same guard loop. A second spelling for the same five questions would be a
-- second place for them to be answered differently.
--
--   generation            bumped on every write, so a stale write is detectable
--   intent                **the user wants the resolver on.** A second flag rather than a second
--                         meaning of `enabled_by_us`, and the separation is load-bearing: a rollback
--                         clears ownership but must *not* clear intent, or the subsystem would turn
--                         itself off after every reboot and never come back. `nekotuid` re-arms from
--                         `intent` once the engine is healthy, and only an explicit disable clears it.
--   backend               which OS mechanism was driven, for a snapshot that must match it
--   enabled_by_us         the ownership flag: without it the guard cannot tell our change from the
--                         user's own resolver configuration, and restoring over the latter would
--                         destroy a setting we never touched
--   snapshot_json         the OS state observed *before* the change — the thing that gets put back
--   applied_state_json    the OS state observed *after*, which is what a rollback is checked against
--                         (null is meaningful: a crash between the two writes, where the apply may or
--                         may not have happened, and the safe answer is to put the snapshot back)
--   upstreams_json        the resolvers the container was told to use, so a restart does not have to
--                         guess them from a config file the container rewrites itself
--   last_incident_json    the last failure, kept for `nekotui dns doctor` rather than for the guard
--   status                idle | enabling | enabled | disabling | rolled_back | externally_modified
--
-- Nothing references this table and it references nothing, so — like `0005` and unlike `0004` — there
-- is no cascade to avoid and `migrate` runs this in a plain transaction.

CREATE TABLE IF NOT EXISTS dns_journal (
    id                  INTEGER PRIMARY KEY CHECK(id = 1),
    generation          INTEGER NOT NULL DEFAULT 0,
    intent              INTEGER NOT NULL DEFAULT 0 CHECK(intent IN (0,1)),
    backend             TEXT,
    enabled_by_us       INTEGER NOT NULL DEFAULT 0 CHECK(enabled_by_us IN (0,1)),
    snapshot_json       TEXT,
    applied_state_json  TEXT,
    upstreams_json      TEXT,
    last_incident_json  TEXT,
    status              TEXT NOT NULL DEFAULT 'idle',
    updated_at          INTEGER NOT NULL
) STRICT;
