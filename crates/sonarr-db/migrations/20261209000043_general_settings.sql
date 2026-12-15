-- The general settings sonarr-rs keeps for clients without acting on them
-- (instance name, application URL, proxy, certificate validation; D56),
-- as the API's JSON. Listening, the URL base, trusted networks and the log
-- level live in the config file; sign-in in host_settings.
CREATE TABLE general_config (
    id       integer PRIMARY KEY CHECK (id = 1),
    settings jsonb NOT NULL DEFAULT '{}'::jsonb CHECK (jsonb_typeof(settings) = 'object')
);
INSERT INTO general_config (id) VALUES (1);
