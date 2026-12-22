-- Lidarr's three metadata consumers (step 19h8b1, D177) with their
-- settings' defaults, off, as Lidarr's `MetadataFactory` adds them; the
-- music library's own, as the movies' are (D148).
INSERT INTO metadata_consumers (library, name, implementation, config_contract, settings)
VALUES ('music', 'Kodi (XBMC) / Emby', 'XbmcMetadata', 'XbmcMetadataSettings',
        '{"artistMetadata": true, "albumMetadata": true, "artistImages": true,
          "albumImages": true}'::jsonb),
       ('music', 'Roksbox', 'RoksboxMetadata', 'RoksboxMetadataSettings',
        '{"trackMetadata": true, "artistImages": true, "albumImages": true}'::jsonb),
       ('music', 'WDTV', 'WdtvMetadata', 'WdtvMetadataSettings',
        '{"trackMetadata": true}'::jsonb);
