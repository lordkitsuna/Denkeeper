-- Several versions of a movie (D186): extra versions beside the main
-- one, each with its own profile and file. The main version is the
-- movie itself and `movie_files`; these tables hold only the extras, so
-- everything reading `movie_files` stays the main version's.

CREATE TABLE movie_versions (
    id                 integer GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    movie_id           integer NOT NULL REFERENCES movies (id) ON DELETE CASCADE,
    -- Goes into file names: `{main file name} - {name}.mkv`.
    name               text NOT NULL CHECK (
                           name ~ '^[A-Za-z0-9+._()-]([A-Za-z0-9 +._()-]{0,30}[A-Za-z0-9+._()-])?$'),
    quality_profile_id integer NOT NULL REFERENCES movie_quality_profiles (id),
    monitored          boolean NOT NULL DEFAULT true,
    added              timestamptz NOT NULL DEFAULT now(),
    UNIQUE (id, movie_id)
);

CREATE UNIQUE INDEX movie_versions_name ON movie_versions (movie_id, lower(name));

-- A version's file: `movie_files`' columns, one file per version.
CREATE TABLE movie_version_files (
    id                 integer GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    version_id         integer NOT NULL UNIQUE,
    movie_id           integer NOT NULL,
    -- Relative to the movie's folder.
    relative_path      text NOT NULL CHECK (relative_path <> ''),
    -- Bytes.
    size               bigint NOT NULL CHECK (size >= 0),
    date_added         timestamptz NOT NULL DEFAULT now(),
    scene_name         text,
    release_group      text,
    edition            text,
    original_file_path text,
    indexer_flags      integer NOT NULL DEFAULT 0,
    quality_id         integer NOT NULL REFERENCES movie_quality_definitions (quality),
    revision_version   smallint NOT NULL DEFAULT 1,
    revision_real      smallint NOT NULL DEFAULT 0,
    revision_is_repack boolean NOT NULL DEFAULT false,
    languages          integer[] NOT NULL DEFAULT '{}',
    media_info         jsonb,
    FOREIGN KEY (version_id, movie_id) REFERENCES movie_versions (id, movie_id) ON DELETE CASCADE
);

CREATE INDEX movie_version_files_movie ON movie_version_files (movie_id);
