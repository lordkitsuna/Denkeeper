-- D265: a file Manual Import placed on episodes its name doesn't read as.
-- A scan's relink (D243) moves a file that another numbering linked;
-- without this it couldn't tell the user's placement from an earlier
-- numbering's, and undid it on every scan. A replaced file is a new row,
-- so the mark goes with the old one.
ALTER TABLE episode_files ADD COLUMN placed_by_hand boolean NOT NULL DEFAULT false;
