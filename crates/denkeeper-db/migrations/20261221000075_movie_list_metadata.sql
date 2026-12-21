-- TMDB's details for the movies the lists name (D162), for Radarr's
-- discover (`/api/v3/importlist/movie`): Radarr's `MovieMetadata` rows of
-- its list movies. Kept while a list names the movie.
CREATE TABLE movie_list_metadata (
    tmdb_id            integer PRIMARY KEY CHECK (tmdb_id > 0),
    imdb_id            text,
    title              text NOT NULL,
    original_title     text,
    sort_title         text NOT NULL,
    status             text NOT NULL,
    overview           text,
    year               integer NOT NULL DEFAULT 0,
    secondary_year     integer,
    in_cinemas         timestamptz,
    physical_release   timestamptz,
    digital_release    timestamptz,
    runtime            integer NOT NULL DEFAULT 0,
    certification      text,
    studio             text,
    website            text,
    youtube_trailer_id text,
    genres             text[] NOT NULL DEFAULT '{}',
    original_language  text,
    images             jsonb NOT NULL DEFAULT '[]'::jsonb,
    ratings            jsonb NOT NULL DEFAULT '{}'::jsonb,
    popularity         real NOT NULL DEFAULT 0,
    collection_tmdb_id integer,
    collection_title   text,
    fetched_at         timestamptz NOT NULL
);
