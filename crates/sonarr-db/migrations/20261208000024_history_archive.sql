-- History older than a cutoff (6 months by default), packed per series and
-- year into one compressed value (D34, docs/db-performance.md 10i).
--
-- PostgreSQL has no compressed table type; it compresses single values
-- over about 2 kB (lz4 by default from version 19). Packing a series' year
-- of events into one jsonb array makes that value large enough, and the
-- packed rows need no indexes of their own. On the synthetic library the
-- 834,000 rows older than 6 months went from about 240 MB (rows and their
-- share of the indexes) to 37 MB.
--
-- `history_archive_move` moves rows (the `ArchiveHistory` command runs it
-- daily). Grabs of downloads still tracked stay put: the queue, imports
-- and failed-download handling read them. Readers take the recent table
-- first and unpack the archive only when a page reaches past it
-- (`sonarr_db::history`).

CREATE TABLE history_archive (
    series_id    integer NOT NULL REFERENCES series (id) ON DELETE CASCADE,
    -- The UTC year of every event in `rows`.
    year         smallint NOT NULL,
    row_count    integer NOT NULL CHECK (row_count > 0),
    first_date   timestamptz NOT NULL,
    last_date    timestamptz NOT NULL,
    min_id       integer NOT NULL,
    max_id       integer NOT NULL,
    -- Rows per event type, so totals don't unpack.
    event_counts jsonb NOT NULL,
    -- One array per event, oldest first (by date, then id):
    -- [id, episode_id, event_type, date as microseconds since the Unix
    --  epoch, quality_id, revision_version, revision_real,
    --  revision_is_repack, source_title, download_id, languages, data].
    rows         jsonb NOT NULL CHECK (jsonb_typeof(rows) = 'array'),
    PRIMARY KEY (series_id, year)
);
CREATE INDEX history_archive_year ON history_archive (year);
CREATE INDEX history_archive_last_date ON history_archive (last_date);
-- Big values compress best with lz4 (19's default; set here for servers
-- built with it that changed the default). Falls back to pglz if absent.
DO $$
BEGIN
    ALTER TABLE history_archive ALTER COLUMN rows SET COMPRESSION lz4;
EXCEPTION WHEN feature_not_supported OR invalid_parameter_value THEN
    NULL;
END;
$$;

-- An archived event as a history row.
CREATE FUNCTION history_archive_entries(series_id integer, rows jsonb)
RETURNS TABLE (
    id                 integer,
    series_id          integer,
    episode_id         integer,
    event_type         history_event_type,
    date               timestamptz,
    quality_id         smallint,
    revision_version   smallint,
    revision_real      smallint,
    revision_is_repack boolean,
    source_title       text,
    download_id        text,
    languages          jsonb,
    data               jsonb
)
LANGUAGE sql IMMUTABLE PARALLEL SAFE AS $$
    SELECT (e ->> 0)::integer, series_id, (e ->> 1)::integer,
           (e ->> 2)::history_event_type,
           timestamptz 'epoch' + (e ->> 3)::bigint * interval '1 microsecond',
           (e ->> 4)::smallint, (e ->> 5)::smallint, (e ->> 6)::smallint, (e ->> 7)::boolean,
           e ->> 8, e ->> 9, e -> 10, e -> 11
    FROM jsonb_array_elements(rows) AS e;
$$;

-- An event packed for `rows`.
CREATE FUNCTION history_archive_pack(h history) RETURNS jsonb
LANGUAGE sql IMMUTABLE PARALLEL SAFE AS $$
    SELECT jsonb_build_array(
        h.id, h.episode_id, h.event_type,
        (extract(epoch FROM h.date) * 1000000)::bigint,
        h.quality_id, h.revision_version, h.revision_real, h.revision_is_repack,
        h.source_title, h.download_id, h.languages, h.data);
$$;

-- Totals per event type count archived rows too: a statement on chunks
-- applies the net change of their `event_counts` (history_counts,
-- migration 18). Net, so a chunk rewritten with more rows never takes a
-- total below zero on the way.
CREATE FUNCTION history_archive_counts_apply(changes jsonb) RETURNS void
LANGUAGE sql AS $$
    -- An update for existing totals: a CHECK is tested on the row an
    -- INSERT proposes before ON CONFLICT applies, so a negative change can't
    -- go through one.
    WITH net AS (
        SELECT e.key::history_event_type AS event_type, sum(e.value::bigint) AS change
        FROM jsonb_array_elements(changes) AS c (item), jsonb_each_text(c.item) AS e (key, value)
        GROUP BY e.key
    ), updated AS (
        UPDATE history_counts h SET count = h.count + net.change
        FROM net WHERE h.event_type = net.event_type
        RETURNING h.event_type
    )
    INSERT INTO history_counts (event_type, count)
    SELECT event_type, change FROM net
    WHERE event_type NOT IN (SELECT event_type FROM updated);
$$;

-- A chunk's counts, negated.
CREATE FUNCTION history_archive_negated(counts jsonb) RETURNS jsonb
LANGUAGE sql IMMUTABLE AS $$
    SELECT coalesce(jsonb_object_agg(key, -value::bigint), '{}') FROM jsonb_each_text(counts);
$$;

CREATE FUNCTION history_archive_counts_inserted() RETURNS trigger
LANGUAGE plpgsql AS $$
BEGIN
    PERFORM history_archive_counts_apply(
        (SELECT coalesce(jsonb_agg(event_counts), '[]') FROM new_rows));
    RETURN NULL;
END;
$$;

CREATE FUNCTION history_archive_counts_updated() RETURNS trigger
LANGUAGE plpgsql AS $$
BEGIN
    PERFORM history_archive_counts_apply((
        SELECT coalesce(jsonb_agg(change), '[]') FROM (
            SELECT event_counts AS change FROM new_rows
            UNION ALL
            SELECT history_archive_negated(event_counts) FROM old_rows) c));
    RETURN NULL;
END;
$$;

CREATE FUNCTION history_archive_counts_deleted() RETURNS trigger
LANGUAGE plpgsql AS $$
BEGIN
    PERFORM history_archive_counts_apply(
        (SELECT coalesce(jsonb_agg(history_archive_negated(event_counts)), '[]')
         FROM old_rows));
    RETURN NULL;
END;
$$;

CREATE TRIGGER history_archive_counts_insert AFTER INSERT ON history_archive
    REFERENCING NEW TABLE AS new_rows
    FOR EACH STATEMENT EXECUTE FUNCTION history_archive_counts_inserted();
CREATE TRIGGER history_archive_counts_update AFTER UPDATE ON history_archive
    REFERENCING OLD TABLE AS old_rows NEW TABLE AS new_rows
    FOR EACH STATEMENT EXECUTE FUNCTION history_archive_counts_updated();
CREATE TRIGGER history_archive_counts_delete AFTER DELETE ON history_archive
    REFERENCING OLD TABLE AS old_rows
    FOR EACH STATEMENT EXECUTE FUNCTION history_archive_counts_deleted();

-- Truncating history leaves the archive: its counts stay.
CREATE OR REPLACE FUNCTION history_counts_clear() RETURNS trigger
LANGUAGE plpgsql AS $$
BEGIN
    DELETE FROM history_counts;
    INSERT INTO history_counts (event_type, count)
    SELECT key::history_event_type, sum(value::bigint)
    FROM history_archive, jsonb_each_text(event_counts)
    GROUP BY key;
    RETURN NULL;
END;
$$;

-- Rewrites the chunks of (series_id, year) from `events` (packed arrays),
-- sorted, with their summary; drops a chunk left empty.
CREATE FUNCTION history_archive_store(series_id integer, year smallint, events jsonb)
RETURNS void
LANGUAGE plpgsql AS $$
BEGIN
    IF jsonb_array_length(events) = 0 THEN
        DELETE FROM history_archive a WHERE a.series_id = $1 AND a.year = $2;
        RETURN;
    END IF;
    INSERT INTO history_archive AS a (series_id, year, row_count, first_date, last_date,
                                      min_id, max_id, event_counts, rows)
    SELECT $1, $2, count(*),
           timestamptz 'epoch' + min((e ->> 3)::bigint) * interval '1 microsecond',
           timestamptz 'epoch' + max((e ->> 3)::bigint) * interval '1 microsecond',
           min((e ->> 0)::integer), max((e ->> 0)::integer),
           (SELECT jsonb_object_agg(t, n) FROM (
                SELECT x ->> 2 AS t, count(*) AS n FROM jsonb_array_elements(events) x
                GROUP BY 1) c),
           jsonb_agg(e ORDER BY (e ->> 3)::bigint, (e ->> 0)::integer)
    FROM jsonb_array_elements(events) e
    ON CONFLICT ON CONSTRAINT history_archive_pkey DO UPDATE
        SET row_count = excluded.row_count, first_date = excluded.first_date,
            last_date = excluded.last_date, min_id = excluded.min_id,
            max_id = excluded.max_id, event_counts = excluded.event_counts,
            rows = excluded.rows;
END;
$$;

-- Moves history rows dated before `cutoff` into the archive, except grabs
-- of downloads still tracked. Returns how many moved.
CREATE FUNCTION history_archive_move(cutoff timestamptz) RETURNS bigint
LANGUAGE plpgsql AS $$
DECLARE
    chunk record;
    moved bigint := 0;
BEGIN
    CREATE TEMP TABLE history_moving ON COMMIT DROP AS
    WITH gone AS (
        DELETE FROM history h
        WHERE h.date < cutoff
          AND NOT (h.event_type = 'grabbed' AND h.download_id IS NOT NULL
                   AND EXISTS (SELECT 1 FROM tracked_downloads t
                               WHERE t.download_id = h.download_id))
        RETURNING h.*
    )
    SELECT g.series_id, extract(year FROM g.date AT TIME ZONE 'UTC')::smallint AS year,
           jsonb_agg(history_archive_pack(g::history)) AS events, count(*) AS n
    FROM gone g
    GROUP BY 1, 2;

    FOR chunk IN SELECT * FROM history_moving LOOP
        PERFORM history_archive_store(
            chunk.series_id, chunk.year,
            coalesce((SELECT a.rows FROM history_archive a
                      WHERE a.series_id = chunk.series_id AND a.year = chunk.year), '[]')
            || chunk.events);
        moved := moved + chunk.n;
    END LOOP;
    DROP TABLE history_moving;
    RETURN moved;
END;
$$;

-- Deleting episodes deletes their history (the foreign key); the archived
-- part goes the same way here.
CREATE FUNCTION history_archive_episodes_deleted() RETURNS trigger
LANGUAGE plpgsql AS $$
DECLARE
    chunk record;
BEGIN
    FOR chunk IN
        SELECT a.series_id, a.year, a.rows FROM history_archive a
        WHERE a.series_id IN (SELECT DISTINCT series_id FROM old_rows)
    LOOP
        IF EXISTS (SELECT 1 FROM jsonb_array_elements(chunk.rows) e
                   WHERE (e ->> 1)::integer IN (SELECT id FROM old_rows)) THEN
            PERFORM history_archive_store(
                chunk.series_id, chunk.year,
                coalesce((SELECT jsonb_agg(e) FROM jsonb_array_elements(chunk.rows) e
                          WHERE (e ->> 1)::integer NOT IN (SELECT id FROM old_rows)), '[]'));
        END IF;
    END LOOP;
    RETURN NULL;
END;
$$;

CREATE TRIGGER history_archive_episodes_delete AFTER DELETE ON episodes
    REFERENCING OLD TABLE AS old_rows
    FOR EACH STATEMENT EXECUTE FUNCTION history_archive_episodes_deleted();

-- Grabs of tracked downloads stay in history; this index serves that
-- check while moving.
CREATE INDEX tracked_downloads_download_id ON tracked_downloads (download_id);

