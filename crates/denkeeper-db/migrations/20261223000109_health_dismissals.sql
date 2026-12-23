-- Health issues the user dismissed or snoozed (D190): by library, check
-- and exact message, so a changed message shows again.
CREATE TABLE health_dismissals (
    id          integer GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    library     text NOT NULL CHECK (library IN ('series', 'movies', 'music')),
    source      text NOT NULL CHECK (source <> ''),
    message     text NOT NULL,
    -- Snoozed until then; NULL for dismissed until the user restores it.
    until       timestamptz,
    created_at  timestamptz NOT NULL DEFAULT now(),
    UNIQUE (library, source, message)
);
