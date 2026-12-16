-- Pending releases (D38): upstream's `PendingReleases`, releases held back
-- by a delay profile or a download client that failed, judged again at
-- each RSS sync.
CREATE TABLE pending_releases (
    id           integer GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    series_id    integer NOT NULL REFERENCES series (id) ON DELETE CASCADE,
    indexer_id   integer NOT NULL REFERENCES indexers (id) ON DELETE CASCADE,
    title        text NOT NULL,
    publish_date timestamptz NOT NULL,
    added        timestamptz NOT NULL DEFAULT now(),
    -- Upstream's `PendingReleaseReason`.
    reason       text NOT NULL
                 CHECK (reason IN ('delay', 'downloadClientUnavailable', 'fallback')),
    -- The episodes the release was matched to when it was held.
    episode_ids  integer[] NOT NULL,
    -- The release as the indexer gave it.
    release      jsonb NOT NULL CHECK (jsonb_typeof(release) = 'object')
);
CREATE INDEX pending_releases_series ON pending_releases (series_id);
