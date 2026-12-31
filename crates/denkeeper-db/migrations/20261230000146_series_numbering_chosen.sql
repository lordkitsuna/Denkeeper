-- D246: the user picked the series' Episode Numbering, the aired order
-- included. A displayed ordering other than the aired order counts as
-- picked whatever this says (D239).
ALTER TABLE series ADD COLUMN numbering_chosen boolean NOT NULL DEFAULT false;
