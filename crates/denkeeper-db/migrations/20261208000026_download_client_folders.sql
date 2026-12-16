-- What the download poll last learnt about a client's folders (D15, D36):
-- {"completed", "incomplete", "foreign": [names]}, for the health checks,
-- which read stored state rather than asking the client.
ALTER TABLE download_clients
    ADD COLUMN folders            jsonb CHECK (jsonb_typeof(folders) = 'object'),
    ADD COLUMN folders_checked_at timestamptz;
