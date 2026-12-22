-- D181: the poll's steps and the queues read the downloads still in their
-- clients; gone ones are kept 30 days, then forgotten.
CREATE INDEX tracked_downloads_active
    ON tracked_downloads (download_client_id, state)
    WHERE gone_at IS NULL;
CREATE INDEX tracked_downloads_gone
    ON tracked_downloads (gone_at)
    WHERE gone_at IS NOT NULL;
