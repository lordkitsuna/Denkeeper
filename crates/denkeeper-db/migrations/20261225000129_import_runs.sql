-- Imports from Sonarr, Radarr and Lidarr as runs with progress, and the
-- library items they stage for adding afterwards (D194, step 22).
--
-- A run is one import or dry run: its stage, the item it's on, and its
-- report so far, kept so a page reload or a restart still shows them. An
-- import writes everything it read from the old database at once: the
-- settings and providers directly, each series, movie or artist as an
-- item here. A background command (`ImportLibrary`) then adds the items
-- from TMDB or MusicBrainz, a few at a time; it picks up after a restart
-- from the items still pending.

CREATE TABLE import_runs (
    id          integer     GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    program     text        NOT NULL CHECK (program IN ('sonarr', 'radarr', 'lidarr')),
    dry_run     boolean     NOT NULL,
    -- The import command that started it; NULL from the command line, or
    -- once the command was trimmed.
    command_id  integer     REFERENCES commands (id) ON DELETE SET NULL,
    path        text        NOT NULL,
    stage       text        NOT NULL DEFAULT 'reading'
                            CHECK (stage IN ('reading', 'planning', 'settings', 'library',
                                             'done', 'failed')),
    -- What it's working on now, for the page.
    current     text,
    -- The plan's report and what the import did before the library.
    report      text,
    started_at  timestamptz NOT NULL DEFAULT now(),
    -- Last progress: the page calls a run that hasn't moved stalled.
    updated_at  timestamptz NOT NULL DEFAULT now(),
    finished_at timestamptz,
    CHECK ((finished_at IS NOT NULL) = (stage IN ('done', 'failed')))
);

CREATE INDEX import_runs_command ON import_runs (command_id);

CREATE TABLE import_items (
    id          bigint      GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    run_id      integer     NOT NULL REFERENCES import_runs (id) ON DELETE CASCADE,
    -- The old program's order.
    position    integer     NOT NULL,
    title       text        NOT NULL,
    -- What adding it needs, as the old database had it (the program's
    -- own shape: `import_job::staged`).
    payload     jsonb       NOT NULL CHECK (jsonb_typeof(payload) = 'object'),
    status      text        NOT NULL DEFAULT 'pending'
                            CHECK (status IN ('pending', 'working', 'done', 'failed')),
    -- What adding it did, or why it failed.
    outcome     text,
    updated_at  timestamptz NOT NULL DEFAULT now(),
    UNIQUE (run_id, position)
);

CREATE INDEX import_items_pending ON import_items (run_id, position)
    WHERE status IN ('pending', 'working');

CREATE TRIGGER import_runs_ui_notify
    AFTER INSERT OR UPDATE OR DELETE ON import_runs
    FOR EACH STATEMENT EXECUTE FUNCTION ui_notify('imports');

CREATE TRIGGER import_items_ui_notify
    AFTER UPDATE ON import_items
    FOR EACH STATEMENT EXECUTE FUNCTION ui_notify('imports');
