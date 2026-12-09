-- The import list sync (D47): what each list held at its last good fetch
-- (upstream's `ImportListItemInfo`), each list's sync status and back-off
-- (upstream's `ImportListStatus`), and the clean library settings.
CREATE TABLE import_list_items (
    id             integer GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    import_list_id integer NOT NULL REFERENCES import_lists (id) ON DELETE CASCADE,
    title          text NOT NULL DEFAULT '',
    year           integer NOT NULL DEFAULT 0,
    -- 0 or NULL when the list didn't give one.
    tvdb_id        integer NOT NULL DEFAULT 0,
    tmdb_id        integer NOT NULL DEFAULT 0,
    imdb_id        text,
    -- When TMDB last knew no series for the item; it isn't asked again for
    -- a day (D47). A match is kept in tmdb_id instead.
    tmdb_lookup_failed_at timestamptz
);
CREATE INDEX import_list_items_list ON import_list_items (import_list_id);

CREATE TABLE import_list_status (
    import_list_id      integer PRIMARY KEY REFERENCES import_lists (id) ON DELETE CASCADE,
    initial_failure     timestamptz,
    most_recent_failure timestamptz,
    escalation_level    integer NOT NULL DEFAULT 0 CHECK (escalation_level BETWEEN 0 AND 9),
    disabled_till       timestamptz,
    last_info_sync      timestamptz,
    has_removed_item_since_last_clean boolean NOT NULL DEFAULT false
);

-- Upstream's `ListSyncLevel` and `ListSyncTag` config, one row.
CREATE TABLE import_list_config (
    id              integer PRIMARY KEY CHECK (id = 1),
    list_sync_level text NOT NULL DEFAULT 'disabled'
                    CHECK (list_sync_level IN ('disabled', 'logOnly', 'keepAndUnmonitor', 'keepAndTag')),
    list_sync_tag   integer REFERENCES tags (id) ON DELETE SET NULL
);
INSERT INTO import_list_config (id) VALUES (1);
