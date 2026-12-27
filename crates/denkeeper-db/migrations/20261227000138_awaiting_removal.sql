-- Downloads waiting for removal (Denkeeper's `awaitingRemoval`): nothing
-- of the download was imported because none of its files was an upgrade.
-- Upstream marks such a download imported and its client removes it,
-- with its data, even a user's interactive grab or a torrent still
-- seeding for a private tracker. Here it waits in the client until the
-- user imports it anyway or removes it, now or later.

ALTER TABLE tracked_downloads DROP CONSTRAINT tracked_downloads_state_check;
ALTER TABLE tracked_downloads ADD CONSTRAINT tracked_downloads_state_check CHECK (state IN (
    'downloading', 'importBlocked', 'importPending', 'importing', 'imported', 'importFailed',
    'failedPending', 'failed', 'ignored', 'awaitingRemoval'));

ALTER TABLE tracked_downloads
    -- Since when it waits: set when it starts waiting, cleared when it
    -- stops (the trigger below).
    ADD COLUMN awaiting_since timestamptz,
    -- The later removal the user (or the setting below) chose: once the
    -- client's seed goal is met, or from `remove_after` on. None: it
    -- waits until the user acts.
    ADD COLUMN remove_when text,
    ADD COLUMN remove_after timestamptz,
    ADD CONSTRAINT tracked_downloads_awaiting_since
        CHECK ((state = 'awaitingRemoval') = (awaiting_since IS NOT NULL)),
    ADD CONSTRAINT tracked_downloads_remove_later CHECK (
        (remove_when IS NULL AND remove_after IS NULL)
        OR (state = 'awaitingRemoval'
            AND ((remove_when = 'seedGoal' AND remove_after IS NULL)
                 OR (remove_when = 'date' AND remove_after IS NOT NULL))));

-- The waiting columns follow the state, whichever statement changes it
-- (the import, a queue action, a grab of the same download starting it
-- over, a manual import): set on the way in, cleared on the way out.
CREATE FUNCTION tracked_download_awaiting() RETURNS trigger
LANGUAGE plpgsql AS $$
BEGIN
    IF NEW.state = 'awaitingRemoval' THEN
        IF TG_OP = 'INSERT' OR OLD.state IS DISTINCT FROM 'awaitingRemoval'
           OR NEW.awaiting_since IS NULL THEN
            NEW.awaiting_since := now();
        END IF;
    ELSE
        NEW.awaiting_since := NULL;
        NEW.remove_when := NULL;
        NEW.remove_after := NULL;
    END IF;
    RETURN NEW;
END;
$$;

CREATE TRIGGER tracked_download_awaiting
    BEFORE INSERT OR UPDATE OF state, awaiting_since, remove_when, remove_after
    ON tracked_downloads
    FOR EACH ROW EXECUTE FUNCTION tracked_download_awaiting();

-- Settings > Download Clients > Options (Denkeeper's own, beside Sonarr's
-- resource): a download that starts waiting is removed once its client's
-- seed goal is met. Off, it waits until the user acts.
ALTER TABLE download_client_config
    ADD COLUMN remove_awaiting_on_seed_goal boolean NOT NULL DEFAULT false;
