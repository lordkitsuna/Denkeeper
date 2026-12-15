-- Extra files (upstream's SubtitleFiles, ExtraFiles and MetadataFiles; D69):
-- files kept beside an episode file (subtitles, other extras) or made for a
-- media server (metadata, D70). Rows go with their episode file and series.
CREATE TABLE extra_files (
    id              integer GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    series_id       integer NOT NULL REFERENCES series (id) ON DELETE CASCADE,
    -- None for series and season level files (metadata).
    episode_file_id integer,
    season_number   integer,
    kind            text NOT NULL CHECK (kind IN ('subtitle', 'other', 'metadata')),
    -- Relative to the series folder.
    relative_path   text NOT NULL CHECK (relative_path <> ''),
    -- With the dot: `.srt`.
    extension       text NOT NULL,
    -- Subtitles: the language id (upstream's `Language`), its tags
    -- (`forced`, `sdh`), its title and which copy it is.
    language_id     integer,
    language_tags   text[] NOT NULL DEFAULT '{}',
    title           text,
    copy            integer NOT NULL DEFAULT 0,
    -- Metadata: the consumer (`XbmcMetadata`), what the file is, and a hash
    -- of what was written so unchanged files aren't rewritten.
    consumer        text,
    metadata_type   text,
    hash            text,
    added           timestamptz NOT NULL DEFAULT now(),
    last_updated    timestamptz NOT NULL DEFAULT now(),
    FOREIGN KEY (episode_file_id, series_id) REFERENCES episode_files (id, series_id)
        ON DELETE CASCADE,
    UNIQUE (series_id, relative_path)
);

CREATE INDEX extra_files_episode_file ON extra_files (episode_file_id)
    WHERE episode_file_id IS NOT NULL;
