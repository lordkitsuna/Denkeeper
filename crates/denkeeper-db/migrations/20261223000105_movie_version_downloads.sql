-- Downloads and history of a movie's extra versions (D186): which
-- version a tracked download or a history row is for. Rows without a
-- link are the main version's, so the many reads of tracked downloads
-- and history stay as they are; the judge's reads tell them apart.

CREATE TABLE tracked_download_versions (
    tracked_download_id integer PRIMARY KEY REFERENCES tracked_downloads (id) ON DELETE CASCADE,
    version_id          integer NOT NULL REFERENCES movie_versions (id) ON DELETE CASCADE
);

CREATE INDEX tracked_download_versions_version ON tracked_download_versions (version_id);

CREATE TABLE movie_history_versions (
    history_id integer PRIMARY KEY REFERENCES movie_history (id) ON DELETE CASCADE,
    version_id integer NOT NULL REFERENCES movie_versions (id) ON DELETE CASCADE
);

CREATE INDEX movie_history_versions_version ON movie_history_versions (version_id);
