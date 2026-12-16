-- The files of a download and what became of each (step 7h, D8, D28).
CREATE TABLE download_files (
    tracked_download_id integer NOT NULL REFERENCES tracked_downloads (id) ON DELETE CASCADE,
    -- Relative to the download's output path ('' for a single-file download).
    relative_path       text NOT NULL,
    size                bigint NOT NULL CHECK (size >= 0),
    modified            timestamptz,
    state               text NOT NULL CHECK (state IN ('imported', 'skipped', 'rejected')),
    -- The episode file it became; gone again when that file is replaced.
    episode_file_id     integer REFERENCES episode_files (id) ON DELETE SET NULL,
    -- Upstream's rejection messages.
    reasons             text[] NOT NULL DEFAULT '{}',
    updated_at          timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (tracked_download_id, relative_path),
    CHECK (state <> 'rejected' OR cardinality(reasons) > 0)
);
CREATE INDEX download_files_episode_file ON download_files (episode_file_id);
