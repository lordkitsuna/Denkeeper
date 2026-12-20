-- Where a movie is being moved to while its `MoveMovie` command runs
-- (step 17h3c, D145), as a series' `pending_path` (D49): `path` stays
-- the old folder until the move is done.
ALTER TABLE movies ADD COLUMN pending_path text;
