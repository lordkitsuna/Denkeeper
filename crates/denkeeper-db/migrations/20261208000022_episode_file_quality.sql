-- The covering file's quality id on the episode row too, so Wanted >
-- Cutoff Unmet counts from episodes alone instead of joining every file
-- (D34, docs/db-performance.md 10g). Kept like the other derived columns
-- of migration 19: only episode_display_refresh writes it, now also when a
-- file's quality changes.

ALTER TABLE episodes ADD COLUMN episode_file_quality_id integer;

CREATE OR REPLACE FUNCTION episode_display_refresh(ids integer[]) RETURNS void
LANGUAGE sql AS $$
    UPDATE episodes e
    SET display_season_number = d.season_number,
        display_episode_number = d.episode_number,
        display_absolute_number = d.absolute_number,
        episode_file_id = d.episode_file_id,
        episode_file_quality_id = d.quality_id
    FROM (
        SELECT x.id, shown.season_number, shown.episode_number,
               coalesce(absolute.absolute_number, shown.absolute_number) AS absolute_number,
               file.episode_file_id, f.quality_id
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
        LEFT JOIN episode_files f ON f.id = file.episode_file_id
    ) d
    WHERE e.id = d.id
      AND (e.display_season_number, e.display_episode_number, e.display_absolute_number,
           e.episode_file_id, e.episode_file_quality_id)
          IS DISTINCT FROM (d.season_number, d.episode_number, d.absolute_number,
                            d.episode_file_id, d.quality_id);
$$;

-- A file's quality changing: the episodes it holds.
CREATE FUNCTION episode_display_by_files() RETURNS trigger
LANGUAGE plpgsql AS $$
BEGIN
    PERFORM episode_display_refresh(array(
        SELECT c.episode_id FROM episode_file_coverage c
        WHERE c.episode_file_id IN (SELECT id FROM changed)));
    RETURN NULL;
END;
$$;

CREATE TRIGGER episode_display_files_update AFTER UPDATE ON episode_files
    REFERENCING NEW TABLE AS changed
    FOR EACH STATEMENT EXECUTE FUNCTION episode_display_by_files();

SELECT episode_display_refresh(array(SELECT id FROM episodes WHERE episode_file_id IS NOT NULL));

-- Cutoff Unmet: episodes by file quality.
DROP INDEX episodes_with_file;
CREATE INDEX episodes_file_quality ON episodes (episode_file_quality_id, aired_at, id)
    WHERE episode_file_quality_id IS NOT NULL AND display_season_number IS NOT NULL;
