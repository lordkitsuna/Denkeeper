-- Upstream's Roksbox, WDTV and Plex metadata consumers (D91): as for Kodi
-- (migration 45), one definition each from the start, off, with upstream's
-- settings defaults.
INSERT INTO metadata_consumers (name, implementation, config_contract, settings)
VALUES ('Roksbox', 'RoksboxMetadata', 'RoksboxMetadataSettings',
        '{"episodeMetadata": true, "seriesImages": true, "seasonImages": true,
          "episodeImages": true}'::jsonb),
       ('WDTV', 'WdtvMetadata', 'WdtvMetadataSettings',
        '{"episodeMetadata": true, "seriesImages": true, "seasonImages": true,
          "episodeImages": true}'::jsonb),
       ('Plex', 'PlexMetadata', 'PlexMetadataSettings',
        '{"seriesPlexMatchFile": true, "episodeMappings": false}'::jsonb)
ON CONFLICT DO NOTHING;
