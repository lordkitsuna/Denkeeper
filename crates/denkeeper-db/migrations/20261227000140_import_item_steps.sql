-- How far each staged import item got. Adding a series, movie or artist
-- takes several writes: its row, then (after a TMDB or MusicBrainz
-- refresh) its monitoring and files, then its first refresh queued.
-- `step` is written in the same transaction as the row (`added`, with
-- `created_id`, the id of the row the item made) and as the queued
-- refresh (`finished`), so an item a stop or a failure left half added
-- is finished from its step, on the row it made, instead of being
-- counted done.

ALTER TABLE import_items
    ADD COLUMN step text NOT NULL DEFAULT 'staged',
    -- The series, movie or artist the item made, once `added`.
    ADD COLUMN created_id integer,
    ADD CONSTRAINT import_items_step_check CHECK (step IN ('staged', 'added', 'finished')),
    ADD CONSTRAINT import_items_created_check CHECK ((step = 'staged') = (created_id IS NULL));
