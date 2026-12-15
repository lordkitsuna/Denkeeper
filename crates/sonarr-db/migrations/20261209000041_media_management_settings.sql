-- Upstream's media management options (D54): one row, kept as the API's
-- JSON (camelCase); anything missing reads as upstream's default.
CREATE TABLE media_management_config (
    id       integer PRIMARY KEY CHECK (id = 1),
    settings jsonb NOT NULL DEFAULT '{}'::jsonb CHECK (jsonb_typeof(settings) = 'object')
);
INSERT INTO media_management_config (id) VALUES (1);
