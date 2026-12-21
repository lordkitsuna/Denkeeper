-- Music root folders (D177): Lidarr's root folders carry a name and what
-- an artist added under them gets by default. The folder itself is a
-- `root_folders` row of the music library; these are its settings.

CREATE TABLE music_root_folders (
    root_folder_id                   integer PRIMARY KEY REFERENCES root_folders (id) ON DELETE CASCADE,
    name                             text NOT NULL CHECK (name <> ''),
    default_metadata_profile_id      integer NOT NULL REFERENCES music_metadata_profiles (id),
    default_quality_profile_id       integer NOT NULL REFERENCES music_quality_profiles (id),
    -- API v1's `MonitorTypes`.
    default_monitor_option           text NOT NULL DEFAULT 'all'
        CHECK (default_monitor_option IN ('all', 'future', 'missing', 'existing', 'latest', 'first', 'none', 'unknown')),
    -- API v1's `NewItemMonitorTypes`.
    default_new_item_monitor_option  text NOT NULL DEFAULT 'all'
        CHECK (default_new_item_monitor_option IN ('all', 'none', 'new'))
);
CREATE INDEX music_root_folders_metadata_profile ON music_root_folders (default_metadata_profile_id);
CREATE INDEX music_root_folders_quality_profile ON music_root_folders (default_quality_profile_id);

-- A deleted tag drops out of the defaults (Lidarr's tag details don't
-- list root folders, so they don't hold a tag in use).
CREATE TABLE music_root_folder_tags (
    root_folder_id integer NOT NULL REFERENCES music_root_folders (root_folder_id) ON DELETE CASCADE,
    tag_id         integer NOT NULL REFERENCES tags (id) ON DELETE CASCADE,
    PRIMARY KEY (root_folder_id, tag_id)
);
CREATE INDEX music_root_folder_tags_tag ON music_root_folder_tags (tag_id);
