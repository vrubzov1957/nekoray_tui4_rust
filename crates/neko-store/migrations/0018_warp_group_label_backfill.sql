-- The label `0017` added was never backfilled, so an installation that had already folded grew a
-- **second** `WARP` group (`ADR-0119`).
--
-- `0017` gave `groups` a `warp_label` column defaulting to `0`, and that default was right for every
-- group except the one the column is about. The previous model created its WARP group **by name**
-- (`WARP_GROUP_NAME`), so on an installation that predates the label that row stayed unlabelled —
-- holding the nodes — while the fold, which looks the group up *by label*, did not find it and
-- created a fresh `WARP` beside it. The user then saw two groups: an empty one pinned to the front of
-- the walk, and the one with the servers at its old position near the end of the list.
--
-- Two repairs, in this order. Each is guarded, because a database that is already correct must be
-- untouched and an **empty** database must be a no-op — the files in `migrations/` are also the
-- recipe for building the current schema, so that second property is a requirement rather than a
-- courtesy (`scripts/verify-static.py` applies them in order to a fresh database).
--
--   1. nothing carries the label and a group called `WARP` exists -> that is the WARP group, label it;
--   2. something carries the label and a group called `WARP` is still unlabelled -> the nodes stayed
--      with the duplicate. Move them onto the labelled group, then drop the duplicate.
--
-- The move must come before the delete: `servers.group_id` is `REFERENCES groups(id) ON DELETE
-- CASCADE`, so deleting the duplicate first would take the nodes with it. The delete carries a second
-- guard of its own — "the group is empty" — so no path through this file can lose a server row.
--
-- `kind = 'manual'` is part of every predicate because that is the kind the previous model created
-- the group with; a subscription that happens to be called `WARP` is not this product's WARP group.

UPDATE groups
   SET warp_label = 1
 WHERE warp_label = 0
   AND kind = 'manual'
   AND name = 'WARP'
   AND id = (SELECT id FROM groups
              WHERE warp_label = 0 AND kind = 'manual' AND name = 'WARP'
              ORDER BY created_at, id LIMIT 1)
   AND NOT EXISTS (SELECT 1 FROM groups WHERE warp_label = 1);

UPDATE servers
   SET group_id = (SELECT id FROM groups WHERE warp_label = 1 ORDER BY created_at, id LIMIT 1)
 WHERE group_id = (SELECT id FROM groups
                    WHERE warp_label = 0 AND kind = 'manual' AND name = 'WARP'
                    ORDER BY created_at, id LIMIT 1)
   AND EXISTS (SELECT 1 FROM groups WHERE warp_label = 1);

DELETE FROM groups
 WHERE warp_label = 0
   AND kind = 'manual'
   AND name = 'WARP'
   AND id = (SELECT id FROM groups
              WHERE warp_label = 0 AND kind = 'manual' AND name = 'WARP'
              ORDER BY created_at, id LIMIT 1)
   AND EXISTS (SELECT 1 FROM groups WHERE warp_label = 1)
   AND NOT EXISTS (SELECT 1 FROM servers WHERE servers.group_id = groups.id);
