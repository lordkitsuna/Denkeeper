-- Lidarr's `importFailed`: a music download imported in part, not tried
-- again (D177).
ALTER TABLE tracked_downloads DROP CONSTRAINT tracked_downloads_state_check;
ALTER TABLE tracked_downloads ADD CONSTRAINT tracked_downloads_state_check
    CHECK (state IN ('downloading', 'importBlocked', 'importPending', 'importing', 'imported',
                     'importFailed', 'failedPending', 'failed', 'ignored'));
