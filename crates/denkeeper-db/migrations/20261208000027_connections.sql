-- Connections (upstream's notifications, `/api/v5/connection`).
CREATE TABLE connections (
    id                       integer GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    name                     text NOT NULL CHECK (name <> ''),
    -- Upstream's class name (`Discord`) and settings contract.
    implementation           text NOT NULL CHECK (implementation <> ''),
    config_contract          text NOT NULL,
    settings                 jsonb NOT NULL DEFAULT '{}'::jsonb
                             CHECK (jsonb_typeof(settings) = 'object'),
    -- The events it is told about: the resource's `on…` flags that are
    -- true, by name without `on` (`Grab`, `SeriesAdd`).
    events                   text[] NOT NULL DEFAULT '{}'
                             CHECK (events <@ ARRAY['Grab', 'Download', 'Upgrade',
                                 'ImportComplete', 'Rename', 'SeriesAdd', 'SeriesDelete',
                                 'EpisodeFileDelete', 'EpisodeFileDeleteForUpgrade',
                                 'HealthIssue', 'HealthRestored', 'ApplicationUpdate',
                                 'ManualInteractionRequired']),
    include_health_warnings  boolean NOT NULL DEFAULT false
);
-- Upstream: names are unique, ignoring case.
CREATE UNIQUE INDEX connections_name_unique ON connections (lower(name));

CREATE TABLE connection_tags (
    connection_id integer NOT NULL REFERENCES connections (id) ON DELETE CASCADE,
    tag_id        integer NOT NULL REFERENCES tags (id),
    PRIMARY KEY (connection_id, tag_id)
);
CREATE INDEX connection_tags_tag ON connection_tags (tag_id);
