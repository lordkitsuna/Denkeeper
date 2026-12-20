-- Radarr's MovieTranslation (D127): a movie's title and overview in other
-- languages, from TMDB's translations. Matching release titles (17e4)
-- falls back to them, as Radarr's FindByTitle does. `language_id` is a
-- Radarr language id (denkeeper_parser::movie_language); 0, Unknown,
-- when its ISO table has no entry for TMDB's code.
CREATE TABLE movie_translations (
    id          integer GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    movie_id    integer NOT NULL REFERENCES movies (id) ON DELETE CASCADE,
    title       text NOT NULL CHECK (title <> ''),
    clean_title text NOT NULL CHECK (clean_title <> ''),
    overview    text,
    language_id integer NOT NULL,
    UNIQUE (movie_id, language_id, clean_title)
);
CREATE INDEX movie_translations_clean ON movie_translations (clean_title);

-- Clean titles now follow Radarr's CleanMovieTitle (D127), which only the
-- program can compute: one refresh of every movie stores them, with the
-- translations. Queued as the RefreshMovie command (flags as registered);
-- nothing is queued without movies.
INSERT INTO commands (name, body, trigger, is_long_running)
SELECT 'RefreshMovie', '{}'::jsonb, 'unspecified', true
WHERE EXISTS (SELECT 1 FROM movies)
ON CONFLICT DO NOTHING;
