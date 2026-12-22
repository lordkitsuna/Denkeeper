-- Lidarr's import lists (D177): its `ImportListDefinition`, a library of
-- their own beside the shows' and the movies', with their tags.
CREATE TABLE music_import_lists (
    id                      integer GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    name                    text NOT NULL CHECK (name <> ''),
    implementation          text NOT NULL CHECK (implementation <> ''),
    config_contract         text NOT NULL,
    settings                jsonb NOT NULL DEFAULT '{}'::jsonb
                            CHECK (jsonb_typeof(settings) = 'object'),
    enable_automatic_add    boolean NOT NULL DEFAULT false,
    -- Lidarr's `ImportListMonitorType`, as the API names it.
    should_monitor          text NOT NULL DEFAULT 'none'
                            CHECK (should_monitor IN ('none', 'specificAlbum', 'entireArtist')),
    should_monitor_existing boolean NOT NULL DEFAULT false,
    should_search           boolean NOT NULL DEFAULT false,
    root_folder_path        text NOT NULL,
    -- Lidarr's `NewItemMonitorTypes`.
    monitor_new_items       text NOT NULL DEFAULT 'all'
                            CHECK (monitor_new_items IN ('all', 'none', 'new')),
    quality_profile_id      integer NOT NULL REFERENCES music_quality_profiles (id),
    metadata_profile_id     integer NOT NULL REFERENCES music_metadata_profiles (id)
);
CREATE UNIQUE INDEX music_import_lists_name_unique ON music_import_lists (lower(name));
CREATE INDEX music_import_lists_quality_profile ON music_import_lists (quality_profile_id);
CREATE INDEX music_import_lists_metadata_profile ON music_import_lists (metadata_profile_id);

CREATE TABLE music_import_list_tags (
    import_list_id integer NOT NULL REFERENCES music_import_lists (id) ON DELETE CASCADE,
    tag_id         integer NOT NULL REFERENCES tags (id),
    PRIMARY KEY (import_list_id, tag_id)
);
CREATE INDEX music_import_list_tags_tag ON music_import_list_tags (tag_id);
