-- The music's connections take Lidarr's events (D177): its import is
-- `ReleaseImport`, with its artist, album, failure and retag hooks; no
-- manual interaction.
ALTER TABLE connections DROP CONSTRAINT connections_events_check;
ALTER TABLE connections ADD CONSTRAINT connections_events_check CHECK (
    CASE library
        WHEN 'series' THEN events <@ ARRAY['Grab', 'Download', 'Upgrade', 'ImportComplete',
            'Rename', 'SeriesAdd', 'SeriesDelete', 'EpisodeFileDelete',
            'EpisodeFileDeleteForUpgrade', 'HealthIssue', 'HealthRestored', 'ApplicationUpdate',
            'ManualInteractionRequired']
        WHEN 'music' THEN events <@ ARRAY['Grab', 'ReleaseImport', 'Upgrade', 'Rename',
            'ArtistAdd', 'ArtistDelete', 'AlbumDelete', 'HealthIssue', 'HealthRestored',
            'DownloadFailure', 'ImportFailure', 'TrackRetag', 'ApplicationUpdate']
        ELSE events <@ ARRAY['Grab', 'Download', 'Upgrade', 'Rename', 'MovieAdded',
            'MovieDelete', 'MovieFileDelete', 'MovieFileDeleteForUpgrade', 'HealthIssue',
            'HealthRestored', 'ApplicationUpdate', 'ManualInteractionRequired']
    END);
