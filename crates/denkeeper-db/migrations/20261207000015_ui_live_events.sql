-- Live updates for the web UI (docs/DECISIONS.md D29): one notification per
-- statement on the `sonarr_ui` channel, naming what changed. Payloads are
-- topic names only (`queue`, `history`, `blocklist`); pages refetch.
CREATE FUNCTION ui_notify() RETURNS trigger
LANGUAGE plpgsql AS $$
BEGIN
    PERFORM pg_notify('sonarr_ui', TG_ARGV[0]);
    RETURN NULL;
END;
$$;

CREATE TRIGGER tracked_downloads_ui_notify
    AFTER INSERT OR UPDATE OR DELETE ON tracked_downloads
    FOR EACH STATEMENT EXECUTE FUNCTION ui_notify('queue');

CREATE TRIGGER history_ui_notify
    AFTER INSERT OR DELETE ON history
    FOR EACH STATEMENT EXECUTE FUNCTION ui_notify('history');

CREATE TRIGGER blocklist_ui_notify
    AFTER INSERT OR DELETE ON blocklist
    FOR EACH STATEMENT EXECUTE FUNCTION ui_notify('blocklist');
