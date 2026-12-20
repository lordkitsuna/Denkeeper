-- A movie's extra files (step 17h4, D146): subtitles and other files
-- beside its movie file, and the metadata consumers' files; as the shows'
-- `extra_files` (D69, D71).
ALTER TABLE movie_files ADD UNIQUE (id, movie_id);

CREATE TABLE movie_extra_files (
    id            integer GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    movie_id      integer NOT NULL REFERENCES movies (id) ON DELETE CASCADE,
    -- None for the movie's own metadata images.
    movie_file_id integer,
    kind          text NOT NULL CHECK (kind IN ('subtitle', 'other', 'metadata')),
    -- Relative to the movie's folder.
    relative_path text NOT NULL CHECK (relative_path <> ''),
    -- With the dot: `.srt`.
    extension     text NOT NULL,
    -- Subtitles: Radarr's language id, its tags (`forced`, `sdh`), its
    -- title and which copy it is.
    language_id   integer,
    language_tags text[] NOT NULL DEFAULT '{}',
    title         text,
    copy          integer NOT NULL DEFAULT 0,
    -- Metadata: the consumer (`XbmcMetadata`), what the file is, and a hash
    -- of what was written so unchanged files aren't rewritten.
    consumer      text,
    metadata_type text,
    hash          text,
    added         timestamptz NOT NULL DEFAULT now(),
    last_updated  timestamptz NOT NULL DEFAULT now(),
    FOREIGN KEY (movie_file_id, movie_id) REFERENCES movie_files (id, movie_id)
        ON DELETE CASCADE,
    UNIQUE (movie_id, relative_path)
);

CREATE INDEX movie_extra_files_movie_file ON movie_extra_files (movie_file_id)
    WHERE movie_file_id IS NOT NULL;
