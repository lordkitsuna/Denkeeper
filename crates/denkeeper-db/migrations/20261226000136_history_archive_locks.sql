-- Every rewrite of a series' archived history (migration 24) holds that
-- series' lock first.
--
-- A chunk is rewritten by reading its packed `rows`, changing them and
-- storing the whole array back. Moving history in and deleting episodes
-- read without a lock, so one could store over the other's uncommitted
-- rewrite from the copy it read before: a move's rows were lost (gone
-- from `history`, missing from the chunk), or a deleted episode's rows
-- came back. A row lock alone doesn't cover a chunk the move is about to
-- create, nor the chunks `history_archive_forget` picks by id range, so
-- the lock is an advisory one per series, held to the end of the
-- transaction. Taken before the read, it makes the read (a new statement,
-- under READ COMMITTED) see the other writer's committed chunk. Writers
-- take the locks of several series in ascending order.

-- The two-key form, apart from the one-key locks (the command queue's);
-- 24 is the archive's migration.
CREATE FUNCTION history_archive_lock(locked_series integer) RETURNS void
LANGUAGE sql AS $$
    SELECT pg_advisory_xact_lock(24, locked_series);
$$;

CREATE OR REPLACE FUNCTION history_archive_move(cutoff timestamptz) RETURNS bigint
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

    FOR chunk IN SELECT * FROM history_moving ORDER BY series_id, year LOOP
        PERFORM history_archive_lock(chunk.series_id);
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

CREATE OR REPLACE FUNCTION history_archive_episodes_deleted() RETURNS trigger
LANGUAGE plpgsql AS $$
DECLARE
    locked_series integer;
    chunk record;
BEGIN
    FOR locked_series IN SELECT DISTINCT o.series_id FROM old_rows o ORDER BY 1 LOOP
        PERFORM history_archive_lock(locked_series);
    END LOOP;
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

CREATE OR REPLACE FUNCTION history_archive_forget(forgotten_series integer, forgotten_ids integer[])
RETURNS bigint
LANGUAGE plpgsql AS $$
DECLARE
    chunk record;
    kept jsonb;
    removed bigint := 0;
BEGIN
    IF coalesce(cardinality(forgotten_ids), 0) = 0 THEN
        RETURN 0;
    END IF;
    PERFORM history_archive_lock(forgotten_series);
    FOR chunk IN
        SELECT a.year, a.rows, a.row_count FROM history_archive a
        WHERE a.series_id = forgotten_series
          AND a.max_id >= (SELECT min(i) FROM unnest(forgotten_ids) AS i)
          AND a.min_id <= (SELECT max(i) FROM unnest(forgotten_ids) AS i)
        FOR UPDATE
    LOOP
        SELECT coalesce(jsonb_agg(e), '[]'::jsonb) INTO kept
        FROM jsonb_array_elements(chunk.rows) AS e
        WHERE (e ->> 0)::integer <> ALL (forgotten_ids);
        IF jsonb_array_length(kept) < chunk.row_count THEN
            removed := removed + chunk.row_count - jsonb_array_length(kept);
            PERFORM history_archive_store(forgotten_series, chunk.year, kept);
        END IF;
    END LOOP;
    RETURN removed;
END;
$$;
