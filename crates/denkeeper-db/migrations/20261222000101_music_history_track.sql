-- D179: deleting tracks (a refresh dropping them, an artist deleted) sets
-- their history rows' track to null; without an index each deleted
-- track scanned the whole music history.
CREATE INDEX music_history_track ON music_history (track_id) WHERE track_id IS NOT NULL;
