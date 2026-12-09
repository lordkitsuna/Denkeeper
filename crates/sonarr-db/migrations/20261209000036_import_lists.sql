-- Import lists (D45): provider rows like connections, with upstream's
-- `ImportListDefinition` options for the series they add.
CREATE TABLE import_lists (
    id                          integer GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    name                        text NOT NULL CHECK (name <> ''),
    implementation              text NOT NULL CHECK (implementation <> ''),
    config_contract             text NOT NULL,
    settings                    jsonb NOT NULL DEFAULT '{}'::jsonb
                                CHECK (jsonb_typeof(settings) = 'object'),
    enable_automatic_add        boolean NOT NULL DEFAULT false,
    search_for_missing_episodes boolean NOT NULL DEFAULT true,
    -- The API's names: upstream's `MonitorTypes` (`all`, `none`, ...).
    should_monitor              text NOT NULL DEFAULT 'all',
    monitor_new_items           text NOT NULL DEFAULT 'all' CHECK (monitor_new_items IN ('all', 'none')),
    quality_profile_id          integer NOT NULL REFERENCES quality_profiles (id),
    series_type                 text NOT NULL DEFAULT 'standard'
                                CHECK (series_type IN ('standard', 'daily', 'anime')),
    season_folder               boolean NOT NULL DEFAULT true,
    root_folder_path            text NOT NULL,
    -- Upstream's `TagExistingType`.
    tag_existing                text NOT NULL DEFAULT 'none' CHECK (tag_existing IN ('none', 'add', 'sync')),
    -- Upstream's `Language` id (1: English).
    language_id                 integer NOT NULL DEFAULT 1
);
CREATE UNIQUE INDEX import_lists_name_unique ON import_lists (lower(name));
CREATE INDEX import_lists_quality_profile ON import_lists (quality_profile_id);

CREATE TABLE import_list_tags (
    import_list_id integer NOT NULL REFERENCES import_lists (id) ON DELETE CASCADE,
    tag_id         integer NOT NULL REFERENCES tags (id),
    PRIMARY KEY (import_list_id, tag_id)
);
CREATE INDEX import_list_tags_tag ON import_list_tags (tag_id);
