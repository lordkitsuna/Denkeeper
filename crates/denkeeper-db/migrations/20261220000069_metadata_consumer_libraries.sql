-- Metadata consumers per library (step 17h4b2, D148): `/api/v5/metadata`
-- lists the shows' consumers, Radarr's `/api/v3/metadata` the movies'.
-- Radarr's consumers write other files with other settings, so the two
-- libraries' consumers aren't linked as connections are (D131).
ALTER TABLE metadata_consumers
    ADD COLUMN library text NOT NULL DEFAULT 'series' CHECK (library IN ('series', 'movies'));
-- Every insert names its library.
ALTER TABLE metadata_consumers ALTER COLUMN library DROP DEFAULT;

DROP INDEX metadata_consumers_name_unique;
CREATE UNIQUE INDEX metadata_consumers_name_unique ON metadata_consumers (library, lower(name));

-- Radarr's four consumers with their settings' defaults, off, as Radarr's
-- `MetadataFactory` adds them. Language 1 is English.
INSERT INTO metadata_consumers (library, name, implementation, config_contract, settings)
VALUES ('movies', 'Kodi (XBMC) / Emby', 'XbmcMetadata', 'XbmcMetadataSettings',
        '{"movieMetadata": true, "useMovieNfo": false, "movieMetadataLanguage": 1,
          "movieMetadataURL": false, "addCollectionName": true, "movieImages": true}'::jsonb),
       ('movies', 'Emby (Legacy)', 'MediaBrowserMetadata', 'MediaBrowserMetadataSettings',
        '{"movieMetadata": true}'::jsonb),
       ('movies', 'Roksbox', 'RoksboxMetadata', 'RoksboxMetadataSettings',
        '{"movieMetadata": true, "movieImages": true}'::jsonb),
       ('movies', 'WDTV', 'WdtvMetadata', 'WdtvMetadataSettings',
        '{"movieMetadata": true, "movieImages": true}'::jsonb);
