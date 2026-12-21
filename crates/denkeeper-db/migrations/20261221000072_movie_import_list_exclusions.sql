-- Radarr's `ImportListExclusion` (D159): movies import lists and
-- collections never add. TMDB's movie ids are their own number space, so
-- the shows' table (D46) isn't shared.
CREATE TABLE movie_import_list_exclusions (
    id          integer GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    tmdb_id     integer NOT NULL UNIQUE CHECK (tmdb_id > 0),
    movie_title text NOT NULL CHECK (movie_title <> ''),
    movie_year  integer NOT NULL DEFAULT 0 CHECK (movie_year >= 0)
);
