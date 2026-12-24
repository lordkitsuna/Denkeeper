-- A deleted series version's archived history goes with it (D192).
-- Its recent rows are deleted with the version, but archived rows
-- (migration 24) are packed per series and year and kept their ids
-- while the cascade took their links (`history_series_versions`), so
-- they read as the main version's afterwards. This takes rows out of a
-- series' chunks by id, rewriting each chunk touched (dropping one left
-- empty) through `history_archive_store`, whose triggers keep the
-- totals. Returns how many rows went.

CREATE FUNCTION history_archive_forget(forgotten_series integer, forgotten_ids integer[])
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
