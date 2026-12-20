-- Grabbing movies (D135): a tracked download is a show's or a movie's;
-- the movies' history and blocklist are their own tables, in Radarr's
-- shapes (Radarr's quality ids and language ids).
ALTER TABLE tracked_downloads
    ADD COLUMN movie_id integer REFERENCES movies (id) ON DELETE SET NULL,
    ADD CONSTRAINT tracked_downloads_one_library
        CHECK (series_id IS NULL OR movie_id IS NULL);
CREATE INDEX tracked_downloads_movie ON tracked_downloads (movie_id)
    WHERE movie_id IS NOT NULL;

-- Radarr's `MovieHistoryEventType`, without Unknown.
CREATE TYPE movie_history_event AS ENUM (
    'grabbed',
    'downloadFolderImported',
    'downloadFailed',
    'movieFileDeleted',
    'movieFolderImported',
    'movieFileRenamed',
    'downloadIgnored'
);

CREATE TABLE movie_history (
    id                 integer GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    movie_id           integer NOT NULL REFERENCES movies (id) ON DELETE CASCADE,
    event_type         movie_history_event NOT NULL,
    date               timestamptz NOT NULL DEFAULT now(),
    quality_id         integer NOT NULL REFERENCES movie_quality_definitions (quality),
    revision_version   smallint NOT NULL DEFAULT 1,
    revision_real      smallint NOT NULL DEFAULT 0,
    revision_is_repack boolean NOT NULL DEFAULT false,
    source_title       text NOT NULL,
    download_id        text CHECK (download_id <> ''),
    -- Radarr's language ids.
    languages          integer[] NOT NULL DEFAULT '{}',
    -- Radarr's history data, camelCase as its API shows it.
    data               jsonb NOT NULL DEFAULT '{}' CHECK (jsonb_typeof(data) = 'object')
);
CREATE INDEX movie_history_movie ON movie_history (movie_id, date DESC);
CREATE INDEX movie_history_date ON movie_history (date DESC);
CREATE INDEX movie_history_download ON movie_history (download_id)
    WHERE download_id IS NOT NULL;

CREATE TABLE movie_blocklist (
    id                 integer GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    movie_id           integer NOT NULL REFERENCES movies (id) ON DELETE CASCADE,
    source_title       text NOT NULL,
    quality_id         integer NOT NULL REFERENCES movie_quality_definitions (quality),
    revision_version   smallint NOT NULL DEFAULT 1,
    revision_real      smallint NOT NULL DEFAULT 0,
    revision_is_repack boolean NOT NULL DEFAULT false,
    languages          integer[] NOT NULL DEFAULT '{}',
    date               timestamptz NOT NULL DEFAULT now(),
    published_date     timestamptz,
    -- Bytes.
    size               bigint,
    protocol           text NOT NULL CHECK (protocol IN ('usenet', 'torrent')),
    indexer            text,
    -- Radarr's `IndexerFlags` bits.
    indexer_flags      integer NOT NULL DEFAULT 0,
    message            text,
    torrent_info_hash  text
);
CREATE INDEX movie_blocklist_movie ON movie_blocklist (movie_id);
