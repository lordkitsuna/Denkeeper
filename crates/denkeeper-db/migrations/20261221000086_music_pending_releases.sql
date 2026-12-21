-- The music's pending releases (Lidarr's `PendingRelease`; D177): a
-- release a delay holds back, or no client took, kept for its artist
-- until it's grabbed, rejected or replaced. The albums it maps to are
-- kept with it (Lidarr maps them again on each read).
CREATE TABLE music_pending_releases (
    id             integer GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    artist_id      integer NOT NULL REFERENCES artists (id) ON DELETE CASCADE,
    album_ids      integer[] NOT NULL CHECK (cardinality(album_ids) > 0),
    -- NULL for a pushed release of no known indexer.
    indexer_id     integer REFERENCES indexers (id) ON DELETE CASCADE,
    title          text NOT NULL,
    publish_date   timestamptz NOT NULL,
    added          timestamptz NOT NULL DEFAULT now(),
    -- Lidarr's `PendingReleaseReason`.
    reason         text NOT NULL
                   CHECK (reason IN ('delay', 'downloadClientUnavailable', 'fallback')),
    -- Lidarr's `PendingReleaseAdditionalInfo.ReleaseSource`.
    release_source text NOT NULL,
    -- The release as the indexer gave it.
    release        jsonb NOT NULL CHECK (jsonb_typeof(release) = 'object')
);
CREATE INDEX music_pending_releases_artist ON music_pending_releases (artist_id);
