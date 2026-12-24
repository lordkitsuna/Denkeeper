-- The stalled download clock (D187), counting only time a download could
-- move (D192): a download the client holds on purpose (stopped, or
-- checking its data: Transmission reports both as downloading, as
-- upstream reads them) is never stalled, and the clock starts over when
-- it is let go, or when a gone download comes back.

ALTER TABLE tracked_downloads ADD COLUMN client_on_hold boolean NOT NULL DEFAULT false;

CREATE OR REPLACE FUNCTION tracked_download_progress() RETURNS trigger
LANGUAGE plpgsql AS $$
BEGIN
    IF NEW.remaining_size IS DISTINCT FROM OLD.remaining_size
       OR NEW.client_status IS DISTINCT FROM OLD.client_status
       OR NEW.client_on_hold IS DISTINCT FROM OLD.client_on_hold
       OR (OLD.gone_at IS NOT NULL AND NEW.gone_at IS NULL) THEN
        NEW.progress_at := now();
    END IF;
    RETURN NEW;
END;
$$;

DROP TRIGGER tracked_download_progress ON tracked_downloads;
CREATE TRIGGER tracked_download_progress
    BEFORE UPDATE OF remaining_size, client_status, client_on_hold, gone_at ON tracked_downloads
    FOR EACH ROW EXECUTE FUNCTION tracked_download_progress();
