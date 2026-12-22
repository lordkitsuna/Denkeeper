-- Dry run mode (D178): chosen on Settings > General, in effect from the
-- next start. While it is on, what would have changed a disk is kept
-- here instead of done.
ALTER TABLE host_settings
    ADD COLUMN dry_run boolean NOT NULL DEFAULT false;

CREATE TABLE planned_actions (
    id               bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    -- 'series', 'movies' or 'music'; NULL for what belongs to none
    -- (a backup).
    library          text CHECK (library IN ('series', 'movies', 'music')),
    -- What would have been done: 'import', 'rename', 'grab', ...
    action           text NOT NULL CHECK (action <> ''),
    -- The series, movie, artist or release it is for.
    subject          text NOT NULL,
    source           text NOT NULL DEFAULT '',
    target           text NOT NULL DEFAULT '',
    first_planned_at timestamptz NOT NULL DEFAULT now(),
    last_planned_at  timestamptz NOT NULL DEFAULT now(),
    -- A plan found again (each RSS sync, poll or refresh) counts here
    -- instead of adding a row.
    times            integer NOT NULL DEFAULT 1 CHECK (times > 0),
    -- Paths can be longer than a btree entry allows: the same plan is
    -- found by a hash of its parts.
    plan_key         text GENERATED ALWAYS AS (md5(
        coalesce(library, '') || chr(31) || action || chr(31) || subject
        || chr(31) || source || chr(31) || target)) STORED UNIQUE
);

CREATE INDEX planned_actions_last ON planned_actions (last_planned_at DESC, id DESC);
