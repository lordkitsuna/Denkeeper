-- Upstream's `MarkItemAsImported` (the client's post-import category) runs
-- once per finished import, on `DownloadCompletedEvent`. Kept here so a
-- later poll, or a restart, doesn't mark the download again. Downloads
-- imported before this were never marked and stay as they are.
ALTER TABLE tracked_downloads
    ADD COLUMN client_marked_imported boolean NOT NULL DEFAULT false;

UPDATE tracked_downloads SET client_marked_imported = true WHERE state = 'imported';
