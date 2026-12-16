-- Episode history (upstream's `EpisodeHistory`): one row per episode and
-- event, with the event's data as upstream's string dictionary.

CREATE TABLE history (
    id           integer GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    series_id    integer NOT NULL REFERENCES series (id) ON DELETE CASCADE,
    episode_id   integer NOT NULL REFERENCES episodes (id) ON DELETE CASCADE,
    source_title text NOT NULL,
    -- API v5 `QualityModel` and `Language` list.
    quality      jsonb NOT NULL,
    languages    jsonb NOT NULL DEFAULT '[]'::jsonb CHECK (jsonb_typeof(languages) = 'array'),
    date         timestamptz NOT NULL DEFAULT now(),
    event_type   text NOT NULL
                 CHECK (event_type IN ('grabbed', 'seriesFolderImported', 'downloadFolderImported',
                                       'downloadFailed', 'episodeFileDeleted', 'episodeFileRenamed',
                                       'downloadIgnored')),
    download_id  text,
    data         jsonb NOT NULL DEFAULT '{}'::jsonb CHECK (jsonb_typeof(data) = 'object')
);
CREATE INDEX history_series_date ON history (series_id, date DESC);
CREATE INDEX history_episode ON history (episode_id);
CREATE INDEX history_download_id ON history (download_id);
CREATE INDEX history_date ON history (date DESC);
