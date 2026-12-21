-- Grabbing music (D177): a tracked download is a show's, a movie's or an
-- artist's, with the albums it holds; the music's history and blocklist
-- are their own tables, in Lidarr's shapes (its quality ids).
ALTER TABLE tracked_downloads
    ADD COLUMN artist_id integer REFERENCES artists (id) ON DELETE SET NULL,
    DROP CONSTRAINT tracked_downloads_one_library,
    ADD CONSTRAINT tracked_downloads_one_library
        CHECK (num_nonnulls(series_id, movie_id, artist_id) <= 1);
CREATE INDEX tracked_downloads_artist ON tracked_downloads (artist_id)
    WHERE artist_id IS NOT NULL;

-- The albums a tracked download holds, in release order.
CREATE TABLE tracked_download_albums (
    tracked_download_id integer NOT NULL REFERENCES tracked_downloads (id) ON DELETE CASCADE,
    album_id            integer NOT NULL REFERENCES albums (id) ON DELETE CASCADE,
    position            integer NOT NULL,
    PRIMARY KEY (tracked_download_id, album_id)
);
CREATE INDEX tracked_download_albums_album ON tracked_download_albums (album_id);

-- Lidarr's `EntityHistoryEventType`, without Unknown.
CREATE TYPE music_history_event AS ENUM (
    'grabbed',
    'artistFolderImported',
    'trackFileImported',
    'downloadFailed',
    'trackFileDeleted',
    'trackFileRenamed',
    'albumImportIncomplete',
    'downloadImported',
    'trackFileRetagged',
    'downloadIgnored'
);

CREATE TABLE music_history (
    id                 integer GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    artist_id          integer NOT NULL REFERENCES artists (id) ON DELETE CASCADE,
    album_id           integer REFERENCES albums (id) ON DELETE CASCADE,
    track_id           integer REFERENCES tracks (id) ON DELETE SET NULL,
    event_type         music_history_event NOT NULL,
    date               timestamptz NOT NULL DEFAULT now(),
    quality_id         integer NOT NULL REFERENCES music_quality_definitions (quality),
    revision_version   smallint NOT NULL DEFAULT 1,
    revision_real      smallint NOT NULL DEFAULT 0,
    revision_is_repack boolean NOT NULL DEFAULT false,
    source_title       text NOT NULL,
    download_id        text CHECK (download_id <> ''),
    -- Lidarr's history data, camelCase as its API shows it.
    data               jsonb NOT NULL DEFAULT '{}' CHECK (jsonb_typeof(data) = 'object')
);
CREATE INDEX music_history_artist ON music_history (artist_id, date DESC);
CREATE INDEX music_history_album ON music_history (album_id, date DESC);
CREATE INDEX music_history_date ON music_history (date DESC);
CREATE INDEX music_history_download ON music_history (download_id)
    WHERE download_id IS NOT NULL;

CREATE TABLE music_blocklist (
    id                 integer GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    artist_id          integer NOT NULL REFERENCES artists (id) ON DELETE CASCADE,
    album_ids          integer[] NOT NULL DEFAULT '{}',
    source_title       text NOT NULL,
    quality_id         integer NOT NULL REFERENCES music_quality_definitions (quality),
    revision_version   smallint NOT NULL DEFAULT 1,
    revision_real      smallint NOT NULL DEFAULT 0,
    revision_is_repack boolean NOT NULL DEFAULT false,
    date               timestamptz NOT NULL DEFAULT now(),
    published_date     timestamptz,
    -- Bytes.
    size               bigint,
    protocol           text NOT NULL CHECK (protocol IN ('usenet', 'torrent')),
    indexer            text,
    -- Lidarr's `IndexerFlags` bits.
    indexer_flags      integer NOT NULL DEFAULT 0,
    message            text,
    torrent_info_hash  text
);
CREATE INDEX music_blocklist_artist ON music_blocklist (artist_id);
