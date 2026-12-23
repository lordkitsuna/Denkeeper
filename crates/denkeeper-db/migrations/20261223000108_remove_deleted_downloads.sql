-- Removing a deleted series', movie's or artist's downloads from the
-- client (D188); on unless the user turns it off.
ALTER TABLE download_client_config
    ADD COLUMN remove_deleted_downloads boolean NOT NULL DEFAULT true;
