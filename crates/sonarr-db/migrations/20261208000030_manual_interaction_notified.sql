-- Upstream's `HasNotifiedManualInteractionRequired`: a blocked download is
-- announced once. Kept here so a restart doesn't announce it again.
ALTER TABLE tracked_downloads
    ADD COLUMN manual_interaction_notified boolean NOT NULL DEFAULT false;
