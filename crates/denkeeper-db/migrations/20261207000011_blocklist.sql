-- Blocklist and indexer status (step 7f, D26).

-- Releases that failed, per series (upstream's `Blocklist`). Deleting a
-- series deletes its rows, as upstream's `SeriesDeletedEvent` handler.
CREATE TABLE blocklist (
    id                integer GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    series_id         integer NOT NULL REFERENCES series (id) ON DELETE CASCADE,
    episode_ids       integer[] NOT NULL,
    source_title      text NOT NULL,
    -- API v5 `QualityModel` and `Language` list.
    quality           jsonb NOT NULL,
    languages         jsonb NOT NULL DEFAULT '[]'::jsonb CHECK (jsonb_typeof(languages) = 'array'),
    date              timestamptz NOT NULL DEFAULT now(),
    published_date    timestamptz,
    size              bigint,
    protocol          text NOT NULL CHECK (protocol IN ('usenet', 'torrent')),
    indexer           text,
    indexer_flags     integer NOT NULL DEFAULT 0,
    release_type      text,
    message           text,
    source            text,
    -- Upper case, as download ids.
    torrent_info_hash text
);
CREATE INDEX blocklist_series_hash ON blocklist (series_id, upper(torrent_info_hash));
CREATE INDEX blocklist_series_title ON blocklist (series_id, source_title);
CREATE INDEX blocklist_date ON blocklist (date DESC);

-- Upstream's `IndexerStatus`: escalating back-off after failures.
CREATE TABLE indexer_status (
    indexer_id          integer PRIMARY KEY REFERENCES indexers (id) ON DELETE CASCADE,
    initial_failure     timestamptz,
    most_recent_failure timestamptz,
    escalation_level    integer NOT NULL DEFAULT 0 CHECK (escalation_level BETWEEN 0 AND 9),
    disabled_till       timestamptz
);
