-- A movie download's files keep the movie file each became (step 17h2,
-- D142), as a show's keep their episode file (D8).
ALTER TABLE download_files
    ADD COLUMN movie_file_id integer REFERENCES movie_files (id) ON DELETE SET NULL,
    ADD CHECK (episode_file_id IS NULL OR movie_file_id IS NULL);
CREATE INDEX download_files_movie_file ON download_files (movie_file_id);
