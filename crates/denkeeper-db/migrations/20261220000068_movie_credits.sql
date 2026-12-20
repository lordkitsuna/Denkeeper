-- A movie's cast and crew (step 17h4b1, D147): Radarr's `Credits`, from
-- TMDB's credits on each refresh; Radarr's `/api/v3/credit` and the
-- Kodi NFO's actors, directors and writers read them.
CREATE TABLE movie_credits (
    id             integer GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    movie_id       integer NOT NULL REFERENCES movies (id) ON DELETE CASCADE,
    -- TMDB's `credit_id`, one per role.
    credit_tmdb_id text NOT NULL CHECK (credit_tmdb_id <> ''),
    person_tmdb_id integer NOT NULL,
    name           text NOT NULL,
    kind           text NOT NULL CHECK (kind IN ('cast', 'crew')),
    -- The cast's role; the crew's department and job.
    character      text,
    department     text,
    job            text,
    -- TMDB's billing order for the cast, TMDB's listing order for the crew.
    credit_order   integer NOT NULL,
    -- The person's photo on TMDB, full size.
    headshot_url   text,
    UNIQUE (movie_id, credit_tmdb_id)
);
