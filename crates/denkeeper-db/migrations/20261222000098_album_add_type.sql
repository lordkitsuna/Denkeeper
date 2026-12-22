-- Lidarr's `AddAlbumOptions` on albums (D177): an album added by hand
-- (`manual`) is kept by refreshes whatever MusicBrainz and the metadata
-- profile list for its artist, and one added to be searched is searched
-- after its refresh.
ALTER TABLE albums
    ADD COLUMN add_type text NOT NULL DEFAULT 'automatic'
        CHECK (add_type IN ('automatic', 'manual')),
    ADD COLUMN search_on_add boolean NOT NULL DEFAULT false;
