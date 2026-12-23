-- Several versions of a series (D186, 20e): extra versions beside the
-- main one, each with its own quality profile and episode files. The
-- main version is the series itself with `episode_files`; these tables
-- hold only the extras, so everything reading `episode_files` (and the
-- trigger-kept copies on episodes and seasons) stays the main version's.

CREATE TABLE series_versions (
    id                 integer GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    series_id          integer NOT NULL REFERENCES series (id) ON DELETE CASCADE,
    -- Goes into file names: `{main file name} - {name}.mkv`.
    name               text NOT NULL CHECK (
                           name ~ '^[A-Za-z0-9+._()-]([A-Za-z0-9 +._()-]{0,30}[A-Za-z0-9+._()-])?$'),
    quality_profile_id integer NOT NULL REFERENCES quality_profiles (id),
    monitored          boolean NOT NULL DEFAULT true,
    added              timestamptz NOT NULL DEFAULT now(),
    UNIQUE (id, series_id)
);

CREATE UNIQUE INDEX series_versions_name ON series_versions (series_id, lower(name));

-- A version's episode file: `episode_files`' columns.
CREATE TABLE episode_version_files (
    id                 integer GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    version_id         integer NOT NULL,
    series_id          integer NOT NULL,
    -- Relative to the series folder.
    relative_path      text NOT NULL CHECK (relative_path <> ''),
    -- Bytes.
    size               bigint NOT NULL CHECK (size >= 0),
    date_added         timestamptz NOT NULL DEFAULT now(),
    scene_name         text,
    release_group      text,
    original_file_path text,
    release_type       text NOT NULL DEFAULT 'unknown'
                       CHECK (release_type IN ('unknown', 'singleEpisode', 'multiEpisode',
                                               'seasonPack', 'multiSeasonPack')),
    indexer_flags      integer NOT NULL DEFAULT 0,
    -- API v5 `QualityModel` and `Language` list, as `episode_files`.
    quality            jsonb NOT NULL,
    languages          jsonb NOT NULL DEFAULT '[]'::jsonb CHECK (jsonb_typeof(languages) = 'array'),
    media_info         jsonb,
    UNIQUE (id, version_id),
    UNIQUE (series_id, relative_path),
    FOREIGN KEY (version_id, series_id) REFERENCES series_versions (id, series_id) ON DELETE CASCADE
);

CREATE INDEX episode_version_files_version ON episode_version_files (version_id);

-- Which episodes (or parts) a version's file holds: per version, as
-- `episode_file_coverage` is for the main one. An episode a version's
-- file holds isn't deleted by a refresh, as with the main's (G2: the
-- episode key is checked at commit).
CREATE TABLE episode_version_file_coverage (
    file_id    integer NOT NULL,
    version_id integer NOT NULL,
    episode_id integer NOT NULL,
    series_id  integer NOT NULL,
    part       smallint NOT NULL DEFAULT 0 CHECK (part >= 0),
    PRIMARY KEY (version_id, episode_id, part),
    FOREIGN KEY (file_id, version_id) REFERENCES episode_version_files (id, version_id)
        ON DELETE CASCADE,
    FOREIGN KEY (episode_id, series_id) REFERENCES episodes (id, series_id)
        DEFERRABLE INITIALLY DEFERRED
);

CREATE INDEX episode_version_file_coverage_file ON episode_version_file_coverage (file_id);
CREATE INDEX episode_version_file_coverage_episode ON episode_version_file_coverage (episode_id);

-- A whole-episode row and a part row for the same episode and version.
CREATE FUNCTION episode_version_coverage_whole_or_parts() RETURNS trigger
LANGUAGE plpgsql AS $$
BEGIN
    IF EXISTS (
        SELECT 1 FROM episode_version_file_coverage
        WHERE version_id = NEW.version_id
          AND episode_id = NEW.episode_id
          AND (part = 0) <> (NEW.part = 0)
          AND (TG_OP = 'INSERT' OR NOT (episode_id = OLD.episode_id AND part = OLD.part))
    ) THEN
        RAISE EXCEPTION 'episode % is covered both whole and in parts', NEW.episode_id
            USING ERRCODE = 'unique_violation',
                  CONSTRAINT = 'episode_version_coverage_whole_or_parts';
    END IF;
    RETURN NEW;
END;
$$;

CREATE TRIGGER episode_version_coverage_whole_or_parts
    BEFORE INSERT OR UPDATE ON episode_version_file_coverage
    FOR EACH ROW EXECUTE FUNCTION episode_version_coverage_whole_or_parts();

-- Which version a tracked series download is for; without a row, the
-- main version's.
CREATE TABLE tracked_download_series_versions (
    tracked_download_id integer PRIMARY KEY REFERENCES tracked_downloads (id) ON DELETE CASCADE,
    version_id          integer NOT NULL REFERENCES series_versions (id) ON DELETE CASCADE
);

CREATE INDEX tracked_download_series_versions_version
    ON tracked_download_series_versions (version_id);

-- Which version a history row is for. No key to `history`: archived
-- rows (migration 24) keep their ids, and their link stays with them.
-- A link whose row was deleted links nothing (ids aren't reused).
CREATE TABLE history_series_versions (
    history_id integer PRIMARY KEY,
    version_id integer NOT NULL REFERENCES series_versions (id) ON DELETE CASCADE
);

CREATE INDEX history_series_versions_version ON history_series_versions (version_id);
