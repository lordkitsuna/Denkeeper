-- A track file's extra files (step 19h8a, D177): Lidarr's lyric files
-- (`LyricFiles`) and other extra files (`ExtraFiles`) in one table, as
-- the movies' `movie_extra_files` (D146).
CREATE TABLE music_extra_files (
    id            integer GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    artist_id     integer NOT NULL REFERENCES artists (id) ON DELETE CASCADE,
    album_id      integer REFERENCES albums (id) ON DELETE CASCADE,
    track_file_id integer REFERENCES track_files (id) ON DELETE CASCADE,
    kind          text NOT NULL CONSTRAINT music_extra_files_kind CHECK (kind IN ('lyric', 'other')),
    -- Relative to the artist's folder.
    relative_path text NOT NULL CHECK (relative_path <> ''),
    -- With the dot: `.lrc`.
    extension     text NOT NULL,
    added         timestamptz NOT NULL DEFAULT now(),
    last_updated  timestamptz NOT NULL DEFAULT now(),
    UNIQUE (artist_id, relative_path)
);

CREATE INDEX music_extra_files_track_file ON music_extra_files (track_file_id)
    WHERE track_file_id IS NOT NULL;
CREATE INDEX music_extra_files_album ON music_extra_files (album_id)
    WHERE album_id IS NOT NULL;
