-- A movie's title chosen among its original and alternative titles
-- (D191, Radarr #1447). `title` is the one every page, name and API
-- uses; `tmdb_title` keeps TMDB's while a choice stands (NULL: `title`
-- is TMDB's).
ALTER TABLE movies
    ADD COLUMN title_choice text CHECK (title_choice <> ''),
    ADD COLUMN tmdb_title text;
