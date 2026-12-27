-- Each of Library Import's leftovers names the track whose library file
-- it copies: Activity > Cleanup lists one only while that track has a
-- file other than it, so a copy of a track the library lacks is never
-- offered for removal. A row goes with its track.
-- Rows listed before this named no track, and some were the only copies
-- of tracks the library didn't have (a copy was listed whole): they are
-- dropped, their files left where they are.
DELETE FROM music_library_leftovers;

ALTER TABLE music_library_leftovers
    ADD COLUMN track_id integer NOT NULL REFERENCES tracks (id) ON DELETE CASCADE;

CREATE INDEX music_library_leftovers_track ON music_library_leftovers (track_id);
