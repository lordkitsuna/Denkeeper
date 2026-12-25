-- A second, limited API key (D199): it reads the library and queues
-- searches, for a media server such as Foxden. NULL until the user makes
-- one on Settings > General.
ALTER TABLE host_settings
    ADD COLUMN limited_api_key text
        CHECK (limited_api_key <> '' AND limited_api_key !~ '\s'
               AND limited_api_key <> api_key);
