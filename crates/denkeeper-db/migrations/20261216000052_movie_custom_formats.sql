-- Movie custom formats (D98, D104): Radarr's, kept apart from the shows'.
-- A format belongs to one library; names are unique within it.
ALTER TABLE custom_formats
    ADD COLUMN library text NOT NULL DEFAULT 'series' CHECK (library IN ('series', 'movies'));
ALTER TABLE custom_formats DROP CONSTRAINT custom_formats_name_key;
ALTER TABLE custom_formats ADD CONSTRAINT custom_formats_library_name_key UNIQUE (library, name);

-- A movie format's score in a movie profile; no row scores 0. The format
-- is a movie one (checked in Rust).
CREATE TABLE movie_quality_profile_format_items (
    quality_profile_id integer NOT NULL REFERENCES movie_quality_profiles (id) ON DELETE CASCADE,
    custom_format_id   integer NOT NULL REFERENCES custom_formats (id) ON DELETE CASCADE,
    score              integer NOT NULL DEFAULT 0,
    PRIMARY KEY (quality_profile_id, custom_format_id)
);
CREATE INDEX movie_quality_profile_format_items_format
    ON movie_quality_profile_format_items (custom_format_id);
