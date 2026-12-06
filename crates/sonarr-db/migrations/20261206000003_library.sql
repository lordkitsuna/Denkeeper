-- The library: series, episodes, orderings and files (docs/DECISIONS.md D13, D14).
--
-- Episodes are content without numbers. Every way of numbering a series is an
-- ordering; its entries say which episode (or part of one) a season/episode
-- number means. Files cover episodes. Enum-like columns hold the API v5 strings.
--
-- Composite foreign keys carry series_id along, so an ordering entry or a file
-- can never point at another series' episode.

CREATE TABLE tags (
    id    integer GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    label text NOT NULL CHECK (label <> '')
);
-- Sonarr treats tag labels case-insensitively.
CREATE UNIQUE INDEX tags_label_unique ON tags (lower(label));

CREATE TABLE root_folders (
    id   integer GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    path text NOT NULL UNIQUE CHECK (path <> '')
);

CREATE TABLE series (
    id                 integer GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    -- Cached from the metadata provider.
    title              text NOT NULL CHECK (title <> ''),
    sort_title         text NOT NULL,
    clean_title        text NOT NULL,
    original_title     text,
    title_slug         text NOT NULL UNIQUE,
    status             text NOT NULL DEFAULT 'continuing'
                       CHECK (status IN ('continuing', 'ended', 'upcoming', 'deleted')),
    overview           text,
    network            text,
    air_time           text,
    year               integer,
    runtime            integer CHECK (runtime >= 0),
    first_aired        date,
    last_aired         date,
    certification      text,
    genres             text[] NOT NULL DEFAULT '{}',
    original_country   text,
    original_language  text,
    images             jsonb NOT NULL DEFAULT '[]'::jsonb CHECK (jsonb_typeof(images) = 'array'),
    ratings            jsonb,
    -- Which provider this series' episodes and orderings currently come from
    -- (D13). A provider switch re-links per series; this shows how far it got.
    metadata_provider  text NOT NULL CHECK (metadata_provider IN ('tmdb', 'tvdb')),
    last_refreshed     timestamptz,
    -- The user's settings.
    path               text NOT NULL UNIQUE CHECK (path <> ''),
    root_folder_id     integer REFERENCES root_folders (id),
    series_type        text NOT NULL DEFAULT 'standard'
                       CHECK (series_type IN ('standard', 'daily', 'anime')),
    season_folder      boolean NOT NULL DEFAULT true,
    monitored          boolean NOT NULL DEFAULT true,
    monitor_new_items  text NOT NULL DEFAULT 'all' CHECK (monitor_new_items IN ('all', 'none')),
    use_scene_numbering boolean NOT NULL DEFAULT false,
    -- References quality profiles once they exist (their own step).
    quality_profile_id integer NOT NULL,
    added              timestamptz NOT NULL DEFAULT now()
);

CREATE TABLE series_tags (
    series_id integer NOT NULL REFERENCES series (id) ON DELETE CASCADE,
    -- A tag in use can't be deleted out from under a series; the API decides
    -- what deleting a used tag means.
    tag_id    integer NOT NULL REFERENCES tags (id),
    PRIMARY KEY (series_id, tag_id)
);

-- Provider ids are attributes, not identity (D13).
CREATE TABLE series_external_ids (
    series_id   integer NOT NULL REFERENCES series (id) ON DELETE CASCADE,
    provider    text NOT NULL
                CHECK (provider IN ('tmdb', 'tvdb', 'imdb', 'tvmaze', 'tvrage', 'mal', 'anilist')),
    external_id text NOT NULL CHECK (external_id <> ''),
    PRIMARY KEY (series_id, provider, external_id)
);
-- One id per single-valued provider per series, and never the same show twice
-- in the library. MAL and AniList list several ids per series (one per entry).
CREATE UNIQUE INDEX series_external_ids_one_per_provider
    ON series_external_ids (series_id, provider)
    WHERE provider IN ('tmdb', 'tvdb', 'imdb', 'tvmaze', 'tvrage');
CREATE UNIQUE INDEX series_external_ids_one_series_per_id
    ON series_external_ids (provider, external_id)
    WHERE provider IN ('tmdb', 'tvdb', 'imdb', 'tvmaze', 'tvrage');

CREATE TABLE alternate_titles (
    id                  integer GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    series_id           integer NOT NULL REFERENCES series (id) ON DELETE CASCADE,
    title               text NOT NULL CHECK (title <> ''),
    clean_title         text NOT NULL,
    season_number       integer,
    scene_season_number integer,
    scene_origin        text,
    comment             text
);
CREATE INDEX alternate_titles_clean_title ON alternate_titles (clean_title);

-- Content, no numbers (D14). The id is what API v5 calls the episode id.
CREATE TABLE episodes (
    id               integer GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    series_id        integer NOT NULL REFERENCES series (id) ON DELETE CASCADE,
    title            text,
    overview         text,
    air_date         date,
    air_date_utc     timestamptz,
    runtime          integer CHECK (runtime >= 0),
    finale_type      text CHECK (finale_type IN ('series', 'season', 'midseason')),
    images           jsonb NOT NULL DEFAULT '[]'::jsonb CHECK (jsonb_typeof(images) = 'array'),
    monitored        boolean NOT NULL DEFAULT true,
    last_search_time timestamptz,
    added            timestamptz NOT NULL DEFAULT now(),
    UNIQUE (id, series_id)
);
CREATE INDEX episodes_series ON episodes (series_id);

CREATE TABLE episode_external_ids (
    episode_id  integer NOT NULL REFERENCES episodes (id) ON DELETE CASCADE,
    provider    text NOT NULL CHECK (provider IN ('tmdb', 'tvdb', 'imdb')),
    external_id text NOT NULL CHECK (external_id <> ''),
    PRIMARY KEY (episode_id, provider)
);
CREATE INDEX episode_external_ids_lookup ON episode_external_ids (provider, external_id);

-- A way of numbering a series: the provider's aired order, a TMDB episode
-- group, TVDB's DVD or absolute order, scene numbering.
CREATE TABLE orderings (
    id           integer GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    series_id    integer NOT NULL REFERENCES series (id) ON DELETE CASCADE,
    provider     text NOT NULL CHECK (provider IN ('tmdb', 'tvdb', 'scene', 'user')),
    -- What API v5 calls the season type: official, dvd, absolute, alternate...
    kind         text NOT NULL CHECK (kind <> ''),
    -- The provider's id for it (a TMDB episode group id), if it has one.
    provider_ref text,
    name         text NOT NULL,
    -- Shown in the UI and API, used for folders and file names. At most one per
    -- series; the application keeps exactly one once episodes exist.
    is_display   boolean NOT NULL DEFAULT false,
    UNIQUE (id, series_id),
    UNIQUE (series_id, provider, kind, provider_ref)
);
CREATE UNIQUE INDEX orderings_one_display_per_series
    ON orderings (series_id) WHERE is_display;

CREATE TABLE ordering_seasons (
    ordering_id   integer NOT NULL REFERENCES orderings (id) ON DELETE CASCADE,
    season_number integer NOT NULL CHECK (season_number >= 0),
    title         text,
    monitored     boolean NOT NULL DEFAULT true,
    PRIMARY KEY (ordering_id, season_number)
);

-- "S02E05 in this ordering is this episode." Several episodes may share a
-- number (the ordering merges them); `part` > 0 numbers the pieces when the
-- ordering splits one episode (11-minute segments).
CREATE TABLE ordering_entries (
    ordering_id     integer NOT NULL,
    episode_id      integer NOT NULL,
    series_id       integer NOT NULL,
    part            smallint NOT NULL DEFAULT 0 CHECK (part >= 0),
    season_number   integer NOT NULL CHECK (season_number >= 0),
    episode_number  integer NOT NULL CHECK (episode_number >= 0),
    absolute_number integer CHECK (absolute_number > 0),
    PRIMARY KEY (ordering_id, episode_id, part),
    FOREIGN KEY (ordering_id, series_id) REFERENCES orderings (id, series_id) ON DELETE CASCADE,
    FOREIGN KEY (episode_id, series_id) REFERENCES episodes (id, series_id) ON DELETE CASCADE
);
CREATE INDEX ordering_entries_number
    ON ordering_entries (ordering_id, season_number, episode_number);
CREATE INDEX ordering_entries_absolute
    ON ordering_entries (ordering_id, absolute_number) WHERE absolute_number IS NOT NULL;
CREATE INDEX ordering_entries_episode ON ordering_entries (episode_id);

CREATE TABLE episode_files (
    id                 integer GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    series_id          integer NOT NULL REFERENCES series (id) ON DELETE CASCADE,
    relative_path      text NOT NULL CHECK (relative_path <> ''),
    size               bigint NOT NULL CHECK (size >= 0),
    date_added         timestamptz NOT NULL DEFAULT now(),
    scene_name         text,
    release_group      text,
    original_file_path text,
    release_type       text NOT NULL DEFAULT 'unknown'
                       CHECK (release_type IN ('unknown', 'singleEpisode', 'multiEpisode',
                                               'seasonPack', 'multiSeasonPack')),
    indexer_flags      integer NOT NULL DEFAULT 0,
    -- Shapes owned by later steps (qualities, languages, media info).
    quality            jsonb NOT NULL,
    languages          jsonb NOT NULL DEFAULT '[]'::jsonb CHECK (jsonb_typeof(languages) = 'array'),
    media_info         jsonb,
    UNIQUE (id, series_id),
    UNIQUE (series_id, relative_path)
);

-- Which episodes (or parts) a file holds. The primary key means no episode part
-- has two files. Deleting a file frees its episodes. An episode with a file
-- can't be deleted on its own. That key is checked at commit (DEFERRED), not per
-- step: deleting a series cascades to episodes before the cascade through files
-- has removed the coverage rows, and only the end state matters (gotcha G2).
CREATE TABLE episode_file_coverage (
    episode_file_id integer NOT NULL,
    episode_id      integer NOT NULL,
    series_id       integer NOT NULL,
    part            smallint NOT NULL DEFAULT 0 CHECK (part >= 0),
    PRIMARY KEY (episode_id, part),
    FOREIGN KEY (episode_file_id, series_id) REFERENCES episode_files (id, series_id) ON DELETE CASCADE,
    FOREIGN KEY (episode_id, series_id) REFERENCES episodes (id, series_id)
        DEFERRABLE INITIALLY DEFERRED
);
CREATE INDEX episode_file_coverage_file ON episode_file_coverage (episode_file_id);

-- A whole-episode row (part 0) and a part row for the same episode would mean
-- the episode is covered twice; the primary key can't see that, so check it.
CREATE FUNCTION episode_file_coverage_whole_or_parts() RETURNS trigger
LANGUAGE plpgsql AS $$
BEGIN
    IF EXISTS (
        SELECT 1 FROM episode_file_coverage
        WHERE episode_id = NEW.episode_id
          AND (part = 0) <> (NEW.part = 0)
          -- OLD is NULL on INSERT; without the TG_OP test the comparison
          -- below would be NULL and switch the check off.
          AND (TG_OP = 'INSERT' OR NOT (episode_id = OLD.episode_id AND part = OLD.part))
    ) THEN
        RAISE EXCEPTION 'episode % is covered both whole and in parts', NEW.episode_id
            USING ERRCODE = 'unique_violation',
                  CONSTRAINT = 'episode_file_coverage_whole_or_parts';
    END IF;
    RETURN NEW;
END;
$$;

CREATE TRIGGER episode_file_coverage_whole_or_parts
    BEFORE INSERT OR UPDATE ON episode_file_coverage
    FOR EACH ROW EXECUTE FUNCTION episode_file_coverage_whole_or_parts();
