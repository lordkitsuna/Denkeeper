-- The music library (D177): Lidarr's artists, albums, releases and
-- tracks, refreshed from MusicBrainz. As in Lidarr, an artist's metadata
-- is its own row so the artists a track credits (who aren't in the
-- library) have one too; albums and tracks point at metadata, not at the
-- library's artist. Names of enum-like values are API v1's strings.

CREATE TABLE artist_metadata (
    id                integer GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    -- MusicBrainz's artist id.
    foreign_artist_id text NOT NULL UNIQUE CHECK (foreign_artist_id <> ''),
    name              text NOT NULL,
    sort_name         text NOT NULL,
    disambiguation    text NOT NULL DEFAULT '',
    -- MusicBrainz's type: Person, Group...
    artist_type       text,
    status            text NOT NULL DEFAULT 'continuing' CHECK (status IN ('continuing', 'ended')),
    aliases           text[] NOT NULL DEFAULT '{}',
    genres            text[] NOT NULL DEFAULT '{}',
    -- API v1's `Links`: [{url, name}].
    links             jsonb NOT NULL DEFAULT '[]'::jsonb CHECK (jsonb_typeof(links) = 'array'),
    -- MusicBrainz's average, 0 to 5, and its votes.
    rating            real,
    rating_votes      integer NOT NULL DEFAULT 0
);

CREATE TABLE artists (
    id                  integer GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    artist_metadata_id  integer NOT NULL UNIQUE REFERENCES artist_metadata (id),
    clean_name          text NOT NULL,
    sort_name           text NOT NULL,
    path                text NOT NULL UNIQUE CHECK (path <> ''),
    monitored           boolean NOT NULL DEFAULT true,
    -- Lidarr's `NewItemMonitorTypes`: which albums a refresh finds are
    -- monitored.
    monitor_new_items   text NOT NULL DEFAULT 'all' CHECK (monitor_new_items IN ('all', 'none', 'new')),
    quality_profile_id  integer NOT NULL REFERENCES music_quality_profiles (id),
    metadata_profile_id integer NOT NULL REFERENCES music_metadata_profiles (id),
    added               timestamptz NOT NULL DEFAULT now(),
    last_info_sync      timestamptz,
    -- Lidarr's `AddArtistOptions` until the first refresh after adding.
    add_options         jsonb
);
CREATE INDEX artists_quality_profile ON artists (quality_profile_id);
CREATE INDEX artists_metadata_profile ON artists (metadata_profile_id);

CREATE TABLE artist_tags (
    artist_id integer NOT NULL REFERENCES artists (id) ON DELETE CASCADE,
    tag_id    integer NOT NULL REFERENCES tags (id),
    PRIMARY KEY (artist_id, tag_id)
);
CREATE INDEX artist_tags_tag ON artist_tags (tag_id);

-- A release group.
CREATE TABLE albums (
    id                 integer GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    artist_metadata_id integer NOT NULL REFERENCES artist_metadata (id),
    foreign_album_id   text NOT NULL UNIQUE CHECK (foreign_album_id <> ''),
    title              text NOT NULL,
    clean_title        text NOT NULL,
    disambiguation     text NOT NULL DEFAULT '',
    release_date       date,
    -- Lidarr's primary type name; secondary type names.
    album_type         text NOT NULL,
    secondary_types    text[] NOT NULL DEFAULT '{}',
    monitored          boolean NOT NULL DEFAULT true,
    -- Any release may be grabbed, not only the monitored one.
    any_release_ok     boolean NOT NULL DEFAULT true,
    added              timestamptz NOT NULL DEFAULT now(),
    last_info_sync     timestamptz
);
CREATE INDEX albums_artist ON albums (artist_metadata_id);

CREATE TABLE album_releases (
    id                 integer GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    album_id           integer NOT NULL REFERENCES albums (id) ON DELETE CASCADE,
    foreign_release_id text NOT NULL UNIQUE CHECK (foreign_release_id <> ''),
    title              text NOT NULL,
    status             text NOT NULL,
    -- Milliseconds.
    duration           bigint NOT NULL DEFAULT 0 CHECK (duration >= 0),
    labels             text[] NOT NULL DEFAULT '{}',
    countries          text[] NOT NULL DEFAULT '{}',
    disambiguation     text NOT NULL DEFAULT '',
    release_date       date,
    -- API v1's `MediumResource`s: [{mediumNumber, mediumName, mediumFormat}].
    media              jsonb NOT NULL DEFAULT '[]'::jsonb CHECK (jsonb_typeof(media) = 'array'),
    track_count        integer NOT NULL DEFAULT 0 CHECK (track_count >= 0),
    monitored          boolean NOT NULL DEFAULT false
);
-- Lidarr keeps one release of an album monitored.
CREATE UNIQUE INDEX album_releases_one_monitored ON album_releases (album_id) WHERE monitored;
CREATE INDEX album_releases_album ON album_releases (album_id);

CREATE TABLE tracks (
    id                    integer GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    album_release_id      integer NOT NULL REFERENCES album_releases (id) ON DELETE CASCADE,
    foreign_track_id      text NOT NULL UNIQUE CHECK (foreign_track_id <> ''),
    foreign_recording_id  text NOT NULL,
    artist_metadata_id    integer NOT NULL REFERENCES artist_metadata (id),
    -- As printed: 1, A1.
    track_number          text NOT NULL,
    absolute_track_number integer NOT NULL,
    title                 text NOT NULL,
    -- Milliseconds.
    duration              bigint NOT NULL DEFAULT 0 CHECK (duration >= 0),
    medium_number         integer NOT NULL
);
CREATE INDEX tracks_release ON tracks (album_release_id);
CREATE INDEX tracks_artist ON tracks (artist_metadata_id);
