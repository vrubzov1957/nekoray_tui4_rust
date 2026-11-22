-- 0030 — a group row says when its last tester ran, and which kind it was.
--
-- The group manager lists one row per group and must stay O(groups): a `MAX(servers.last_test_at)`
-- per row would put a scan of every server behind every refresh. The two columns are therefore an
-- aggregate the one writer of a measurement keeps in the same transaction as the server row.
--
-- `last_test_kind` is nullable because the backfill can recover `last_test_at` from existing rows
-- but not the type that produced it — the schema before this file did not record one. `NULL` reads
-- as "a test, kind unknown", not as "never tested".
--
-- No `NOT NULL DEFAULT`: a group that has never been tested has no measurement, which is the same
-- state this column had before it existed.

ALTER TABLE groups ADD COLUMN last_test_at INTEGER;
ALTER TABLE groups ADD COLUMN last_test_kind TEXT;

UPDATE groups
   SET last_test_at = (
       SELECT MAX(s.last_test_at) FROM servers s WHERE s.group_id = groups.id
   );
