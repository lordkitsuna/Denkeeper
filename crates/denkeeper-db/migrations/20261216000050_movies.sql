-- Movies (D98, D99): Radarr's library beside the shows. A movie is one
-- row with its TMDB metadata and the user's settings; enum-like columns
-- hold the API v3 strings. Tags are shared with the shows.

-- A root folder holds shows or movies, never both.
ALTER TABLE root_folders
    ADD COLUMN library text NOT NULL DEFAULT 'series' CHECK (library IN ('series', 'movies'));

CREATE TABLE movies (
    id                   integer GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    tmdb_id              integer NOT NULL UNIQUE CHECK (tmdb_id > 0),
    imdb_id              text CHECK (imdb_id <> ''),
    -- Cached from TMDB.
    title                text NOT NULL CHECK (title <> ''),
    original_title       text,
    sort_title           text NOT NULL,
    clean_title          text NOT NULL,
    clean_original_title text,
    title_slug           text NOT NULL UNIQUE,
    status               text NOT NULL DEFAULT 'tba'
                         CHECK (status IN ('tba', 'announced', 'inCinemas', 'released', 'deleted')),
    overview             text,
    year                 integer NOT NULL DEFAULT 0,
    secondary_year       integer,
    in_cinemas           timestamptz,
    physical_release     timestamptz,
    digital_release      timestamptz,
    -- Minutes.
    runtime              integer NOT NULL DEFAULT 0 CHECK (runtime >= 0),
    certification        text,
    studio               text,
    website              text,
    youtube_trailer_id   text,
    genres               text[] NOT NULL DEFAULT '{}',
    keywords             text[] NOT NULL DEFAULT '{}',
    -- ISO 639-1, as TMDB gives it.
    original_language    text,
    images               jsonb NOT NULL DEFAULT '[]'::jsonb CHECK (jsonb_typeof(images) = 'array'),
    -- API v3 `Ratings` (only `tmdb` from TMDB).
    ratings              jsonb NOT NULL DEFAULT '{}'::jsonb CHECK (jsonb_typeof(ratings) = 'object'),
    popularity           real NOT NULL DEFAULT 0,
    collection_tmdb_id   integer CHECK (collection_tmdb_id > 0),
    collection_title     text,
    last_refreshed       timestamptz,
    -- The user's settings.
    path                 text NOT NULL UNIQUE CHECK (path <> ''),
    monitored            boolean NOT NULL DEFAULT true,
    minimum_availability text NOT NULL DEFAULT 'released'
                         CHECK (minimum_availability IN ('tba', 'announced', 'inCinemas', 'released')),
    -- References the movie quality profiles once they exist (17d).
    quality_profile_id   integer NOT NULL,
    added                timestamptz NOT NULL DEFAULT now(),
    last_search_time     timestamptz,
    -- Upstream's `AddMovieOptions` until the first search after adding.
    add_options          jsonb
);
CREATE INDEX movies_collection ON movies (collection_tmdb_id) WHERE collection_tmdb_id IS NOT NULL;
CREATE INDEX movies_imdb ON movies (imdb_id) WHERE imdb_id IS NOT NULL;

CREATE TABLE movie_tags (
    movie_id integer NOT NULL REFERENCES movies (id) ON DELETE CASCADE,
    tag_id   integer NOT NULL REFERENCES tags (id),
    PRIMARY KEY (movie_id, tag_id)
);
CREATE INDEX movie_tags_tag ON movie_tags (tag_id);

-- Upstream's `AlternativeTitle`: TMDB's titles in other countries, kept
-- for matching release names.
CREATE TABLE movie_alternative_titles (
    id          integer GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    movie_id    integer NOT NULL REFERENCES movies (id) ON DELETE CASCADE,
    title       text NOT NULL CHECK (title <> ''),
    clean_title text NOT NULL,
    source_type text NOT NULL DEFAULT 'tmdb' CHECK (source_type IN ('tmdb', 'mappings', 'user')),
    UNIQUE (movie_id, clean_title)
);
CREATE INDEX movie_alternative_titles_clean ON movie_alternative_titles (clean_title);
