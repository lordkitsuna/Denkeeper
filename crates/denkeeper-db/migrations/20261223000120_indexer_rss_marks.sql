-- Upstream's `IndexerStatus.LastRssSyncReleaseInfo` (D192): the newest
-- release each indexer copy's RSS feed gave at the last sync (copies are
-- per library, D129), where the next sync stops paging.
CREATE TABLE indexer_rss_marks (
    indexer_id   integer PRIMARY KEY REFERENCES indexers (id) ON DELETE CASCADE,
    publish_date timestamptz NOT NULL,
    guid         text NOT NULL,
    updated_at   timestamptz NOT NULL DEFAULT now()
);
