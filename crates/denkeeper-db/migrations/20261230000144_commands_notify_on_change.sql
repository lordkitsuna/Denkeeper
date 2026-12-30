-- The audit's P5 (D236): `commands_ui_notify` fired once per statement,
-- rows or none, so the five-second lease recovery's empty UPDATE and
-- every worker heartbeat (only `lease_expires_at` moves) sent a
-- `commands` notification, and every open page refetched its activity
-- every few seconds. Now an insert notifies when it added a row, and an
-- update only when a row changed more than its lease time.
DROP TRIGGER commands_ui_notify ON commands;

CREATE FUNCTION commands_ui_notify_added() RETURNS trigger
    LANGUAGE plpgsql
    AS $$
BEGIN
    IF EXISTS (SELECT 1 FROM added) THEN
        PERFORM pg_notify('sonarr_ui', 'commands');
    END IF;
    RETURN NULL;
END;
$$;

CREATE FUNCTION commands_ui_notify_changed() RETURNS trigger
    LANGUAGE plpgsql
    AS $$
BEGIN
    IF EXISTS (
        SELECT 1
        FROM changed_after a
        JOIN changed_before b ON b.id = a.id
        WHERE to_jsonb(a) - 'lease_expires_at' IS DISTINCT FROM to_jsonb(b) - 'lease_expires_at'
    ) THEN
        PERFORM pg_notify('sonarr_ui', 'commands');
    END IF;
    RETURN NULL;
END;
$$;

CREATE TRIGGER commands_ui_notify_insert
    AFTER INSERT ON commands
    REFERENCING NEW TABLE AS added
    FOR EACH STATEMENT EXECUTE FUNCTION commands_ui_notify_added();

CREATE TRIGGER commands_ui_notify_update
    AFTER UPDATE ON commands
    REFERENCING OLD TABLE AS changed_before NEW TABLE AS changed_after
    FOR EACH STATEMENT EXECUTE FUNCTION commands_ui_notify_changed();
