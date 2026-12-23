-- RSS sync up to once a day (D191; upstream stops at 120 minutes).
ALTER TABLE indexer_config DROP CONSTRAINT indexer_config_rss_sync_interval_check;
ALTER TABLE indexer_config ADD CONSTRAINT indexer_config_rss_sync_interval_check
    CHECK (rss_sync_interval = 0 OR rss_sync_interval BETWEEN 10 AND 1440);
