-- The music metadata consumers' files (step 19h8b2b, D177): Lidarr's
-- `MetadataFiles` beside the lyric and other files, with the consumer,
-- what the file is (`ArtistMetadata`, `AlbumImage`...) and a hash of what
-- was written, so an unchanged file isn't written again.
ALTER TABLE music_extra_files
    DROP CONSTRAINT music_extra_files_kind,
    ADD CONSTRAINT music_extra_files_kind CHECK (kind IN ('lyric', 'other', 'metadata')),
    ADD COLUMN consumer      text,
    ADD COLUMN metadata_type text,
    ADD COLUMN hash          text;
