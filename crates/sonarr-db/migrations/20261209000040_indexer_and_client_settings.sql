-- Upstream's indexer and download client options (`ConfigService`;
-- D53), one row each, with upstream's defaults.
CREATE TABLE indexer_config (
    id                integer PRIMARY KEY CHECK (id = 1),
    -- Minutes; usenet only; 0 for none.
    minimum_age       integer NOT NULL DEFAULT 0 CHECK (minimum_age >= 0),
    -- Days; usenet only; 0 for no limit.
    retention         integer NOT NULL DEFAULT 0 CHECK (retention >= 0),
    -- MB; 0 for no limit.
    maximum_size      integer NOT NULL DEFAULT 0 CHECK (maximum_size >= 0),
    -- Minutes; 0 turns RSS sync off, else 10 to 120.
    rss_sync_interval integer NOT NULL DEFAULT 15
                      CHECK (rss_sync_interval = 0 OR rss_sync_interval BETWEEN 10 AND 120)
);
INSERT INTO indexer_config (id) VALUES (1);

CREATE TABLE download_client_config (
    id                                 integer PRIMARY KEY CHECK (id = 1),
    -- Upstream's `|`-separated folder names that a client is still writing.
    download_client_working_folders    text NOT NULL DEFAULT '_UNPACK_|_FAILED_',
    enable_completed_download_handling boolean NOT NULL DEFAULT true,
    auto_redownload_failed             boolean NOT NULL DEFAULT true,
    auto_redownload_failed_from_interactive_search boolean NOT NULL DEFAULT true
);
INSERT INTO download_client_config (id) VALUES (1);
