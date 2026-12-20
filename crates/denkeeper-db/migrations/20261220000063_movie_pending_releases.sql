-- The movies' pending releases (Radarr's `PendingRelease`; D137): releases
-- a delay profile holds back, or that no client took, judged again later.
-- Their own table, as the movies' history and blocklist (D135): the shows'
-- rows are per episode.
CREATE TABLE movie_pending_releases (
    id           integer GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    movie_id     integer NOT NULL REFERENCES movies (id) ON DELETE CASCADE,
    -- NULL for a pushed release of no known indexer.
    indexer_id   integer REFERENCES indexers (id) ON DELETE CASCADE,
    title        text NOT NULL,
    publish_date timestamptz NOT NULL,
    added        timestamptz NOT NULL DEFAULT now(),
    -- Radarr's `PendingReleaseReason`.
    reason       text NOT NULL
                 CHECK (reason IN ('delay', 'downloadClientUnavailable', 'fallback')),
    -- The release as the indexer gave it.
    release      jsonb NOT NULL CHECK (jsonb_typeof(release) = 'object')
);
CREATE INDEX movie_pending_releases_movie ON movie_pending_releases (movie_id);
