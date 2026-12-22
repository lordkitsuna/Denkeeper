-- Moving artist folders (D177, 19i3a): where a queued `MoveArtist`
-- moves the artist's folder to; the path changes once it has moved, as
-- the series' and movies' (D49, D145).
ALTER TABLE artists ADD COLUMN pending_path text CHECK (pending_path <> '');
