-- Stalled downloads (D187): when a tracked download last moved, and how
-- long one may stand still before it is failed (0: never, the default).

ALTER TABLE tracked_downloads ADD COLUMN progress_at timestamptz NOT NULL DEFAULT now();

-- A download moves when what's left of it, or the client's status of
-- it, changes; a poll writing the same values leaves the time alone.
CREATE FUNCTION tracked_download_progress() RETURNS trigger
LANGUAGE plpgsql AS $$
BEGIN
    IF NEW.remaining_size IS DISTINCT FROM OLD.remaining_size
       OR NEW.client_status IS DISTINCT FROM OLD.client_status THEN
        NEW.progress_at := now();
    END IF;
    RETURN NEW;
END;
$$;

CREATE TRIGGER tracked_download_progress
    BEFORE UPDATE OF remaining_size, client_status ON tracked_downloads
    FOR EACH ROW EXECUTE FUNCTION tracked_download_progress();

ALTER TABLE download_client_config
    ADD COLUMN stalled_download_minutes integer NOT NULL DEFAULT 0
        CHECK (stalled_download_minutes BETWEEN 0 AND 10080);
