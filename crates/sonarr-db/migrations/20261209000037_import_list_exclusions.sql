-- Import list exclusions (D46): series the lists never add. Upstream keys
-- them by TVDB id; sonarr-rs keeps the TMDB id too (D9), one or both.
CREATE TABLE import_list_exclusions (
    id      integer GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    tvdb_id integer CHECK (tvdb_id > 0),
    tmdb_id integer CHECK (tmdb_id > 0),
    title   text NOT NULL CHECK (title <> ''),
    CHECK (tvdb_id IS NOT NULL OR tmdb_id IS NOT NULL)
);
CREATE UNIQUE INDEX import_list_exclusions_tvdb ON import_list_exclusions (tvdb_id);
CREATE UNIQUE INDEX import_list_exclusions_tmdb ON import_list_exclusions (tmdb_id);
