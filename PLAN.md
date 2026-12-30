# Plan

Roadmap in steps. Only the current step is detailed; later steps get detailed
when they start. Decisions behind this plan: `docs/DECISIONS.md`.

The crates as built (AGENTS.md lists their roles, `docs/code-map.md`
their modules): `denkeeper-server` (the binary, routes, UI, services),
`denkeeper-db`, `denkeeper-api`, `denkeeper-parser`, `denkeeper-matching`,
`denkeeper-profiles`, `denkeeper-organizer`, `denkeeper-metadata`,
`denkeeper-indexers`, `denkeeper-download`, `denkeeper-notifications`,
`denkeeper-importlists`, `denkeeper-provider`, `denkeeper-http`. (The first
plan had a `sonarr-core` domain crate and a separate UI crate; neither
was made: the domain lives in the crates above, the UI in the server.)

## Step 0: bootstrap (done)
License, docs, workspace skeleton, CI.

## Step 1: server shell (done)
Goal: a `denkeeper` binary that serves `GET /ping` on a Unix socket and/or TCP,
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
Goal: Denkeeper connects to PostgreSQL 19, migrates, and runs commands from a
persistent queue that survives restarts (D6). `/ping` reflects database health.
- New crate `denkeeper-db`: sqlx 0.9 (tokio, rustls, postgres, macros, migrate,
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
- Server: `[database]` config (`url` secret, from `DENKEEPER_DATABASE_URL`,
  never logged), `/ping` runs `SELECT 1` cached 5 s and returns 500
  `{"status":"Error"}` when it fails.
- Tests: unit tests in the regular suite; database tests behind the
  `db-tests` feature, run against a throwaway PG19 with `DATABASE_URL`.
  CI gets a database job.

## Step 3: API v5 contract harness (done)
Goal: `/api/v5` exists with Sonarr's auth, JSON conventions and error shape,
checked against Sonarr's own spec, and the command endpoints work on the
persistent queue. Decisions: D11 (API key), D12 (API conventions).
- New crate `denkeeper-api`:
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
  `DENKEEPER_API_KEY` / `[auth] api_key` override it. Checked from the `apikey`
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
- Database tests for the endpoints run under `denkeeper-server`'s `db-tests`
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
  ordering, in `denkeeper-db`.
- Tests: constraints (duplicate external ids, two display orderings, a second
  file for an episode, deleting an episode that has a file) and display numbering
  for merged and split entries.

## Step 5a: TMDB client and series refresh (done)
Goal: a series row with a TMDB id becomes a full library entry: episodes, the
TMDB aired ordering, one ordering per TMDB episode group, external ids.
- Config: `[metadata] tmdb_api_key` / `DENKEEPER_TMDB_API_KEY` (D13, user's own).
  A v4 read access token (starts `eyJ`) is sent as `Authorization: Bearer`, a
  v3 key as `api_key`.
- New crate `denkeeper-metadata`: TMDB client on reqwest/rustls; requests paced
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
- `denkeeper-db` views: series with root folder path, tags, external ids and the
  display ordering's kind; seasons of the display ordering; per-season
  statistics as upstream's SQL (`episodeCount` = monitored and aired, or with a
  file; `episodeFileCount` = episodes with a file; size from distinct files;
  next/previous airing from monitored episodes; release groups); season types
  from all orderings (name, kind, season numbers, episode count); episodes with
  display numbers, absolute number (from an absolute ordering when there is one),
  TVDB id and file id, filtered by series (+ season), ids, or file.
- `denkeeper-api`: `SeriesResource`, `SeasonResource`, `SeasonStatisticsResource`,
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

## Step 5c: root folders (done)
Goal: v5 clients list, add and remove root folders, so a series can be added
to one. Upstream: `Sonarr.Api.V5/RootFolders/`, `NzbDrone.Core/RootFolders/RootFolderService.cs`,
`Validation/Paths/*`. Decision D17.
- Routes: `GET /api/v5/rootfolder`, `GET /api/v5/rootfolder/{id}` (`timeout`
  query, default true), `POST /api/v5/rootfolder` (201 + `Location`),
  `DELETE /api/v5/rootfolder/{id}` (204).
- Validation on `path`, in upstream's order and messages, as a
  `ValidationFailure` array: valid absolute path without traversal, not already
  a root folder, exists, not a system folder (upstream's Linux list), writable.
  Paths are cleaned (no trailing `/`) before comparing; comparison is
  case-sensitive as on Linux.
- Disk details (`accessible`, `isEmpty`, free/total space via `statvfs`,
  unmapped folders: subfolders no series uses, minus upstream's special
  folders, sorted by name ignoring case) run on the blocking pool with a 5 s
  limit per folder; a folder that doesn't answer shows as inaccessible
  instead of holding up the list (upstream waits, and a hung mount stalls the
  page).
- Series no longer store a root folder id (migration 5 drops it):
  `rootFolderPath` is worked out on read as upstream's
  `GetBestRootFolderPath` (the longest root folder that holds the series
  path, else the path's parent), so deleting a root folder never touches
  series.
- `statvfs` through `rustix` (pure Rust syscalls, already in the tree).
- Tests: contract tests for every response, validation failures, a missing
  folder showing as inaccessible, unmapped folders against series paths, and
  `rootFolderPath` before and after deleting the root folder.

## Step 5d: adding and deleting series (done)
Goal: `POST /api/v5/series` and `DELETE /api/v5/series/{id}`. Upstream:
`SeriesController` (`AddSeries`, `DeleteSeries`), `Tv/AddSeriesService.cs`,
`AddSeriesValidator`, `SeriesFolderAsRootFolderValidator`,
`SeriesScannedHandler`, `EpisodeMonitoredService`, `EpisodeRepository.SetMonitored`.
- Identify the series by `tmdbId`, else `tvdbId` (resolved through TMDB's
  `/find`), since clients that only know TVDB ids send those; 400 when
  neither resolves. Duplicate check on the TMDB id ("This series has already
  been added").
- Path from `path`, or `rootFolderPath` + folder name (upstream's default
  series folder format `{Series Title}`, cleaned of characters invalid in
  paths); upstream's validators and messages.
- `addOptions` stored on the series in the same transaction as the insert,
  together with a queued `RefreshSeries`; the refresh applies them (episode
  and season monitoring per `MonitorTypes`) in its own transaction and clears
  them there, so a failed refresh leaves the options for the next attempt
  instead of a half-added series (upstream applies them after the scan, and
  a refresh failure leaves the series without episodes and without its
  monitoring choice). Searches after add are recorded and wait for the search
  step.
- Quality profiles don't exist yet: the id is stored and must be > 0; the
  check that it exists comes with profiles.
- Delete: removes the series and everything under it in one transaction;
  `deleteFiles` is accepted but files are only deleted once the disk layer
  exists (until then 400 if true, never a silent no-op).

## Step 5e: editing series and monitoring (done)
Goal: v5 clients edit a series and monitor seasons and episodes. Upstream:
`SeriesController.UpdateSeries`/`UpdateSeasonMonitored`, `Series.ApplyChanges`,
`SeriesService.UpdateSeries`, `SeriesEditedService`, `EpisodeController` PUTs,
`EpisodeRepository.SetMonitoredBySeason`. Decision D19.
- `PUT /api/v5/series/{id}` (202): applies upstream's `ApplyChanges` fields:
  path, quality profile, season folder, monitored, new-item monitoring,
  series type, tags, seasons, season type. A season whose flag changes sets
  every episode in it to match, as upstream. All in one transaction.
  Validation as upstream's PUT rules (path not empty and path rules against
  other series; quality profile > 0; season type not empty), plus: the season
  type must be one the series has, and tags must exist.
- `seasonType` switches the display ordering at once (D14). Upstream refuses
  to change it once files exist ("Unable to change Season Type for a series
  with episode files") because its files hang off numbers; ours cover
  episodes, so switching is safe and allowed. Season flags in the same
  request apply to the seasons the client saw, before the switch.
- `moveFiles=true` with a changed path answers 400 until files can be moved,
  rather than changing the path while the files stay behind. Seasons missing
  from the body are left alone (upstream would drop them).
- `PUT /api/v5/series/{id}/season` (season flag plus its episodes; 404 for a
  season the display ordering doesn't have), `PUT /api/v5/episode/{id}`,
  `PUT /api/v5/episode/monitor` (`episodeIds`, `monitored`).
- Tests: contract tests for every response; season flags cascading to
  episodes only when changed; switching season type with a file present;
  validation failures; 404s.

## Step 6a: parser crate, regex layer, quality and language parsing (done)
Goal: the `denkeeper-parser` crate with upstream's quality and language parsing,
proven on upstream's own test cases. Pure functions, no database. Upstream:
`NzbDrone.Core/Parser/QualityParser.cs`, `LanguageParser.cs`, `IsoLanguages.cs`,
`ParserCommon.cs`, `RegexReplace.cs`, `Qualities/{Quality,QualityModel,
Revision,QualitySource,QualityDetectionSource}.cs`, `Languages/Language.cs`;
tests `NzbDrone.Core.Test/ParserTests/{QualityParserFixture,
ExtendedQualityParserRegex,LanguageParserFixture,IsoLanguagesFixture}.cs`.
Decision D20.
- Regex layer (`upstream_regex`): upstream's patterns verbatim on
  `fancy-regex` (pure Rust; lookaround, variable-length lookbehind,
  conditionals; all 190 upstream patterns compile). Two .NET behaviours added:
  - capture history: a repeated group's every capture, as .NET's
    `Group.Captures` (upstream reads them for multi-episode ranges, seasons,
    alternate titles). Each repeated group is wrapped in a hidden group, and
    its span is split back into units with the repeated part's own pattern,
    matched against the full text so lookarounds see the same text. If the
    split doesn't land exactly on the span's end, only the last capture is
    reported, and a debug event logged.
  - `IgnorePatternWhitespace` as .NET does it (whitespace inside `[...]`
    kept), by stripping the pattern ourselves.
- Models: `Quality` (upstream's ids, names, sources, resolutions),
  `QualityModel` with `Revision` and detection sources, `Language` (ids and
  names) and ISO language lookup. Serialized names match API v5's.
- Test corpus: upstream's `[TestCase]` rows turned into Rust tables by a
  script kept in the repo (`crates/denkeeper-parser/corpus/convert.py`), so a
  newer upstream can be re-converted; assertions ported by hand per fixture.
  Any case that fails is listed with the reason in `corpus/DIFFERENCES.md`;
  none is skipped silently.

## Step 6b: title and episode parsing (done)
`Parser.cs` (`ParseTitle`, `ParsePath`, `ParseSeasonTitle`, normalization,
`SeriesTitleInfo`), `ReleaseGroupParser`, `SceneChecker`,
`ValidateParsedEpisodeInfo`, `SeasonNumbersFormatter`, with the remaining
fixtures (single, multi, season, daily, absolute, anime, mini-series, crap,
unicode, hashed, path, release group, sub group). Expand before starting.

## Step 7a: matching a release to the library (done)
Goal: from a parsed release (6b) to a series and its episodes, choosing the
ordering the release was numbered in (D14), with upstream's series finding.
Exposed as `GET /api/v5/parse` (title or path), as upstream's
`ParseController`. Upstream: `Parser/ParsingService.cs`, `Tv/SeriesService`
(`FindAllByTitle`, `FindByTitleInexact`), `Tv/EpisodeService.FindEpisodeByTitle`,
`ValidateParsedEpisodeInfo`. Decision D21.
- New crate `denkeeper-matching`, pure functions over loaded data (no I/O), so
  every case is a unit test:
  - finding the series: upstream's order (clean title, original title and
    alternate titles; every title of `A (B)` / `A AKA B`; title plus year;
    then indexer ids: TVDB, TMDB, IMDb), ambiguity reported with the
    candidates, a known target series (search) checked first. Scene mappings
    don't exist yet; the alternate titles table stands in for them.
  - reading the release in every ordering: `SxxEyy` through each ordering's
    entries (a merged entry gives several episodes, a split one a part);
    absolute numbers through absolute orderings, else numbered in aired order
    across regular seasons; daily releases by air date (and part); season
    packs and multi-season packs by season; partial season packs (`Part 2`)
    by blocks: an ordering season titled as that part when there is one, else
    the season split at gaps of four weeks or more between air dates;
    specials (`S00`, `E00`, `Special`) by episode title as upstream.
  - choosing: orderings that read the release the same way agree. When they
    differ: an episode title in the release that names a candidate's episode,
    then the display ordering, then TMDB's aired order. A choice made only by
    the default with disagreeing alternatives is marked ambiguous and lists
    them, so import (later) can send it to review instead of guessing (D14).
    Release group history and declared contents arrive with downloads (7b).
  - `ValidateParsedEpisodeInfo`: a daily release for a standard series
    matches nothing, as upstream (its fixture runs here).
- `denkeeper-db`: loaders for series identities (titles, ids, year) and one
  series' library (episodes, orderings, seasons, entries).
- Tests: matching scenarios as unit tests (a merged two-parter that DVD and
  aired orders number differently, anime absolute numbers, a `Part 2` pack,
  specials by title, ambiguity), the loaders on PostgreSQL, and
  `/api/v5/parse` against the spec.

## Step 7b: download clients, tracked downloads and the queue (done)
Goal: Denkeeper watches the owner's download client and shows what it holds
in `GET /api/v5/queue`, with each download's state kept in the database (D6,
D8). Transmission first (the owner's client); grabbing arrives with indexers
in 7c, importing in 7d. Decision D22. Upstream: `Download/Clients/Transmission`,
`Download/TrackedDownloads`, `Queue/QueueService`, `Sonarr.Api.V5/Provider`,
`Sonarr.Api.V5/DownloadClient`, `Sonarr.Api.V5/Queue`,
`Sonarr.Http/ClientSchema/SchemaBuilder`.
- Provider framework (shared with indexers in 7c): each implementation
  declares its settings fields (name, label and help text in upstream's
  English, type, privacy, select options, order); settings are stored as
  JSON; resources carry them as `fields`. Passwords and API keys go out as
  `********` and an incoming `********` keeps the stored value, as upstream.
  `schema` lists the implementations this build has.
- `/api/v5/downloadclient`: list, get, create, update, delete, bulk edit and
  delete, `schema`, `test`, `testall`; create and update test an enabled
  client unless `skipTesting`. Name required and unique, as upstream.
- New crate `denkeeper-download`: the client enum (items, remove, test, add by
  magnet or torrent file, mark imported) and Transmission over its JSON
  RPC: the `X-Transmission-Session-Id` handshake, basic auth, labels on 4.0+
  else the category subfolder, upstream's status mapping and seed limits.
  Tested against a fake RPC server carrying upstream's fixture cases.
- Tracked downloads: a table keyed on (client, download id) holding the
  client's view (title, sizes, status, output path, seen times), the parsed
  release and its match (series, episodes, ambiguity), and the state
  (`downloading`, `importPending`, `importBlocked`, `failedPending`,
  `failed`, `imported`, `ignored`). The `RefreshMonitoredDownloads` command
  polls every enabled client, upserts rows in one transaction per client and
  marks rows the client no longer has as gone. A client that can't be
  reached keeps its rows and records the error.
- A scheduler: `scheduled_tasks` table (name, interval, last run), pushing
  `RefreshMonitoredDownloads` every minute and `MessagingCleanup` every five,
  as upstream.
- `/api/v5/queue` (paged, filters and sorts as upstream), `queue/status`,
  `queue/details`, `DELETE queue/{id}` and `queue/bulk` with
  `removalMethod` (remove from client, change category, ignore). Blocklisting
  arrives with indexers (7c): until then any `blocklistMethod` other than
  `doNotBlocklist` is a 400 saying so.
- Tests: Transmission against the fake server, the monitor on PostgreSQL
  (new, changed, gone, client down), the routes against the spec.

## Step 7c: indexers, interactive search and grabbing (done)
Goal: the owner's Jackett indexers (Torznab) answer searches, the API shows
the releases matched to the library, and grabbing one sends it to
Transmission with the grab recorded (D8, D14, D22). Automatic decisions
need quality profiles and come in 7d; here the user picks. Decision D23.
Upstream: `Indexers/Newznab`, `Indexers/Torznab`, `Indexers/HttpIndexerBase`,
`IndexerSearch` (criteria), `Download/DownloadService`,
`Download/TorrentClientBase`, `MediaFiles/TorrentInfo`, `History`,
`Sonarr.Api.V5/Indexer`, `Sonarr.Api.V5/Release`, `Sonarr.Api.V5/History`.
- New crate `denkeeper-indexers`: Newznab and Torznab (one request generator,
  Torznab's attributes on top of Newznab's XML parser), capabilities fetched
  and cached per indexer, search criteria (episode, season, daily, anime,
  special) built as upstream's `NewznabRequestGenerator`, paging, test
  (capabilities and Jackett's `all` endpoint warning). Tested against a fake
  indexer serving upstream's XML fixtures.
- Provider routes shared between download clients and indexers: one
  generic module, so `/api/v5/indexer` gets the same set (list, get,
  create, update, delete, bulk, schema, test, testall) plus the
  `newznabCategories` action.
- Interactive search: `GET /api/v5/release` for an episode or a season:
  criteria from the library (ids, titles, the display ordering's numbers),
  every enabled indexer queried concurrently, each release parsed and
  matched (D21); rejections from matching only for now (unknown series,
  episodes not asked for, ambiguous). Results are kept 30 minutes for
  grabbing, as upstream.
- Grabbing: `POST /api/v5/release` (guid and indexer, optionally the
  series and episodes it holds: D14's declared contents). The torrent file
  or magnet is fetched, its info hash read (bencode, SHA-1), the client
  chosen (protocol, priority, tags) and the torrent added; then one
  transaction writes the `grabbed` history rows and the tracked download
  with its grab time, indexer and declared episodes.
- History: `history` table (upstream's event types and data) and
  `GET /api/v5/history` (paged), `history/since`, `history/series`.
- Tests: Torznab and Newznab against the fake, the torrent info hash on
  upstream's fixtures, search and grab end to end through the API with the
  fake indexer and the fake Transmission.

## Step 7d: quality profiles and the decision engine (done)
Goal: releases are judged against the series' quality profile, as upstream:
wanted qualities, sizes for the runtime, upgrades over the files on disk and
over what is already queued; and the best release comes first by upstream's
comparer. Decision D24.
Upstream: `Qualities`, `Profiles/Qualities`, `DecisionEngine`
(`UpgradableSpecification`, `QualityAllowedByProfile`, `AcceptableSize`,
`UpgradeDisk`, `Queue`, `DownloadDecisionComparer`),
`Sonarr.Api.V5/Profiles/Quality`, `Sonarr.Api.V5/Qualities`.
- New crate `denkeeper-profiles`: the profile model (items, groups, cutoff,
  sizes per quality), upstream's default profiles, the profile validators,
  `GetIndex`, the quality comparer and `UpgradableSpecification`.
- Tables `quality_definitions` (titles; weights stay upstream's) and
  `quality_profiles` (items as jsonb, checked in Rust); the six default
  profiles seeded by the migration; `series.quality_profile_id` becomes a
  foreign key (existing rows pointing nowhere move to the first profile).
- Routes: `/api/v5/qualitydefinition` (list, get, put one, put many),
  `/api/v5/qualityprofile` (list, get, schema, create, update, delete;
  delete refused while a series uses it). Adding or editing a series checks
  the profile exists.
- Decisions: quality allowed by profile, acceptable size (runtime of the
  episodes, 45 minutes for a new show's first season), upgrade over the
  files on disk (season packs by upstream's default "all"), upgrade over
  the queue; `qualityWeight` and ordering from the profile. Propers and
  repacks follow upstream's default (prefer and upgrade).
- Tests: the profile logic on upstream's cases, the routes against the
  spec, decisions end to end with the fake indexer.

## Step 7e: RSS sync and automatic search (done)
Goal: Denkeeper grabs on its own: the RSS feeds every 15 minutes, and the
search commands (episode, season, series, missing), with season packs first
for anime (D10). Decision D25.
Upstream: `Indexers/RssSyncService`, `Indexers/FetchAndParseRssService`,
`IndexerSearch` (`EpisodeSearchService`, `SeasonSearchService`,
`SeriesSearchService`, `ReleaseSearchService`),
`Download/ProcessDownloadDecisions`, `DecisionEngine/Specifications`
(`RssSync/*`, `FullSeason`, `NotSample`, `MultiSeason`, `Repack`,
`SeasonPackOnly`), `Indexers/SeedConfigProvider`,
`Download/DownloadClientProvider` (round robin).
- Decisions get a mode: interactive, automatic search (monitored episodes
  only, or not) or RSS. New specifications: full season not aired, sample,
  multi-season, repack, season pack only (search), monitored episodes,
  history and indexer tags (RSS).
- Processing decisions as upstream: approved releases, best first, one per
  episode; a client failure skips the rest of that protocol for the run.
  No pending releases (no delay profiles; a failure is retried next run).
- Commands: `RssSync` (scheduled every 15 minutes), `EpisodeSearch`,
  `SeasonSearch`, `SeriesSearch`, `MissingEpisodeSearch`. Automatic
  searches set episodes' last search time.
- D10 for anime seasons: pack queries first (the standard-format season
  queries, whatever the indexer setting), grab, then episode queries only for
  wanted episodes still uncovered; identical queries to one indexer inside a
  search are sent once; each search logs its request count.
- Grabbing: seed goals from the indexer sent to Transmission, round robin
  between clients of the same priority, the release source in history.
- Tests: decisions per mode, processing (one grab per episode), the
  commands end to end with the fake indexer and fake Transmission, the
  anime pack-first flow counting requests.

## Step 7f: blocklist, failed downloads and indexer backoff (done)
Goal: a release that failed is never grabbed again, a failed download is
replaced by searching again, and an indexer that keeps failing is rested.
Decision D26.
Upstream: `Blocklisting`, `Download/FailedDownloadService`,
`Download/RedownloadFailedDownloadService`, `Download/DownloadEventHub`,
`History/HistoryService` (`DownloadFailedEvent`), `Parser/ReleaseComparer`,
`DecisionEngine/Specifications/BlocklistSpecification`,
`ThingiProvider/Status` and `Indexers/IndexerStatusService`,
`Sonarr.Api.V5/Blocklist`, `Sonarr.Api.V5/Queue` (removal with blocklist),
`Sonarr.Api.V5/History` (`failed`).
- Tables `blocklist` (rows go with their series) and `indexer_status`.
- Marking a download failed, in one transaction: a blocklist row, a
  `downloadFailed` history row per episode, the tracked download `failed`,
  and the search commands that replace it (upstream's defaults: redownload
  on, also after an interactive grab); then the client removes it when the
  client says so (`removeFailedDownloads`).
- Sources: the queue (`blocklistMethod` blocklistAndSearch, blocklistOnly),
  `POST /api/v5/history/failed/{id}`, and the monitor: a download the client
  reports failed goes `failedPending`, then `failed` with the steps above.
- Decisions reject blocklisted releases (`blocklisted`, all modes).
- Routes: `/api/v5/blocklist` (paged, by series and protocol), delete one,
  delete many; command `ClearBlocklist`.
- Indexer backoff: upstream's escalation (1 minute to 24 hours, an hour at
  least for request limits, gentler in the first 15 minutes after start);
  RSS and searches skip an indexer until it may be used again; a success
  steps it back down.
- Tests: the backoff arithmetic, the blocklist comparer, failing from the
  queue, from history and from the client, the redownload command pushed,
  and a blocklisted release rejected end to end.

## Step 7g: custom formats (done)
Goal: prefer or avoid releases by group, title words, source, resolution,
size or release type, scored per quality profile. Decision D27.
Upstream: `CustomFormats` (`CustomFormat`, `CustomFormatCalculationService`,
`SpecificationMatchesGroup`, `Specifications/*`), `Profiles/Qualities`
(`FormatItems`, the format events), `DecisionEngine/Specifications/
CustomFormatAllowedByProfileSpecification`, `DownloadDecisionComparer`
(`CompareCustomFormatScore`), `Sonarr.Api.V5/CustomFormats`,
`Sonarr.Api.V5/Profiles/Quality` (format items validator).
- Conditions: release title, release group (regex, case ignored, .NET
  syntax through the parser's `UpstreamRegex`), source, resolution, size,
  release type; each can be negated or required; conditions of one kind
  match if any does (required ones must), the format if every kind does.
- Tables `custom_formats` (conditions as jsonb, checked in Rust) and
  `quality_profile_format_items` (score per profile and format; rows go
  with either side). A new format gets score 0 in every profile; removing
  the last one resets the profiles' format scores, as upstream.
- Routes: `/api/v5/customformat` (list, get, create, update, delete, bulk
  update and delete, schema with upstream's presets); quality profiles list
  every format with its score and require all of them on input.
- Scores everywhere upstream has them: the release (minimum score
  rejection, upgrade rules, ordering second after quality), files on disk,
  the queue, recent grabs in history; `customFormats` and
  `customFormatScore` in interactive results, history and the queue.
- Tests: matching rules on upstream's cases, routes against the spec, a
  preferred group winning and an avoided group rejected end to end.

## Step 7h: import and disk scan (done)
Goal: finished downloads land in the series folders as episode files, with
D8's file tracking so a download leaves the queue once its files are
handled; and files already in series folders are found. Decision D28.
Upstream: `Download/CompletedDownloadService`,
`MediaFiles/DownloadedEpisodesImportService`, `MediaFiles/EpisodeImport`
(`ImportDecisionMaker`, `ImportApprovedEpisodes`, `Specifications/*`,
`DetectSample`), `MediaFiles/UpgradeMediaFileService`,
`MediaFiles/EpisodeFileMovingService`, `MediaFiles/DiskScanService`,
`MediaFiles/MediaFileExtensions`, `History/HistoryService`.
- Table `download_files` (D8): each video file of a download by relative
  path, with size and mtime, and its outcome: `imported` (with its episode
  file), `skipped` (sample, not an upgrade, nothing wanted) or `rejected`
  (needs the user), with the reasons.
- Import of `importPending` downloads after each poll: list the video files
  (upstream's extensions), parse each file (folder and download title as
  fallbacks), match it to the series' episodes, judge it (sample, full
  season, multi-season, matches the grab, same episodes, upgrade with custom
  formats, free space), then transfer it: hardlink for torrents (copy if
  that fails), move for usenet; into `Season N` (`Specials`) under the
  series folder when it uses season folders, keeping the file name
  (upstream's default: no renaming). Replaced files are deleted.
- One transaction per file: the old episode files go, the new one and its
  coverage come, history (`downloadFolderImported`, `episodeFileDeleted`
  with reason `Upgrade`), the `download_files` row. The download becomes
  `imported` when nothing is pending or rejected; rejected files keep it
  `importBlocked` with their reasons as status messages.
- Removal of imported downloads from the client when the client removes
  completed downloads and allows it (seed goal reached).
- `RescanSeries` (also after `RefreshSeries`): files in the series folder
  without a row are matched and added; rows whose file is gone are removed.
- Tests: import decisions on fixtures, a torrent imported by hardlink end to
  end (queue empties, history, episode has its file), an upgrade replacing a
  file, a rejected file blocking, a pack missing an episode still leaving
  the queue (D8), the disk scan adding and removing files.

## Step 8: server-rendered UI (done)
Goal: the web UI, rendered by axum, looking like upstream's (v5 theme: the
paper/ink palette, light and dark), with minimal JS (D5). Decision D29.
Sub-steps, each its own PR (stacked):
- 8a, shell and sign-in: askama templates, embedded static assets, the page
  layout (header with series search, sidebar as upstream's), forms login
  with a first-run account page, sessions, auth settings (required /
  disabled for local addresses, external), the series index (table), 404.
- 8b, series: series detail (seasons, episodes, files, monitoring, search
  buttons), add series (lookup, root folder, profile), edit and delete;
  posters cached from TMDB.
- 8c, activity: queue with live progress (SSE), history, blocklist;
  manual actions (remove, blocklist).
- 8d, wanted: missing and cutoff unmet, with their API routes.
- 8e, settings, in three PRs: 8e1 media management (root folders) and
  general (sign-in, account, API key); 8e2 indexers and download clients
  (forms from the providers' field lists); 8e3 profiles and quality
  titles; 8e4 custom formats. The original list: media management (root folders), profiles, quality
  definitions, custom formats, indexers, download clients, general (auth,
  API key).
- 8f, system and calendar: status, tasks, queued commands, calendar.

### Step 8a: shell and sign-in (done)
Upstream: `Sonarr.Http/Authentication/*` (`AuthenticationService`: 5 failed
attempts lock an address out for 5 minutes; cookie lifetime 7 days,
sliding), `NzbDrone.Core/Authentication/*`, `IpAddressExtensions.IsLocalAddress`,
`frontend/src/Styles/Themes/themes.css`, `Components/Page/*`,
`Series/Index/*`.
- Tables `users` (one account; argon2id hash) and `sessions` (SHA-256 of a
  random token, expiry sliding 7 days); auth settings in `host_settings`:
  method `forms` or `external`, required `enabled` or
  `disabledForLocalAddresses`.
- First start with forms auth and no user: create `sonarr` with
  `[auth] initial_password` (or `DENKEEPER_INITIAL_PASSWORD`), else a
  generated 20-character password logged once (upstream's
  `InitialUserService`); no open setup page anyone could reach first.
- `/login` (GET form, POST), `/logout` (POST). Failed attempts counted per
  address; 5 lock it out for 5 minutes.
- Middleware: UI pages need a session (or `external`, or a local address
  when so configured); a missing one redirects to `/login?returnUrl=`.
  POSTs must carry a same-origin `Origin` (or `Referer`) as CSRF guard;
  cookies are `HttpOnly`, `SameSite=Lax`, `Secure` over https.
- Static assets compiled in, served at `/static/<name>` with a content hash
  query and long cache lifetime; one CSS file from upstream's theme
  variables (GPLv3, attributed) and a small JS file (theme toggle, sidebar).
- Layout: header (brand, series search box filtering the index), sidebar
  with upstream's sections (links to pages not built yet show a "not yet"
  page), the series index as a table (title, network, quality profile,
  next airing, seasons, episodes with files / total, size, status).
- Tests: login, lockout, initial user, session expiry, local
  address bypass, CSRF refusal, page rendering of the index, assets.

### Step 8b: series pages (done)
Upstream: `frontend/src/Series/Details/*`, `AddSeries/AddNewSeries/*`,
`Series/Edit/*`, `Series/Delete/*`. Decision D30.
- Pages read and change data through the API v5 routes in process (D30):
  the same validation and behaviour as an API client gets.
- Series detail (`/series/{titleSlug}`): header (poster, year, network,
  status, path, profile, size, monitored), overview, seasons newest first
  with their episodes (number, title, air date, file or missing or
  unaired), monitor toggles for series, season and episode, buttons for
  refresh and scan, series, season and episode searches; links from the
  index.
- Edit (`/series/{titleSlug}/edit`): monitored, new seasons, profile,
  series type, season folders, path; validation messages on the form.
- Delete (`/series/{titleSlug}/delete`): confirm page (files stay on disk,
  as the API refuses `deleteFiles` for now).
- Add new (`/add/new?term=`): TMDB lookup results with poster, year,
  overview; series already added link to their page; an add form per result
  (root folder, monitor, profile, series type, season folders, search on
  add) without script (`<details>`).
- Posters load from TMDB's image server for now (`w185`); caching them
  locally waits for a data directory.
- Tests: detail page content, toggles, commands queued, edit with a
  validation error, delete, add through the fake TMDB.

### Step 8c: activity pages and live updates (done)
Upstream: `frontend/src/Activity/{Queue,History,Blocklist}/*`.
Wanted pages move to 8d with their API routes (`/api/v5/wanted/*` isn't
served yet).
- Migration: statement-level triggers notify `sonarr_ui` with `queue`,
  `history` or `blocklist`; a listener fans them out (and command changes
  as `commands`) to `GET /events` as Server-Sent Events, with keep-alives,
  `X-Accel-Buffering: no`, streams ended at shutdown.
- Queue: status (tracked state for finished downloads, else the client's),
  series, episodes or seasons, release, quality, client, progress, time
  left, status messages; remove per row with upstream's removal and
  blocklist choices (`DELETE /api/v5/queue/{id}`). Refreshed live.
- History (newest first, paged by 50): event, series, episode, source
  title with a detail line, quality, date. Blocklist: paged, remove per
  row, Clear (`ClearBlocklist`). First pages refresh live.
- Tests: pages over a real grab (fake indexer and Transmission), remove
  with blocklist, blocklist removal; notifications reach `/events`; the
  stream ends at shutdown.

### Step 8d: wanted (done)
Upstream: `Sonarr.Api.V5/Wanted/{Missing,Cutoff}Controller.cs`,
`EpisodeRepository.EpisodesWithoutFiles` / `EpisodesWhereCutoffUnmet`,
`EpisodeCutoffService`, `frontend/src/Wanted`.
- `GET /api/v5/wanted/missing`: aired (air time plus the series' runtime
  is past) without a file; `monitored` (episode and series, or either
  not), `includeSpecials`, `seriesIds`, `qualityProfileIds`, `seriesType`;
  sort by air date (default, ascending), last search or series title;
  paged; `includeSubresources=series`.
- `GET /api/v5/wanted/cutoff`: with a file whose quality is below the
  profile's cutoff (the first allowed quality when upgrades are off;
  quality only, as upstream), no specials; `quality` filter and sort.
- `GET /api/v5/wanted/{missing,cutoff}/{id}`: the episode.
- `seriesTags` and the `episodeFile`/`images` subresources wait for tags,
  an episode file resource and media covers.
- Pages: both lists (50 a page), monitored/unmonitored switch, a search
  per row (`EpisodeSearch`), "Search All" on missing
  (`MissingEpisodeSearch`; on cutoff unmet `CutoffUnmetEpisodeSearch`,
  added later).

### Step 8e1: media management and general settings (done)
Upstream: `frontend/src/Settings/{MediaManagement/RootFolder,General}`,
`Sonarr.Http/Authentication` for the sign-in options (D29).
- `/settings`: the sections, as upstream's settings index.
- `/settings/mediamanagement`: root folders (path, free space, unmapped
  folders), add by path and delete, through `/api/v5/rootfolder` (D30).
  Naming and file management options wait for their API (no
  `config/naming` or `config/mediamanagement` yet).
- `/settings/general`: Security (method forms/external, required
  enabled/disabled for local addresses), the account (username, password
  with the current one and a confirmation; other sessions are signed out),
  and the API key (shown; set in the configuration is said so). These are
  UI sign-in settings (D29) with no API v5 shape here yet
  (`config/host` is upstream's), so the page writes them directly.
- Tests: root folder add (and its validation message) and delete; switching
  to local-address bypass; renaming and a password change that signs out
  other browsers; wrong current password refused.

### Step 8e2: indexer and download client settings (done)
Upstream: `frontend/src/Settings/{Indexers,DownloadClients}`.
- `/settings/indexers` and `/settings/downloadclients`: the list (name,
  type, protocol, switches on, priority, remove) and the types to add, from
  `schema`.
- One form for both kinds, built from the API's field list: text,
  password (private fields keep upstream's mask, which the API keeps),
  number (float or whole), checkbox, select, multi-select, and lists
  (comma-separated, for selects without options such as categories); the
  kind's switches; an indexer's download client and priority.
- Save posts or puts through the API (which tests the provider, as
  upstream); Test calls `test`; refusals and test failures show the API's
  messages on the form.
- Tests: field conversion and controls (unit); add, test, refused save,
  indexer with categories and a masked key kept, rename, remove.

### Step 8e3: profiles and quality settings (done)
Upstream: `frontend/src/Settings/{Profiles/Quality,Quality}`.
- `/settings/profiles`: profiles with their allowed qualities (highest
  first) and cutoff; add from `schema`, edit, remove (the API's refusal,
  e.g. a profile in use, is shown).
- The form: name, upgrades, cutoff (allowed items), every item with
  allowed, an order number (no script: numbers instead of dragging) and,
  for single qualities, min / preferred / max size in MB a minute (empty
  is no limit; in v5 sizes are per profile item); format score
  thresholds and each format's score. Groups show their qualities but are
  edited through the API for now.
- `/settings/quality`: quality titles (v5's definitions carry only those),
  saved with one `PUT /api/v5/qualitydefinition`.

### Step 8e4: custom format settings (done)
Upstream: `frontend/src/Settings/CustomFormats`.
- `/settings/customformats`: formats with their conditions as badges (`!`
  negated, `*` required); add, edit, remove.
- The form: name, "include when renaming", one block per condition (name,
  its fields from the schema, negate, required, remove). Conditions are
  added (`intent=add` with a kind) and removed (ticked, on the next submit)
  by posting the form, which carries the whole state: no script.
- Field controls shared with the provider forms (`field_form.rs`,
  `field_control.html`).

### Step 8f: system and calendar (done)
- API: `GET /api/v5/system/status` (D32), `GET /api/v5/system/task`
  (+`/{id}`; tasks get an id column, upstream's display names and .NET
  `TimeSpan` durations), `GET /api/v5/calendar` (+`/{id}`; `start`, `end`
  as dates or instants, defaults today to two days on, `includeUnmonitored`,
  `includeSpecials`, `tags`, `includeSubresources=series`).
- Pages: `/system/status` (about, disk space per root folder),
  `/system/tasks` (scheduled tasks with run now, recent commands),
  `/calendar` (a week agenda, Monday first, previous/next/today, show
  unmonitored). System > Events (logs) waits: logs aren't kept anywhere the
  server can read them back.

## Step 9: log files and archive (done)
Decision D33 (the owner's design). Daily log files through
`tracing-appender`; `logs/` module: `zstd_frames.rs` (frame lengths without
decompressing, skippable frames), `log_archive.rs` (day headers, index,
append with trimming, one-day reads), `log_files.rs` (list, read, the
`ArchiveLogFiles` run, system `zstd` with the `ruzstd` fallback). API
`/api/v5/log/file` (+`/{filename}`), System > Log Files and `/logfile/`.
Config: `[log] directory`, `file_retention_days`, `archive_level`,
`zstd_command`.

## Step 10: database performance pass (done)
Decision D34. The schema is ours, but no pass had measured it at scale.
10a (done): the seed, the bench and the baseline (`docs/db-performance.md`).
10b (done): custom plans per run (G4), foreign key indexes (migration 17).
10c (done): history paging by index, totals from `history_counts` (migration 18).
10d (done): display numbers, file and `aired_at` on the episode row (migration 19).
10e (done): Wanted lists in SQL, typed `episode_files.quality_id` (migration 20).
10f (done): trigger-kept season and ordering statistics (migration 21), the series list.
10g (done): the file's quality id on the episode row (migration 22); every
bench case is within budget.
10h (done): slimmer history rows (migration 23).
10i (done): history older than `archive_after_days` packed per series and
year, compressed (migration 24, `ArchiveHistory`).
Step 10 is complete.
Then one PR per fix, each re-running the bench.

Method:
- A seed tool (`tools/`, not shipped) building a synthetic library well
  past a big real one: 3,000 series, 200,000 episodes with two orderings
  each, 150,000 episode files, 1,000,000 history rows, 20,000 blocklist
  rows, 50,000 commands, tracked downloads.
- Every hot query run with `EXPLAIN (ANALYZE, BUFFERS)`, before and after;
  budgets at that size: page reads under 50 ms, the download poll's
  transaction under 20 ms, no sequential scan of `episodes`, `history` or
  `ordering_entries` for one series or one page.
- An opt-in benchmark suite (`db-bench` feature, not in CI's default run)
  that loads the seed and fails over budget, so regressions show.

Known suspects from a first look (2026-12-07), to confirm by measuring:
- Episode numbering: `episode_views` and the Wanted/calendar reads find
  each episode's display numbers with a `LATERAL` subquery per row (plus
  the absolute number and TVDB id). Candidates: a `display_numbers` table
  (or columns on `episodes`) kept by the same transaction that changes
  orderings, indexed by `(series_id, season_number, episode_number)`.
- Wanted and calendar load every candidate episode and filter, sort and
  page in Rust; the air-time filter (`coalesce(air_date_utc, air_date)`)
  can't use an index. Candidates: a stored generated `aired_at` column with
  an index, and the Wanted filters, sort and `LIMIT/OFFSET` in SQL.
- Qualities live in `jsonb` (`episode_files`, `history`, `blocklist`), so
  cutoff-unmet and quality filters parse JSON per row in Rust. Candidate:
  a typed `quality_id smallint` (and revision) beside the JSON, indexed.
- Series statistics (episode, file and size counts per season) are
  aggregated on every series list. Candidate: a per-season statistics
  table maintained by triggers on episodes, coverage and files.
- Foreign keys without an index on the referencing side:
  `alternate_titles(series_id)` (a series delete scans it), `sessions(user_id)`,
  `indexers(download_client_id)` and the tag links (small, but cheap to fix).
- History reads by `(event_type, date)` and `(download_id, event_type)`
  as the import and failed-download paths do; check their plans.
- Housekeeping growth: commands are trimmed; history isn't. Decide
  retention (or partitioning `history` by month) once measured.
  (Sessions were never a concern: every sign-in check deletes the expired
  ones first, `auth::session`.)

## Step 11: import from Sonarr (done)
Decision D35. The owner's Sonarr uses SQLite; the importer brings over
the library, settings, indexers and download clients (not history or the
blocklist).

- 11a (done): reading `sonarr.db` through `sqlite3 -readonly -json`,
  typed by column name (v4 and v5); a fixture database for tests built
  from the owner's schema dump (Sonarr v4, migration 214 era).
- 11b (done): the plan (dry run): what would be created, updated or
  skipped, with TMDB ids resolved from TVDB ids, as a report.
- 11c (done): applying settings: tags, root folders, quality definition
  titles, custom formats, quality profiles (v4 sizes moved into them as
  upstream's migration 207 does).
- 11d (done): applying the library: series (added and refreshed from
  TMDB), season and episode monitoring, episode files.
- 11e (done): indexers and download clients, read and validated as the
  API saves them.
- 11f (done): `denkeeper --import-sonarr <sonarr.db> [--dry-run]
  [--sqlite <program>]`.
- 11g (done): Settings > Import: a path, a dry run shown as a report,
  then import, as a queued command (`ImportSonarr`).
Step 11 is complete.

## Step 12: download folder cleanup (D15) (done)
What in the client and its folders no longer serves the library, each
with a reason; never removed automatically.
- 12a, the list (read-only): items gain `added` and `seeding_time`;
  `DownloadClient::folders()` (the set directory or category folder, the
  incomplete folder, every torrent's name); `downloads/cleanup.rs` gives
  each finished item a reason: superseded (all its imported files
  upgraded away), removed from the library (its series deleted), never
  imported (failed, ignored, all skipped), unknown (not tracked), or a
  leftover (nothing in the client owns it). Items still downloading or
  being handled, and anything hardlinked to a library file (inode
  check), stay off.
- 12b, the page: `/activity/cleanup` (UI routes, not `/api/v5`), the
  list with size, age, ratio and seeding time; the user ticks items and
  confirms. Torrents go through the client's API with their data;
  leftovers are deleted as files.
- 12c, health checks (D36). 12c1: `GET /api/v5/health`, `CheckHealth`,
  the Health section of System > Status, and upstream's checks whose data
  exists (API key length, download clients, indexer RSS/search/status,
  root folders). 12c2: D15's folder checks: the completed folder shared
  with other categories, downloading and completed folders the same, the
  library on another filesystem (hardlinks fail).

## Step 13: connections (notifications) (D37) (done)
Upstream: `NzbDrone.Core/Notifications`, `Sonarr.Api.V5/Connections`.
Order agreed with the owner: notifications, then language and indexer
flag conditions, delay profiles, more download clients.
- 13a, connections as providers: `/api/v5/connection` (no bulk routes in
  v5), migration 27, crate `denkeeper-notifications` with Discord and
  Webhook (fields, validators, test messages), Settings > Connect.
- 13b, delivery: a durable outbox (`notification_events`) written in the
  same transaction as the event; a loop sends to each connection with the
  event on and a matching tag, retrying with back-off; Discord embeds and
  Webhook payloads as upstream. 13b1 (done): grab, import and upgrade,
  series add and delete, health issue and restore. 13b2 (done): import
  complete, episode file delete, manual interaction.
- 13c (done), the Sonarr import brings Discord and Webhook connections over.

## Step 14: delay profiles (D38) (done)
Upstream: `NzbDrone.Core/Profiles/Delay`, `Download/Pending`,
`DecisionEngine/Specifications/RssSync/DelaySpecification.cs`.
- 14a (done): the profiles: migration 31, `/api/v5/delayprofile` with
  reorder, the protocol specification and preferred-protocol ranking,
  the Sonarr import.
- 14b (done): the delay: upstream's `DelaySpecification` (temporary rejection,
  bypasses, the oldest pending release) and pending releases kept in the
  database, re-judged at each RSS sync, dropped when something as good is
  grabbed or they're rejected.
- 14c (done): pending releases in the queue (status `delay`, removable
  and blocklistable).
- 14d (done): `/api/v5/tag`, and Settings > Profiles for delay profiles
  with tags.

## Later steps, including step 15 (done)
Done: cutoff unmet search (`CutoffUnmetEpisodeSearch`: the Cutoff Unmet
list's episodes for the same filters, minus the queue, searched a season
at a time, longest-unsearched first; "Search All" on its page).
Then: notifications (step 13, done); language and indexer flag
conditions (done, D27); delay profiles (step 14, done); more download
clients (step 15, D39, done: qBittorrent, SABnzbd with the usenet grab,
NZBGet).

## Step 16: the owner's next four features (done)
In the owner's order:
- 16a (done, D40): release profiles: required and ignored terms
  (substrings or `/regex/`), the air date restriction, season packs
  before every episode aired, per indexer and tag; `/api/v5/releaseprofile`,
  tag usage, Settings > Profiles and the Sonarr import.
- 16b (done, D41): remote path mappings: client item and folder paths
  remapped per host; `/api/v5/remotepathmapping`, Settings > Download
  Clients and the Sonarr import.
- 16c: renaming and organizing files, in three parts:
  - 16c1 (done, D42): naming settings: the `denkeeper-organizer` crate
    (upstream's `FileNameBuilder`, samples and validation),
    `/api/v5/settings/naming` and its examples, Settings > Media
    Management > Episode Naming, the Sonarr import.
  - 16c2 (done, D43): imports named by the settings (file names, season
    folders, upstream's scene name), new series folders from the series
    folder format.
  - 16c3 (done, D44): `/api/v5/rename` (the preview), `RenameFiles` and
    `RenameSeries`, the Rename connection event, the series page's
    Organize.
- 16d: import lists, in three parts:
  - 16d1 (done, D45): the lists: the `denkeeper-importlists` crate
    (Sonarr, Custom, Plex RSS), `/api/v5/importlist`, Settings > Import
    Lists, the Sonarr import.
  - 16d2 (done, D46): exclusions: `/api/v5/importlistexclusion`, the
    exclusions table on Settings > Import Lists, "Add List Exclusion" on
    series delete, the Sonarr import.
  - 16d3 (done, D47): the sync: `ImportListSync` on its schedule and after a list
    is saved, items matched to TMDB, exclusions skipped, series added
    and existing ones tagged, `/api/v5/settings/importlist` with the
    clean library levels, list items and status.
  - Not ported (owner, 2026-12-09): AniList, MyAnimeList and other lists
    that need a sign-in or ids TMDB can't map.

## Step 17: movies (Radarr) (D98) (done)
The owner (2026-12-16): Denkeeper does what Radarr does too, beside the
shows. Radarr's API v3 is served at `/api/v3` with the same API key; the
UI gets Movies under Series and the movie settings. Reference: Radarr's
`develop` branch, cloned read-only beside upstream Sonarr. Each part is
its own PR, in this order:
- 17a (this plan, D98).
- 17b: the movie library, in two parts:
  - 17b1 (D99): the movie tables (movies, tags, alternative titles; root
    folders per library), TMDB movie details, lookup and refresh.
  - 17b2 (D100): Radarr's qualities (their own ids), its default
    quality definitions and profiles, seeded, so a movie can have a
    profile (edited in 17d).
  - 17b3 (D101): the first `/api/v3` routes: `system/status` (`appName`
    "Radarr"), `movie` (list, get, lookup, add, edit, delete),
    `rootfolder`, `tag`, `qualityprofile` and `qualitydefinition` (read),
    the `RefreshMovie` command.
  Collections, credits and movie files come with the parts that use
    them (17h, 17i).
- 17c (D102): the Movies pages: index, details, add from TMDB, edit, delete;
  Movies in the sidebar under Series.
- 17d: movie qualities and profiles, separate from the shows' (owner),
  in three parts:
  - 17d1 (D103): editing movie quality definitions (titles, sizes) and
    profiles through `/api/v3` and Settings > Movies.
  - 17d2 (D104): movie custom formats (Radarr's conditions, edition and
    year included) and the profiles' format scores.
  - 17d3 (D105): movie delay and release profiles.
- 17e: the movie parser: Radarr's `Parser` ported with its test cases
  beside the shows' (title, year, edition, IMDb/TMDB ids), and matching
  a release to a movie, in four parts:
  - 17e1 (D106): Radarr's quality parser (the title parser needs it).
  - 17e2 (D107): the movie title parser: titles, year, edition, ids,
    release group, hashes, hardcoded subs.
  - 17e3 (D126): Radarr's languages and language parser (and the language
    half of `ParserFixture.should_not_parse_wrong_language_in_title`).
  - 17e4a (D127): movie translations kept, stored clean titles switch to
    `clean_movie_title`.
  - 17e4b (D128): matching a parsed release to a movie (Radarr's
    `ParsingService` and `FindByTitle`).
- 17f: indexers, download clients and connections for both libraries
  (owner): one entry in the UI with a checkbox per library; stored as a
  linked copy per library so each API shows an exact record, the shared
  fields kept in step, the library fields (categories) per copy; `/api/v3`
  provider routes. Split:
  - 17f1 (D129): indexers: library and link per row, Radarr's Newznab and
    Torznab fields, `/api/v3/indexer`.
  - 17f2 (D130): download clients the same way (Radarr's movie
    categories and priorities), `/api/v3/downloadclient`; a movie
    indexer's client then the movies' copy.
  - 17f3 (D131): connections, `/api/v3/notification`.
  - 17f4 (D132): the UI: one entry per linked indexer, client and connection
    with a checkbox per library.
- 17g: finding movies: Radarr's decision specifications (minimum
  availability and the rest), interactive search, RSS sync, the movie
  search commands, grabs, the queue, tracked downloads, history,
  blocklist and failed downloads for movies. In four steps:
  - 17g1 (D133): judging a movie release: custom formats on movie
    releases, movie profiles through the shared upgrade rules, Radarr's
    language aggregation, its specifications that need no download state
    and its release ordering. Pure, with Radarr's test cases.
  - 17g2 (D134): movie searches: Radarr's indexer requests, interactive
    search (`GET /api/v3/release`), the release cache, the movie page's
    Interactive Search; Radarr's movie indexer settings.
  - 17g3: grabbing movies, in three:
    - 17g3a (D135): movie downloads, history and blocklist tables, the
      grab, `POST /api/v3/release`, the Interactive Search's grab.
    - 17g3b (D136): the history and blocklist routes, the
      specifications reading them, history in release resources.
    - 17g3c (D137): pending releases and the delay for movies, push,
      already imported.
  - 17g4: tracked movie downloads, the queue, failed downloads, RSS sync
    and searches (D138):
    - 17g4a (D138): polling the movie clients, the queue's reads
      (`/api/v3/queue`, details, status, pending releases in it) and
      its specification.
    - 17g4b (D139): removing and grabbing from the queue, failed
      downloads (with `POST /api/v3/history/failed/{id}`), `MoviesSearch`.
    - 17g4c (D140): RSS sync for movies, the missing movie search
      (cutoff unmet comes with movie files in 17h).
- 17h: importing movies: movie files placed and named by Radarr's naming
  settings, media management, rename, disk scan, extras and metadata
  files; manual import; `CutoffUnmetMoviesSearch` (D140). In five:
  - 17h1 (D141): movie files (table, `/api/v3/moviefile`, on the movie
    resources, read by the judge), Radarr's naming settings
    (`/api/v3/config/naming`) and file name builder, new movies' folders
    by the folder format, `CutoffUnmetMoviesSearch`.
  - 17h2 (D142): importing finished movie downloads (Radarr's import
    specifications, placing and naming the file, `downloadFolderImported`
    history, the tracked download imported).
  - 17h3: rename, disk scan, moving movie folders. In three:
    - 17h3a (D143): rename (`/api/v3/rename`, `RenameMovie`, Radarr's
      `RenameFiles` with a `movieId`).
    - 17h3b (D144): disk scan (`RescanMovie`, after refreshes): files
      added and removed.
    - 17h3c (D145): moving movie folders (`MoveMovie`, the movie PUT's
      `moveFiles`; the movie editor's comes with the editor in 17i).
  - 17h4: extras and metadata files for movies.
    - 17h4a (D146): subtitles and other extras (imported with the movie
      file, moved on renames, recycled with it, found by the scan;
      `/api/v3/extrafile`).
    - 17h4b1 (D147): movie covers kept on disk and movie credits
      (`/api/v3/mediacover`, `/api/v3/credit`), which the NFOs need.
    - 17h4b2 (D148): metadata consumers per library (each library's
      own, not linked) and Radarr's `/api/v3/metadata`; its
      `/api/v3/config/metadata` (certification country) comes in 17i.
    - 17h4b3 (D149): the Kodi consumer's movie files (NFO and images)
      after imports, scans, refreshes and renames.
    - 17h4b4 (D150): Emby (Legacy)'s `movie.xml`, Roksbox's and WDTV's
      files, and metadata files already in a movie folder after a scan.
  - 17h5: manual import for movies; the movie naming settings and the
    movie's file on the Movies pages. In two:
    - 17h5a (D151): Radarr's `/api/v3/manualimport`, the `ManualImport`
      command for movies and `DownloadedMoviesScan`.
    - 17h5b (D152): the pages: manual import for movies, the movie
      naming settings, the movie's file on its page.
- 17i: the rest of `/api/v3`, in parts:
  - 17i1 (D153): the movie editor (`/api/v3/movie/editor`, its
    `moveFiles` a `MoveMovie` per movie), a new movie's refresh, scan
    and `searchForMovie` (Radarr's `RefreshMovie` with `isNewMovie`);
    the shows' searches after an add, which never ran.
  - 17i2 (D154): the calendar and its iCal feed, Wanted (missing,
    cutoff unmet).
  - 17i3 (D155): alternative titles, `/api/v3/config/metadata` (the
    certification country refreshes use) with its setting on Settings >
    Movies.
  - 17i4a (D157): collections kept as movies refresh,
    `RefreshCollections` from TMDB (daily, 15 days per collection),
    `/api/v3/collection` reads and edits.
  - 17i4b (D158): monitored collections adding their missing movies
    (Radarr's `SyncCollectionMovies`, through the add path the API
    shares), queued after a monitored collection is kept, and Movies >
    Collections.
  - 17i5a (D159): import list exclusions (`/api/v3/exclusions`), set
    by a delete's `addImportExclusion` (the API, the editor, the delete
    page), honoured by the collections.
  - 17i5b1 (D160): movie import lists stored and served
    (`/api/v3/importlist`, `/api/v3/config/importlist`) with the lists
    that need neither OAuth nor Radarr's metadata server: Radarr, Custom
    Lists, RSS List, StevenLu Custom, Plex Watchlist RSS.
  - 17i5b2 (D161): the movie list sync: fetch, TMDB matching, adds
    with each list's options, exclusions, Radarr's clean library levels;
    one `ImportListSync` for both libraries.
  - 17i5b3a (D162): `/api/v3/importlist/movie` (discover): the lists'
    movies with TMDB's details kept by the sync, TMDB's trending and
    popular movies, adding from it.
  - 17i5b3b (D163): Settings > Movies > Import Lists: the movie lists
    through the provider pages, the clean library level, Sync Lists and
    the movie exclusions.
  - 17i5b4 (D164): Movies > Discover: the lists' and TMDB's movies
    filtered and sorted, the selected ones added or excluded.
  - 17i5b5 (D165): the TMDb lists (Popular, List, Company, Keyword,
    Person) through the server's TMDB client.
  - 17i5b6a (D166): Radarr's messages for a movie's notice: Webhook,
    Discord, Telegram, Emby / Jellyfin; a movie copy's Webhook test.
  - 17i5b6b (D167): movie notices queued at their events to the movie
    connections (tags by movie, health once per linked pair).
  - 17i5b7 (D168): health for movies: `/api/v3/health` over the
    movies' folders, clients and indexers with Radarr's checks; both
    libraries' issues announced together.
  - 17i5b8a (D169): Radarr's system routes over the shared state
    (tasks, backups, logs, restart, shutdown).
  - 17i5b8b1 (D170): filesystem, disk space, the download client
    settings, remote path mappings, languages, indexer flags.
  - 17i5b8b2 (D171): the host, UI and media management settings
    (Radarr's own fields beside the shared ones).
  - 17i5b8c (D172): custom filters, parse, movie import and folder.
  - 17i5b8d (D173): auto tagging for movies (Radarr's conditions).
  - 17i5b8e (D174): the movies' auto tagging rules on Settings > Tags.
  - 17i5b9 (D175): the movies on the Calendar and Wanted pages.
- 17j (done): import from Radarr, like the Sonarr import (owner; D176):
  - 17j1 (D176): reading `radarr.db`, the plan and dry run, the settings
    (tags, root folders, quality definitions, custom formats, quality
    profiles, delay and release profiles, naming), `--import-radarr`
    and the `ImportRadarr` command.
  - 17j2 (D176): movies (added from TMDB with Radarr's settings) and their
    files, collections' settings, import list exclusions.
  - 17j3a (D176): indexers, download clients, connections, remote path
    mappings; release profiles get their indexer.
  - 17j3b (D176): import lists, metadata consumers, auto tagging.
  - 17j4 (D176): Settings > Import from Radarr.

## Step 18: the Sonarr UI's missing tools (D108) (done)
The owner (2026-12-16), after looking at the live instance: the pages
work, but much of upstream's frontend around them is missing. This step
runs before 17e3. The plain table stays the series index's default
view. Found by crawling every page against `frontend/src` at the
reference commit. Each part is its own PR:
- 18a: Wanted shows the air date when TMDB gives no air time, newest
  first as upstream's default.
- 18b1 (D109): the series index: Posters and Overview views beside the
  table, upstream's filters (all, monitored, unmonitored, continuing,
  ended, missing episodes), its sort keys, the footer's totals, Update
  All and RSS Sync.
- 18b2 (D110): the series index's custom filters (upstream's filter
  builder, kept through `/api/v5/customfilter`).
- 18b3 (D111): the series table's column options (which columns show, and
  upstream's other columns: type, previous airing, added, latest season,
  year, path, genres, rating, certification, release groups, tags).
- 18c1 (D112): series details: each episode's file (quality, size;
  languages, release group and formats on hover), collapsible seasons
  with their size, tags, alternate titles, certification, rating and
  links.
- 18c2 (D113): episode details (summary, file, history), series history
  and Preview Rename per season.
- 18c3 (D114): interactive search per episode and season.
- 18d1 (D115): `/api/v5/seasonpass` (upstream's Season Pass: flags and a
  monitoring choice for many series).
- 18d2 (D116): select mode on the series index: Edit, Rename Files, Set
  Tags, Update Monitoring (Season Pass), Delete (with files).
- 18e (D117): the calendar: Month, Day, Forecast and Agenda views beside the
  week, air times where known, status colours and their legend, the
  monitored filter and Search for Missing.
- 18f1 (D118): the queue's tools: sortable columns, custom formats,
  Refresh, the unknown series filter, selecting items to remove or grab.
- 18f2 (D119): history filters, details and Mark as Failed; blocklist details
  and removing several.
- 18f3 (D120): Wanted selection, sorting, filters and Search All for cutoff
  unmet.
- 18g1 (D121): Settings > Tags: each tag's uses and details, deleting
  unused tags.
- 18g2a (D122): Auto Tagging's rules, `/api/v5/autotagging`, tags
  applied when series are refreshed or edited.
- 18g2b (D123): Auto Tagging on the Tags page: the rules and their form.
- 18g3 (D124): System > Events: the database log (D3) and `/api/v5/log`.
- 18h (D125): the UI settings in use: Light and Auto themes, colour-impaired
  mode, header colour.

## Step 19: music (Lidarr) (D177) (done)
The owner (2026-12-21): the last media type. Denkeeper does what Lidarr
does, beside the shows and movies. Lidarr's API v1 is served at
`/api/v1` with the same API key (no clash with `/api/v5` or `/api/v3`);
the UI gets Music under Movies and the music settings. Reference:
Lidarr's `develop` branch, cloned read-only beside the others. The
library is the third `Library` (D98's split: shared tags, account,
general settings, providers entered once; separate root folders,
naming, profiles, lists). Each part is its own commit, in this order:
- 19a (this plan, D177).
- 19b: the music library, in four parts (profiles before the artists
  that name them):
  - 19b1 (D177): `Library::Music` everywhere a library is chosen (parts
    not built yet give music nothing, or the shows' behaviour where no
    route reaches it); the per-library tables take `music`.
  - 19b2 (D177): Lidarr's qualities (its own ids), default definitions and
    profiles, and metadata profiles (primary and secondary album types,
    release statuses), which decide the albums an artist gets; seeded.
  - 19b3a (D177): a MusicBrainz client in `denkeeper-metadata` (1
    request a second, Denkeeper's User-Agent with the project URL,
    bounded retries; a fake MusicBrainz under `tests/support`); an
    artist with its wanted albums, releases and tracks, and artist
    search, as Lidarr's `SkyHookProxy` maps them (release groups to
    albums, releases to tracks).
  - 19b3b (D177): the music tables (artists and their metadata, albums,
    album releases with media, tracks); artist refresh into them
    (Lidarr's refresh services; lookup comes with the API in 19b4).
  - 19b4a (D177): `/api/v1` beside v3 and v5 with Lidarr's spec
    vendored: `system/status` (`appName` "Lidarr"), `command`, `tag`
    (with artist usage), `rootfolder` (with Lidarr's name and add
    defaults, editable), `qualitydefinition`, `qualityprofile` and
    `metadataprofile` (read).
  - 19b4b (D177): `artist` (list, get, lookup, add, edit, delete) with
    Lidarr's add validators, the MusicBrainz client in the server's
    state, `RefreshArtist` (and the scheduled refresh).
  - 19b4c (D177): `album` (list, get, monitor), `search`.
  - 19b4d (D177): album art from the Cover Art Archive, artist images
    from fanart.tv with an optional key.
- 19c: the Music pages: artist index, artist details (albums by type,
  monitoring), album details (releases, tracks), add from MusicBrainz,
  edit, delete; Music in the sidebar under Movies.
  - 19c1 (D177): Music in the sidebar, the artist index, Add New, the
    artist's page (albums by type, monitoring, refresh), edit, delete;
    Settings > Music (music root folders with their add defaults).
  - 19c2 (D177): the album's page (releases, the monitored one chosen,
    tracks), with Lidarr's `/api/v1/track`.
- 19d: music profiles, separate from the others: editing quality
  definitions, quality and metadata profiles (19d1, D177); custom formats
  with Lidarr's conditions and format scores (19d2, D177); delay and release
  profiles (19d3, D177).
- 19e: the music parser: Lidarr's `Parser` with its fixtures
  (`QualityParserFixture`, `MusicParserFixture`, `ArtistTitleInfoFixture`
  and the rest) beside the others: the quality parser (codecs,
  bitrates, bit depth; 19e1, D177), the title parser (artist, album, year,
  discographies, release group; 19e2, D177), matching a release to an artist
  and albums (`ParsingService`; 19e3, D177).
- 19f: indexers, download clients and connections for the third
  library: a linked copy per library as D129-D131 (the link groups take
  a third copy), Lidarr's fields (music categories, `t=music` searches,
  the music category and priorities), Lidarr's connection events,
  `/api/v1` provider routes, a third checkbox in the UI. In parts:
  19f1 indexers (D177), 19f2 download clients (D177), 19f3 connections (D177), 19f4
  the settings pages' third checkbox (D177).
- 19g: finding albums: Lidarr's decision specifications, interactive
  search, RSS sync, `AlbumSearch`, `ArtistSearch`, the missing and
  cutoff unmet searches, grabs, the queue, tracked downloads, history,
  blocklist, failed downloads; in parts like 17g. 19g1 Lidarr's search
  requests and capabilities (D177), 19g2a its specifications (D177),
  19g2b its decision and ordering (D177), 19g2c the judge loaded and
  interactive search (D177), 19g3a grabbing a release (D177), 19g3b
  history and blocklist routes (D177), 19g4a polling music clients
  (D177), 19g4b Lidarr's queue reads (D177), 19g4c the album and
  artist search commands (D177), 19g4d failed music downloads and queue
  removal (D177), 19g5a music pending releases (D177), 19g5b RSS sync for music
  (D177), 19g6 the missing album search and the add's search (D177);
  the cutoff unmet search moves to 19h, with the track files it reads.
- 19h: importing tracks: reading audio tags (`lofty`, pure Rust);
  Lidarr's identification (candidate releases, `DistanceCalculator`,
  the Munkres track mapping, its `IdentificationService` test cases)
  by tags, names and durations; import decisions; naming (Lidarr's
  `FileNameBuilder`: artist and album folders, track and multi-disc
  formats); rename, rescan, manual import, `DownloadedAlbumsScan`;
  extras (lyrics, cover files) and the metadata consumers' files
  (Kodi's `artist.nfo` and `album.nfo`, Roksbox, WDTV); in parts.
  19h1 the distances and the track mapping (D177), 19h2 reading audio
  tags (D177), 19h3 track files: the table, `/api/v1/trackfile`,
  statistics, decisions reading them (D177), 19h4a grouping a folder's
  files, 19h4b identifying them as library releases, 19h5a names filling
  missing tags, 19h5b import decisions, 19h5c naming, 19h5d importing
  approved files, 19h5e1 music downloads imported by the poll, 19h5e2
  `DownloadedAlbumsScan`, 19h5e3 Wanted and `CutoffUnmetAlbumSearch`,
  19h5e4 Settings > Music > Naming, 19h6a renaming track files, 19h6b1 the music disk scan, 19h6b2 what queues it, 19h7a manual import's listing, 19h7b `ManualImport` for music, 19h7c Music > Manual Import, 19h8a lyric and other extra files, 19h8b1 `/api/v1/metadata`, 19h8b2a the music consumers' texts, 19h8b2b writing them (D177). 19i1 the settings routes, 19i2 the calendar, 19i3a moving artists and the artist editor, 19i3b Album Studio, 19i3c the artist folder by the naming settings, 19i4 the shared system routes, 19i5 parse, 19i6 health, 19i7a import list exclusions, 19i7b music import lists stored and served, 19i7c the music list sync, 19i7d the music list pages, 19i8a music auto tagging, 19i8b on Settings > Tags, 19i9 release push, 19i10a albums kept by refreshes and `RefreshAlbum`, 19i10b `POST /api/v1/album`, 19i10c the music list sync's album adds, 19i10d albums on Music > Add New, 19i11a albums on the Calendar, 19i11b the music's Wanted lists, 19i12a Lidarr's notification messages, 19i12b music notices queued at their events (D177).
- 19i: the rest of `/api/v1` and its pages: calendar, wanted,
  `albumstudio`, `track`, `trackfile`, history, `parse`, rename, the
  import lists (MusicBrainz series, Last.fm user and tag with the
  user's Last.fm key, Headphones, Lidarr, custom) and exclusions,
  health checks, auto tagging, Calendar and Wanted, in parts.
  Not ported: Spotify lists (they sign in through Lidarr's own OAuth
  service) and Lidarr Lists (Lidarr's hosted service).
- 19j: writing audio tags: Lidarr's `retag` and the "write audio tags"
  setting with `lofty`, off by default as in Lidarr. In parts: 19j1
  writing a file's tags and Lidarr's diff, 19j2 the tags written by the
  setting after imports and refreshes, 19j3 `/api/v1/retag` and the retag
  commands, 19j4 the artist's Preview Rename and Preview Retag (D177).
- 19k: fingerprinting, optional: Chromaprint in pure Rust
  (`rusty-chromaprint`) and AcoustID lookups with the user's own key,
  for files whose tags don't identify them; Lidarr's "allow
  fingerprinting" setting. In parts: 19k0 the dependencies, 19k1 a
  file's fingerprint, 19k2 the AcoustID client and the user's key, 19k3
  identification by fingerprints (D177).
- 19l: import from Lidarr, like the Sonarr and Radarr imports, last:
  from Lidarr's schema at the reference commit (migration 81) with
  made-up rows, as the owner has no Lidarr install to test on. The
  owner may drop it. In parts: 19l1 reading `lidarr.db`, the plan, the
  settings, `--import-lidarr`; 19l2 artists with their albums'
  monitoring and track files, exclusions; 19l3 indexers, download
  clients, connections, path mappings, import lists, metadata
  consumers, auto tagging; 19l4 the page and `ImportLidarr`.


## Step 20: several versions of a movie or series (D186) (done)
The owner (2026-12-23, D184): the most asked-for feature across
Sonarr's and Radarr's trackers. An item keeps its main version, which
is all the Sonarr and Radarr APIs show, and may have extra versions,
each with its own name and quality profile, whose files sit in the
item's folder with the version's name after the main file name
(`Movie (2020) - 2160p.mkv`). Movies first, then series. Each part is
its own commit:
- 20a: movie versions stored (`movie_versions`, `movie_version_files`),
  added, edited and removed on the movie's page; their file names; the
  movie's scans leaving version files alone.
- 20b: a version's judge (its profile, its file, its downloads and
  history), interactive search and grabbing for a version; downloads
  and history carry the version, the main's reads leave it out.
- 20c1: a version's downloads imported into its file (upgrades within
  the version); its file deleted from the page and with the version;
  scans dropping a vanished version file.
- 20c2: a version's files found by scans, renamed with the movie's;
  failed downloads of a version recorded as its own.
- 20d: automatic searches, missing and cutoff searches and RSS sync
  judging each monitored version; `MovieVersionsSearch` for a
  version's own search and its failed downloads.
- 20e: series versions, the same steps for episodes:
  - 20e1: storage (versions, their episode files and coverage, the
    download and history links), the series page's Versions section,
    scans leaving version files alone and forgetting vanished ones.
  - 20e2: a version's judge, interactive search and grabs for an
    episode or season of a version.
  - 20e3: a version's downloads imported into its own files.
  - 20e4: scans adopting version-named files, renames, failures.
  - 20e5: automatic searches and RSS for series versions,
    `SeriesVersionsSearch` for a version's own search and its failed
    downloads.

## Step 21: the rest of the owner's feature program (D184) (done)
In the owner's order, each its own commit:
- 21a: stalled downloads (D187): a download Denkeeper grabbed that
  hasn't moved for the set minutes is failed as a failed download is.
- 21b: a deleted movie's download removed through Activity > Cleanup's
  removal (D188; series' and artists' too).
- 21c: custom filters with OR; dismissable and snoozable health
  warnings:
  - 21c1: OR groups in the series' custom filters (D189).
  - 21c2: the Movies list's custom filters, with OR (D185 left them
    for this step).
  - 21c3: health warnings dismissed or snoozed (D190).
- 21d: the small wins listed in D184, one commit each (D191):
  - 21d1: RSS sync up to once a day.
  - 21d2: Hardlinks Only: a torrent's import fails rather than copy.
  - 21d3: a warning before leaving an unsaved form.
  - 21d4: pause tasks and cancel all queued ones.
  - 21d5: System > Recycle Bin: browse, restore, delete, empty.
  - 21d6: the Indexer custom format condition.
  - 21d7: blocklisting a release from search results.
  - 21d8: a mass rename previewed before it runs.
  - 21d9: a movie's title chosen among its others.
  - 21d10: an artist's aliases in indexer searches.
  - 21d11: an artist's albums monitored by release type.
  - 21d12: a MusicBrainz link pasted into Add New.
  - 21d13: the DSD music quality.
  - 21d14: Withdrawn, Expunged, Cancelled and Unknown release statuses.
  - 21d15: a self-hosted MusicBrainz mirror.
  - 21d16: the health check says why an indexer rests.
  - 21d17: your own words in a series' interactive search.
  - 21d18: previous and next episode on an episode's search.
  - 21d19: album primary and secondary type naming tokens.
  - 21d20: artist folders by sort name.
- 21e: single-file albums with a cue sheet, split into per-track FLAC.
  - 21e1: the cue sheet parser (`denkeeper-parser::cue_sheet`).
  - 21e2: cutting an image into FLAC tracks, tagged from the sheet.
  - 21e3: the download import and DownloadedAlbumsScan cut images.
    Done; step 21 is done.

## Step 22: findings from installing on a real server (D194 to D196) (done)
Collected while the owner installs on a real server, and started once
the list is complete.
- 22a: a dry run's sandbox proven at start. The sandboxed child tries
  to make a file outside its writable folders and expects it refused.
  If the write succeeds, it deletes the file and warns that the kernel
  isn't enforcing the sandbox. Today the status comes only from
  Landlock's answer to `restrict_self` (`write_sandbox.rs`), passed to
  the child in its environment.
- 22b: the install guide's gaps:
  - `trusted_networks` shown as a list of quoted strings.
  - a socket URL for a server on another port and socket folder
    (`?host=...&port=...&user=...&password=...`) and percent-encoding
    the password.
  - the creation commands pointed at the right server
    (`-h <socket folder> -p <port>`) when several are installed.
  - why the log folder must be absolute under systemd: the default
    `log` is relative to the working folder, `/` for a service.
- 22c: the imports finish at once and fetch metadata afterwards. Today
  the Sonarr import fetches each series from TMDB, one after another,
  before the next (`sonarr_import/apply_library.rs`), so a large library
  takes many minutes. Instead (as built; D194):
  - The settings and providers are written at once. Each series, movie,
    collection or artist is staged in PostgreSQL with everything the old
    database knew of it (episodes, files, albums, tags, profile), so the
    staging survives a restart (the fixed decision on persistent state),
    and the import command finishes.
  - A background job (`ImportLibrary`) adds the staged items a few at
    a time through the inline import's own code, so each appears whole
    or not at all and nothing else has to skip half-made items (the
    first idea was placeholder series that scans and searches left
    alone). It resumes after a restart.
  - The import page shows the job's progress and what each item became.
  - Radarr's import (TMDB) and Lidarr's (MusicBrainz, one request a
    second) the same way; Lidarr's gains the most.
- 22d: TMDB requests faster. The client spaces requests 50 ms apart
  (`tmdb_client.rs`, 20 a second); move to just below TMDB's limit
  (check its documented limit first; about 40 a second if it's still
  about 50). The spacing only helps when requests overlap: a
  one-at-a-time import is held back by each request's round trip, so
  22c's job fetches a few series at once under the shared spacing.
- 22e: one import page for all three. Settings > Import takes the old
  database's path and which program it's from (Sonarr, Radarr or
  Lidarr), and checks the file matches before reading it (a
  `radarr.db` given as Sonarr's is refused with a reason). The three
  pages today (`/settings/import`, `/settings/movies/import`,
  `/settings/music/import`) lead to it.
- 22f: an import shows its progress while it runs: its stage (reading,
  settings, library, metadata), how far through (`142 of 610 series`,
  as a bar and a percentage), the item it's on, and the problems so
  far. The progress is kept in PostgreSQL with the command, so it
  survives a reload and a restart, and the page updates itself (the
  live updates of step 8c). A run that hasn't moved for a while says
  so, so a stall is visible without the logs. 22c's background job
  shows the same way.
- 22g: a season search grabs the whole season before its episodes.
  Anime seasons especially: indexers list a lone first episode beside
  the season pack, and today's ranking (upstream's
  `DownloadDecisionComparer`: quality and custom format score before
  episode count, `release_search.rs`) can grab the lone episode first;
  the pack then overlaps a grab of the same run and is skipped, and
  later the queue check (`profile_specs.rs`, upstream's
  `QueueSpecification`: any episode in the queue at equal or better
  preference) rejects it. The owner's choices (2026-12-25):
  - In a season search, an approved release covering the season's
    wanted episodes wins over single episodes even when a single is of
    better quality or scores higher; singles only fill episodes no
    approved pack covers. The profile still decides what is approved;
    a better single can come later as an upgrade.
  - A lone episode the pack covers is not grabbed at all.
  - A pack is not rejected because some of its episodes are already
    downloading as singles, when it brings wanted episodes nothing in
    the queue covers; the singles keep downloading.
  A decision entry, since it departs from upstream.
- 22h: music already on disk. Adding a music root folder scans it, but
  files of artists not in the library stay unmatched: Lidarr's
  `addNewArtists` isn't read (D177, 19h6b1). The owner's library has
  never been in Lidarr, so the artists must come from the files: their
  MusicBrainz tags where present, otherwise artist and album tags or
  folder names looked up on MusicBrainz, added with the root folder's
  defaults. The owner's choice (2026-12-25): a page to review the
  matches first, as Series > Library Import: each unmatched folder with
  the artist it was taken for, the user confirms or corrects each match
  before anything is added, and nothing is added automatically.

## Step 23: album-first music, as the files are (D198) (done)
The owner's music is one folder per album (some with disc subfolders,
some inside a container folder), largely soundtracks, compilations and
fan music. Library Import took each folder for an artist (D196), and the
default metadata profile keeps only studio albums, so the Music page
showed artists and not the albums on disk. The owner wants the albums
as they are, named, tagged and with covers, for a media server to show.
The owner's choices (2026-12-25): albums MusicBrainz doesn't know become
local albums; matched albums are moved into Artist/Album folders; of two
copies of a track the better is kept and the other listed on Cleanup.
- 23a: the folders are albums. Library Import walks a root folder for
  album folders: a folder with audio files, or one whose subfolders are
  discs (`Disc 1`, `CD2`, `Disk I`, `Disc 2 - ...`); a folder without
  audio files is a container and its folders are looked at in turn. A
  folder with audio files and album folders too is both. Each album
  folder's files are grouped (as an import groups them) and each group
  is identified as a MusicBrainz release: its release or album ids in
  the tags, else a search by album and album artist from the tags, else
  the folder's name, else the files' fingerprints; the candidates'
  releases are compared with the files by Lidarr's distance (tracks,
  durations, titles, numbers), and the best are kept for the review.
  WMA files, whose tags can't be read, go by their names.
- 23b: local albums. A group nothing fits closely enough can be added
  as a local album: its title, artist, year, discs and tracks from its
  tags and file names, its cover from the folder's front image. Local
  artists and albums are marked in the schema; a refresh never asks
  MusicBrainz about them nor removes them; searches and upgrades leave
  them out. A local album under an artist already in the library
  belongs to that artist; otherwise a local artist is made, or Various
  Artists for compilations.
- 23c: adding moves the files. A confirmed album is added with its
  artist (from MusicBrainz, or local); the artist is new with no other
  album monitored, its folder named by Settings > Music > Naming under
  the root folder; the album is monitored. Its files are imported into
  the album through the import's own steps: moved, renamed by the
  naming settings, tagged (MusicBrainz ids too) with the cover
  embedded, whatever the tag-writing setting says. The folder's other
  files go with them: images (a scans or artwork folder as it is), logs,
  cue sheets, notes; playlists, checksum files and system files
  (`desktop.ini`, `Thumbs.db`) don't, as they name the old files. A
  `cover.jpg` is left in each album folder (the Cover Art Archive's, or
  the folder's own front image). The old folder is removed once nothing
  of value is left in it.
- 23d: copies. Where a folder has a track twice (FLAC and Opus), the
  import keeps the better by quality as the track; the other stays where
  it was and is listed on Activity > Cleanup ("a better copy is in the
  library") to remove or keep. Nothing is deleted without the user.
- 23e: a metadata profile that keeps every type and status
  ("Everything"), given to the artists Library Import adds, so their
  soundtracks, compilations, EPs and singles show.
- 23f: the Music page's Albums view: the albums with files, as covers
  with title, artist and year, paged; and the review page shows albums
  (with their tracks' fit) rather than artists.

## Step 24: a limited API key for Foxden (D199) (done)
Foxden, the media server, stops autoplay at a gap in the episode numbers
and warns that the episodes between are not in the library. It guesses
from the numbers alone. With Denkeeper's episode list it could tell an
episode that aired and is wanted but has no file (warn, offer a search)
from one that hasn't aired, isn't wanted, or is numbered differently.
The owner chose (2026-12-25) to let Foxden read Denkeeper, optionally.
Foxden should not hold the full API key, which can change every setting
and read every provider's secrets.
- 24a: a second, limited API key, generated, replaced or removed on
  Settings > General and kept in `host_settings`. It reads the library
  (series, episodes, files, calendars, wanted, queue, command status,
  covers, system status, in all three APIs) and queues searches
  (`EpisodeSearch`, `SeasonSearch`, `SeriesSearch`, `MoviesSearch`,
  `AlbumSearch`, `ArtistSearch`); anything else answers 403. A change
  takes effect at once.
- Foxden's side (its own project): the connection, the gap check's use
  of it, and the search button.

## Step 25: Sonarr's API v3 (D230)
The owner (2026-12-29): Ombi treats Sonarr's v5 as an extension and
needs v3 for the rest, so it won't work until v3 is served. This
reopens D2.
- The clash: `/api/v3` is Radarr's (D98). Sonarr's v3 and Radarr's share
  paths with other meanings (`system/status` names the app;
  `qualityprofile`, `rootfolder`, `command`, `queue`, `history` and
  more), so one `/api/v3` can't be both.
- Proposed (owner to confirm): each API also under its program's prefix,
  `/sonarr/api/v3`, `/radarr/api/v3` and `/lidarr/api/v1`; bare
  `/api/v3` stays Radarr's and `/api/v5` stays Sonarr's. Ombi, Overseerr
  or Jellyseerr and Prowlarr take a base URL per app (`/sonarr`).
- 25a: the prefixes and the routing; the API tests run under them.
- 25b: Sonarr's v3 contract vendored from the reference commit
  (`src/Sonarr.Api.V3`), its resources mapped onto v5's handlers
  (series, episodes, episode files, lookup, quality and language
  profiles, root folders, tags, commands, queue, history, calendar,
  wanted, system status), spec-checked as `api_v5/` is.
- 25c: what Ombi calls, checked against its source, with a test.
- Done (D232): 25a and 25b, and 25c against Ombi's source; the owner's
  own Ombi is the last check.

