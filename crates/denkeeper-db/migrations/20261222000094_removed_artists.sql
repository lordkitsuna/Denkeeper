-- Lidarr's `ArtistStatusType.Deleted`: an artist MusicBrainz no longer
-- has, as its refresh marks it (D177).
ALTER TABLE artist_metadata
    DROP CONSTRAINT artist_metadata_status_check,
    ADD CONSTRAINT artist_metadata_status_check
        CHECK (status IN ('continuing', 'ended', 'deleted'));
