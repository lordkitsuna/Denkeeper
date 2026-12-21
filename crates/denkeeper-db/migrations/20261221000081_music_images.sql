-- Artist and album images (D177, Lidarr's `MediaCover`s): API v1's
-- `[{coverType, remoteUrl}]`. Artists' come from fanart.tv when a key
-- is set, albums' from the Cover Art Archive.
ALTER TABLE artist_metadata
    ADD COLUMN images jsonb NOT NULL DEFAULT '[]'::jsonb CHECK (jsonb_typeof(images) = 'array');
ALTER TABLE albums
    ADD COLUMN images jsonb NOT NULL DEFAULT '[]'::jsonb CHECK (jsonb_typeof(images) = 'array');
