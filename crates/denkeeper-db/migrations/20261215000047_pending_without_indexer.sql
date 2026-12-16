-- A pushed release may name no indexer Sonarr knows (upstream keeps
-- IndexerId 0), and is held like any other when a delay keeps it back
-- (D76).
ALTER TABLE pending_releases ALTER COLUMN indexer_id DROP NOT NULL;
