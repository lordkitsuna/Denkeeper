-- Lidarr's track files (D177, 19h3): an imported audio file, of an album
-- or unmapped (Lidarr's AlbumId 0, here NULL; a deleted album's files
-- become unmapped, as Lidarr's UnlinkFilesByAlbum), and the tracks it holds.
CREATE TABLE track_files (
    id                 integer GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    album_id           integer REFERENCES albums (id) ON DELETE SET NULL,
    path               text NOT NULL UNIQUE CHECK (path <> ''),
    size               bigint NOT NULL CHECK (size >= 0),
    modified           timestamptz NOT NULL,
    date_added         timestamptz NOT NULL DEFAULT now(),
    original_file_path text,
    scene_name         text,
    release_group      text,
    -- Lidarr's QualityModel, as the history's.
    quality_id         integer NOT NULL REFERENCES music_quality_definitions (quality),
    revision_version   smallint NOT NULL DEFAULT 1,
    revision_real      smallint NOT NULL DEFAULT 0,
    revision_is_repack boolean NOT NULL DEFAULT false,
    indexer_flags      integer NOT NULL DEFAULT 0,
    -- Lidarr's MediaInfoModel: audioFormat, audioBitrate, audioChannels,
    -- audioBits, audioSampleRate.
    media_info         jsonb NOT NULL DEFAULT '{}'::jsonb CHECK (jsonb_typeof(media_info) = 'object')
);
CREATE INDEX track_files_album ON track_files (album_id);

ALTER TABLE tracks ADD COLUMN track_file_id integer REFERENCES track_files (id) ON DELETE SET NULL;
CREATE INDEX tracks_track_file ON tracks (track_file_id);
