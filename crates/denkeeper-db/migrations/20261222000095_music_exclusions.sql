-- Lidarr's import list exclusions: artists and albums by MusicBrainz id,
-- never added by music import lists and left out by refreshes (D177).
CREATE TABLE music_import_list_exclusions (
    id         serial PRIMARY KEY,
    foreign_id text NOT NULL UNIQUE CHECK (foreign_id <> ''),
    name       text NOT NULL
);
