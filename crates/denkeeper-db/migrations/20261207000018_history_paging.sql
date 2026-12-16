-- History pages sort by (date, id), newest or oldest first, optionally
-- filtered by event type or series (D34, docs/db-performance.md). These
-- indexes give each of those an ordered walk with no sort, in both
-- directions; the old ones lacked the id tiebreak or the event type.

DROP INDEX history_date;
DROP INDEX history_series_date;
CREATE INDEX history_date ON history (date, id);
CREATE INDEX history_series_date ON history (series_id, date, id);
CREATE INDEX history_event_date ON history (event_type, date, id);

-- Every history page reports the total, and counting a million rows takes
-- 50 ms. Rows per event type are kept here instead, in step with history
-- by statement triggers in the same transaction (D34: a copy only the
-- database maintains). Pages filtered by series, episode or download still
-- count with their indexes; those sets are small.
CREATE TABLE history_counts (
    event_type text PRIMARY KEY,
    count      bigint NOT NULL CHECK (count >= 0)
);
INSERT INTO history_counts (event_type, count)
SELECT event_type, count(*) FROM history GROUP BY event_type;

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
-- An update moves rows between event types: remove the old, add the new.
CREATE TRIGGER history_counts_update_old AFTER UPDATE ON history
    REFERENCING OLD TABLE AS removed
    FOR EACH STATEMENT EXECUTE FUNCTION history_counts_remove();
CREATE TRIGGER history_counts_update_new AFTER UPDATE ON history
    REFERENCING NEW TABLE AS added
    FOR EACH STATEMENT EXECUTE FUNCTION history_counts_add();
CREATE TRIGGER history_counts_truncate AFTER TRUNCATE ON history
    FOR EACH STATEMENT EXECUTE FUNCTION history_counts_clear();
