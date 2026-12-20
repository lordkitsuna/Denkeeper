-- Movie files and Radarr's naming settings (D141).

-- Radarr's `NamingConfig`: one row (id 1) with Radarr's defaults. The
-- colon replacement keeps Radarr's numbers (0 to 4: delete, dash,
-- spaceDash, spaceDashSpace, smart).
CREATE TABLE movie_naming_config (
    id                         integer PRIMARY KEY CHECK (id = 1),
    rename_movies              boolean NOT NULL,
    replace_illegal_characters boolean NOT NULL,
    colon_replacement_format   integer NOT NULL CHECK (colon_replacement_format BETWEEN 0 AND 4),
    standard_movie_format      text NOT NULL,
    movie_folder_format        text NOT NULL
);

INSERT INTO movie_naming_config VALUES (
    1, false, true, 4,
    '{Movie Title} ({Release Year}) {Quality Full}',
    '{Movie Title} ({Release Year})'
);

-- Radarr's `MovieFile`. A movie has at most one file: an import replaces
-- the one there (Radarr's `Movie.MovieFileId`).
CREATE TABLE movie_files (
    id                 integer GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    movie_id           integer NOT NULL UNIQUE REFERENCES movies (id) ON DELETE CASCADE,
    -- Relative to the movie's folder.
    relative_path      text NOT NULL CHECK (relative_path <> ''),
    -- Bytes.
    size               bigint NOT NULL CHECK (size >= 0),
    date_added         timestamptz NOT NULL DEFAULT now(),
    scene_name         text,
    release_group      text,
    edition            text,
    original_file_path text,
    -- Radarr's `IndexerFlags` bits.
    indexer_flags      integer NOT NULL DEFAULT 0,
    quality_id         integer NOT NULL REFERENCES movie_quality_definitions (quality),
    revision_version   smallint NOT NULL DEFAULT 1,
    revision_real      smallint NOT NULL DEFAULT 0,
    revision_is_repack boolean NOT NULL DEFAULT false,
    -- Radarr's language ids.
    languages          integer[] NOT NULL DEFAULT '{}',
    -- Not read (D28): always null for now.
    media_info         jsonb
);
