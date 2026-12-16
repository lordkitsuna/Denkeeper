-- Statistics the series list shows, kept per season and per ordering
-- (D34, docs/db-performance.md 10f). Aggregating 198,000 episodes and
-- 396,000 ordering entries on every series list took 400 and 240 ms.
--
-- Only statement triggers write these tables, recomputing the seasons
-- or orderings a statement touched, so they can't drift. Figures that
-- depend on today's date aren't stored; what's stored lets the reader
-- derive them from the few episodes airing today or later
-- (`library_view::season_statistics`).

-- One row per season of a series' display ordering that numbers at
-- least one episode.
CREATE TABLE season_statistics (
    series_id                integer NOT NULL REFERENCES series (id) ON DELETE CASCADE,
    season_number            integer NOT NULL,
    total_episode_count      integer NOT NULL,
    -- Episodes with a file (not files).
    episode_file_count       integer NOT NULL,
    monitored_episode_count  integer NOT NULL,
    -- Bytes, each file once even when it holds several episodes.
    size_on_disk             bigint NOT NULL,
    last_aired               date,
    release_groups           text[] NOT NULL,
    -- Monitored episodes without a file that have an air date: those aired
    -- by today count towards upstream's `episodeCount`.
    monitored_unfiled_dated  integer NOT NULL,
    -- The latest air date of a monitored episode.
    last_monitored_air_date  date,
    PRIMARY KEY (series_id, season_number)
);

CREATE FUNCTION season_statistics_refresh(series_ids integer[], season_numbers integer[])
RETURNS void
LANGUAGE sql AS $$
    DELETE FROM season_statistics st
    USING unnest(series_ids, season_numbers) AS k (series_id, season_number)
    WHERE st.series_id = k.series_id AND st.season_number = k.season_number;

    INSERT INTO season_statistics
    SELECT e.series_id, e.display_season_number,
           count(*),
           count(e.episode_file_id),
           count(*) FILTER (WHERE e.monitored),
           coalesce((SELECT sum(f.size) FROM episode_files f
                     WHERE f.id IN (SELECT x.episode_file_id FROM episodes x
                                    WHERE x.series_id = e.series_id
                                      AND x.display_season_number = e.display_season_number)), 0),
           max(e.air_date),
           coalesce((SELECT array_agg(DISTINCT f.release_group ORDER BY f.release_group)
                     FROM episode_files f
                     WHERE f.release_group IS NOT NULL
                       AND f.id IN (SELECT x.episode_file_id FROM episodes x
                                    WHERE x.series_id = e.series_id
                                      AND x.display_season_number = e.display_season_number)), '{}'),
           count(*) FILTER (WHERE e.monitored AND e.episode_file_id IS NULL AND e.air_date IS NOT NULL),
           max(e.air_date) FILTER (WHERE e.monitored)
    FROM episodes e
    JOIN (SELECT DISTINCT * FROM unnest(series_ids, season_numbers)) AS k (series_id, season_number)
      ON e.series_id = k.series_id AND e.display_season_number = k.season_number
    GROUP BY e.series_id, e.display_season_number;
$$;

-- Episode statements: the seasons of the rows before and after.
CREATE FUNCTION season_statistics_by_old_episodes() RETURNS trigger
LANGUAGE plpgsql AS $$
BEGIN
    PERFORM season_statistics_refresh(array_agg(series_id), array_agg(display_season_number))
    FROM (SELECT DISTINCT series_id, display_season_number FROM old_rows
          WHERE display_season_number IS NOT NULL) k;
    RETURN NULL;
END;
$$;

CREATE FUNCTION season_statistics_by_new_episodes() RETURNS trigger
LANGUAGE plpgsql AS $$
BEGIN
    PERFORM season_statistics_refresh(array_agg(series_id), array_agg(display_season_number))
    FROM (SELECT DISTINCT series_id, display_season_number FROM new_rows
          WHERE display_season_number IS NOT NULL) k;
    RETURN NULL;
END;
$$;

-- A file's size or release group: the seasons of the episodes it holds.
CREATE FUNCTION season_statistics_by_files() RETURNS trigger
LANGUAGE plpgsql AS $$
BEGIN
    PERFORM season_statistics_refresh(array_agg(series_id), array_agg(display_season_number))
    FROM (SELECT DISTINCT e.series_id, e.display_season_number FROM episodes e
          WHERE e.episode_file_id IN (SELECT id FROM new_rows)
            AND e.display_season_number IS NOT NULL) k;
    RETURN NULL;
END;
$$;

CREATE TRIGGER season_statistics_episodes_insert AFTER INSERT ON episodes
    REFERENCING NEW TABLE AS new_rows
    FOR EACH STATEMENT EXECUTE FUNCTION season_statistics_by_new_episodes();
CREATE TRIGGER season_statistics_episodes_delete AFTER DELETE ON episodes
    REFERENCING OLD TABLE AS old_rows
    FOR EACH STATEMENT EXECUTE FUNCTION season_statistics_by_old_episodes();
CREATE TRIGGER season_statistics_episodes_update_old AFTER UPDATE ON episodes
    REFERENCING OLD TABLE AS old_rows
    FOR EACH STATEMENT EXECUTE FUNCTION season_statistics_by_old_episodes();
CREATE TRIGGER season_statistics_episodes_update_new AFTER UPDATE ON episodes
    REFERENCING NEW TABLE AS new_rows
    FOR EACH STATEMENT EXECUTE FUNCTION season_statistics_by_new_episodes();
CREATE TRIGGER season_statistics_files_update AFTER UPDATE ON episode_files
    REFERENCING NEW TABLE AS new_rows
    FOR EACH STATEMENT EXECUTE FUNCTION season_statistics_by_files();

-- Per ordering: the seasons it numbers and how many episodes (API v5's
-- `seasonTypes`). One row per ordering with entries.
CREATE TABLE ordering_statistics (
    ordering_id    integer PRIMARY KEY REFERENCES orderings (id) ON DELETE CASCADE,
    season_numbers integer[] NOT NULL,
    episode_count  integer NOT NULL
);

CREATE FUNCTION ordering_statistics_refresh(ordering_ids integer[]) RETURNS void
LANGUAGE sql AS $$
    DELETE FROM ordering_statistics WHERE ordering_id = ANY(ordering_ids);
    INSERT INTO ordering_statistics (ordering_id, season_numbers, episode_count)
    SELECT oe.ordering_id,
           array_agg(DISTINCT oe.season_number ORDER BY oe.season_number),
           count(DISTINCT oe.episode_id)
    FROM ordering_entries oe
    -- An ordering deleted in the same statement has no row to refer to.
    WHERE oe.ordering_id = ANY(ordering_ids)
      AND EXISTS (SELECT 1 FROM orderings o WHERE o.id = oe.ordering_id)
    GROUP BY oe.ordering_id;
$$;

CREATE FUNCTION ordering_statistics_by_entries() RETURNS trigger
LANGUAGE plpgsql AS $$
BEGIN
    PERFORM ordering_statistics_refresh(array(SELECT DISTINCT ordering_id FROM changed));
    RETURN NULL;
END;
$$;

CREATE TRIGGER ordering_statistics_entries_insert AFTER INSERT ON ordering_entries
    REFERENCING NEW TABLE AS changed
    FOR EACH STATEMENT EXECUTE FUNCTION ordering_statistics_by_entries();
CREATE TRIGGER ordering_statistics_entries_delete AFTER DELETE ON ordering_entries
    REFERENCING OLD TABLE AS changed
    FOR EACH STATEMENT EXECUTE FUNCTION ordering_statistics_by_entries();
CREATE TRIGGER ordering_statistics_entries_update_old AFTER UPDATE ON ordering_entries
    REFERENCING OLD TABLE AS changed
    FOR EACH STATEMENT EXECUTE FUNCTION ordering_statistics_by_entries();
CREATE TRIGGER ordering_statistics_entries_update_new AFTER UPDATE ON ordering_entries
    REFERENCING NEW TABLE AS changed
    FOR EACH STATEMENT EXECUTE FUNCTION ordering_statistics_by_entries();

-- Fill both from what's there.
SELECT season_statistics_refresh(array_agg(series_id), array_agg(display_season_number))
FROM (SELECT DISTINCT series_id, display_season_number FROM episodes
      WHERE display_season_number IS NOT NULL) k;
SELECT ordering_statistics_refresh(array(SELECT id FROM orderings));

-- Episodes airing today or later: the date-dependent statistics read
-- only these.
CREATE INDEX episodes_air_date ON episodes (air_date);
