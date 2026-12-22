-- D181: a music download's files keep the track file each became, as a
-- show's keep their episode file and a movie's its movie file, so the
-- download folder cleanup can tell what is still in the library.
ALTER TABLE download_files
    ADD COLUMN track_file_id integer REFERENCES track_files (id) ON DELETE SET NULL,
    ADD CHECK (num_nonnulls(episode_file_id, movie_file_id, track_file_id) <= 1);
CREATE INDEX download_files_track_file ON download_files (track_file_id)
    WHERE track_file_id IS NOT NULL;

-- Files imported before this: the import's history names the file taken
-- and the track file made from it (one renamed since isn't found).
UPDATE download_files f
SET track_file_id = tf.id
FROM tracked_downloads t, music_history h, track_files tf
WHERE f.tracked_download_id = t.id
  AND f.state = 'imported'
  AND f.episode_file_id IS NULL AND f.movie_file_id IS NULL
  AND h.download_id = t.download_id
  AND h.event_type = 'trackFileImported'
  AND h.data ->> 'droppedPath' = CASE WHEN f.relative_path = '' THEN t.output_path
                                      ELSE rtrim(t.output_path, '/') || '/' || f.relative_path END
  AND tf.path = h.data ->> 'importedPath';
