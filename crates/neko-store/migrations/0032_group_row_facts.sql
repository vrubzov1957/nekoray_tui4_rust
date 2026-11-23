-- 0032 — the two facts a group row needs and did not have (iteration 93).
--
-- `subscriptions.valid_count` is the number of servers the **last refresh** of this subscription
-- produced after the importer's own deduplication and rejection. It is deliberately not
-- `COUNT(servers)`: the group list already prints that number, and the whole point of this one is to
-- be the denominator a reader compares it against after pruning dead rows by hand. `NULL` means the
-- subscription has not been refreshed since the column existed — an unknown, not zero.
--
-- `groups.last_opened_at` is when the user last looked at the group. The group list puts a dot on a
-- row whose last measurement is newer than this, i.e. "tested, and you have not read the result yet".
-- It is a coarse value: `set_current_group` only writes it when the stored one is more than a few
-- seconds old, so flipping through groups with `[`/`]` does not turn every keystroke into a write.
--
-- Both are nullable and additive; a database that predates this file reads "unknown" for both.

ALTER TABLE subscriptions ADD COLUMN valid_count INTEGER;
ALTER TABLE groups ADD COLUMN last_opened_at INTEGER;
