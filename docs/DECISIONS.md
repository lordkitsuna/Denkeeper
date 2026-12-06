# Decisions

Each entry: the decision, why, and what it rules out. Newest at the bottom.

## D1. License: GPL-3.0-only (2026-12-06)
Sonarr is GPLv3 (plain v3 text, no "or later" notice), and we port its
behaviour, parser rules and test cases. A derived work must stay GPLv3, so we use
`GPL-3.0-only`.

## D2. API compatibility target: Sonarr API v5 only (2026-12-06)
We match `/api/v5` as defined by `src/Sonarr.Api.V5/openapi.json` at the
reference commit in `AGENTS.md`. This is a rewrite, not a drop-in clone, so v5 is
the compromise. `/api/v3` is not served.
Known gap: clients that still speak only v3 (Prowlarr app sync,
Overseerr/Jellyseerr, Recyclarr and others at the time of writing) won't work
until they support v5. Revisit if a v3 shim becomes worth it.
Compatibility means same paths, methods, field names, casing, enum strings,
status codes and auth (`X-Api-Key` header or `apikey` query). Behaviour behind
the contract may differ where Sonarr's behaviour is a known bug.

## D3. Database: PostgreSQL 19 only (2026-12-06)
No SQLite. One database for main data and logs, with separate schemas. The
schema carries the integrity rules: foreign keys, unique constraints, `jsonb`,
`timestamptz`. Driver: `sqlx` (pure Rust, compile-time checked queries, offline
data committed).

## D4. Listeners: Unix socket first, TCP HTTP/1.1 fallback (2026-12-06)
Every instance sits behind nginx. The primary listener is a Unix domain socket
that nginx proxies to; a TCP listener (HTTP/1.1) is the fallback for setups
that can't use the socket. nginx handles TLS, HTTP/2 and HTTP/3 and compression;
the app does none of these. Forwarded headers are trusted only from the socket or
from configured proxy addresses.
Consequence: no TLS stack in the app; static files and images may be served by
nginx through `X-Accel-Redirect`.

## D5. Web UI: server-rendered with axum, minimal JS (2026-12-06)
The UI is rendered on the server and should look and feel like Sonarr's. JS only
where the interaction can't be done without it (for example live queue
progress, drag-and-drop ordering). Templating crate is decided in the UI step.
Live updates: proposed Server-Sent Events (fine over HTTP/1.1 behind nginx with
buffering off) instead of Sonarr's SignalR; to confirm in the UI step.

## D6. State is persistent and explicit (2026-12-06)
Sonarr keeps tracked downloads and parts of the command queue in memory and
reconstructs state from history, which causes stuck imports, lost queue items
and duplicate commands after restarts. Here:
- downloads are a persisted state machine keyed on `(download_client_id,
  download_id)`, every transition logged in the same transaction;
- history is an append-only event log, never the source of current state;
- commands are a Postgres job table (`FOR UPDATE SKIP LOCKED`, leases with
  heartbeat, `LISTEN/NOTIFY` wake-ups, unique key against duplicates).

## D7. Pure Rust where reasonable (2026-12-06)
`unsafe` forbidden workspace-wide. rustls instead of OpenSSL. A C dependency
needs a decision entry saying why.

## D8. A download whose files are all handled leaves the queue (2026-12-06)
Sonarr bug this fixes: queue items stuck in `importBlocked` with "Episode file
already imported at ...". Cause, in Sonarr at the reference commit:
- A download only becomes `Imported` when every episode *parsed from the release
  title* has a `DownloadFolderImported` history row for that download id
  (`CompletedDownloadService.VerifyImport` and
  `TrackedDownloadAlreadyImported.IsImported`). A pack missing an episode, a title
  that maps to more episodes than the files hold, or episode ids that changed
  in a metadata refresh (the code comments on this edge case) means it never
  passes.
- So the next poll imports the same folder again. Files already taken are
  rejected by `EpisodeImport/Specifications/AlreadyImportedSpecification`, and the
  rejection is treated as a blocking problem (`SetStateToImportBlocked`), so the
  item stays in the queue forever and has to be removed by hand.
How we do it:
- Track each file in a download in a table, keyed on (download, relative path)
  with size and mtime: `imported` (with the episode file it became), `skipped`
  (sample, extra, not wanted, not an upgrade) or `rejected` (needs the user).
- A file already imported from this download is `imported`, never a rejection.
- The download is done when no file is left pending or `rejected`; it moves to
  `imported` in the same transaction and leaves the queue. Episodes the title
  promised but the files didn't hold are not a queue problem: they stay missing
  and are searched for as usual. A status message notes them on the history entry.
- Only real problems keep an item in the queue as `importBlocked`, such as an
  unknown series, unparseable files or a permissions error.
- If the client can't remove the download yet (torrent still seeding, or
  removal turned off), we keep tracking it for later removal but don't list it in
  the queue. API v5's `TrackedDownloadState` enum is unchanged; we just stop
  returning finished items.

## D9. Database stack details (2026-12-06)
- sqlx 0.9 with `tls-rustls-ring-webpki`. `ring` contains some C and assembly;
  it is the usual rustls backend and far smaller than OpenSSL or aws-lc-rs, so it
  is accepted under D7.
- Times are `chrono::DateTime<Utc>` in Rust and `timestamptz` in SQL.
- API-visible ids are `integer` (int32), like Sonarr's.
- Enum-like columns are `text` with CHECK constraints holding the API v5
  strings, not Postgres enum types: no translation layer, and adding a value is
  a constraint change, not an `ALTER TYPE`.
- Queries use the checked macros with offline data in `.sqlx/` (STYLE.md).
- Database tests run behind the `db-tests` feature against a real PostgreSQL 19,
  one fresh database per test (`#[sqlx::test]`).

## D10. Season searches try packs first, for every series type (2026-12-06)
Requested by the owner: searching anime spends many indexer API calls on
per-episode queries, which some indexers penalize. Evidence in FINDINGS.md.
How we search a season (season search command, or a missing search that groups
several episodes of one season):
1. Pack queries first: the season query for every title alias, plus for anime
   the free-text title queries that find batches, whatever the indexer's
   "standard format" setting.
2. Run the decision engine on those results. If accepted releases cover every
   wanted episode of the season, grab them and stop: no per-episode queries.
3. Otherwise search per episode, but only for wanted episodes that step 2 left
   uncovered.
Step 1 is skipped for a season that is still airing (an episode that hasn't
aired yet and isn't within 24 h), where packs can't exist yet; for anime the
search then goes per episode for what's wanted, for other types the season query
already returns single episodes. An episode with no air date counts as aired
when a later episode of the same season has aired; Sonarr treats it as not
aired, which sends whole finished seasons to per-episode search.
Also: each search logs how many indexer requests it made, and identical
queries to one indexer inside a single search are sent once.
API: unchanged; this is behaviour behind the same commands.

## D11. API key: generated, stored in the database, overridable (2026-12-06)
Sonarr generates its key into `config.xml` and shows it in Settings. Here it is
generated on first start (32 lowercase hex characters, like Sonarr's
`Guid.ToString("N")`) into a single-row `host_settings` table, so it survives
reinstalls of the binary and is shared by anything using the same database.
`[auth] api_key` / `SONARR_RS_API_KEY` override it, like Sonarr's
`SONARR__AUTH__APIKEY`. Until the UI exists, `sonarr-rs --print-api-key` shows it;
logs never do (and go to stderr, so the printed key can be captured).
Accepted as upstream: `apikey` query (any case), `X-Api-Key`, then
`Authorization` with or without `Bearer `; compared in constant time; failure
is an empty 401. Every `/api` route needs it for now. Sonarr's "disabled for
local addresses" arrives with UI auth, using `ClientInfo` so it works behind
nginx (upstream's never applies there, FINDINGS.md).

## D12. API v5 conventions (2026-12-06)
- Output as Sonarr's STJson: camelCase, enums as camelCase strings, null fields
  left out (not written as `null`), dates RFC 3339 UTC, durations as .NET
  `TimeSpan` text.
- Input: property names and enum values in any letter case
  (`sonarr_api::case_insensitive`); unknown properties ignored. Enums given as
  numbers are not accepted (upstream accepts them; their values don't match
  serde's variant order). Bodies must be JSON, or carry no content type (415
  otherwise).
- Errors: `ErrorModel` `{message, description?, content?}` without stack
  traces; validation failures as a `ValidationFailure` array with 400; 404s and
  401s with empty bodies.
- Contract: routes and response bodies are tested against the vendored spec.
  Upstream's spec lists only base properties for `Command`, so its
  `additionalProperties: false` is relaxed in tests.
- Deliberate differences, behaviour only, same shapes:
  - `DELETE /api/v5/command/{id}` for an unknown id is 404 (upstream 409).
  - `clientUserAgent` is recorded (upstream reads a header that never exists).
  - `stateChangeTime` is when the status last changed (upstream sends
    `started ?? ended`).
  - `GET /api` lists no deprecated versions (v3 isn't served, D2).
  - Recently ended commands stay listed for 5 minutes (upstream: until the next
    cleanup, 5 to 10 minutes).

## Gotchas

### G1. Don't use `Router::nest` for the URL base (2026-12-06)
axum 0.8's `nest("/sonarr", ..)` matches `/sonarr` but not `/sonarr/`, so the
trailing-slash form fell through to the "outside the base" redirect and went to
`/sonarr/sonarr/`. The base is stripped by `app::url_base_layer` before routing
instead. Regression test: `app::tests::url_base_itself_is_inside_the_base`.
