-- Upstream's UI options (D55): one row, the API's JSON (camelCase);
-- missing keys read as upstream's defaults.
CREATE TABLE ui_config (
    id       integer PRIMARY KEY CHECK (id = 1),
    settings jsonb NOT NULL DEFAULT '{}'::jsonb CHECK (jsonb_typeof(settings) = 'object')
);
INSERT INTO ui_config (id) VALUES (1);
