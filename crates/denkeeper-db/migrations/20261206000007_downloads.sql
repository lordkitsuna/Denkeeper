-- Download clients, tracked downloads and the scheduler (docs/DECISIONS.md
-- D8, D22). Enum-like columns hold the API v5 strings (D9).

CREATE TABLE download_clients (
    id                          integer GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    name                        text NOT NULL CHECK (name <> ''),
    -- Upstream's class name (`Transmission`) and settings contract.
    implementation              text NOT NULL CHECK (implementation <> ''),
    config_contract             text NOT NULL,
    -- Field values keyed by upstream's field names.
    settings                    jsonb NOT NULL DEFAULT '{}'::jsonb
                                CHECK (jsonb_typeof(settings) = 'object'),
    enable                      boolean NOT NULL DEFAULT true,
    protocol                    text NOT NULL CHECK (protocol IN ('usenet', 'torrent')),
    priority                    integer NOT NULL DEFAULT 1 CHECK (priority BETWEEN 1 AND 50),
    remove_completed_downloads  boolean NOT NULL DEFAULT true,
    remove_failed_downloads     boolean NOT NULL DEFAULT true,
    -- The last poll: when it ran and, if it failed, why.
    polled_at                   timestamptz,
    poll_error                  text
);
-- Upstream: names are unique, ignoring case.
CREATE UNIQUE INDEX download_clients_name_unique ON download_clients (lower(name));

CREATE TABLE download_client_tags (
    download_client_id integer NOT NULL REFERENCES download_clients (id) ON DELETE CASCADE,
    tag_id             integer NOT NULL REFERENCES tags (id),
    PRIMARY KEY (download_client_id, tag_id)
);

-- One row per download a client holds for sonarr-rs. Rows outlive the
-- download (`gone_at`) for history and folder cleanup (D15).
CREATE TABLE tracked_downloads (
    id                        integer GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    download_client_id        integer NOT NULL REFERENCES download_clients (id) ON DELETE CASCADE,
    -- The client's id; for torrents the info hash in upper case.
    download_id               text NOT NULL CHECK (download_id <> ''),
    protocol                  text NOT NULL CHECK (protocol IN ('usenet', 'torrent')),
    -- The client's view, refreshed on every poll.
    title                     text NOT NULL,
    category                  text,
    output_path               text NOT NULL,
    total_size                bigint NOT NULL,
    remaining_size            bigint NOT NULL,
    remaining_ms              bigint CHECK (remaining_ms >= 0),
    seed_ratio                double precision,
    client_status             text NOT NULL
                              CHECK (client_status IN ('queued', 'paused', 'downloading',
                                                       'completed', 'failed', 'warning')),
    client_message            text,
    can_be_removed            boolean NOT NULL DEFAULT false,
    can_move_files            boolean NOT NULL DEFAULT false,
    has_post_import_category  boolean NOT NULL DEFAULT false,
    -- sonarr-rs' view.
    state                     text NOT NULL DEFAULT 'downloading'
                              CHECK (state IN ('downloading', 'importBlocked', 'importPending',
                                               'importing', 'imported', 'failedPending',
                                               'failed', 'ignored')),
    status                    text NOT NULL DEFAULT 'ok'
                              CHECK (status IN ('ok', 'warning', 'error')),
    -- Upstream's `TrackedDownloadStatusMessage` list: [{title, messages}].
    status_messages           jsonb NOT NULL DEFAULT '[]'::jsonb
                              CHECK (jsonb_typeof(status_messages) = 'array'),
    -- What the title matched (D21); the title the match was made from, so a
    -- changed title is matched again.
    series_id                 integer REFERENCES series (id) ON DELETE SET NULL,
    matched_title             text,
    match_ambiguous           boolean NOT NULL DEFAULT false,
    -- When it was grabbed, and from which indexer (grabbing arrives in 7c).
    added                     timestamptz,
    indexer                   text,
    first_seen                timestamptz NOT NULL DEFAULT now(),
    last_seen                 timestamptz NOT NULL DEFAULT now(),
    -- When the client stopped listing it.
    gone_at                   timestamptz,
    UNIQUE (download_client_id, download_id)
);
CREATE INDEX tracked_downloads_series ON tracked_downloads (series_id);

-- The episodes a tracked download holds, in release order.
CREATE TABLE tracked_download_episodes (
    tracked_download_id integer NOT NULL REFERENCES tracked_downloads (id) ON DELETE CASCADE,
    episode_id          integer NOT NULL REFERENCES episodes (id) ON DELETE CASCADE,
    position            integer NOT NULL,
    PRIMARY KEY (tracked_download_id, episode_id)
);
CREATE INDEX tracked_download_episodes_episode ON tracked_download_episodes (episode_id);

-- Upstream's scheduled tasks: commands pushed on an interval.
CREATE TABLE scheduled_tasks (
    name             text PRIMARY KEY,
    interval_minutes integer NOT NULL CHECK (interval_minutes > 0),
    last_execution   timestamptz,
    last_start       timestamptz
);
