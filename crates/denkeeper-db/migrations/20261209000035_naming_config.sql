-- Naming settings (D42): upstream's `NamingConfig`, one row (id 1) with
-- upstream's defaults. The two enums keep upstream's numbers, as the API
-- sends them.
CREATE TABLE naming_config (
    id                       integer PRIMARY KEY CHECK (id = 1),
    rename_episodes          boolean NOT NULL,
    replace_illegal_characters boolean NOT NULL,
    colon_replacement_format integer NOT NULL CHECK (colon_replacement_format BETWEEN 0 AND 5),
    custom_colon_replacement_format text NOT NULL,
    multi_episode_style      integer NOT NULL CHECK (multi_episode_style BETWEEN 0 AND 5),
    standard_episode_format  text NOT NULL,
    daily_episode_format     text NOT NULL,
    anime_episode_format     text NOT NULL,
    series_folder_format     text NOT NULL,
    season_folder_format     text NOT NULL,
    specials_folder_format   text NOT NULL
);

INSERT INTO naming_config VALUES (
    1, false, true, 4, '', 5,
    '{Series Title} - S{season:00}E{episode:00} - {Episode Title} {Quality Full}',
    '{Series Title} - {Air-Date} - {Episode Title} {Quality Full}',
    '{Series Title} - S{season:00}E{episode:00} - {Episode Title} {Quality Full}',
    '{Series Title}',
    'Season {season}',
    'Specials'
);
