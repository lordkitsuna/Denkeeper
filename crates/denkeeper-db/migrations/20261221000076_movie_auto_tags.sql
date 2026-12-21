-- Auto tagging rules per library (D173): Radarr's rules test movies with
-- their own conditions; names are unique within a library.
ALTER TABLE auto_tags
    ADD COLUMN library text NOT NULL DEFAULT 'series' CHECK (library IN ('series', 'movies'));
ALTER TABLE auto_tags DROP CONSTRAINT auto_tags_name_key;
ALTER TABLE auto_tags ADD CONSTRAINT auto_tags_library_name_key UNIQUE (library, name);
