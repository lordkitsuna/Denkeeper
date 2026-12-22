-- Each music list's status and back-off (Lidarr's `ImportListStatus`;
-- D177), as the movie lists keep theirs.
CREATE TABLE music_import_list_status (
    import_list_id      integer PRIMARY KEY REFERENCES music_import_lists (id) ON DELETE CASCADE,
    initial_failure     timestamptz,
    most_recent_failure timestamptz,
    escalation_level    integer NOT NULL DEFAULT 0 CHECK (escalation_level BETWEEN 0 AND 9),
    disabled_till       timestamptz,
    last_info_sync      timestamptz
);
