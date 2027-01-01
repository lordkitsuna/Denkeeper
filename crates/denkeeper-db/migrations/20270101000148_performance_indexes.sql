-- D264: the movie and music history pages filtered by event type (the
-- UI's common filter) walked the whole table; and deleting an album
-- scanned the leftovers for the rows its foreign key sets to NULL.
CREATE INDEX movie_history_event ON movie_history (event_type, date DESC);
CREATE INDEX music_history_event ON music_history (event_type, date DESC);
CREATE INDEX music_library_leftovers_album ON music_library_leftovers (album_id)
    WHERE album_id IS NOT NULL;
