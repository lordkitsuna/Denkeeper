-- What the movie list sync keeps (D161): each list's movies from its last
-- good fetch (Radarr's `ImportListMovies`), with the TMDB match or miss
-- for the ids the list gave, and each list's status and back-off
-- (Radarr's `ImportListStatus`).
CREATE TABLE movie_import_list_items (
    id                    integer GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    import_list_id        integer NOT NULL REFERENCES movie_import_lists (id) ON DELETE CASCADE,
    -- As the list gave them.
    title                 text NOT NULL DEFAULT '',
    year                  integer NOT NULL DEFAULT 0,
    imdb_id               text,
    -- The list's or TMDB's match; 0 when there is none.
    tmdb_id               integer NOT NULL DEFAULT 0 CHECK (tmdb_id >= 0),
    -- When TMDB last knew no movie for the item; it isn't asked again
    -- for a day.
    tmdb_lookup_failed_at timestamptz
);
CREATE INDEX movie_import_list_items_list ON movie_import_list_items (import_list_id);
CREATE INDEX movie_import_list_items_tmdb ON movie_import_list_items (tmdb_id);

CREATE TABLE movie_import_list_status (
    import_list_id      integer PRIMARY KEY REFERENCES movie_import_lists (id) ON DELETE CASCADE,
    initial_failure     timestamptz,
    most_recent_failure timestamptz,
    escalation_level    integer NOT NULL DEFAULT 0 CHECK (escalation_level BETWEEN 0 AND 9),
    disabled_till       timestamptz,
    last_info_sync      timestamptz
);
