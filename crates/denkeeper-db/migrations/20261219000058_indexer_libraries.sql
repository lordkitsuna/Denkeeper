-- Indexers per library (D129): each library has its own copy of an
-- indexer, so each API (`/api/v5` for the shows, `/api/v3` for the movies)
-- lists exactly upstream's record. Copies of one indexer share a link id;
-- the shared fields are kept in step by the code that saves them.
CREATE SEQUENCE indexer_links AS integer;

ALTER TABLE indexers
    ADD COLUMN library text NOT NULL DEFAULT 'series' CHECK (library IN ('series', 'movies')),
    ADD COLUMN link_id integer NOT NULL DEFAULT nextval('indexer_links');
ALTER SEQUENCE indexer_links OWNED BY indexers.link_id;
-- Every insert names its library.
ALTER TABLE indexers ALTER COLUMN library DROP DEFAULT;

-- Names are unique within a library, ignoring case.
DROP INDEX indexers_name_unique;
CREATE UNIQUE INDEX indexers_name_unique ON indexers (library, lower(name));
-- One copy per library in a link.
ALTER TABLE indexers ADD CONSTRAINT indexers_link_library_key UNIQUE (link_id, library);
