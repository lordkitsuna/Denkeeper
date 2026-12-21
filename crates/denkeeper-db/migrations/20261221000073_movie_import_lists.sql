-- Radarr's import lists (D160): its `ImportListDefinition`, a library of
-- their own beside the shows' `import_lists`, with their tags and
-- Radarr's `ListSyncLevel`.
CREATE TABLE movie_import_lists (
    id                   integer GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    name                 text NOT NULL CHECK (name <> ''),
    implementation       text NOT NULL CHECK (implementation <> ''),
    config_contract      text NOT NULL,
    settings             jsonb NOT NULL DEFAULT '{}'::jsonb
                         CHECK (jsonb_typeof(settings) = 'object'),
    enabled              boolean NOT NULL DEFAULT false,
    enable_auto          boolean NOT NULL DEFAULT false,
    -- Radarr's `MonitorTypes`, as the API names them.
    monitor              text NOT NULL DEFAULT 'movieOnly'
                         CHECK (monitor IN ('movieOnly', 'movieAndCollection', 'none')),
    quality_profile_id   integer NOT NULL REFERENCES movie_quality_profiles (id),
    root_folder_path     text NOT NULL,
    search_on_add        boolean NOT NULL DEFAULT false,
    minimum_availability text NOT NULL DEFAULT 'tba'
                         CHECK (minimum_availability IN ('tba', 'announced', 'inCinemas', 'released'))
);
CREATE UNIQUE INDEX movie_import_lists_name_unique ON movie_import_lists (lower(name));
CREATE INDEX movie_import_lists_quality_profile ON movie_import_lists (quality_profile_id);

CREATE TABLE movie_import_list_tags (
    import_list_id integer NOT NULL REFERENCES movie_import_lists (id) ON DELETE CASCADE,
    tag_id         integer NOT NULL REFERENCES tags (id),
    PRIMARY KEY (import_list_id, tag_id)
);
CREATE INDEX movie_import_list_tags_tag ON movie_import_list_tags (tag_id);

-- Radarr's `ListSyncLevel` config, one row.
CREATE TABLE movie_import_list_config (
    id              integer PRIMARY KEY CHECK (id = 1),
    list_sync_level text NOT NULL DEFAULT 'disabled'
                    CHECK (list_sync_level IN ('disabled', 'logOnly', 'keepAndUnmonitor',
                                               'removeAndKeep', 'removeAndDelete'))
);
INSERT INTO movie_import_list_config (id) VALUES (1);
