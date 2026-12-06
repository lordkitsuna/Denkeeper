# Plan

Roadmap in steps. Only the current step is detailed; later steps get detailed
when they start. Decisions behind this plan: `docs/DECISIONS.md`.

Planned crates (create each when its step starts):
- `sonarr-server`: binary; config, listeners, routing, API v5 handlers, UI pages.
- `sonarr-db`: sqlx pool, migrations, queries, job queue.
- `sonarr-core`: domain types and state machines (series, episodes, files,
  downloads, commands).
- `sonarr-api`: v5 DTOs matching `openapi.json`, conversions to and from core.
- `sonarr-parser`: release and file name parsing.
- Later: `sonarr-indexers`, `sonarr-download-clients`, `sonarr-metadata`,
  `sonarr-import`, `sonarr-notifications`, `sonarr-ui`.

## Step 0: bootstrap (done)
License, docs, workspace skeleton, CI.

## Step 1: server shell (done)
Goal: a `sonarr-rs` binary that serves `GET /ping` on a Unix socket and/or TCP,
shuts down cleanly, and has an nginx example config.
- Config: file plus environment overrides (socket path, socket mode/group, TCP
  bind address, URL base, trusted proxies, log level).
- Unix socket listener: remove a stale socket file at start only if nothing is
  listening on it; set the file mode; remove it at shutdown.
- TCP listener: HTTP/1.1; optional, and on by default only when no socket is set.
- Both listeners share one axum `Router`.
- `X-Forwarded-For`/`-Proto`/`-Host` honoured only from trusted sources
  (connections on the socket count as trusted).
- URL base support (Sonarr's `UrlBase`), since nginx may serve under a sub-path.
- Graceful shutdown on SIGINT/SIGTERM.
- `tracing` logging.
- `GET /ping` returns what Sonarr v5 returns (check `openapi.json` and the
  upstream controller).
- `docs/nginx.example.conf`: socket upstream, TCP fallback upstream, sub-path,
  `X-Accel-Buffering` for later SSE.
Tests: config parsing, socket lifecycle (stale file, permissions), ping over
socket and over TCP, forwarded-header trust rules.

## Step 2: database foundation (done)
Goal: sonarr-rs connects to PostgreSQL 19, migrates, and runs commands from a
persistent queue that survives restarts (D6). `/ping` reflects database health.
- New crate `sonarr-db`: sqlx 0.9 (tokio, rustls, postgres, macros, migrate,
  json, chrono, uuid), queries checked at compile time, offline data in `.sqlx/`.
- `Database::connect`: retries until reachable or shutdown, refuses servers
  older than 19 (D3), runs embedded migrations.
- `commands` table mirroring Sonarr's `CommandModel` plus queue columns:
  flags `requires_disk_access`/`is_exclusive`/`is_long_running`, `attempts`,
  `max_attempts`, `lease_owner`, `lease_expires_at`. Status, trigger, result as
  text with CHECK constraints using the v5 enum strings.
- Duplicate guard: unique partial index on `(name, md5(body::text))` while
  queued or started; pushing a duplicate returns the existing command
  (Sonarr's `Push`, without its comparer bug, see FINDINGS.md).
- Claim: one transaction holding an advisory lock, applying Sonarr's
  exclusivity rules (`CommandQueue.TryGet`), ordered by priority then queue time.
- Lease with heartbeat; expired leases are requeued while `attempts <
  max_attempts`, otherwise `orphaned`. Clean shutdown waits a grace period,
  then puts unfinished commands back to `queued` without using an attempt.
- `NOTIFY sonarr_commands` from a trigger on insert and status change; the
  worker `LISTEN`s and also polls as a fallback.
- Cancel (queued only), trim (ended more than a day ago, like Sonarr).
- Worker: registry of command definitions (name, flags, handler), names matched
  case-insensitively, a concurrency limit, unknown names fail the command.
- Server: `[database]` config (`url` secret, from `SONARR_RS_DATABASE_URL`,
  never logged), `/ping` runs `SELECT 1` cached 5 s and returns 500
  `{"status":"Error"}` when it fails.
- Tests: unit tests in the regular suite; database tests behind the
  `db-tests` feature, run against a throwaway PG19 with `DATABASE_URL`.
  CI gets a database job.

## Step 3: API v5 contract harness (done)
Goal: `/api/v5` exists with Sonarr's auth, JSON conventions and error shape,
checked against Sonarr's own spec, and the command endpoints work on the
persistent queue. Decisions: D11 (API key), D12 (API conventions).
- New crate `sonarr-api`:
  - `openapi/v5.json`: Sonarr's spec, vendored at the reference commit.
  - `json`: Sonarr's JSON rules. Output: camelCase, enums as camelCase
    strings, `null` fields omitted (STJson `WhenWritingNull`). Input: property
    names and enum values matched case-insensitively (STJson
    `PropertyNameCaseInsensitive`, `JsonStringEnumConverter`), through a wrapper
    deserializer so every DTO gets it without per-type code.
  - `error`: `ErrorModel` `{message, description?, content?}`, never a stack
    trace; 400 validation responses as a `ValidationFailure` array.
  - `command`: `CommandResource` and the mapping from `Command`.
- API key (D11): generated on first start (32 lowercase hex, like Sonarr's
  `Guid.ToString("N")`) and stored in a new single-row `host_settings` table;
  `SONARR_RS_API_KEY` / `[auth] api_key` override it. Checked from the `apikey`
  query parameter, then `X-Api-Key`, then `Authorization: Bearer`, in constant
  time; failure is an empty 401. All of `/api` requires it for now; the
  "disabled for local addresses" option arrives with UI auth.
- Routes: `GET /api` (`{"current":"v5","deprecated":[]}`), and
  `GET/POST /api/v5/command`, `GET/DELETE /api/v5/command/{id}`:
  - POST: name required (400 validation array), unknown name 400, the rest
    of the body kept as the command's arguments, `Priority` from the body,
    trigger `manual`, `sendUpdatesToClient` forced on with
    `suppressMessages` = the client's value negated (as upstream), real
    `User-Agent` recorded; 201 with the resource and a `Location` header.
  - GET list: queued and started commands plus those ended in the last
    5 minutes (upstream's in-memory window); started first, then by status,
    then priority (high first).
  - DELETE: 204; 409 when not queued; 404 when unknown (upstream: 409).
- Contract tests: every implemented route and method must exist in the spec,
  and each response body is validated against the spec's response schema
  (JSON Schema; OpenAPI `nullable` translated). `Command.additionalProperties`
  is relaxed, since real command bodies carry command-specific fields the
  spec doesn't list.
- Database tests for the endpoints run under `sonarr-server`'s `db-tests`
  feature in the CI database job.

## Step 4: library schema (done)
Goal: the tables for series, episodes, orderings and files, built for D13 and
D14, with the integrity rules in the schema, and the queries the API will need
(episodes with their display numbering). No metadata client yet.
- `tags`, `root_folders`, `series` (Sonarr's `Series` fields that are ours to
  keep: path, root folder, monitoring, series type, season folders, quality
  profile id; metadata fields cached from the provider), `series_tags`,
  `series_external_ids` (provider, id; one TMDB/TVDB/IMDb id can't belong to two
  series), `alternate_titles`.
- `episodes`: content with no numbers (title, overview, air dates, runtime,
  finale type, monitored, last search), `episode_external_ids`.
- `orderings` (per series: provider, kind such as aired/dvd/absolute/group/scene,
  provider reference such as a TMDB episode group id, name; exactly one display
  ordering per series), `ordering_seasons` (season number, title, monitored),
  `ordering_entries` (ordering, episode, part, season, episode number, absolute
  number; several episodes may share a number, one episode may be split into parts).
- `episode_files` (path relative to the series, size, release group, scene name,
  quality and media info as `jsonb` until their own steps), `episode_file_coverage`
  (file, episode, part; primary key on episode and part, so no episode has two
  files; deleting a file frees its episodes; an episode with a file can't be
  deleted).
- Rust: row types and the queries for series and episodes in the display
  ordering, in `sonarr-db`.
- Tests: constraints (duplicate external ids, two display orderings, a second
  file for an episode, deleting an episode that has a file) and display numbering
  for merged and split entries.

## Step 5a: TMDB client and series refresh (done)
Goal: a series row with a TMDB id becomes a full library entry: episodes, the
TMDB aired ordering, one ordering per TMDB episode group, external ids.
- Config: `[metadata] tmdb_api_key` / `SONARR_RS_TMDB_API_KEY` (D13, user's own).
  A v4 read access token (starts `eyJ`) is sent as `Authorization: Bearer`, a
  v3 key as `api_key`.
- New crate `sonarr-metadata`: TMDB client on reqwest/rustls; requests paced
  (20 per second, under TMDB's limit); 429 honours `Retry-After`, 5xx retried
  with backoff, both a bounded number of times. Endpoints: TV details with
  `append_to_response=external_ids,episode_groups`, season details, episode
  group details, TV search. Models keep only the fields used; everything
  optional and unknown fields ignored, so TMDB additions never break parsing.
- Refresh, in one transaction per series: cached series fields (title, status,
  overview, network, years, genres, images as TMDB image URLs); external ids
  (TVDB, IMDb, TVRage from TMDB, D13; an id another series already has is
  skipped with a warning, not a failed refresh); episodes matched by their TMDB
  episode id, inserted or updated; episodes gone from TMDB deleted only when no
  file holds them, otherwise kept and reported; the `official` ordering rebuilt
  from season/episode numbers; one ordering per episode group (kind from the
  group type: absolute, dvd, digital, storyarc, production, tv, original), its
  seasons from the groups and its entries from episode order; orderings no
  longer offered removed (display falls back to `official`); a display
  ordering set when there is none.
- `RefreshSeries` command (Sonarr's name; `seriesIds` in the body, none = all),
  failing with a clear message when no TMDB key is configured.
- Tests: models parsed from fixtures; pacing and retries against a fake TMDB
  server; refresh end to end on PostgreSQL with a fictional show served by the
  fake server (create, then a changed second refresh: rename, removal with and
  without a file, a dropped group). No test calls TMDB.

## Step 5b: series and episode read routes (done)
Goal: v5 clients can read the library and search TMDB. Upstream:
`Sonarr.Api.V5/Series/SeriesController.cs`, `SeriesLookupController.cs`,
`Episodes/EpisodeController.cs`, the resource mappers, and
`NzbDrone.Core/SeriesStats/SeriesStatisticsRepository.cs`. Decision D16.
- `sonarr-db` views: series with root folder path, tags, external ids and the
  display ordering's kind; seasons of the display ordering; per-season
  statistics as upstream's SQL (`episodeCount` = monitored and aired, or with a
  file; `episodeFileCount` = episodes with a file; size from distinct files;
  next/previous airing from monitored episodes; release groups); season types
  from all orderings (name, kind, season numbers, episode count); episodes with
  display numbers, absolute number (from an absolute ordering when there is one),
  TVDB id and file id, filtered by series (+ season), ids, or file.
- `sonarr-api`: `SeriesResource`, `SeasonResource`, `SeasonStatisticsResource`,
  `SeriesStatisticsResource`, `SeasonTypeResource`, `EpisodeResource`, with
  upstream's defaults (ids 0 when absent, `ended`, `percentOfEpisodes`,
  `folder`, dates as upstream formats them).
- Routes: `GET /api/v5/series` (`tvdbId` filter), `/api/v5/series/{id}`,
  `/api/v5/episode` (`seriesId` [+ `seasonNumber`], `episodeIds`,
  `episodeFileId`; 400 otherwise, as upstream), `/api/v5/episode/{id}`,
  `/api/v5/series/lookup?term=` (TMDB search; `tmdb:`, `tvdb:`/`tvdbid:`,
  `imdb:` prefixes through TMDB's find endpoint; series already in the
  library come back as their library resource).
- Contract tests for every route on a library filled by the real refresh code
  from the fake TMDB.

## Step 5c: adding series and series writes
Goal: v5 clients add, edit and delete series. Upstream:
`Sonarr.Api.V5/Series/SeriesController.cs` (POST, PUT, DELETE),
`NzbDrone.Core/Tv/AddSeriesService.cs`, `AddSeriesValidator`,
`SeriesPathValidator` and friends, `MonitoringOptions`. Expand this section
first. Open questions: quality profiles don't exist yet (store the id, validate
later or add a minimal profile table); root folders need a route
(`/api/v5/rootfolder`) for clients to pick one; adding queues `RefreshSeries`.

## Later steps (order to be confirmed)
parser and its test corpus; matching
(D14: orderings, evidence, user-declared contents, multi-part seasons); download lifecycle state machine and download
clients (SABnzbd, NZBGet, qBittorrent, Transmission); indexers
(Newznab/Torznab) and the decision engine, with season searches that try
packs first (D10); import pipeline and disk scan;
server-rendered UI; importer from an existing Sonarr database; notifications.
