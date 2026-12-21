-- Radarr's `MovieCollection` (D157): a TMDB collection some library
-- movie belongs to, with the settings its missing movies are added with.
CREATE TABLE movie_collections (
    id                   integer GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    tmdb_id              integer NOT NULL UNIQUE CHECK (tmdb_id > 0),
    title                text NOT NULL,
    clean_title          text NOT NULL,
    sort_title           text NOT NULL,
    overview             text,
    images               jsonb NOT NULL DEFAULT '[]'::jsonb CHECK (jsonb_typeof(images) = 'array'),
    monitored            boolean NOT NULL DEFAULT false,
    quality_profile_id   integer NOT NULL REFERENCES movie_quality_profiles (id),
    root_folder_path     text NOT NULL,
    search_on_add        boolean NOT NULL DEFAULT false,
    minimum_availability text NOT NULL DEFAULT 'released'
                         CHECK (minimum_availability IN ('tba', 'announced', 'inCinemas', 'released')),
    added                timestamptz NOT NULL DEFAULT now(),
    last_info_sync       timestamptz
);
CREATE INDEX movie_collections_quality_profile ON movie_collections (quality_profile_id);

CREATE TABLE movie_collection_tags (
    collection_id integer NOT NULL REFERENCES movie_collections (id) ON DELETE CASCADE,
    tag_id        integer NOT NULL REFERENCES tags (id),
    PRIMARY KEY (collection_id, tag_id)
);
CREATE INDEX movie_collection_tags_tag ON movie_collection_tags (tag_id);

-- The collection's movies as TMDB lists them, in the library or not
-- (Radarr keeps these as metadata rows with the collection's id).
CREATE TABLE movie_collection_parts (
    collection_id integer NOT NULL REFERENCES movie_collections (id) ON DELETE CASCADE,
    tmdb_id       integer NOT NULL CHECK (tmdb_id > 0),
    title         text NOT NULL,
    clean_title   text NOT NULL,
    sort_title    text NOT NULL,
    status        text NOT NULL
                  CHECK (status IN ('tba', 'announced', 'inCinemas', 'released', 'deleted')),
    overview      text,
    year          integer NOT NULL DEFAULT 0,
    images        jsonb NOT NULL DEFAULT '[]'::jsonb CHECK (jsonb_typeof(images) = 'array'),
    ratings       jsonb NOT NULL DEFAULT '{}'::jsonb CHECK (jsonb_typeof(ratings) = 'object'),
    PRIMARY KEY (collection_id, tmdb_id)
);

-- Radarr's `MovieCollectionService` on `MoviesDeletedEvent`: a collection
-- goes when the last library movie in it does.
CREATE FUNCTION movie_collection_orphaned() RETURNS trigger
LANGUAGE plpgsql AS $$
BEGIN
    DELETE FROM movie_collections c
    WHERE c.tmdb_id = OLD.collection_tmdb_id
      AND NOT EXISTS (SELECT 1 FROM movies m WHERE m.collection_tmdb_id = c.tmdb_id);
    RETURN NULL;
END;
$$;
CREATE TRIGGER movies_collection_orphaned
    AFTER DELETE ON movies
    FOR EACH ROW WHEN (OLD.collection_tmdb_id IS NOT NULL)
    EXECUTE FUNCTION movie_collection_orphaned();
