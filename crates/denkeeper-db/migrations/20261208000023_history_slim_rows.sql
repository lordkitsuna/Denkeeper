-- Slimmer history rows (D34, docs/db-performance.md 10h). Measured on the
-- synthetic library, history took 512 bytes a row with its indexes; the
-- event type as text and the quality as JSON were most of what isn't the
-- release title.
--
-- * The event type becomes an enum (4 bytes, and its indexes shrink too).
-- * The quality becomes the quality id and the revision's three fields.
--   Upstream's quality table is fixed, so the JSON the API shows is rebuilt
--   from `qualities` (`history_quality_json`): readers and writers still
--   see the same JSON, nothing is lost.
-- * Columns are ordered so the fixed-width ones pack without padding.
--
-- The table is rebuilt in place of the old one; ids are kept.

-- Upstream's qualities (`Quality.All`), as `sonarr_parser::Quality`
-- serializes them. A test checks the two stay equal.
CREATE TABLE qualities (
    id         smallint PRIMARY KEY,
    name       text NOT NULL,
    source     text NOT NULL,
    resolution integer NOT NULL
);
INSERT INTO qualities (id, name, source, resolution) VALUES
    (0, 'Unknown', 'unknown', 0),
    (1, 'SDTV', 'television', 480),
    (2, 'DVD', 'dvd', 480),
    (3, 'WEBDL-1080p', 'web', 1080),
    (4, 'HDTV-720p', 'television', 720),
    (5, 'WEBDL-720p', 'web', 720),
    (6, 'Bluray-720p', 'bluray', 720),
    (7, 'Bluray-1080p', 'bluray', 1080),
    (8, 'WEBDL-480p', 'web', 480),
    (9, 'HDTV-1080p', 'television', 1080),
    (10, 'Raw-HD', 'televisionRaw', 1080),
    (12, 'WEBRip-480p', 'webRip', 480),
    (13, 'Bluray-480p', 'bluray', 480),
    (14, 'WEBRip-720p', 'webRip', 720),
    (15, 'WEBRip-1080p', 'webRip', 1080),
    (16, 'HDTV-2160p', 'television', 2160),
    (17, 'WEBRip-2160p', 'webRip', 2160),
    (18, 'WEBDL-2160p', 'web', 2160),
    (19, 'Bluray-2160p', 'bluray', 2160),
    (20, 'Bluray-1080p Remux', 'blurayRaw', 1080),
    (21, 'Bluray-2160p Remux', 'blurayRaw', 2160),
    (22, 'Bluray-576p', 'bluray', 576);

CREATE TYPE history_event_type AS ENUM (
    'grabbed', 'seriesFolderImported', 'downloadFolderImported', 'downloadFailed',
    'episodeFileDeleted', 'episodeFileRenamed', 'downloadIgnored'
);

-- A quality model's JSON (`QualityModel` as upstream serializes it) from
-- the stored fields.
CREATE FUNCTION history_quality_json(stored_id smallint, stored_version smallint,
                                     stored_real smallint, stored_is_repack boolean)
RETURNS jsonb
LANGUAGE sql STABLE PARALLEL SAFE AS $$
    SELECT jsonb_build_object(
        'quality', jsonb_build_object('id', q.id, 'name', q.name, 'source', q.source,
                                      'resolution', q.resolution),
        'revision', jsonb_build_object('version', stored_version, 'real', stored_real,
                                       'isRepack', stored_is_repack))
    FROM qualities q WHERE q.id = stored_id;
$$;

-- The stored fields from a quality model's JSON: `quality.id` (or a bare
-- number in `quality`; anything else is Unknown, 0) and the revision
-- (version 1, real 0, no repack when absent).
CREATE FUNCTION history_quality_id(quality jsonb) RETURNS smallint
LANGUAGE sql IMMUTABLE PARALLEL SAFE AS $$
    SELECT CASE
        WHEN jsonb_typeof(quality -> 'quality' -> 'id') = 'number'
             AND quality -> 'quality' ->> 'id' ~ '^[0-9]{1,4}$'
            THEN (quality -> 'quality' ->> 'id')::smallint
        WHEN jsonb_typeof(quality -> 'quality') = 'number'
             AND quality ->> 'quality' ~ '^[0-9]{1,4}$'
            THEN (quality ->> 'quality')::smallint
        ELSE 0::smallint
    END;
$$;

CREATE FUNCTION history_revision_part(quality jsonb, part text, absent smallint)
RETURNS smallint
LANGUAGE sql IMMUTABLE PARALLEL SAFE AS $$
    SELECT CASE
        WHEN jsonb_typeof(quality -> 'revision' -> part) = 'number'
             AND quality -> 'revision' ->> part ~ '^-?[0-9]{1,4}$'
            THEN (quality -> 'revision' ->> part)::smallint
        ELSE absent
    END;
$$;

CREATE TABLE history_slim (
    id                 integer GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    series_id          integer NOT NULL REFERENCES series (id) ON DELETE CASCADE,
    episode_id         integer NOT NULL REFERENCES episodes (id) ON DELETE CASCADE,
    event_type         history_event_type NOT NULL,
    date               timestamptz NOT NULL DEFAULT now(),
    quality_id         smallint NOT NULL REFERENCES qualities (id),
    revision_version   smallint NOT NULL DEFAULT 1,
    revision_real      smallint NOT NULL DEFAULT 0,
    revision_is_repack boolean NOT NULL DEFAULT false,
    source_title       text NOT NULL,
    download_id        text,
    languages          jsonb NOT NULL DEFAULT '[]'::jsonb CHECK (jsonb_typeof(languages) = 'array'),
    data               jsonb NOT NULL DEFAULT '{}'::jsonb CHECK (jsonb_typeof(data) = 'object')
);

INSERT INTO history_slim (id, series_id, episode_id, event_type, date, quality_id,
                          revision_version, revision_real, revision_is_repack, source_title,
                          download_id, languages, data)
OVERRIDING SYSTEM VALUE
SELECT h.id, h.series_id, h.episode_id, h.event_type::history_event_type, h.date,
       CASE WHEN EXISTS (SELECT 1 FROM qualities q WHERE q.id = history_quality_id(h.quality))
            THEN history_quality_id(h.quality) ELSE 0 END,
       history_revision_part(h.quality, 'version', 1::smallint),
       history_revision_part(h.quality, 'real', 0::smallint),
       coalesce((h.quality -> 'revision' ->> 'isRepack')::boolean, false),
       h.source_title, h.download_id, h.languages, h.data
FROM history h
ORDER BY h.id;

SELECT setval(pg_get_serial_sequence('history_slim', 'id'),
              greatest((SELECT max(id) FROM history_slim), 1),
              (SELECT max(id) FROM history_slim) IS NOT NULL);

DROP TABLE history;
DROP FUNCTION history_counts_add(), history_counts_remove(), history_counts_clear();
ALTER TABLE history_slim RENAME TO history;
ALTER INDEX history_slim_pkey RENAME TO history_pkey;
ALTER TABLE history RENAME CONSTRAINT history_slim_series_id_fkey TO history_series_id_fkey;
ALTER TABLE history RENAME CONSTRAINT history_slim_episode_id_fkey TO history_episode_id_fkey;
ALTER TABLE history RENAME CONSTRAINT history_slim_quality_id_fkey TO history_quality_id_fkey;
ALTER TABLE history RENAME CONSTRAINT history_slim_languages_check TO history_languages_check;
ALTER TABLE history RENAME CONSTRAINT history_slim_data_check TO history_data_check;
ALTER SEQUENCE history_slim_id_seq RENAME TO history_id_seq;

CREATE INDEX history_date ON history (date, id);
CREATE INDEX history_series_date ON history (series_id, date, id);
CREATE INDEX history_event_date ON history (event_type, date, id);
CREATE INDEX history_episode ON history (episode_id);
CREATE INDEX history_download_id ON history (download_id);

-- Totals per event type (migration 18), now by the enum.
ALTER TABLE history_counts
    ALTER COLUMN event_type TYPE history_event_type USING event_type::history_event_type;

CREATE FUNCTION history_counts_add() RETURNS trigger
LANGUAGE plpgsql AS $$
BEGIN
    INSERT INTO history_counts AS c (event_type, count)
    SELECT event_type, count(*) FROM added GROUP BY event_type
    ON CONFLICT (event_type) DO UPDATE SET count = c.count + excluded.count;
    RETURN NULL;
END;
$$;

CREATE FUNCTION history_counts_remove() RETURNS trigger
LANGUAGE plpgsql AS $$
BEGIN
    UPDATE history_counts c SET count = c.count - r.count
    FROM (SELECT event_type, count(*) AS count FROM removed GROUP BY event_type) r
    WHERE c.event_type = r.event_type;
    RETURN NULL;
END;
$$;

CREATE FUNCTION history_counts_clear() RETURNS trigger
LANGUAGE plpgsql AS $$
BEGIN
    DELETE FROM history_counts;
    RETURN NULL;
END;
$$;

CREATE TRIGGER history_counts_insert AFTER INSERT ON history
    REFERENCING NEW TABLE AS added
    FOR EACH STATEMENT EXECUTE FUNCTION history_counts_add();
CREATE TRIGGER history_counts_delete AFTER DELETE ON history
    REFERENCING OLD TABLE AS removed
    FOR EACH STATEMENT EXECUTE FUNCTION history_counts_remove();
CREATE TRIGGER history_counts_update_old AFTER UPDATE ON history
    REFERENCING OLD TABLE AS removed
    FOR EACH STATEMENT EXECUTE FUNCTION history_counts_remove();
CREATE TRIGGER history_counts_update_new AFTER UPDATE ON history
    REFERENCING NEW TABLE AS added
    FOR EACH STATEMENT EXECUTE FUNCTION history_counts_add();
CREATE TRIGGER history_counts_truncate AFTER TRUNCATE ON history
    FOR EACH STATEMENT EXECUTE FUNCTION history_counts_clear();

-- Make sure the counts match the rebuilt table.
DELETE FROM history_counts;
INSERT INTO history_counts (event_type, count)
SELECT event_type, count(*) FROM history GROUP BY event_type;

ANALYZE history;
