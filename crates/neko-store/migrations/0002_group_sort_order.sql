ALTER TABLE groups ADD COLUMN sort_order INTEGER NOT NULL DEFAULT 0;

UPDATE groups
SET sort_order = (
    SELECT COUNT(*) * 10
    FROM groups AS before
    WHERE before.created_at < groups.created_at
       OR (before.created_at = groups.created_at AND before.id < groups.id)
);

CREATE INDEX IF NOT EXISTS idx_groups_sort_order ON groups(sort_order, id);
