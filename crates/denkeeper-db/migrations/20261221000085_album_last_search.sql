-- Lidarr's `Album.LastSearchTime` (D177): set when an album search
-- reaches at least one indexer; the missing and cutoff searches take the
-- least recently searched albums first.
ALTER TABLE albums ADD COLUMN last_search_time timestamptz;
