-- 0028 — a WARP node's last service suite, on the row the table renders (`ADR-0215`).
--
-- The zapret strategy table has carried a per-service degree since `0006`/`0013`
-- (`test_answered`/`test_total`/`test_clear_groups`/`test_partial_groups`). A WARP node is now
-- measured with the same target set through its own tunnel, and its badge is the same one: the four
-- columns are copied here rather than derived from `test_status`, for the reason `0006` gives — the
-- verdict is lossy, and "reachable but pinned to a colo that cuts YouTube" is precisely the state
-- the badge exists to show.
--
-- All four are written together by the one call that records a service measurement
-- (`AppService::probe_speed_server`), so a row cannot carry one without the others. `test_total = 0`
-- is "never measured" — the default, and also what a database that predates this table has — and is
-- kept apart from a `0/9` degree, whose total is 9.
--
-- The lists are comma-separated in `MVP_TARGETS` order, for the reason `0006` gives: the group names
-- are the tester's vocabulary and a bitmask would be a second, silently-drifting copy of it.

ALTER TABLE servers ADD COLUMN test_answered INTEGER NOT NULL DEFAULT 0;
ALTER TABLE servers ADD COLUMN test_total INTEGER NOT NULL DEFAULT 0;
ALTER TABLE servers ADD COLUMN test_clear_groups TEXT NOT NULL DEFAULT '';
ALTER TABLE servers ADD COLUMN test_partial_groups TEXT NOT NULL DEFAULT '';
