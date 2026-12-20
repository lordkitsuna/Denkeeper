-- Connections per library (D131), as the indexers (D129) and download
-- clients (D130): `/api/v5/connection` lists the shows' copies, Radarr's
-- `/api/v3/notification` the movies'. Copies of one connection share a
-- link id; the shared fields are kept in step by the code that saves them.
CREATE SEQUENCE connection_links AS integer;

ALTER TABLE connections
    ADD COLUMN library text NOT NULL DEFAULT 'series' CHECK (library IN ('series', 'movies')),
    ADD COLUMN link_id integer NOT NULL DEFAULT nextval('connection_links');
ALTER SEQUENCE connection_links OWNED BY connections.link_id;
-- Every insert names its library.
ALTER TABLE connections ALTER COLUMN library DROP DEFAULT;

DROP INDEX connections_name_unique;
CREATE UNIQUE INDEX connections_name_unique ON connections (library, lower(name));
ALTER TABLE connections ADD CONSTRAINT connections_link_library_key UNIQUE (link_id, library);

-- Each library's events: Sonarr's, or Radarr's (which has its movie
-- hooks and no `ImportComplete`).
ALTER TABLE connections DROP CONSTRAINT connections_events_check;
ALTER TABLE connections ADD CONSTRAINT connections_events_check CHECK (
    CASE library
        WHEN 'series' THEN events <@ ARRAY['Grab', 'Download', 'Upgrade', 'ImportComplete',
            'Rename', 'SeriesAdd', 'SeriesDelete', 'EpisodeFileDelete',
            'EpisodeFileDeleteForUpgrade', 'HealthIssue', 'HealthRestored', 'ApplicationUpdate',
            'ManualInteractionRequired']
        ELSE events <@ ARRAY['Grab', 'Download', 'Upgrade', 'Rename', 'MovieAdded',
            'MovieDelete', 'MovieFileDelete', 'MovieFileDeleteForUpgrade', 'HealthIssue',
            'HealthRestored', 'ApplicationUpdate', 'ManualInteractionRequired']
    END);
