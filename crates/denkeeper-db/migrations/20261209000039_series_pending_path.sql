-- Upstream's `Series.PendingPath`: where a series is being moved to while
-- its `MoveSeries` command runs (D49). `path` stays the old folder until
-- the move is done.
ALTER TABLE series ADD COLUMN pending_path text;
