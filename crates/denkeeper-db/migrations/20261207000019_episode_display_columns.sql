-- What every library read needs from an episode, kept on its row (D34,
-- docs/db-performance.md). Reads found each episode's display numbers and
-- file with LATERAL lookups per row: 1.5 s for the whole library's
-- statistics, and no index could serve the Wanted lists or the calendar.
--
-- D14 still holds: an episode has no numbers of its own. The display_*
-- columns copy what the display ordering says, and episode_file_id what the
-- coverage says. Only the triggers below write them, in the same statement
-- as the change, so they can't drift; the application never sets them.

ALTER TABLE episodes
    -- When it airs: the UTC time, else the start of its air date in UTC
    -- (EpisodeView::aired_at, D25).
    ADD COLUMN aired_at timestamptz
        GENERATED ALWAYS AS (coalesce(air_date_utc, air_date::timestamp AT TIME ZONE 'UTC')) STORED,
    -- The display ordering's entry for it (the lowest part when it splits
    -- the episode); NULL when that ordering doesn't number it.
    ADD COLUMN display_season_number integer,
    ADD COLUMN display_episode_number integer,
    -- From an absolute ordering when the series has one, else the display one.
    ADD COLUMN display_absolute_number integer,
    -- The file covering it (the lowest part's when split), if any.
    ADD COLUMN episode_file_id integer;

-- Recomputes the derived columns of `ids`, writing only rows that change.
CREATE FUNCTION episode_display_refresh(ids integer[]) RETURNS void
LANGUAGE sql AS $$
    UPDATE episodes e
    SET display_season_number = d.season_number,
        display_episode_number = d.episode_number,
        display_absolute_number = d.absolute_number,
        episode_file_id = d.episode_file_id
    FROM (
        SELECT x.id, shown.season_number, shown.episode_number,
               coalesce(absolute.absolute_number, shown.absolute_number) AS absolute_number,
               file.episode_file_id
        FROM unnest(ids) AS x (id)
        LEFT JOIN LATERAL (
            SELECT oe.season_number, oe.episode_number, oe.absolute_number
            FROM ordering_entries oe
            JOIN orderings o ON o.id = oe.ordering_id AND o.is_display
            WHERE oe.episode_id = x.id
            ORDER BY oe.part LIMIT 1
        ) shown ON true
        LEFT JOIN LATERAL (
            SELECT oe.absolute_number FROM ordering_entries oe
            JOIN orderings o ON o.id = oe.ordering_id AND o.kind = 'absolute'
            WHERE oe.episode_id = x.id AND oe.absolute_number IS NOT NULL
            ORDER BY o.id, oe.part LIMIT 1
        ) absolute ON true
        LEFT JOIN LATERAL (
            SELECT c.episode_file_id FROM episode_file_coverage c
            WHERE c.episode_id = x.id
            ORDER BY c.part LIMIT 1
        ) file ON true
    ) d
    WHERE e.id = d.id
      AND (e.display_season_number, e.display_episode_number, e.display_absolute_number,
           e.episode_file_id)
          IS DISTINCT FROM (d.season_number, d.episode_number, d.absolute_number, d.episode_file_id);
$$;

-- Statement triggers: one refresh per statement, over the episodes its rows
-- name (transition tables `changed`).
CREATE FUNCTION episode_display_by_episode() RETURNS trigger
LANGUAGE plpgsql AS $$
BEGIN
    PERFORM episode_display_refresh(array(SELECT DISTINCT episode_id FROM changed));
    RETURN NULL;
END;
$$;

-- A display or kind change renumbers every episode of the series.
CREATE FUNCTION episode_display_by_series() RETURNS trigger
LANGUAGE plpgsql AS $$
BEGIN
    PERFORM episode_display_refresh(array(
        SELECT e.id FROM episodes e
        WHERE e.series_id IN (SELECT DISTINCT series_id FROM changed)));
    RETURN NULL;
END;
$$;

CREATE TRIGGER episode_display_entries_insert AFTER INSERT ON ordering_entries
    REFERENCING NEW TABLE AS changed
    FOR EACH STATEMENT EXECUTE FUNCTION episode_display_by_episode();
CREATE TRIGGER episode_display_entries_delete AFTER DELETE ON ordering_entries
    REFERENCING OLD TABLE AS changed
    FOR EACH STATEMENT EXECUTE FUNCTION episode_display_by_episode();
CREATE TRIGGER episode_display_entries_update_old AFTER UPDATE ON ordering_entries
    REFERENCING OLD TABLE AS changed
    FOR EACH STATEMENT EXECUTE FUNCTION episode_display_by_episode();
CREATE TRIGGER episode_display_entries_update_new AFTER UPDATE ON ordering_entries
    REFERENCING NEW TABLE AS changed
    FOR EACH STATEMENT EXECUTE FUNCTION episode_display_by_episode();

CREATE TRIGGER episode_display_coverage_insert AFTER INSERT ON episode_file_coverage
    REFERENCING NEW TABLE AS changed
    FOR EACH STATEMENT EXECUTE FUNCTION episode_display_by_episode();
CREATE TRIGGER episode_display_coverage_delete AFTER DELETE ON episode_file_coverage
    REFERENCING OLD TABLE AS changed
    FOR EACH STATEMENT EXECUTE FUNCTION episode_display_by_episode();
CREATE TRIGGER episode_display_coverage_update_old AFTER UPDATE ON episode_file_coverage
    REFERENCING OLD TABLE AS changed
    FOR EACH STATEMENT EXECUTE FUNCTION episode_display_by_episode();
CREATE TRIGGER episode_display_coverage_update_new AFTER UPDATE ON episode_file_coverage
    REFERENCING NEW TABLE AS changed
    FOR EACH STATEMENT EXECUTE FUNCTION episode_display_by_episode();

-- Inserting or deleting an ordering changes no numbers by itself: its
-- entries come after it, and go with it (the entry triggers see those).
CREATE TRIGGER episode_display_orderings_update AFTER UPDATE ON orderings
    REFERENCING NEW TABLE AS changed
    FOR EACH STATEMENT EXECUTE FUNCTION episode_display_by_series();

SELECT episode_display_refresh(array(SELECT id FROM episodes));

-- A series' episodes in display order (episode lists, statistics).
CREATE INDEX episodes_display
    ON episodes (series_id, display_season_number, display_episode_number);
-- The calendar's window.
CREATE INDEX episodes_aired_at ON episodes (aired_at);
-- Episodes a file holds (episode lists by file, cutoff unmet).
CREATE INDEX episodes_episode_file ON episodes (episode_file_id) WHERE episode_file_id IS NOT NULL;
-- Wanted > Missing: numbered episodes no file holds, by air time.
CREATE INDEX episodes_missing ON episodes (aired_at, id)
    WHERE episode_file_id IS NULL AND display_season_number IS NOT NULL;
