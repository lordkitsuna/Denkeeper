-- Lidarr's naming settings (its `NamingConfig`; D177): one row, seeded
-- with Lidarr's defaults.

CREATE TABLE music_naming_config (
    id                         integer PRIMARY KEY CHECK (id = 1),
    rename_tracks              boolean NOT NULL,
    replace_illegal_characters boolean NOT NULL,
    -- Lidarr's `ColonReplacementFormat`: delete, dash, space dash, space
    -- dash space, smart.
    colon_replacement_format   integer NOT NULL CHECK (colon_replacement_format BETWEEN 0 AND 4),
    standard_track_format      text NOT NULL,
    multi_disc_track_format    text NOT NULL,
    artist_folder_format       text NOT NULL
);

INSERT INTO music_naming_config VALUES (
    1, false, true, 4,
    '{Album Title} ({Release Year})/{Artist Name} - {Album Title} - {track:00} - {Track Title}',
    '{Album Title} ({Release Year})/{Medium Format} {medium:00}/{Artist Name} - {Album Title} - {track:00} - {Track Title}',
    '{Artist Name}'
);
