-- A download's file imported as an extra version's (D186) keeps the
-- version file it became, as a main import keeps its episode or movie
-- file: the download folder cleanup (D15) and RemoveDeletedDownloads
-- (D188) then see it in the library until an upgrade or a deletion
-- clears the link, rather than taking the download for superseded.
ALTER TABLE download_files
    ADD COLUMN episode_version_file_id integer
        REFERENCES episode_version_files (id) ON DELETE SET NULL,
    ADD COLUMN movie_version_file_id integer
        REFERENCES movie_version_files (id) ON DELETE SET NULL,
    ADD CHECK (num_nonnulls(episode_file_id, movie_file_id, track_file_id,
                            episode_version_file_id, movie_version_file_id) <= 1);
CREATE INDEX download_files_episode_version_file ON download_files (episode_version_file_id)
    WHERE episode_version_file_id IS NOT NULL;
CREATE INDEX download_files_movie_version_file ON download_files (movie_version_file_id)
    WHERE movie_version_file_id IS NOT NULL;

-- Files imported as a version before this: the import's history (linked
-- to the version) names the file taken and where it was placed; a file
-- renamed since, or whose history was archived, isn't found.
UPDATE download_files f
SET movie_version_file_id = vf.id
FROM tracked_downloads t, tracked_download_versions tv, movie_history h,
     movie_history_versions hv, movie_version_files vf, movies m
WHERE f.tracked_download_id = t.id
  AND f.state = 'imported'
  AND num_nonnulls(f.episode_file_id, f.movie_file_id, f.track_file_id) = 0
  AND tv.tracked_download_id = t.id
  AND h.download_id = t.download_id
  AND h.event_type = 'downloadFolderImported'
  AND hv.history_id = h.id
  AND hv.version_id = tv.version_id
  AND h.data ->> 'droppedPath' = CASE WHEN f.relative_path = '' THEN t.output_path
                                      ELSE rtrim(t.output_path, '/') || '/' || f.relative_path END
  AND vf.version_id = tv.version_id
  AND m.id = vf.movie_id
  AND rtrim(m.path, '/') || '/' || vf.relative_path = h.data ->> 'importedPath';

UPDATE download_files f
SET episode_version_file_id = vf.id
FROM tracked_downloads t, tracked_download_series_versions tv, history h,
     history_series_versions hv, episode_version_files vf, series s
WHERE f.tracked_download_id = t.id
  AND f.state = 'imported'
  AND num_nonnulls(f.episode_file_id, f.movie_file_id, f.track_file_id) = 0
  AND tv.tracked_download_id = t.id
  AND h.download_id = t.download_id
  AND h.event_type = 'downloadFolderImported'
  AND hv.history_id = h.id
  AND hv.version_id = tv.version_id
  AND h.data ->> 'droppedPath' = CASE WHEN f.relative_path = '' THEN t.output_path
                                      ELSE rtrim(t.output_path, '/') || '/' || f.relative_path END
  AND vf.version_id = tv.version_id
  AND s.id = vf.series_id
  AND rtrim(s.path, '/') || '/' || vf.relative_path = h.data ->> 'importedPath';
