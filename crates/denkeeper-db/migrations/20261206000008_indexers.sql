-- Indexers (docs/DECISIONS.md D23): provider rows like download_clients.

CREATE TABLE indexers (
    id                                       integer GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    name                                     text NOT NULL CHECK (name <> ''),
    -- Upstream's class name (`Torznab`) and settings contract.
    implementation                           text NOT NULL CHECK (implementation <> ''),
    config_contract                          text NOT NULL,
    settings                                 jsonb NOT NULL DEFAULT '{}'::jsonb
                                             CHECK (jsonb_typeof(settings) = 'object'),
    enable_rss                               boolean NOT NULL DEFAULT false,
    enable_automatic_search                  boolean NOT NULL DEFAULT false,
    enable_interactive_search                boolean NOT NULL DEFAULT false,
    protocol                                 text NOT NULL CHECK (protocol IN ('usenet', 'torrent')),
    priority                                 integer NOT NULL DEFAULT 25 CHECK (priority BETWEEN 1 AND 50),
    -- Days; 0 means no limit.
    season_search_maximum_single_episode_age integer NOT NULL DEFAULT 0
                                             CHECK (season_search_maximum_single_episode_age >= 0),
    -- The client its grabs go to; NULL for any (upstream's 0).
    download_client_id                       integer REFERENCES download_clients (id) ON DELETE SET NULL
);
-- Upstream: names are unique, ignoring case.
CREATE UNIQUE INDEX indexers_name_unique ON indexers (lower(name));

CREATE TABLE indexer_tags (
    indexer_id integer NOT NULL REFERENCES indexers (id) ON DELETE CASCADE,
    tag_id     integer NOT NULL REFERENCES tags (id),
    PRIMARY KEY (indexer_id, tag_id)
);
