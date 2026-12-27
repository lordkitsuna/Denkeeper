-- The archive move (migration 24, locked since 136) keeps an open grab:
-- a `grabbed` row with a download id that no later import, failure or
-- ignore of that download id follows in recent history.
--
-- A download whose tracked row went with a deleted client is rebuilt by
-- the next poll from its grab and what followed it (D205, D206), reading
-- recent history only. A move running between the client's deletion and
-- that poll found the grab untracked and archived it, so the rebuild
-- missed it. An open grab is one history says nothing more about: a
-- download still in a client, or one removed there before any outcome.
-- "Later" is by (date, id), as the rebuild reads it, so a download
-- grabbed again after an outcome keeps its new grab. One outcome of any
-- episode closes a show's download: a partly imported one is archived
-- with its imports, as before, rather than keeping its grabs and imports
-- in recent history for good.
--
-- A tracked download's imports, failures and ignores now stay with its
-- grabs. Before, they were archived while its grabs stayed, and once its
-- tracked row went (removed from the client, a deleted client) its grabs
-- would have read as open and never been archived; the rebuild needs them
-- too. Rows archived before this aren't brought back.
--
-- Both checks use `history_download_id` and `tracked_downloads_download_id`:
-- a download id has a handful of rows.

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
          AND NOT (h.download_id IS NOT NULL
                   AND h.event_type IN ('grabbed', 'downloadFolderImported', 'downloadFailed',
                                        'downloadIgnored')
                   AND EXISTS (SELECT 1 FROM tracked_downloads t
                               WHERE t.download_id = h.download_id))
          AND NOT (h.event_type = 'grabbed' AND h.download_id IS NOT NULL
                   AND NOT EXISTS (SELECT 1 FROM history o
                                   WHERE o.download_id = h.download_id
                                     AND o.event_type IN ('downloadFolderImported',
                                                          'downloadFailed', 'downloadIgnored')
                                     AND (o.date, o.id) > (h.date, h.id)))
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
