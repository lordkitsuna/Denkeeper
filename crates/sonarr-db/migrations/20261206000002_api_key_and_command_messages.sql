-- API v5 groundwork (docs/DECISIONS.md D11, D12).

-- Sonarr's `Command.SuppressMessages`: set when an API client queues a command
-- without asking for progress updates. Shown in the command's `body`.
ALTER TABLE commands
    ADD COLUMN suppress_messages boolean NOT NULL DEFAULT false;

-- Settings Sonarr keeps in config.xml. One row, created on first start.
CREATE TABLE host_settings (
    id      smallint PRIMARY KEY DEFAULT 1 CHECK (id = 1),
    -- Generated like Sonarr's (32 lowercase hex characters); any non-blank
    -- value without whitespace is accepted.
    api_key text NOT NULL CHECK (api_key <> '' AND api_key !~ '\s')
);
