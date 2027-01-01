# History

One "as built" entry per finished step, newest at the bottom.

## 2026-12-06: Step 0, bootstrap (cloud session)
Added GPLv3 `LICENSE`, `AGENTS.md`, `STYLE.md`, `PLAN.md`, `PROGRESS.md`,
`docs/DECISIONS.md` (D1 to D7: license, API v5 target, PostgreSQL 19, socket-first
listeners, server-rendered UI, persistent state, pure Rust), GitHub Actions CI
(fmt, clippy with `-D warnings`, test), and a Cargo workspace with a placeholder
`sonarr-server` crate building the `sonarr-rs` binary. Upstream reference: Sonarr
`develop` at `03f822c7`.

## 2026-12-06: Step 1, server shell (cloud session)
`sonarr-server` became a library plus the `sonarr-rs` binary. Config from TOML
and `SONARR_RS_*` variables (socket path and mode, TCP bind, URL base, trusted
networks, log level); TCP defaults to 127.0.0.1:8989 only when no socket is set.
Unix socket binding removes a stale socket only when nothing answers on it,
refuses to touch non-socket files, applies the mode, and deletes the file on
shutdown or failed start. One router serves both listeners; `ClientInfo` comes
from the peer plus `X-Forwarded-*` only from loopback, the socket, or trusted
networks (walked right to left). URL base is stripped before routing, with 307
for paths outside it (G1). `/ping` matches Sonarr v5 (no database check yet).
Added `docs/nginx.example.conf` and `docs/config.example.toml`, both tested with
nginx 1.24 proxying to the socket.

## 2026-12-06: Step 2, database foundation (cloud session)
New crate `sonarr-db` (sqlx 0.9, rustls). `Database::connect` retries until
PostgreSQL answers (cancellable mid-attempt), refuses servers older than 19, and
runs embedded migrations. First migration: the `commands` table mirroring
Sonarr's CommandModel plus lease columns, with constraints for impossible
states, a unique partial index against duplicate active commands, and NOTIFY
triggers. Queue functions: push (returns an identical active command),
claim (advisory lock plus Sonarr's exclusivity rules), heartbeat, finish,
recover_expired (requeue while attempts remain, else orphaned), release_owned,
cancel, trim. `Worker` runs commands from a `Registry` with a concurrency limit,
LISTEN plus polling, panic capture, and returns unfinished commands to the queue
on shutdown. Server: `[database]` config with the URL kept out of logs, `/ping`
checks the database (success cached 5 s, 3 s timeout, 500 on failure), startup
wires database, worker and listeners to one stop switch; `MessagingCleanup`
registered. CI gained a PostgreSQL 19 job. Tested live: PG19 restart while
running, PG16 refused, SIGTERM while the database is unreachable.
Also recorded D10 (pack-first season search) and its evidence in FINDINGS.md.

## 2026-12-06: Style pass to the owner's STYLE.md (cloud session)
Replaced the placeholder STYLE.md with the owner's guide; its project-specific
rules moved to AGENTS.md "Project conventions". Lints for the [lint] rules added
to `[workspace.lints]` plus `clippy.toml` (unwrap in tests, disallowed
catch_unwind and poisoned-mutex access). "Document public items" is a review
rule in AGENTS.md instead of `missing_docs`: the lint made about 90 docs that
only restated names, which were removed. Code changes, behaviour unchanged: sonarr-db `lib.rs` and
`commands/mod.rs` reduced to declarations and re-exports (`database.rs`,
`secret.rs`, `command.rs`, `queue.rs`, `registry.rs`); `forwarded.rs` renamed
`client_info.rs`; free functions called through their modules; trait imports
moved into functions; `impl Into` parameters dropped; explicit `parse::<T>()`;
`FixedHealth` a two-variant enum instead of a bool; `Default` for the config
structs (tested against an empty config); named structs instead of tuples
(`UnixBinding`, test response helpers); a combinator chain rewritten as a loop;
`Server::tcp_addr` renamed `tcp_address`; docs only where they add information.

## 2026-12-06: Step 3, API v5 contract harness (cloud session)
New crate `sonarr-api`: Sonarr's v5 OpenAPI spec vendored, a case-insensitive
JSON input layer (property names and enum values, like STJson),
`CommandResource` with upstream's shape (`commandName`, .NET `TimeSpan`
durations, `body` with base properties, nulls omitted), `ErrorModel` without
stack traces, `ValidationFailure`, `ApiInfoResource`. Migration 2:
`commands.suppress_messages`, single-row `host_settings` with the API key
(generated on first start, overridable, D11). Server: `/api` routes behind the
key (query, `X-Api-Key`, `Authorization`; constant-time; empty 401):
`GET /api`, `GET/POST /api/v5/command`, `GET/DELETE /api/v5/command/{id}`,
with upstream's dedupe, ordering and status codes except the documented
differences (D12). `--print-api-key` added; logs moved to stderr. Contract
tests validate every response against the spec (mutation-checked). Live-tested
through the Unix socket.

## 2026-12-06: Step 4, library schema (cloud session)
Recorded D13 (TMDB default, optional TVDB, user keys, internal ids, re-link
instead of reset), D14 (episodes are content, orderings are labels, release
decides the ordering, user-declared download contents, multi-part seasons) and
D15 (download folder cleanup), with upstream evidence in FINDINGS.md. Migration 3:
tags, root folders, series (provider cache plus user settings, `metadata_provider`),
series external ids (one TMDB/TVDB/IMDb/TVmaze/TVRage id per series, never on two
series), alternate titles, episodes without numbers, episode external ids,
orderings (one display ordering per series), ordering seasons, ordering entries
(merges and split parts), episode files, coverage (one file per episode part,
whole-or-parts trigger, coverage→episode key deferred, G2). Composite keys keep
entries and coverage inside one series. `sonarr-db::library`: inserts for the
coming metadata refresh, `displayed_episodes`, `episodes_numbered`. Tests: 7 on
PostgreSQL 19, including the Kim Possible-style merged/split ordering switch;
the trigger's NULL-on-INSERT bug was caught before commit and replayed to prove
the test detects it.

## 2026-12-06: Step 5a, TMDB client and series refresh (cloud session)
New crate `sonarr-metadata`. TMDB v3 client on reqwest with rustls/ring (no
aws-lc-rs; ring's deprecated provider accepted, G3): v3 keys as `api_key`, v4
tokens as bearer; 20 requests per second; 429 (with `Retry-After`), 5xx and
network errors retried three times; errors stripped of URLs so keys never leak.
Models built from TMDB's published OpenAPI field names, tolerant of nulls and
additions. `refresh_series` fetches details (with external ids and episode
groups in one request), seasons and groups, then writes in one transaction:
series metadata, TVDB/IMDb/TVRage ids (conflicts skipped in a savepoint),
episodes by TMDB id, removals only without files, the `official` ordering and
one ordering per episode group (absolute numbering for absolute groups),
withdrawn orderings removed with display falling back to `official`.
Migration 4: `orderings` source unique with NULLS NOT DISTINCT (migration 3
allowed two `official` orderings). Server: `[metadata] tmdb_api_key`,
`RefreshSeries` command (Sonarr's arguments, long running, clear failure
without a key). Tests use a fake TMDB server with a fictional show.

## 2026-12-06: Step 5b, series and episode read routes (cloud session)
`sonarr-db::library` read views, each batched over series ids (four queries
for any number of series): series with root folder, tags and external ids;
display-ordering seasons; per-season statistics after upstream's SQL (aired by
date, files counted once); season types from every ordering; episodes with
display numbers, absolute number from an absolute ordering, TVDB id and file.
`sonarr-api`: `SeriesResource` and parts, `EpisodeResource`. `sonarr-metadata`:
TMDB `/find`, `lookup_series` (`tmdb:`, `tvdb:`, `imdb:` prefixes, else title
search), title slugs. Server: `GET /api/v5/series` (`tvdbId`),
`/series/{id}`, `/series/lookup` (library series returned as themselves; 503
without TMDB), `/episode` (upstream's filter precedence, 400 otherwise),
`/episode/{id}`; ASP.NET-style query parsing (names ignore case, repeated
lists). D16 records the mapping. Contract tests run on a library filled by the
real refresh code from the fake TMDB, including a display-ordering switch; a
renamed field was caught by the spec check. Finding: the spec lists the
episode 400 without a body, upstream sends an `ErrorModel`.

## 2026-12-06: Step 5c, root folders (cloud session)
`/api/v5/rootfolder` list, get (`timeout`), add, delete. Validation in
upstream's order and wording as `ValidationFailure` arrays. `sonarr-server::disk`:
Linux path rules, start-up and system folder checks, write probe, folder
details (`statvfs` through rustix, unmapped folders minus upstream's special
folders) on the blocking pool with a 5 s limit per folder, all folders read
at once. Migration 5 drops `series.root_folder_id`; `rootFolderPath` is the
longest root folder holding the series path, else its parent (upstream's
`GetBestRootFolderPath`), so deleting a root folder leaves series alone. D17.
The plan now splits series writes into 5d (add, delete) and 5e (edit,
monitoring). A test comparing free space between calls was flaky; it now
compares everything but the space fields.

## 2026-12-06: Step 5d, adding and deleting series (cloud session)
`POST /api/v5/series` with upstream's validators and messages; series found
by `tmdbId` or by `tvdbId` through TMDB `/find`; folder from the TMDB title
as upstream's default naming (`sonarr-server::naming`). One transaction
writes the series, its first metadata, tags and choices (`series.pending_add`,
migration 6) and queues `RefreshSeries` (`commands::push_in`). The refresh
applies the choices in its own transaction and clears them
(`library::apply_pending_add`: upstream's monitor types, season rules, older
rules without `monitor`, the chosen season type as display ordering); a
failed refresh keeps them. `DELETE /api/v5/series/{id}` (404 when unknown;
`deleteFiles=true` refused for now). Lookup results now show their `folder`.
D18. Tests: monitoring rules as unit tests, refresh applying and keeping
choices on PostgreSQL, API add/refresh/delete and validation against the
spec; dropping the clear was confirmed to fail the refresh test.

## 2026-12-06: Step 5e, editing series and monitoring (cloud session)
`PUT /api/v5/series/{id}` (upstream's `ApplyChanges` fields in one
transaction; changed season flags carry to their episodes; `seasonType`
switches the display ordering even with files present, D14; `moveFiles` with
a new path refused for now), `PUT /api/v5/series/{id}/season`,
`PUT /api/v5/episode/{id}`, `PUT /api/v5/episode/monitor`.
`sonarr-db::library::monitoring` holds the season/episode flag and
display-ordering-by-kind functions; `pending_add` now uses the latter. D19.
Contract tests for every response; sending an unchanged season flag was
confirmed not to touch episodes (a mutation that cascades anyway fails).

## 2026-12-06: Step 6a, parser crate, quality and language parsing (cloud session)
New crate `sonarr-parser`. `upstream_regex` runs upstream's .NET patterns on
fancy-regex (pure Rust) with the .NET behaviours the parser relies on:
capture history of repeated groups (repeated groups wrapped, spans split back
into units), duplicate group names, named backreferences, .NET group
numbering in replacements, `IgnorePatternWhitespace` keeping class whitespace,
`Matches`/`Replace` iteration. All 190 upstream parser patterns compile (69
with repeated groups). Ported: qualities, revisions and their ordering,
`QualityParser`, media file extensions, languages, ISO 639 table (generated
from upstream's source), `LanguageParser` with subtitle parsing. Upstream's
test cases converted to JSON by `corpus/convert.py`: 320 quality, 208
language and 29 ISO cases pass; 19 language cases wait for `ParseTitle`
(6b), listed in `corpus/DIFFERENCES.md`. Mutations in both parsers were
confirmed to fail the corpus. D20.

## 2026-12-06: Step 6b, title and episode parsing (cloud session)
Ported `Parser.cs` (`ParseTitle`, `ParsePath`, `ParseSeasonTitle`,
`SimplifyTitle`, `ParseSeasonFolder`, title normalization, IMDb ids),
`ReleaseGroupParser`, `FileExtensions.RemoveFileExtension`, `SceneChecker`,
`SeasonNumbersFormatter` and `ParsedEpisodeInfo`. The 170 patterns of
`Parser.cs`, `ParserCommon.cs`, `ReleaseGroupParser.cs` and `FileExtensions.cs`
are generated into `src/patterns.rs` by `tools/generate_patterns.py` with
upstream's comments (109 report title patterns, as upstream). .NET details
kept: indices cut at UTF-16 positions, numbers via NFKC and Unicode digits,
`RemoveDiacritics` approximated by NFD plus non-decomposing letters. The
converter now reads `TestCaseSource` lists and ignores commented-out cases.
All 1,692 converted upstream cases pass, including the 19 language cases
deferred from 6a; `ValidateParsedEpisodeInfoFixture` waits for matching.
Without capture history 59 cases fail, and skipping pre-substitutions fails
62, so the corpus checks both.

## 2026-12-06: Step 7a, matching a release to the library (cloud session)
New crate `sonarr-matching` (pure): `find_series` ports upstream's
`ParsingService.FindSeries` order (clean and original titles, alternate
titles in place of scene mappings, all titles, title plus year, then TVDB,
TMDB, TVRage, IMDb ids; ambiguity reported; a search target checked first).
`match_episodes` reads a release in every ordering (numbers through entries,
merged entries as several episodes, split ones as parts; absolute numbers
through absolute orderings or aired order across regular seasons; season and
multi-season packs; `Part N` packs by a titled ordering season or air-date
gaps of four weeks; daily by air date and part; specials by episode title as
upstream's `FindEpisodeByTitle`; daily releases refused for standard series)
and chooses: agreement, then an episode title in the release, then the
display ordering, then TMDB's aired order; a default with disagreeing
readings is flagged ambiguous with the alternatives (D21). `sonarr-db` loads
series identities and one series' library for it. `GET /api/v5/parse`
answers as upstream's `ParseController` (custom formats empty). Tests:
scenarios on fictional libraries (a two-parter numbered differently by aired
and DVD orders, anime absolute numbers, a part 2 pack, specials, daily),
series finding, and `/api/v5/parse` against the spec; removing the
episode-title evidence fails the scenarios.

## 2026-12-06: Step 7b, download clients, tracked downloads and the queue (cloud session)
New crate `sonarr-provider`: provider settings as upstream's field lists
(declared fields with English labels, defaults, `********` masking that keeps
the stored secret, upstream's value conversions). New crate
`sonarr-download`: the `DownloadClient` enum and Transmission over its JSON
RPC (session-id handshake, basic auth, labels on 4.0+ else the category
subfolder, upstream's status mapping, eta and seed limits, add, remove, mark
imported, test with upstream's messages); its tests carry the cases of
upstream's `TransmissionFixture` against a fake RPC server
(`tests/support`, shared with the API tests). Migration `downloads`:
`download_clients` (+ tags), `tracked_downloads` (client view, state,
status messages, match) with `tracked_download_episodes`, and
`scheduled_tasks`; finishing a command records its scheduled task's run in
the same statement. `RefreshMonitoredDownloads` (and the deprecated
`CheckForFinishedDownload`) polls every enabled client, matches new or
unmatched titles (D21), applies upstream's checks (completed and matched:
`importPending`; unknown or ambiguous series, or episodes only a default
chose: `importBlocked` with a reason) and writes one transaction per client;
an unreachable client keeps its rows and records `poll_error`. A scheduler
pushes it every minute and `MessagingCleanup` every five. Routes:
`/api/v5/downloadclient` (list, get, create, update, delete, bulk, schema,
test, testall, action) and `/api/v5/queue` (paged with upstream's filters
and sorts, status, details, delete and bulk delete with removeFromClient,
changeCategory and ignore; blocklisting refused until 7c). Tested live over
the socket against a fake Transmission.

## 2026-12-06: Step 7c, indexers, interactive search and grabbing (cloud session)
New crate `sonarr-indexers`: Newznab and Torznab with upstream's request
generator (every criteria kind, ids then titles, paging), feed parsers
(attributes, flags, languages, errors, XML cleaning), capabilities (cached a
week, defaults on bad values), test messages and the Jackett `all`
warning; tests carry upstream's indexer fixtures and their feed files.
`sonarr-provider` gained provider-action options, units and nullable
numbers. Migrations `indexers` and `history`. Provider routes became
generic (`provider_routes.rs` with a `ProviderKind` per kind): download
clients unchanged, `/api/v5/indexer` added with Newznab's presets and the
`newznabCategories` action; settings warnings block saving unless
`skipValidation=warnings`. `GET /api/v5/release` searches every enabled
indexer at once for an episode or a season and judges releases by matching
and seeders; results are kept 30 minutes. `POST /api/v5/release` fetches the
torrent file or uses the magnet, reads the info hash (bencode and SHA-1, or
the magnet), picks the client as upstream and records the tracked download
and `grabbed` history in one transaction; `override` declares the episodes.
Grabbed downloads keep their recorded episodes when the monitor polls.
`/api/v5/history`, `history/since` and `history/series`. Tested live over the
socket against a stand-in Jackett.

## 2026-12-06: Step 7d, quality profiles and the decision engine (cloud session)
New crate `sonarr-profiles`: upstream's default quality definitions and six
default profiles, `GetIndex`, the quality comparer, the profile validators
(with upstream's messages and validator names) and
`UpgradableSpecification`. Migration `quality_profiles`: definitions
(titles only; weights stay upstream's), profiles with their items as jsonb,
the defaults seeded (a test keeps the seed equal to the Rust defaults) and
`series.quality_profile_id` as a foreign key. `/api/v5/qualitydefinition`
(list, get, retitle one or many) and `/api/v5/qualityprofile` (list, get,
schema, create, update, delete refused while a series uses it); adding or
editing a series checks the profile exists. Interactive search now applies
the profile: quality wanted, size for the runtime, upgrades over files on
disk and over the queue, with `qualityWeight` from the profile and
upstream's comparer for the order (no longer approved first). No custom
formats, delay profiles or media management settings yet: upstream's
defaults stand in (D24).

## 2026-12-06: Step 7e, RSS sync and automatic search (cloud session)
Decisions now have a mode (interactive, search, RSS) and judge each series
through a `SeriesJudge` loaded once per run (`search/series_judge.rs`). New
specifications: full season not aired, sample, multi-season, season pack
only, monitored episodes, indexer tags (`release_specs.rs`), repack and
recent grab history (`profile_specs.rs`). `process.rs` grabs approved
releases best first, one per episode, skipping a protocol whose client
failed. Commands `RssSync` (scheduled every 15 minutes), `EpisodeSearch`,
`SeasonSearch`, `SeriesSearch` and `MissingEpisodeSearch`; automatic
searches set episodes' last search time. Anime seasons search packs first
with forced standard-format queries, then only uncovered wanted episodes
(D10); one search sends an identical indexer URL once (`SearchMemo`) and
logs its request count. Grabs send the indexer's seed goals to
Transmission (`torrent-set`), take turns between clients of the first
priority, and record their release source. Airing falls back to the air
date where TMDB has no time (D25).

## 2026-12-07: Step 7f, blocklist, failed downloads, indexer backoff (cloud session)
Tables `blocklist` and `indexer_status`. `downloads/failed.rs` fails a
download in one transaction: blocklist row, `downloadFailed` history,
tracked state `failed`, and upstream's redownload searches (episode or
whole season); then the client removes it if its settings and the item
allow. Sources: queue removal with `blocklistAndSearch` or `blocklistOnly`
(with `message`, source from `X-Sonarr-Client` or the user agent),
`POST /api/v5/history/failed/{id}`, and the monitor (`failedPending` then
`failed`). Decisions reject blocklisted releases in every mode (hash, else
title and indexer). `/api/v5/blocklist` (paged, sorted, by series and
protocol), delete one and bulk; `ClearBlocklist`. Indexer back-off ports
upstream's escalation (1 minute to 24 hours, an hour at least for request
limits, 5 minutes at most in the first 15 minutes after start); RSS and
searches skip resting indexers, a success steps one level down (D26).

## 2026-12-07: Step 7g, custom formats (cloud session)
`sonarr-profiles/src/custom_format.rs`: six of upstream's condition kinds
(release title, release group, source, resolution, size, release type),
negate and required, upstream's matching rule (any of a kind, every kind),
.NET patterns through `UpstreamRegex`, the stored shape and validators,
upstream's presets. Tables `custom_formats` and
`quality_profile_format_items`. `/api/v5/customformat` (list, get, create,
update, delete, bulk update and delete, schema with presets); quality
profiles list every format with its score and require all of them back;
deleting the last format resets profile format scores. Decisions score
releases (minimum score rejection, upgrade rules, ordering after quality),
files (scene name or file name, group, size), the queue and recent grabs;
interactive results, history and the queue show `customFormats` and
`customFormatScore` (D27).


## 2026-12-07: Step 7h, import and disk scan (cloud session)
Table `download_files` keeps each video file of a download with its size,
mtime and outcome (`imported` with its episode file, `skipped`, `rejected`
with reasons; D8). After each poll, `importPending` downloads are imported:
video files listed (upstream's extensions, extras and dot folders skipped),
parsed with the download title as fallback for a single file, judged by
upstream's import specifications (ambiguous ordering, full season,
multi-season, matches the grab, sample, same episodes, upgrade with custom
formats, free space), then hardlinked (copy as fallback) for torrents or
moved for usenet into `Season N`/`Specials`, keeping the file name. One
transaction per file replaces episode files and writes
`downloadFolderImported` and `episodeFileDeleted` (Upgrade) history; the
file is renamed into place after commit and replaced files are deleted. A
rejected file keeps the download `importBlocked` with its reasons; a pack
missing an episode still leaves the queue. Imported downloads are removed
from the client when it allows. `RescanSeries` (also after a refresh) adds
matched files without a row and removes rows whose file is gone (D28).

## 2026-12-07: Step 8a, UI shell and sign-in (cloud session)
Decision D29 (askama 0.14, forms or external sign-in, sessions in
PostgreSQL). Migration 14: `users` (argon2id), `sessions` (SHA-256 of the
cookie token, persistent or browser-only, 7 days sliding) and the
`host_settings` sign-in columns. At start, with forms sign-in and no
account, `sonarr` is created with `[auth] initial_password` or a generated
password logged once (upstream's `InitialUserService`); `--reset-password`
prints a new one. `/login` and `/logout`; 5 failures lock an address out for
5 minutes; "disabled for local addresses" and external sign-in skip the
form; every UI POST needs a same-origin `Origin`/`Referer`. Pages carry a
CSP, `no-store`, `nosniff`. Layout with upstream's sidebar and the v5
palette (light, dark, system), the series index table with search, "not
built yet" pages for the rest of the sidebar, a 404 page. Static files are
compiled in and cached by content hash. Unknown `/api` paths stay a bare
404; `/` redirects to `/series`.

## 2026-12-07: Step 8b, series pages (cloud session)
Decision D30: UI pages call the `/api/v5` router in process (`ApiClient`,
the stored key, the browser's `ClientInfo`), so they share the API's
validation and side effects. `/series/{titleSlug}`: poster (TMDB `w185`),
facts, labels, overview, seasons newest first with specials last, episodes
with downloaded / missing / unaired / TBA, monitor toggles for series,
season and episode, refresh and series, season and episode search buttons
(redirects carry a fixed set of notices). Edit (monitored, new seasons,
profile, series type, season folders, path) shows the API's validation
messages on the form; delete keeps files on disk. `/add/new` looks up TMDB
and adds with root folder, monitor option, profile, series type, season
folders and search on add, without script (`<details>`). The index links
to the details.

## 2026-12-07: Step 8c, activity pages and live updates (cloud session)
Migration 15: statement triggers on `tracked_downloads`, `history` and
`blocklist` notify `sonarr_ui` with the topic. `LiveEvents` listens (with
`sonarr_commands`, as `commands`), reconnecting after failures, and `GET
/events` streams the topics as SSE (data repeats the topic, since browsers
drop events without data; `X-Accel-Buffering: no`; a closing message at
shutdown ends every stream so graceful shutdown isn't held). Pages mark a
`data-live` block, which the script refetches (debounced, not while a menu
is open). Queue: upstream's status cell, series and episodes (seasons for
packs), release, quality, client, progress, time left, status messages,
remove with removal and blocklist choices. History: event labels, a detail
line from the data (indexer and client, imported path, reason), paged.
Blocklist: paged, remove, Clear. Wanted pages moved to 8d.

## 2026-12-07: Rust 1.100 (cloud session)
D31. `rust-version` 1.85 → 1.100 (latest stable, 2026-11-25). Clippy's
collapsible-if lint on the new let chains fixed across the workspace
(mechanical, `clippy --fix`), and an `Infallible` router error unwrapped
instead of mapped. `cargo update` to the newest semver-compatible versions;
askama 0.14 → 0.16. Every suite passes unchanged.

## 2026-12-07: dependencies to their latest stable versions (cloud session)
After the move to Rust 1.100 (D31): jsonschema 0.64 → 0.65 and md-5 0.10 →
0.11 (the only direct dependencies a major version behind; md-5 0.11 drops
the second, older `digest` stack). Minimum requirements raised to what the
lock already used: serde_json 1.0.157, sha2 0.11.3, uuid 1.29.3, getrandom
0.4.4. Remaining duplicate crates in the tree (base64, getrandom 0.2,
hashbrown) come from other crates' requirements. No code changes; every
suite passes unchanged.

## 2026-12-07: Step 8d, wanted (cloud session)
`/api/v5/wanted/missing` and `/cutoff` (plus `/{id}`), as upstream's v5
controllers: one database read of numbered episodes with or without a file
(`wanted_candidates`), filtered, sorted and paged in Rust; missing means
the air time plus the series' runtime has passed; cutoff unmet compares the
file's quality with the profile's cutoff (first allowed quality when
upgrades are off), quality only, no specials. `EpisodeResource` gains the
optional `series` subresource. Pages: missing and cutoff unmet with a
monitored switch, row searches and "Search All" for missing.

## 2026-12-07: Step 8e1, media management and general settings (cloud session)
`/settings` lists the sections. `/settings/mediamanagement`: root folders
(path, free space, unmapped count, not-accessible badge), add by path with
the API's validation message, remove, all through `/api/v5/rootfolder`.
`/settings/general`: sign-in method and requirement (D29), the account
(rename, new password with confirmation; the current password is always
asked; other sessions end), the API key shown (and whether the
configuration sets it). Sign-in settings and the account are written
through `sonarr_db::auth` (D30's exception: no API v5 shape here).

## 2026-12-07: Step 8e2, indexer and download client settings (cloud session)
`provider_pages.rs`: one list and one form for both kinds, driven by the
API's `schema` and field lists (text, password with upstream's mask kept,
number, checkbox, select, multi-select, comma lists for option-less
selects such as categories), the kind's switches, an indexer's client and
priority. Save and Test go through the API, which tests the provider as
upstream; its messages show on the form. The posted body is read with
`form_urlencoded` since multi-selects repeat their name. Also: the build
cache had reached 58 GB across toolchains; cleared.

## 2026-12-07: Step 8e3, profiles and quality settings (cloud session)
`profile_pages.rs`: the profile list (allowed qualities highest first,
cutoff), add from schema, edit, remove with the API's refusal shown. The
form sets name, upgrades, cutoff, each item's allowed flag, order (number
inputs; ties keep the old order) and sizes (single qualities; empty is no
limit), format score thresholds and per-format scores, then PUTs or POSTs
the whole profile. `/settings/quality` edits quality titles, all in one
`PUT /api/v5/qualitydefinition` (v5 definitions carry only titles; sizes
are per profile item). Custom formats moved to 8e4.

## 2026-12-07: Step 8e4, custom format settings (cloud session)
`custom_format_pages.rs`: list with condition badges, add, edit, remove.
The form posts its whole state: `conditionCount` and `spec.N.*` inputs
(implementation, name, negate, required, remove, fields); each condition is
rebuilt over its schema fields, removed ones dropped, `intent=add` appends
a fresh one and shows the form again, `intent=save` POSTs or PUTs. Field
controls moved from `provider_pages.rs` into `field_form.rs` and
`field_control.html` so both forms share them.

## 2026-12-07: Step 8f, system and calendar (cloud session)
API: `/api/v5/system/status` (D32: `appName` Sonarr, `version` 5.0.0.0,
sonarr-rs in `instanceName`/`packageVersion`), `/api/v5/system/task`
(migration 16 gives tasks an id; display names split on capitals; .NET
`TimeSpan` durations; next run as the scheduler computes it),
`/api/v5/calendar` (display-ordering episodes airing in the window, the
air date standing in for a missing air time). Pages: status (about, disk
space), tasks (run now for scheduled tasks only, the last 50 commands),
calendar as a Monday-first week agenda in the server's time zone.

## 2026-12-07: Step 9, log files and archive (cloud session)
D33, the owner's design. `tracing-appender` writes `log/sonarr-rs.DATE.txt`
(UTC days) beside stderr. `ArchiveLogFiles` (hourly) moves files older than
`file_retention_days` into `log/archive.log.zst`: a skippable-frame JSON
header per day, then the day's zstd frame from the system `zstd` (level
19; `ruzstd` fastest as fallback, reported); synced appends, cut-short
tails trimmed, already-archived days only deleted. Listing reads headers
and skips frames by size; reading a day decompresses only its frame
(`ruzstd`). `/api/v5/log/file` (+`/{filename}`), System > Log Files with a
viewer and `/logfile/` downloads. Smoke test with the real binary: a
2,000-line day became 314 bytes, and `zstdcat`/`zstdgrep` read the archive.

## 2026-12-07: Step 10a, database performance baseline (cloud session)
`tools/db-perf/seed.sql` builds a deterministic synthetic library (3,000
series, 198k episodes in two orderings, 145k files, 1M history rows);
`tools/db-perf/run.sh` seeds a throwaway database (optionally with
`auto_explain`) and runs `tests/db_bench.rs` (`db-bench` feature: requests
through the real router, medians of seven, 50 ms page and 20 ms poll
budgets). Baseline and plan findings in `docs/db-performance.md`: generic
plans defeat the optional-filter pattern, two foreign keys lack indexes,
statistics and the Wanted lists aggregate the whole library per request,
history sorts by a `CASE` expression.

## 2026-12-07: Step 10b, custom plans and foreign key indexes (cloud session)
G4: every connection sets `plan_cache_mode = force_custom_plan`
(`SESSION_SETTINGS`), since generic plans scanned for the optional-filter
pattern; a db-test checks `Database::connect` applies it. Migration 17
indexes the six foreign keys without one (found from the catalog) and
`ordering_entries(series_id)`. `series_identities` joins grouped external
ids and alternate titles. Queue 101 → 33 ms, calendar 64 → 18 ms,
`series_identities` 873 → 14 ms.

## 2026-12-07: Step 10c, history paging (cloud session)
`history()` runs one of two fixed orders (an `ORDER BY CASE` can't walk an
index) and fetches the page's ids first from the `(…, date, id)` indexes
of migration 18, then only those rows. `history_counts` (statement
triggers with transition tables on insert, delete, update and truncate)
answers totals not filtered by series, episode or download; a db-test
checks it through updates, a series delete cascade and truncation.
Page 2,000: 176 → 3.6 ms; filtered by event type: 151 → 1.0 ms.

## 2026-12-07: Step 10d, display columns on episodes (cloud session)
Migration 19: `episodes` gains `display_season_number`,
`display_episode_number`, `display_absolute_number`, `episode_file_id`
(derived; only `episode_display_refresh` writes them, from statement
triggers on `ordering_entries`, `episode_file_coverage` and `orderings`
updates) and a generated `aired_at`, with indexes for display order, the
calendar window, files and missing episodes. `episode_views`,
`season_statistics`, `wanted_candidates`, `calendar_entries`,
`displayed_episodes` and the monitoring rows read them. A db-test compares
the columns with a from-scratch computation after entries, display and
kind switches, an absolute ordering, a file and removals. Wanted missing
972 → 92 ms, series list 1.7 → 0.86 s.

## 2026-12-07: Step 10e, Wanted lists in SQL (cloud session)
`wanted_candidates` gave way to `missing_page` and `cutoff_page`
(`WantedFilter`, `WantedOrder`, `WantedSort`): filters, upstream's sort
keys (byte order for titles, as the Rust sort had), id tiebreaks and
paging in SQL. The route works out `CutoffQualities` (profile, quality,
rank) from the profiles; migration 20 adds a generated
`episode_files.quality_id` read the way `file_quality` reads it, and an
index of numbered episodes with files by air time. API tests add a page
past the end (total kept) and the other sort keys. Missing 92 → 17 ms,
cutoff 431 → 73 ms (still over; see docs/db-performance.md).

## 2026-12-08: Step 10f, the series list (cloud session)
Migration 21: `season_statistics` and `ordering_statistics`, filled and
kept by statement triggers (episodes, `episode_files` updates, ordering
entries); date-dependent figures derived at read time from episodes
airing today or later (`episodes_air_date` index). `series_views` uses
grouped joins; `series_resources` slices each ordered list per series
(`rows_of`) instead of filtering it per series. A db-test compares the
tables with the whole aggregate on five dates after entries, files,
monitoring, a file update, a display switch and removals, and checks a
series delete leaves nothing. The bench gives the whole-library list a
200 ms budget. `GET /api/v5/series` 925 → 150 ms.

## 2026-12-08: Step 10g, cutoff unmet from episodes (cloud session)
The owner chose to keep the file's quality on the episode row. Migration
22: `episodes.episode_file_quality_id`, written by a replaced
`episode_display_refresh`, plus a statement trigger on `episode_files`
updates; index by quality, air time and id replaces `episodes_with_file`.
`cutoff_page` joins the below-cutoff pairs to it, no files. The display
in-step test also checks the column and a file quality change. Cutoff
73 → 24 ms; the whole bench passes. Sessions needed nothing: expired ones
are deleted on every sign-in check.

## 2026-12-08: Step 10h, slimmer history rows (cloud session)
The owner chose slimmer rows and a compressed archive. Migration 23
rebuilds `history` with ids kept: `history_event_type` enum, `quality_id`
(FK to the new `qualities`, upstream's table) plus revision version, real
and repack, columns ordered for packing; `history_counts` and its
triggers move to the enum. `history_quality_json` rebuilds the JSON for
readers, `history_quality_id` and `history_revision_part` read writers'
JSON, so the Rust types are unchanged. API tests check `qualities`
equals `Quality::ALL` and a full quality model round-trips. 1M rows:
489 → 292 MB.

## 2026-12-08: Step 10i, history archive (cloud session)
Migration 24: `history_archive` (series, UTC year; counts, dates, id
range, packed rows), `history_archive_move` (skips grabs of tracked
downloads), statement triggers keeping `history_counts` (net changes: a
CHECK is tested on the proposed INSERT row before ON CONFLICT, so
decrements go through UPDATE) and dropping archived events of deleted
episodes. `ArchiveHistory` runs daily with `[history]
archive_after_days` (182, 0 off). Readers merge the archive behind a
boundary (the newest archived date) since kept grabs can be older than
archived rows: the db-test found the first design paged them wrong.
Year pruning from chunk counts. 834k old events: 240 → 39 MB.

## 2026-12-08: Episode groups with a repeated season order (cloud session)
Found importing the owner's library: TMDB's "Order by original author"
group for Monogatari lists two seasons with order 2, so the ordering
seasons upsert hit the same row twice and the refresh failed. A season
whose order repeats is now numbered past the group's highest.
## 2026-12-08: Step 11a (part), the sqlite3 reader (cloud session)
`sonarr_import::sqlite_reader::SonarrDatabase`: checks the file and
`sqlite3 -version` (3.33+ for `-json`), runs each statement as
`sqlite3 -readonly -json -bail -batch <absolute path> <sql>` (no shell),
parses rows as JSON objects, and offers `columns` (via
`pragma_table_info`) and `schema_version` (`VersionInfo`). Running a
downloaded Sonarr release to get a real schema was blocked in the cloud
session (third-party code); the owner was asked for `.schema` output.

## 2026-12-08: Step 11a, Sonarr's tables typed (cloud session)
The owner sent their schema (Sonarr v4): kept as
`tests/fixtures/sonarr-v4-schema.sql` (terminal line wraps repaired,
`sqlite_sequence` dropped). `sonarr_model::read_sonarr` reads tags, root
folders, quality definitions, custom formats (`{type, body}` unwrapped to
`StoredSpecification`), quality profiles (items as ours read them),
series (seasons, tags, enums as numbers or names), episodes, episode
files (quality id and revision, languages), indexers and download
clients (settings flattened to the API's dotted names), and counts rows
of tables not imported. `test_fixture` loads the schema with sample rows
in Sonarr's encodings.

## 2026-12-08: Step 11b, the dry-run plan (cloud session)
`import_plan::plan_import` (pure): per item create, update or skip with a
reason; settings take Sonarr's values (same-named custom formats and
profiles are updated: a fresh sonarr-rs already has a default
"HD-1080p"), tags and root folders are reused, series by TMDB id,
indexers and download clients already there are left alone; providers
other than Newznab, Torznab and Transmission are skipped by name.
`ImportPlan::report` is the text the command line will print.
`dry_run::dry_run` reads the database, gathers `Existing` (new
`library::tags`, `ensure_tag`, `external_ids`) and resolves TMDB ids
(Sonarr's own, else a `tvdb:` lookup; without a TMDB key those series are
skipped). `tests/sonarr_import.rs` (db-tests, in CI with `sqlite3`).

## 2026-12-08: Step 11c, applying the settings (cloud session)
`apply_settings::apply_settings` writes tags (`ensure_tag`, every Sonarr
tag mapped), root folders, changed quality definition titles, custom
formats and quality profiles (created, or replacing the same name),
returning `IdMap` (Sonarr's tag, format and profile ids to ours) and an
`ImportLog`; a failing item is logged and the rest go on. Our definitions
have no sizes (v5 moved them into profile items), so the reader ports
upstream's migration 207: v4 definition sizes go onto every profile item
of that quality. Profiles missing qualities (older Sonarr) get them added
as not allowed, lowest rank, logged. A db-test applies the fixture twice:
the second run adds nothing.

## 2026-12-08: Step 11d, applying the library (cloud session)
`episode_match::match_episodes` (pure): Sonarr's TVDB-numbered episodes to
ours by season and episode in TMDB's aired ordering when air dates agree
within a day, then absolute number, then a unique air date; each of ours
once. `apply_library::apply_library` adds each planned series with
Sonarr's path, type, profile (mapped; else the first profile, logged),
monitoring, new-season monitoring and tags, refreshes it from TMDB in
place, sets season then episode monitoring, and inserts each file whose
episodes all matched with Sonarr's quality model, size, scene name and
release group; the rest are counted for a rescan. One log line per
series. A db-test with the fake TMDB checks both fixture series,
monitoring per episode, the two-episode file and a second run.

## 2026-12-08: Step 11e, indexers and download clients (cloud session)
`apply_providers::apply_providers` adds the planned download clients,
then indexers (Sonarr's client link mapped to the imported or same-named
client; otherwise none, logged). Settings go through `read_fields` and
the implementation's validator, as an API save does; enum names Sonarr
stores (`"last"`) become the field's option value (compared without case
or spaces). Priorities are clamped to 1..50, tags mapped. Keys and
passwords come over; the log never shows them (a db-test checks).

## 2026-12-08: Step 11f, the import on the command line (cloud session)
`sonarr-rs --import-sonarr <sonarr.db> [--dry-run] [--sqlite <program>]`
(flags like the binary's other one-off modes; `Mode` lost `Copy`):
connects, runs `import_run::run_import` (dry run; else settings,
providers, then series), prints `ImportReport::text` and exits, non-zero
if any item failed. The plan now lists only quality titles that differ
(`Existing::quality_titles`). Smoke-tested with the release binary on the
fixture database: dry run, a run without a TMDB key (settings, Jackett
and Transmission in; series reported), and a second run (tags reused,
providers left alone).

## 2026-12-08: Step 11g, Settings > Import (cloud session)
`ImportSonarr` command (`path`, `dryRun`; long-running) runs
`run_import`, its report as the message. `/settings/import`
(`import_page.rs`, `settings_import.html`): a path and Dry Run / Import
buttons queue it through `POST /api/v5/command` (D30) and redirect to
`?command=<id>`, which shows status and report (`log-text`), with
`data-live="commands"` while queued or started. Migration 25 notifies
`sonarr_ui` with `commands` on command inserts and updates; the topic
joins `TOPICS`. Listed in the Settings index. D35 records that the
command is open to API-key holders. Tests: the page (queue, escape,
live block) in `tests/ui.rs`; the handler's report and a missing file
in `tests/sonarr_import.rs`.

## 2026-12-08: Step 11, tested on a real Sonarr database (cloud session)
The owner's Sonarr v4.0.17 database (migration 217; 528 series, 18,146
episodes, 11,624 files), redacted in a private copy and deleted after.
`SELECT *` on EpisodeFiles ran past ten minutes (MediaInfo is 375 MB
in all); `rows()` now selects named columns that exist, and the dry run
takes 0.6 s. Titles that already end in "(year)" keep one year. The
not-imported counts skip rows that do nothing: delay profiles without a
delay, metadata writers that are off. A real run brought in root folders,
4 formats, the profile, Transmission and the Torznab indexer; series
need a TMDB key. The fixture gains a no-delay profile and a disabled
metadata writer.

## 2026-12-08: Import, episodes matched by title first (cloud session)
On the owner's library, 2,441 of 18,146 Sonarr episodes found no TMDB
match and 318 files didn't link. Most unlinked files came from TVDB and
TMDB ordering or splitting seasons differently (My Life as a Teenage
Robot, Babylon 5, Miraculous) or disagreeing on dates. `match_episodes`
now tries a title that is unique on both sides first, before season and
episode with agreeing dates. Re-imported (with the Monogatari fix): 16,151
of 18,146 episodes matched, 11,491 of 11,624 files linked, 19 series left
to rescan (was 44), no failures. The rest are mostly TVDB-only specials without
files, and shows TMDB splits in two (Great British Bake Off, Whose Line
Is It Anyway? US, Kitchen Nightmares).

## 2026-12-08: Import, a stale TMDB id (cloud session)
Found importing the owner's library: Sonarr kept TMDB id 301014 for
"Debanhi: Who Killed Our Daughter?", which TMDB merged into 300957. When
TMDB answers 404 for Sonarr's id, `add_series` finds the series again by
its TVDB, then IMDb, id, logs the swap, and records the id it used.
Test: `a_stale_tmdb_id_is_found_again_by_tvdb_id`.

## 2026-12-08: Cutoff unmet search (cloud session)
`CutoffUnmetEpisodeSearch` (upstream's `CutoffUnmetEpisodeSearchCommand`:
`seriesId`, `seriesIds`, `monitored` default true, `qualityProfileIds`,
`seriesType`, `quality`): `cutoff_page` with the API's filters and
`cutoff_qualities` (now shared from `wanted_routes`), one page of
100,000 as upstream, minus queued episodes, grouped by series and
season and searched longest-unsearched first through `search_group`.
The Cutoff Unmet page gets "Search All". Bench on the owner's real
library (`sonarr_real`): every case far under budget (series list 27 ms,
the rest under 6 ms). Tests: the handler grabs only the episode below
its cutoff, skips unmonitored, and leaves queued episodes; the UI queues
the command and shows the notice.

## 2026-12-08: Step 12a, the download cleanup list (cloud session)
D15's list, read-only. `DownloadClientItem` gains `added` (Transmission's
`addedDate`) and `seeding_time`; `DownloadClient::folders()` returns the
set directory or Transmission 3 category folder (`None` when only a
label or nothing is set, since Transmission's own folder holds others'
downloads), the incomplete folder when enabled, and every torrent's
name. `sonarr_db::downloads::download_outcomes` counts each listed
download's imported files and those still in the library;
`library_file_paths` gives every episode file's path.
`downloads/cleanup.rs`: `reason_for` (superseded, removed from the
library, never imported, unknown; nothing while downloading or still
the queue's), `cleanup_list` over enabled clients, and a blocking pass
that drops anything hardlinked to a library file (device and inode) and
lists leftovers in the folders (hidden files and names of any torrent,
`.part` stripped, are skipped). A client that doesn't answer or a
folder this machine can't read is reported, not an error. Tests: the
reasons; hardlinks, owned and stray entries on a temp folder; the fake
Transmission's folders and the new item fields; the outcomes as files
are upgraded and the series deleted.

## 2026-12-08: Step 12b, Activity > Cleanup (cloud session)
`/activity/cleanup` (UI routes, D15; in the sidebar under Activity)
lists `cleanup_list` with reason, size, added date, ratio, seeding time
and client, and any client or folder it couldn't read. Ticked items post
to `/confirm`, which shows only those still on the list with the total
and a warning; `/remove` needs `confirm=yes`. `remove_items` re-reads
the list and acts only on keys still on it (`d:<client>:<id>`,
`l:<client>:<path>`), so a stale page or a forged form can't touch
anything else: downloads go through the client with their data,
leftovers are deleted (folders recursively, symlinks not followed).
Back to the list with how many were removed, failed (logged) or
skipped. `.alert.warning` added to the stylesheet. Tests: keys, form
parsing, notices, durations, removing leftovers; the UI end to end with
the fake Transmission and a temp folder, including a forged path that
stays.

## 2026-12-08: Step 12c1, health checks (cloud session)
D36: `GET /api/v5/health` (`api/health_routes.rs`, `HealthResource` in
sonarr-api) runs `health::health_checks` on each request: pure checks
over `HealthInput` (API key length, enabled download clients and the
last poll's error, indexers' RSS/search flags and back-off, root folders
holding series found missing or empty on disk; series sit in their
deepest root folder, else their parent, as upstream's
`GetBestRootFolderPath`), upstream's messages and wiki fragments.
`CheckHealth` registered from `main` (it needs the API key's length),
scheduled every 360 minutes, logs the issues. System > Status shows a
Health section first. Tests: each check's rules; the route against the
spec on a fresh library (no client, no indexers, `/tv` missing); the
Status page.

## 2026-12-08: Compared with upstream Sonarr (cloud session)
Speed and memory against Sonarr 4.0.17 on the owner's library, both in
a Linux VM on the owner's MacBook: `docs/upstream-comparison.md`,
scripts in `tools/compare/`. sonarr-rs is faster on every comparable
read (full library 139 → 14 ms, calendar 41 → 0.7 ms) and uses 2.4–5×
less memory even counting PostgreSQL. What sonarr-rs keeps after a
burst is glibc heap fragmentation; a pool idle timeout was tried and
does nothing (sqlx reuses idle connections FIFO, so none idles out).
`docs/sonarr-rs.example.service` sets `GLIBC_TUNABLES` (2 arenas,
earlier trim: 104 → 64 MiB after the burst).

## 2026-12-08: Step 12c2, D15's folder checks (cloud session)
`ClientFolders.foreign_in_completed`: torrents in the sonarr-rs folder
that `client_items` doesn't count as ours (another label). Migration 26:
`download_clients.folders` and `folders_checked_at`; the poll stores
`{completed, incomplete, foreign}` at most every 15 minutes
(`record_folders`, `folders_due`, `client_folders`). Health gains
upstream's `DownloadClientRootFolderCheck` (downloads in or under a
root folder) and D15's three, all reason `downloadClientRootFolder`
(D36): folder shared with other labels, incomplete folder overlapping
the finished one, finished folder on another filesystem from a library
root folder (`st_dev`; imports then copy instead of hardlinking). Clients
whose last poll failed are skipped. Step 12 is complete. Tests: each
check; stored folders read back; the fake Transmission's foreign
torrents; a poll storing folders, the health warning they cause, and no
re-read within 15 minutes.

## 2026-12-08: Step 13a, connections (cloud session)
D37. New crate `sonarr-notifications`: `Implementation` (Discord,
Webhook: fields with upstream's labels and defaults, `IsValidUrl`
validators, links, every event supported), `Connection::new/test/send`
(Discord's "Test message from sonarr-rs posted at …", Webhook's test grab
payload; POST/PUT, basic auth, extra headers; upstream's 100 s timeout;
nulls left out of payloads as upstream's JSON settings do). sonarr-provider
gains `FieldType::KeyValueList`/`ValueKind::KeyValueList` (webhook
headers). Migration 27: `connections` (`events text[]`,
`include_health_warnings`) and `connection_tags`; `sonarr_db::connections`.
`api/connection_provider.rs` at `/api/v5/connection`; `ProviderKind::BULK`
(false here, so no bulk routes). Settings > Connect (`provider_pages`
gains a third kind, event checkboxes, no priority or protocol; a
`Name: value` textarea for key/value fields), in the sidebar and the
settings index. Tests: fields, validators, payloads, sending to a fake
receiver (POST, PUT with auth and headers, refusals, unreachable); the
API against the spec (schema, validation, save with test, update, failing
test, delete); the Connect page saving a webhook.

## 2026-12-08: Step 13b1, notification delivery (cloud session)
sonarr-notifications: `Notice` (series, episodes, release, file,
replaced files, download, health; serde, stored as JSON), upstream's
Discord embeds (`GetTitle`, `GetLinksString`, `BytesToString`, colours,
the chosen grab/import fields in order; codecs, languages and subtitles
wait for media info) and Webhook payloads (camelCase, nulls dropped,
PascalCase `eventType`) for grab, import/upgrade, series add/delete and
health issue/restore; `Connection::send_notice`. Migration 28:
`notification_events`/`notification_deliveries`; `enqueue_notification`
(fan-out in SQL), `claim_due_deliveries` (lease, attempt count),
`delivery_sent`/`delivery_failed`/`trim_notifications`; notice data
loaders; `delete_series_in`. Migration 29: `health_notified`. Server:
`notifications::{notice_builder, delivery, health_announce}`; the loop
spawned from `main`; producers in `grab.rs` and `import_download.rs`
(same transaction), series delete (same transaction), series add (after
the completing refresh), `CheckHealth` (every 5 minutes, grace 15).
Tests: embeds and payloads; fan-out rules and lease/retry/trim in
PostgreSQL; an API test where a grab, health changes and a series delete
reach a fake Discord, including a retry after a 502.

## 2026-12-08: Step 13b2, the other notification events (cloud session)
`Notice` gained files, source and destination paths, a delete reason and
the blocked download's title, size, status and messages. Discord embeds
(`Import Complete`, `Episode Deleted`, `Manual interaction needed`, with
upstream's import and manual-interaction field choices) and Webhook
payloads (`Download` for import complete, as upstream;
`EpisodeFileDelete` with a camelCase `deleteReason`;
`ManualInteractionRequired` with `downloadInfo` and status messages).
Producers: import complete in the transaction that marks the download
imported; upgrade deletes in the import's transaction; missing files in
the disk scan's (now transactional) delete; blocked downloads after each
poll, claimed once through migration 30's
`manual_interaction_notified`. `notice_builder` gained
`stored_notice_file`, `download_release` (grab history, else the title)
and `common_folder`. Tests: the new embeds and payloads; API tests where
an import, an upgrade, a disk scan and a blocked pack queue the right
notices, and one import complete reaches a fake Webhook.

## 2026-12-08: Step 13c, connections in the Sonarr import (cloud session)
The import reads Sonarr's `Notifications` table (settings flattened as for
indexers, the `On…` columns as event names, `IncludeHealthWarnings`) and
plans each connection: Discord and Webhook are created, others skipped
with a reason, a name sonarr-rs already has left alone. Settings go
through the API's reading and validation; unsupported events are dropped;
tags map through the imported tags. No test message is sent. The table
left the "not imported" list. Tests: the fixture gained a Discord
connection (tagged, some events on) and a Plex one; the model reads both,
and the API-level import test checks what comes over.

## 2026-12-08: Language and indexer flag conditions (cloud session)
Custom formats gained upstream's `LanguageSpecification` (value, `Except
Language`; `Original` resolved to the series' language) and
`IndexerFlagSpecification` (one flag bit), in upstream's schema order
with its validation messages and option lists. New
`search/languages.rs`: upstream's `AggregateLanguages` for releases
(indexer languages, else the title's minus episode-title ones, else the
series' original language) and `AggregateLanguage` for files (file name,
then the download's title). Release decisions carry their languages (the
release resource and the grab's history use them); release, queue,
history, file and import scoring pass languages, the original language
and indexer flags; imports store the aggregated languages and the grab's
flags on the file and in history. Notices now give the series' original
language as upstream's `{id, name}` rather than TMDB's ISO code. Tests:
condition and aggregation unit tests; the schema; an interactive search
where a freeleech release and one in the series' language score, and a
French one doesn't.

## 2026-12-08: Step 14a, delay profiles (cloud session)
Migration 31: `delay_profiles` (the default as id 1) and
`delay_profile_tags` (a tag in one profile). `sonarr-db`:
`DelayProfile` (`best_for`, `allows`, `delay_for`), CRUD, delete with
renumbering and upstream's `Reorder`. `/api/v5/delayprofile` (list, get,
create, update, delete, `reorder/{id}`) with upstream's validators; a new
`ApiError::MethodNotAllowed` for deleting the default. `SeriesJudge`
carries the series' delay profile: releases of a turned-off protocol are
rejected (`protocolDisabled`) and the preferred protocol ranks right
after the custom format score. The Sonarr import brings delay profiles
over (the default updated, tagged ones added in Sonarr's order) and no
longer lists them as not imported. Tests: reorder and choice unit tests;
an API test of validation, ordering, update, delete and the default; a
release rejected for a turned-off protocol; the import.

## 2026-12-08: Step 14b, the delay and pending releases (cloud session)
Migration 32: `pending_releases`. `sonarr-db`: `PendingRelease`,
`hold_release` (upstream's matching by title, publish date and indexer,
with its reason rules), listing and deleting. New `search/pending.rs`:
the release kept as JSON and read back, `delay_wait` (upstream's
`DelaySpecification` with its bypasses and the oldest held release),
`hold`, `drop_rejected`, `drop_grabbed`, and the held releases as RSS
sources. `Mode::Search` gained `user_invoked` (manual commands skip the
delay, as interactive searches do); `SeriesJudge` carries the series'
held releases; `QualityProfile::last_allowed_quality`.
`process_decisions` now holds delayed releases (`delay`/`fallback`) and
those no client took, drops held releases a grab covers, and after an
RSS sync drops those now rejected; the RSS message reports pending ones
as upstream. Tests: the JSON round trip; an RSS sync that holds two
releases, keeps them while young, ignores the delay for a user's search
and grabs the best once old enough; the highest-quality bypass on the
preferred protocol only.

## 2026-12-08: Step 14c, pending releases in the queue (cloud session)
`/api/v5/queue`, `/queue/details` and `/queue/status` include held
releases (not fallbacks), the best per series and episode group, with
status `delay` or `downloadClientUnavailable`, an estimate from the delay
and the next RSS sync, and the indexer's download client. `QueueResource`
fields that only a tracked download has (tracked status and state,
download id, output path, client) became optional. `DELETE
/api/v5/queue/{id}` and the bulk delete remove a held release and its
siblings for the same episodes, blocklisting it when asked. The queue
page already showed the `delay` status. Test: a held release in the
queue, its estimate and count, removed with a blocklist entry.

## 2026-12-08: Step 14d, tags and the delay profile UI (cloud session)
`sonarr-db`: `tag`, `add_tag`, `rename_tag`, `delete_tag` (refused while
in use), `tag_usage`. `/api/v5/tag` (list by label, get, create, update,
delete) and `/api/v5/tag/detail` with upstream's validation.
Settings > Profiles gained a Delay Profiles section (protocol, delays,
bypasses, tags; move up/down; remove) and a form
(`ui/delay_profile_pages.rs`, `settings_delay_profile_form.html`) where
tags are typed as labels. Tests: the tag API (case, reuse, validation,
details, in-use refusal) and the UI (list, add, validation, move, edit,
remove).

## 2026-12-09: Step 15a, qBittorrent (cloud session)
`sonarr-download` gained `qbittorrent/` (settings and validator, the Web
API v2 with login cookie or API key, the client: items, folders, add,
remove, mark imported, test) and `settings_rules.rs` (the host and URL
base rules Transmission used, now shared). `AddRequest` carries the
torrent file's name and the series' tag labels;
`SettingsFailure::warning`; `os_path::is_rooted`. The grab passes both,
and the Sonarr import brings qBittorrent clients over. Tests: settings,
versions and form encoding; a fake qBittorrent for states, output paths,
seed limits, adding by magnet and file (new and old APIs), the 409,
login cookies, the test's checks, removal, post-import category and
folders; the schema lists both clients.

## 2026-12-09: Step 15b, usenet grabs and SABnzbd (cloud session)
`sonarr-download`: `DownloadSource::Nzb`, `fetch_nzb` and `validate_nzb`
(upstream's NZB checks, with roxmltree), and `sabnzbd/` (settings and
validator, the JSON API with its error forms and SABnzbd's string
numbers and lists, the client: items from queue and history, folders,
add, remove, test). The grab fetches and checks the NZB for a usenet
release and uploads it as `{title}.nzb`; the Sonarr import brings SABnzbd
clients over. Tests: settings, version and time parsing, errors, history
paths; a fake SABnzbd for items, a paused queue, the upload, removal, the
test's failures and folders; an RSS sync that sends a Newznab release to
SABnzbd as an NZB and tracks the id SABnzbd gave.

## 2026-12-09: Step 15c, NZBGet (cloud session)
`sonarr-download` gained `nzbget/` (settings and validator, the JSON-RPC
with basic auth, the client: items from queue and history, folders from
the categories, `append` with a `drone` id, removal through `editqueue`,
the test). Transmission's base64 is shared. The Sonarr import brings
NZBGet clients over. Tests: size halves, history statuses, category
folders, drone ids; a fake NZBGet for items, the time left, appending,
removal by drone or NZBGet id, the test and folders; the schema lists
four clients. Step 15 is complete.

## 2026-12-09: Step 16a, release profiles (cloud session)
`sonarr-profiles` gained `release_profile` (the model, upstream's term
matcher with `/regex/` terms, which profiles apply, the restriction, air
date and season pack rules). Migration 33 stores them with their tags
(applied or excluded). `/api/v5/releaseprofile` with upstream's
validators; tag details list them and a tag they use can't be deleted.
The decision engine rejects releases missing required terms, holding
ignored ones or published too soon after the air date, and lets season
packs through early where every profile allows it. Settings > Profiles
lists, adds, edits and removes them. The Sonarr import brings them over
with tags and indexers mapped. Tests: matching, which profiles apply,
the rules, the API's validation and round trip, tag details, the UI form,
the import of both Sonarr schemas' shapes.

## 2026-12-09: Step 16b, remote path mappings (cloud session)
`sonarr-download` gained `remote_path` (upstream's remote to local
remapping, directory paths) and `DownloadClient::with_path_mappings`,
which maps item output paths and the client's folders. Migration 34
stores the mappings. `/api/v5/remotepathmapping` with upstream's
validators; the download monitor and the cleanup list use the mappings.
Settings > Download Clients lists, adds, edits and removes them; the
Sonarr import brings them over when the local folder exists. Tests:
remapping, a fake SABnzbd read through a mapping, the API's validation,
duplicates and round trip, the UI form, the import.

## 2026-12-09: Step 16c1, naming settings (cloud session)
A new crate, `sonarr-organizer`, ports upstream's `FileNameBuilder` (all
tokens except media info), the naming defaults, the sample names and the
format validation. Migration 35 stores the settings (one row with
upstream's defaults). `/api/v5/settings/naming`, by id and `/examples`,
with upstream's validators and sample checks. Settings > Media Management
gained the Episode Naming section with examples. The Sonarr import brings
the naming settings over. Tests: upstream's builder fixtures (title
tokens and separators, numbers, quality, escapes and affixes, anime and
daily, original names, release groups, multi-episode styles, colons,
truncation, `CleanTitleFixture`), folders, samples and validation, the
settings round trip, the API, the UI and the import.

## 2026-12-09: Step 16c2, naming on import (cloud session)
Imports place files where the naming settings say: the season folder
format and the episode format (or, with renaming off, the scene name),
built by `sonarr-organizer` from the series, the episodes, the file's
scene name, group, quality title and matched custom formats. The scene
name now follows upstream's `SceneNameCalculator`. New series folders,
the lookup's folder and the series-folder-as-root-folder check use the
series folder format. Tests: scene names, a renamed import into a custom
season folder, a new series folder from a custom format.

## 2026-12-09: Step 16c3, renaming files (cloud session)
`/api/v5/rename` and `/rename/bulk` preview what the naming settings would
change; `RenameFiles` and `RenameSeries` move the files, record the new
paths with `episodeFileRenamed` history, remove emptied folders and send
the `Rename` event (webhook and Discord, as upstream's). The series page
gained Organize. Step 16c is complete. Tests: the webhook and Discord
rename messages, previews (renaming off, a season, bulk, errors), a
rename with its history, notice and folder cleanup, the Organize page.

## 2026-12-09: Step 16d1, import lists (cloud session)
New crate `sonarr-importlists` with upstream's Sonarr, Custom and Plex
RSS lists (settings, validators, tests, fetching, the Sonarr list's
actions). Lists are stored in `import_lists` with tags, served at
`/api/v5/importlist` with their series options, counted in tag details,
edited in Settings > Import Lists and brought over by the Sonarr import.
Syncing comes in 16d3. Tests: fetching and parsing each list, the API,
the UI and the import.

## 2026-12-09: Step 16d2, import list exclusions (cloud session)
Exclusions are stored by TVDB id, TMDB id or both, served at
`/api/v5/importlistexclusion` (paged, upstream's validation, `tmdbId`
added) and listed on Settings > Import Lists. Deleting a series with
`addImportListExclusion` (or the delete page's checkbox) excludes it. The
Sonarr import brings exclusions over. Tests: the API, the UI, series
delete and the import.


## 2026-12-09: Step 16d3, the import list sync (cloud session)
`ImportListSync` runs every 5 minutes and after a list is changed:
lists due by their minimum refresh interval are fetched (failures back
off), their items stored, matched to TMDB (TMDB id, `/find` by TVDB, then
IMDb) and added with the list's options; excluded items are skipped,
series already in the library get the list's tags, and `sync` lists'
tags leave series no list holds. The clean library (log, unmonitor or
tag) runs once every list synced and one lost an item, set at
`/api/v5/settings/importlist` and on Settings > Import Lists with Sync
Now. Adding a series is shared with `POST /api/v5/series`
(`series_adding.rs`). After review: a series on two lists gets both
lists' tags, TMDB matches and misses are kept with the list items (a miss
is asked again after a day), and a new list syncs at once. Step 16d is complete. Tests: a full sync against a
custom list on the fake TMDB (add, tags, exclusion, interval, one-list
sync after an edit, clean library, back-off), the settings API, the UI,
the stored items and statuses.

## 2026-12-09: `/api/v5/parse` scores custom formats (cloud session)
From the owner's review: parse always answered no custom formats and a
score of 0. It now matches the formats with the series' profile (size 0,
aggregated languages, as upstream) and answers the aggregated languages.
Tests: formats and score for a series release, none for another group,
formats with score 0 without a series.

## 2026-12-09: Download client and indexer connections kept (cloud session)
From the owner's review: polls, grabs, searches, RSS sync and cleanup
built a new HTTP client per call, so qBittorrent signed in every minute.
`client_cache.rs` keeps one client per download client and indexer until
its definition changes (D48). Tests: the cache keeps a client until its
definition changes and keeps nothing for a failed build; a cloned
qBittorrent client shares its login.

## 2026-12-09: Series pages look up one series (cloud session)
From the owner's review: series details, edit, delete, organize and their
form posts (11 places) loaded every series from `/api/v5/series` to find
one by its slug. They now read the id by the unique slug and fetch
`/api/v5/series/{id}`. Tests: the existing series page tests.

## 2026-12-09: Moving and deleting series folders (cloud session)
From the owner's review: `deleteFiles=true` and `moveFiles=true` answered
400. A path change with `moveFiles` now queues `MoveSeries` (pending path
served, the path set when the folder has moved, the old one kept on
failure); a delete with `deleteFiles` removes the folder afterwards,
keeping folders of other series, root folders and system folders (D49).
The series pages gained Delete Series Folder and Move Files. Tests: the
folder move (rename and file by file), the guards, the API move,
the pending path, a failed move, the delete, the UI checkboxes.

## 2026-12-09: `/api/v5/episodefile` (cloud session)
From the owner's review: list by series or ids, get, edit (quality,
group, scene name; bulk also languages, flags, release type) and delete
episode files, one or in bulk, with upstream's root folder guard, history
and the connection event (D50). Tests: the whole route set against the
spec, including a refused delete on an empty root folder.

## 2026-12-09: Grabbing a held release now (cloud session)
From the owner's review: `POST /api/v5/queue/grab/{id}` and `/grab/bulk`
send a release held by a delay profile to a client now, dropping lesser
held releases for its episodes (D51); Activity > Queue has Grab now on
held rows. Tests: unknown ids, a held release grabbed with its history and
the fallback dropped.

## 2026-12-09: `/api/v5/series/editor` (cloud session)
From the owner's review: bulk edit (monitoring, profile, type, season
folder, tags, root folder with or without moving) and bulk delete of
series (D52). Tests: validation, edits, tag modes, a root folder change
with and without moves, a bulk delete with exclusion.

## 2026-12-09: Indexer and download client settings (cloud session)
From the owner's review: `/api/v5/settings/indexer` (minimum age,
retention, maximum size, RSS interval) and `/settings/downloadclient`
(completed download handling, redownloads, working folders), each used
where upstream uses it; the minimum age, retention and maximum size
specifications are new (D53). Tests: the settings API, a release over the
maximum size kept from an RSS grab, the RSS interval scheduled and turned
off, the specifications and the unpacking check.

## 2026-12-09: Media management settings and the recycle bin (cloud session)
From the owner's review: `/api/v5/settings/mediamanagement` with
upstream's validation. The recycle bin takes deleted series folders,
deleted episode files and files replaced by upgrades, and is cleaned up
daily; propers, hardlinks, minimum free space and auto-unmonitor follow
the settings (D54). Tests: validation, a file and a series folder
recycled with the episode unmonitored, recycling and cleanup on disk.

## 2026-12-09: UI settings (cloud session)
From the owner's review: `/api/v5/settings/ui`, stored over upstream's
defaults with its validation (D55). Tests: defaults, validation, a save
read back.

## 2026-12-09: General settings (cloud session)
From the owner's review, option B: `/api/v5/settings/general` rewrites the
config file's listening, URL base, trusted networks and log level (applied
after a restart), changes sign-in and the account at once, keeps instance
name, application URL, proxy and certificate validation, and refuses an
API key change (D56). The owner's list from the review is complete. Tests:
the TOML rewrite keeping comments, a whole-file save, the API's rules,
the no-config-file answer, a saved password.

## 2026-12-09: v5 only, recorded (cloud session)
The owner confirmed there will be no `/api/v3` layer: v5 only is a
deliberate scope limit (D2 updated; PROGRESS no longer lists it).

## 2026-12-14: Disk space and file system browsing (cloud session)
`/api/v5/diskspace` lists the storage mounts and the disks holding the
series' root folders; `/api/v5/filesystem` browses folders for path pickers
as upstream's lookup, with `/type` and `/mediafiles` (D57). Tests: mountinfo
parsing and the storage filter, the listing rules (cut-back paths, hidden
folders, files, a missing folder, the top), the type answer, video files.

## 2026-12-14: Language listing (cloud session)
`/api/v5/language` and `/api/v5/language/{id}` list upstream's languages in
its order (D58). Tests: the order, one language, an unknown id.

## 2026-12-14: Episode history (cloud session)
`/api/v5/history/episode` answers one episode's history, newest first,
with the event type and subresource filters, 404 for a missing episode, as
upstream's. Tests: a declared grab's row with its series, the 404.

## 2026-12-14: Restart and shutdown (cloud session)
`/api/v5/system/shutdown` stops the server gracefully and
`/api/v5/system/restart` stops it, then starts it again in the same
process (D59). Tests: both flip the stop switch; checked by hand on a
running server that a restart keeps the process id and serves again.

## 2026-12-14: Backups, with an optional database dump (cloud session)
Backups of the config file on the general settings' schedule, plus a
`pg_dump` of the database when `[backup] database_dump` is on (off by
default); a dump that can't be made leaves the backup without it and a
health warning (D60). `GET`/`DELETE /api/v5/system/backup`, System > Backup
in the UI, upstream's backup settings rules. New dependencies: `zip`
(stored entries only), `sha1` (upstream's ids), `url` and
`percent-encoding` (the URL for `pg_dump`). Tests: names, ids, the URL,
retention, a backup with a stand-in `pg_dump` and with a missing one, the
health warning, the API, the settings rules, the UI page and download.
Checked by hand with PostgreSQL 19's `pg_dump`: the zip's dump lists in
`pg_restore --list`, and a missing program shows the warning.

## 2026-12-14: Restoring a backup (cloud session)
`POST /api/v5/system/backup/restore/{id}` and `/restore/upload`, and
Restore and upload on System > Backup: the config file is put back at
once, a database dump is loaded at the next start before the migrations,
in one `psql` transaction that first empties the public schema (D61). The
UI restarts after a restore. Tests: staging (config, dump, refusals that
change nothing), the piped transaction with stand-in programs and a
failure set aside, the health error, the API's answers and upload rules,
the UI's confirm and restore, and with PostgreSQL 19's programs a dump
taken, the library changed, and the restore bringing it back. Checked by
hand on a running server: backup, a tag added, restore, restart, the tag
gone.

## 2026-12-15: Manual import, listing and reprocessing (cloud session)
`GET /api/v5/manualimport` lists a folder's, a download's or a series'
video files with the import's decisions, and `POST` judges items again
with the episodes, quality and languages the user chose (D62).
`tracked_download_by_download_id` finds a download by its client id;
`ParsedEpisodeInfo::new` is public. Tests: a folder with a release
subfolder and an unknown file, a series' listing, reprocessing with
chosen episodes and with only a season, a download's files from a
blocked import, rejection reasons, relative paths, the id hash.

## 2026-12-15: Manual import, the command (cloud session)
`ManualImport` imports the files picked at the chosen episodes, quality,
languages and group, in the mode asked for, with the import's placement
(now usable without a download), and finishes a download once its
grabbed episodes are in (D63). Tests: a copy and a move with no
download, the history they leave, failures that name the files, and a
blocked download imported by hand ending `imported`.

## 2026-12-15: Manual import in the UI (cloud session)
Wanted > Manual Import lists a folder's or a download's files with their
decisions, each row's series, episodes, quality, language and group
editable, Recheck and Import (D64); blocked or pending downloads on the
queue link to it. Tests: episode codes, rows read back by index, and the
page listing, rechecking, naming a wrong code, refusing a row without
episodes and queuing the command.

## 2026-12-15: Importing series on disk, the API (cloud session)
`POST /api/v5/series/import` adds series whose folders already exist,
all or none (D65); `POST /api/v5/series` shares its checks. Tests: a
series in a root folder imported at its own path (the folder no longer
unmapped), the same series twice and an unknown TMDB id refused with
nothing added, an import repeated refused.

## 2026-12-15: Add > Library Import (cloud session)
Library Import lists the root folders, then a root folder's unmapped
folders ten a page with their TMDB matches, and imports the checked ones
with shared options (D66). Tests: lookup terms from folder names, the
page listing a folder and its match, an empty import refused, an import
adding the series at the folder's path.

## 2026-12-15: Series images on disk (cloud session)
Posters and fanart are fetched from TMDB at upstream's sizes after each
refresh into `MediaCover/`, served by `/api/v5/mediacover` and
`/MediaCover`, and given local `url`s on the series resources (D67);
`TmdbClient::image` fetches them. Tests: TMDB paths from stored URLs,
cover names and the full-size fallback, local URLs, and against the fake
TMDB: three poster sizes written, served, missing ones 404, nothing
fetched again when unchanged, removed with the series.

## 2026-12-15: The downloads-folder scan (cloud session)
`DownloadedEpisodesScan` imports what a folder or file holds, judged as
manual import judges it, through the manual import's import loop (D68).
Tests: a folder with a release and an unknown file (one moved into the
library, the other named), a second scan with nothing to import, a
missing path and no path.

## 2026-12-15: Extra files (cloud session)
Subtitles and other files named in the media management settings come
with an imported episode, named after it, follow its renames and go to
the recycle bin with it (D69); migration 44 keeps them. Tests: wanted
extensions, the matching and naming rules (subfolders, language and
tags, one `.nfo`, the only-episode fallback), rename names, and an
import that brings a subtitle and an `.nfo` and a delete that takes
them away.

## 2026-12-15: Metadata consumers' API (cloud session)
`/api/v5/metadata` lists and edits metadata consumers (D70); migration 45
keeps them, with the Kodi (XBMC) / Emby consumer there from the start,
off. Tests: the schema, the seeded definition, turning it on with a
changed field, and a test that passes.

## 2026-12-15: Kodi metadata files (cloud session)
With the Kodi (XBMC) / Emby consumer on, refreshes, rescans and imports
write `tvshow.nfo`, episode NFOs and `poster.jpg`/`fanart.jpg` into series
folders; renames take the NFOs along (D71). Tests: the NFO text against
upstream's layout, the episode guide and URL options, names after the
episode file, and an import that writes them, keeps a release's `.nfo`
aside, rewrites a changed episode keeping it watched, and a rename.

## 2026-12-15: Metadata settings page (cloud session)
`/settings/metadata` turns the Kodi (XBMC) / Emby consumer on and picks
its files (D72). Test: the page, the form, and saving it on with some
boxes unchecked.

## 2026-12-15: TMDB cast, season posters, episode stills (cloud session)
A refresh keeps the series' cast, season posters and episode stills and
ratings from TMDB (D73), for the NFOs; migration 46. Test: a refresh with
them, checking billing order, the main role, posters only where TMDB has
them, and ratings only with votes.

## 2026-12-15: Cast and images in Kodi files (cloud session)
NFOs carry the cast, episode ratings and TMDB episode ids; season posters
and episode thumbs are fetched into series folders (D74). Tests: the NFO
text with actors, ratings and thumbs, the poster names, and a refresh's
files with the thumb following a rename. The D71 test renamed the wrong
episode file's NFO and still passed; it now renames the imported one's.

## 2026-12-15: Calendar feed (cloud session)
`/feed/v5/calendar/sonarr.ics` serves the calendar as iCalendar with
upstream's filters, and the calendar page links to it (D75). Tests: the
text format (escaping, folding), a feed with timed, all-day and confirmed
events, the premieres and tags filters, and refusal without the key.

## 2026-12-15: Pushed releases (cloud session)
`POST /api/v5/release/push` judges a pushed release and grabs or holds it
(D76); migration 47 lets a held release have no indexer. Test: validation,
an unparseable title, an unknown indexer id, a grab recorded as a push, a
rejection, and a delayed release from an unknown indexer held and judged
again under its name.

## 2026-12-15: XEM scene numbering (cloud session)
After a refresh, TheXEM's mappings become a scene ordering (D77);
migration 48 records where each number came from. Tests: upstream's
mapping and extrapolation (split season, skipped mappings, a taken
number), and a refresh against a fake XEM giving scene numbers, then
XEM dropping the series.

## 2026-12-15: Searching by scene numbers (cloud session)
Episode and season searches use XEM's scene numbers where there are some
(D78). Tests: episode searches (standard and anime) by scene numbers or
the display ones, and a season XEM splits searched per scene season.

## 2026-12-15: XEM scene names (cloud session)
XEM's names become the series' alternate titles, used by matching and
searches and shown by the API (D79). Tests: names from a fake XEM stored
with their seasons, a season's name in that season's searches only, and
the API with a release parsed under a season's name.

## 2026-12-15: Deluge (cloud session)
Deluge as a download client (D80). Tests against a fake web JSON RPC:
adding a magnet with label, seed goal and priority; listing and removing;
a lost session and daemon reconnected; the test adding labels and
needing the Label plugin; marking imported; upstream's item states.

## 2026-12-15: rTorrent (cloud session)
rTorrent as a download client (D81). Tests: XML-RPC calls and responses,
settings, items with upstream's states and the kept seed goal, and a fake
XML-RPC endpoint: loading a magnet with label, priority, directory and
goal; removal once past the goal; the imported view; other labels left
out; the test with and without credentials.

## 2026-12-15: Torrent and Usenet Blackhole (cloud session)
The blackhole download clients (D82). Tests: settings and validators, the
watch folder scan (filters, waiting for changes to stop), and an RSS grab
saving a magnet file with nothing tracked and the history without a
download id.

## 2026-12-15: Telegram (cloud session)
Telegram as a connection (D83). Tests: upstream's message lines (episode
numbers, daily, several seasons, anime versions, series removal), the
validator, the HTML payload with links and preview, error properties, and
a fake Bot API taking the test message and refusing it. The Sonarr import
now also brings over Deluge, rTorrent, blackhole and Telegram settings.

## 2026-12-15: Emby / Jellyfin (cloud session)
Emby / Jellyfin as a connection (D84). Tests: the validator, URLs and path
mapping, finding the series by id before name (Jellyfin's string ids
too), and a fake server taking a notification and a library update of
the mapped folder, and refusing the test's API key. The host and URL base
rules moved to sonarr-provider for both crates.

## 2026-12-15: Renamed to Denkeeper (cloud session)
sonarr-rs is now Denkeeper (D85): crates, binary, files, environment
variables and wording. Old environment variable names, log files, log
archives and backup dumps still work. Tests: the old variable names as a
fallback, old log file names.

## 2026-12-15: Ember theme (cloud session)
The web UI takes Foxden's Ember theme and a Denkeeper mark (D86). Checked
by eye: the sign-in, settings and general settings pages rendered in
Chrome, and the mark at 16, 32 and 256 px.

## 2026-12-15: Existing extra files (cloud session)
A disk scan now takes in the extras already in the series folder (D87).
Tests: Kodi file names, and a scan finding a subtitle, an other file, an
episode NFO and thumb, the show NFO and a season poster, leaving out files
with no episode file, then forgetting a deleted one.

## 2026-12-15: Recycling extras of vanished episode files (cloud session)
A disk scan that finds an episode file gone sends its extras to the
recycle bin (D88). Test: a subtitle follows its vanished video into the
bin and its row goes.

## 2026-12-15: Deleting source folders after imports (cloud session)
Manual imports of a download and downloads-folder scans delete the
source folder once only samples are left (D89). Tests: the folder rule
(samples, small rars, featurettes, unreadable), library folders guarded,
and a scan that copies (folder kept) and one that moves (folder gone).

## 2026-12-15: Season and episode images in the API (cloud session)
v5's season and episode `images` (D90). Test: season posters with
`seasonImages` on the series list and item, episode stills with `images`
on the episode list and always on one episode, absent otherwise, all
checked against the spec.

## 2026-12-16: Roksbox, WDTV and Plex metadata (cloud session)
The three other metadata consumers (D91), finishing the owner's list.
Tests: the XML, `.plexmatch` and file names, recognising their files, and
writing all of them for a series with a cover, a season poster and a
still, following a rename and switching from Roksbox to WDTV. Gotcha G5
(new migrations need the migrator rebuilt).

## 2026-12-16: Settings options pages (cloud session)
Indexers, Download Clients and Media Management get Options pages, and
Settings > UI is built (D92). Tests: posted values over saved ones,
choices shown, and through the pages: a refused save shown by its field,
saves reaching each settings resource.

## 2026-12-16: Media management folders and files (cloud session)
Create and delete empty folders, change file dates, set permissions and
rescan after refresh as the settings say (D93). Tests: permissions,
groups, dates, missing and empty folders, the rescan rule, and through the
API a scan making the series folder, an import dated and chmodded, and
empty folders removed by a scan and a delete.

## 2026-12-16: Media management decisions (cloud session)
Season pack upgrades, the free space check when grabbing and "Episode
Title Required" follow the media management settings (D94). Tests: the
season pack modes, the free space rule and its messages, and a TBA title
holding an import while the naming format needs the title.

## 2026-12-16: Rejected extensions and Fail Downloads (cloud session)
Downloads holding dangerous, executable or user-rejected files fail or are
blocked by the indexer's Fail Downloads, and torrent files are checked at
grab (D95). New `import/rejected_files.rs`; `file_names_from_torrent` in
`denkeeper-download`. Tests: the extension rules, torrent file lists, a
torrent with an executable blocklisted at grab, and downloads failed or
blocked at import.

## 2026-12-16: Script import (cloud session)
`useScriptImport` runs the configured script for each imported file with
upstream's environment and reads its output (D96). New
`import/script_import.rs`. Tests: the output rules, and a script that
places a file (renamed by the naming settings) and one that fails.

## 2026-12-16: The outbound proxy (cloud session)
The general settings' proxy (HTTP, SOCKS4, SOCKS5, bypass rules) is used by
every outbound client, applied at start and on save (D97). New crate
`denkeeper-http`. Tests: proxy URLs and bypass rules, requests through a
fake HTTP proxy and a fake SOCKS5 proxy, the settings mapping, and saving
applying it.

## 2026-12-16: Movies planned (cloud session)
The owner asked for Radarr's features beside Sonarr's. Plan in PLAN.md
step 17 and the owner's choices in D98 (API v3 at `/api/v3`, same key,
separate profiles, providers entered once with linked copies per library,
Radarr import last). Radarr's `develop` branch is the reference
(`6aaf5d3880c5a8bf090c00e437ac3b313c8f2425`, 2026-12-14).

## 2026-12-16: Movie library tables and TMDB movies (cloud session)
Step 17b1 (D99): migration 50 (`movies`, `movie_tags`,
`movie_alternative_titles`, `root_folders.library`), `denkeeper_db::movies`,
TMDB movie details and search, `movie_metadata` (upstream's `MapMovie`),
`lookup_movies` and `refresh_movie`. Tests: the mapping, statuses, sort
titles, lookup terms, and a fake-TMDB movie looked up, added, refreshed
and marked deleted.

## 2026-12-16: Movie qualities (cloud session)
Step 17b2 (D100): `denkeeper_parser::movie_quality` (Radarr's 30
qualities with sources and modifiers), `denkeeper_profiles::movie_profiles`
(default definitions and the six default profiles), migration 51 seeding
`movie_quality_definitions` and `movie_quality_profiles`, their rows in
`denkeeper_db::movies`. Tests: ids, grouping and cutoffs, and the seed
equal to the Rust defaults.

## 2026-12-16: The first Radarr API v3 routes (cloud session)
Step 17b3 (D101): `api/movie_routes.rs` (movies: list, get, lookup,
add, edit, delete) and `api/radarr_routes.rs` (status, root folders,
tags, quality definitions and profiles), `RefreshMovie`, root folders
per library, movies in tag usage, Radarr's spec vendored. Tests:
`tests/api_v3.rs` (every route in Radarr's spec; status and qualities;
a movie looked up, added, edited, refreshed and deleted, responses
checked against the spec).

## 2026-12-16: The Movies pages (cloud session)
Step 17c (D102): `ui/movie_pages.rs` and its templates (index, details,
add, edit, delete, Settings > Movies), Movies under Series in the
sidebar, Movies in the settings index. Test: a movie's root folder
added, the movie looked up, added, viewed, monitored, refreshed, edited
and deleted through the pages.

## 2026-12-16: Editing movie qualities and profiles (cloud session)
Step 17d1 (D103): the movie definition and profile write routes, Radarr's
profile validators (`validate_movie_profile`), the profile and quality
pages for either library, Settings > Movies > Profiles and Quality Sizes.
Tests: the validators, the routes against Radarr's spec, and the pages.

## 2026-12-16: Movie custom formats (cloud session)
Step 17d2 (D104): custom formats per library (migration 52), Radarr's
condition kinds (Edition, Quality Modifier, Year; its sources and
indexer flags), `/api/v3/customformat`, movie profile format scores,
Settings > Movies > Custom Formats. Tests: the conditions, the routes
against Radarr's spec, and the pages.

## 2026-12-16: Movie delay and release profiles (cloud session)
Step 17d3 (D105): the movies' delay and release profile tables
(migration 53), `/api/v3/delayprofile` and `/api/v3/releaseprofile`,
the tags' details counting them, and their sections and forms under
Settings > Movies > Profiles. Tests: the routes against Radarr's spec
and the pages.

## 2026-12-16: Radarr's quality parser (cloud session)
Step 17e1 (D106): `movie_quality_parser.rs` (Radarr's `QualityParser`,
`QualityFinder`, extensions) and Radarr's `QualityParserFixture` and
`ExtendedQualityParserRegex` cases under `corpus/radarr/`, all passing.

## 2026-12-16: Radarr's title parser
Step 17e2 (D107): `movie_title_parser.rs` (Radarr's `ParseMovieTitle`,
`ParseMoviePath`, editions, ids, hardcoded subs, `CleanMovieTitle`,
`ToUrlSlug`, `SceneChecker`), `movie_release_group_parser.rs`,
`parsed_movie_info.rs`, `text::remove_accent`. Radarr's parser, edition,
release group, crap, hashed, normalize, URL, slug and scene checker
fixtures under `corpus/radarr/`, all passing (the language half of
seven cases waits for 17e3). First step on the owner's laptop (PostgreSQL
19 built from source; a live instance on the LAN).

## 2026-12-16: UI audit; Wanted air dates
Step 18 planned (D108) from a headless crawl of the live instance
against upstream's frontend. 18a: the Wanted pages show the air date
when there is no air time (every TMDB episode) and list newest first.

## 2026-12-16: The series index's views, filters and sorting
Step 18b1 (D109): `ui/series_index_options.rs` (views, filters, sort
keys, the kept choice) and the index's Posters and Overview views, the
Filter, Sort and View menus, sortable table headers, the footer, Update
All and RSS Sync. Test: filters, both directions, the kept view, the
footer and both commands through the page.

## 2026-12-16: Custom filters
Step 18b2 (D110): migration 54 (`custom_filters`), `custom_filter.rs` in
denkeeper-db, `/api/v5/customfilter` (`custom_filter_routes.rs`), the
series index's custom filters (`ui/series_custom_filter.rs`, upstream's
predicates) and their builder (`ui/series_filter_pages.rs`,
`/series/filters`). Tests: the API against the spec, the predicates and
the builder's value reading (unit), and a filter built, applied, edited
and deleted through the pages. Column options moved to 18b3.

## 2026-12-16: The series table's columns
Step 18b3 (D111): `Column` and `Columns` in `ui/series_index_options.rs`,
the cells in `series_index_page.rs`, the table's Options menu and
`POST /series/columns`. Tests: the columns read and written back (unit),
and chosen through the page with the other options and the cookie kept.

## 2026-12-16: Series details: files, seasons and links
Step 18c1 (D112): `series_details_page.rs` reads the series' episode
files (quality badge, size, details on hover), folds seasons with
upstream's opening rule and their size, and adds certification, rating,
tags, alternate titles and links; `series_summary.rs` reads the fields.
Test: a file's quality, size and release group, the season fold and the
TMDB link on the page.

## 2026-12-16: Episode details and series history
Step 18c2 (D113): `ui/episode_details_page.rs` (episode details, Delete
File, series history), Preview Rename per season (`?season=` on
Organize), episode titles linking to their page; `history_row` shared
from `activity_pages.rs`. Test: the episode page, a 404 for another
episode, the series history, one season's renames, and a file deleted
from disk and recorded in the history.

## 2026-12-16: Interactive search
Step 18c3 (D114): `ui/interactive_search_page.rs` and its template, the
links on the series page, the `grabbed` notice; `tests/ui.rs` now also
includes the fake indexer. Test: an episode's and a season's results
from the fake Torznab with a rejection shown, an unaddressed search as
404, and a grab sent to the fake Transmission and recorded.
Also: an episode with only an air date counts as aired by the local
day, not UTC's (it showed Missing the evening before).

## 2026-12-16: Season Pass
Step 18d1 (D115): `api/season_pass_routes.rs`, `apply_season_pass` in
`library/pending_add.rs` (sharing the add's monitoring writers), the
request types in denkeeper-api. Test: flags only, a monitoring choice,
rollback on an unknown series, a bad choice, and `none`.

## 2026-12-16: Series select mode
Step 18d2 (D116): `ui/series_select_pages.rs` and `series_select.html`,
checkboxes and the footer in `series_index.html`. UI test: edit, tags
added and removed, monitoring, rename queued, delete; select-all in the
posters view. The UI tests' stub registry gained `RenameSeries`.

## 2026-12-17: Calendar views
Step 18e (D117): `ui/calendar_page.rs` (moved out of `system_pages.rs`),
`calendar.html` and `calendar_marks.html`. Unit tests for the views'
days, stepping and statuses; the UI test covers week, month, agenda,
day and forecast, the remembered view and Search for Missing.

## 2026-12-17: Queue tools
Step 18f1 (D118): `queue`, `refresh_queue` and `bulk_queue` in
`ui/activity_pages.rs`, `activity_queue.html`. UI test: sorting both
ways, the unknown series filter, Refresh (and its `back` check), select
mode, bulk removal. The UI tests' stub registry gained
`RefreshMonitoredDownloads`.

## 2026-12-17: History and blocklist tools
Step 18f2 (D119): `history_facts`, `mark_failed`, `blocklist_facts`,
`bulk_blocklist` and `sort_headers` in `ui/activity_pages.rs`;
`history_details.html`. UI test: filters, details, Mark as Failed
(which also blocklists), the blocklist's sorting, details and bulk
removal.

## 2026-12-17: Wanted tools
Step 18f3 (D120): `ui/wanted_pages.rs` (`selected`, sorting, file
qualities), `wanted.html`. The wanted UI test adds sorting, the Search
All confirmation, Search and (Un)monitor Selected and the `back` check.

## 2026-12-18: Settings > Tags
Step 18g1 (D121): `ui/tag_settings_page.rs`, `settings_tags.html`, the
sidebar and settings index entries. Unit test for the count labels; UI
test: no tags, the cards' counts and details, deleting refused in use
and done when unused.

## 2026-12-18: Auto tagging
Step 18g2a (D122): migration 55 (`auto_tags`, `auto_tag_tags`),
`library/auto_tag.rs`, `auto_tagging/` (`rules.rs`, `apply.rs`,
`countries.rs` generated from iso-codes' `iso_3166-1.json`),
`api/auto_tagging_routes.rs`, the hooks in the refresh command and the
series PUTs, `autoTagIds` in tag details. Unit tests for the
conditions, groups, changes, validators and stored fields; API test:
schema, validation, create, list, get, update, delete, series edits
adding and removing tags, the tag's details and its delete refused.
The refresh hook has no test: the API tests stub `RefreshSeries`.

## 2026-12-18: Auto tagging on the Tags page
Step 18g2b (D123): `ui/auto_tag_pages.rs`, `settings_auto_tag_form.html`,
the section in `settings_tags.html`; option values that are text (root
folder paths) are no longer quoted in `field_form`. Unit tests for
reading the form and the stored values; UI test: the empty section, adding
a condition, a refusal, saving, the cards and counts, editing, deleting.

## 2026-12-18: System > Events
Step 18g3 (D124): migration 56 (`logs.events`), `log_events.rs` in
denkeeper-db, `logs/database_log.rs` (the layer and its writer, set up
in `main.rs`), `GET /api/v5/log`, the `ClearLog` command,
`ui/events_page.rs` and `system_events.html`. Unit tests for the
layer's levels, targets and fields and the level badges; API test:
paging, direction, level filter, trimming, clearing; UI test: paging,
the filter, escaping, Clear queued. The UI tests' stub registry gained
`ClearLog`.

## 2026-12-19: The UI settings' style in use
Step 18h (D125): `ui/appearance.rs` (the style from the stored UI
settings), read in `ui_access::require_viewer` into `Viewer` and so
`PageFrame`, and on the sign-in page; `data-*` attributes in
`base.html` and `login.html`; the stylesheet's tokens as `light-dark()`
pairs with a light Ember set, the gradient header and the
colour-impaired patterns; Settings > UI's help texts are upstream's
again. Unit tests for the defaults and the mapping; the UI settings test
checks the default attributes and the saved ones on a page and on the
sign-in page. Light, dark, gradient and colour-impaired renders were
checked by eye in headless Chromium on a sample page.

## 2026-12-19: Radarr's languages and language parser
Step 17e3 (D126): `movie_language.rs` (Radarr's languages and ISO table,
generated from its source) and `movie_language_parser.rs` in
denkeeper-parser; `ParsedMovieInfo.languages`, filled by
`parse_movie_title`; `language_parser`'s subtitle helpers shared and its
`SubtitleTitleInfo` generic over the language. Radarr's
`LanguageParserFixture` and `IsoLanguagesFixture` converted into
`corpus/radarr/` and run by `tests/movie_language_parser.rs` (all 250
cases pass); `should_not_parse_wrong_language_in_title` now asserts the
languages, so DIFFERENCES.md no longer lists it as waiting.

## 2026-12-19: Movie translations and Radarr's clean titles
Step 17e4a (D127): migration 57 (`movie_translations`, and one queued
`RefreshMovie` when there are movies), `MovieTranslation` with
`movies::translations` and the refresh writing them, TMDB's
`translations` in the movie details, and `CleanMovieTitle` for every
stored movie clean title (denkeeper-metadata now depends on
denkeeper-parser). The movies db test checks the clean title and the
translations' languages (by country, by language, Unknown, none without
a title). Migration 57 was also run by hand on a copy of the owner's
real library with one movie added (the refresh queued) and on the
library as it is (nothing queued).

## 2026-12-19: Matching a release to a movie
Step 17e4b (D128): `find_movie.rs` in denkeeper-matching (`find_movie`,
`get_movie`, `find_by_title`, `title_candidates`) and
`movies::movie_identities` in denkeeper-db. `tests/movie_matching.rs`
ports Radarr's `MapFixture`, `FindByTitleFixture` and `GetMovieFixture`
by outcome and adds id, year, numeral and translation cases (11 tests);
the movies db test checks the loaded identity after a refresh.

## 2026-12-19: Indexers for both libraries
Step 17f1 (D129). Migration 58 gives each indexer a library and a link
id. denkeeper-indexers has Radarr's Newznab and Torznab fields,
validator, presets and info link beside Sonarr's, and `SHARED_SETTINGS`;
denkeeper-db's indexer functions take the library, `insert_indexer` a
link to join and `update_indexer` keeps the linked copy's shared fields
in step. The provider routes have a v3 flavour (Radarr's `forceSave`,
`forceTest`, 200 on delete, `/api/v3` locations, `dividerAfter`), and
`/api/v3/indexer` serves the movies' indexers. Checked on a copy of the
real database: its indexer became the shows', with its own link.
`api_v3` tests schema, linking, shared and own fields, release profiles,
Radarr's validator and options, and deleting one copy.
`series_covers_are_kept_and_served` now moves its series id to 70000, as
the other cover tests do: its series 1 poster, in the covers folder all
tests share, made `series_reads_match_the_spec`'s list and single reads
differ under load (the flaky failure at api_v5.rs:871).

## 2026-12-19: Download clients for both libraries
Step 17f2 (D130). Migration 59 gives each download client a library and
a link id and keeps an indexer's client in its library with a composite
foreign key. denkeeper-download has `movie_settings.rs`: Radarr's
setting names, defaults and help texts over Sonarr's clients, and the
mapping both ways; `Implementation` takes the library and lists the
settings linked copies share. denkeeper-db's client functions take the
library, a link to join and the shared settings. `/api/v3/downloadclient`
serves the movies' clients. Checked on a copy of the real database.
`api_v3` tests schema, linking, shared and own fields, the indexer's
client rule, Radarr's validator and deleting one copy.

## 2026-12-19: Connections for both libraries
Step 17f3 (D131). Migration 60 gives each connection a library and a
link id and checks events per library. denkeeper-notifications has
Radarr's events and `movie_connections.rs` (Radarr's fields and
validators over Sonarr's per kind); `Implementation` takes the library
and lists the shared settings. denkeeper-db's connection functions take
the library, a link and the shared settings; the outbox queues to the
shows' copies only. `/api/v3/notification` serves the movies'
connections. The movie download clients' URL base message now gives
Radarr's `/radarr` example. Checked on a copy of the real database.
`api_v3` tests schema, events, linking, shared and own fields,
`forceSave` on `PUT` and deleting one copy.

## 2026-12-19: One settings entry per linked provider
Step 17f4 (D132). `provider_pages.rs` reads each kind's copies (library
and link id) from the database, lists a linked pair once with its
libraries, edits a copy through its library's API, and adds or removes
the other library's copy by a checkbox; deleting an entry deletes every
copy. Templates gain the Libraries column, the "for Movies" add links
and the Libraries checkboxes. `ui` tests a Webhook kept for both
libraries: the movie copy's stored secret, the single list row, the
links between copies, unticking and deleting.

## 2026-12-19: Judging a movie release
Step 17g1 (D133). denkeeper-profiles: `FormatInput.movie` and
`FormatInput::from_movie` with Radarr's Source, Language, Edition,
Quality Modifier and Year matching; `movie_profiles::as_quality_profile`
and `as_quality_model` for the shared upgrade rules. denkeeper-parser:
Radarr's `normalize_movie_title` and `has_multiple_movie_languages`.
denkeeper-server `movie_search/`: `movie_languages.rs` (Radarr's
`AggregateLanguages`), `movie_specs.rs` (its specifications without
download state) and `movie_decision.rs` (a decision per release, its
comparer). Tests port Radarr's AcceptableSize, RawDisk, Repack and
prioritization fixtures and cover availability, languages, hardcoded
subtitles, indexer flags and upgrades. PLAN splits 17g into 17g1-17g4.

## 2026-12-20: Searching for a movie
Step 17g2 (D134). denkeeper-indexers: Radarr's movie caps,
`MovieSearchCriteria`, `movie_search_requests` and `movie_recent_requests`,
`Indexer::new_for` and `search_movie`, `tmdbid` and Radarr's languages
from feeds, `IndexerFlags::radarr_bits`; `multiLanguages` no longer synced
between linked copies. denkeeper-db: migration 61 (Radarr's indexer
options), `movie_indexer_settings`, `set_movie_last_search_time`.
denkeeper-server: `movie_search/movie_release_search.rs` (judge loading,
dispatch, matching, dedupe), `GET /api/v3/release`,
`/api/v3/config/indexer`, the movie release cache, the movie page's
Interactive Search and the movie options on Indexers > Options. Tests
port Radarr's `NewznabRequestGeneratorFixture` and search a movie end to
end against the fake TMDB and Newznab.

## 2026-12-20: Grabbing a movie
Step 17g3a (D135). denkeeper-db: migration 62 (`tracked_downloads.movie_id`,
`movie_history`, `movie_blocklist`), `record_movie_grab`, `NewMovieHistory`;
the shows' queue and download-id lookup read the shows' clients only.
denkeeper-server: `search/grab.rs` split into `choose_clients`,
`release_source` and `send_release` for both libraries;
`movie_search/movie_grab.rs` (Radarr's `DownloadReport`, `IsRecentMovie`,
seed goals and grabbed history data); `MovieDecision.match_type`;
`POST /api/v3/release`; the movie Interactive Search's grab button.
Tests grab a searched movie through a usenet blackhole end to end and
keep a movie grab out of the shows' queue.

## 2026-12-20: Movie history and blocklist
Step 17g3b (D136). denkeeper-db: movie history reads (paged, filtered,
sorted; since; per movie) and `movie_blocklist.rs`. denkeeper-api:
`movie_history_resource.rs`. denkeeper-server: Radarr's
`/api/v3/history`, `/history/since`, `/history/movie` and the
`/api/v3/blocklist` routes; the movie judge's Blocklist and History
specifications; `history` in movie release resources;
`search/release_comparer.rs`, upstream's `ReleaseComparer` for both
libraries, fixing the shows' NZB comparison. Tests: the comparer's
cases, the specifications, and the grabbed movie's history, a
blocklisted release rejected, listed and removed through the API.

## 2026-12-20: Pending and pushed movie releases
Step 17g3c (D137). denkeeper-db: migration 63 (`movie_pending_releases`),
`movie_pending.rs`. denkeeper-indexers: `IndexerFlags::from_radarr_bits`.
denkeeper-server: `movie_search/movie_process.rs` (Radarr's
`ProcessDecisions`, holding and dropping pending releases); the Delay,
Pending and AlreadyImported specifications; `decide_movie_releases`
shared by the search and push; `movie_source`; the shows' push
validator shared; `POST /api/v3/release/push`. Tests: the
specifications' cases, and pushes held by the delay, kept waiting by a
pending release, grabbed once free, unknown and unparsed.

## 2026-12-20: Tracked movie downloads and the movie queue
Step 17g4a (D138). denkeeper-db: `movie_id` on tracked rows and poll
matches, `movie_queue_downloads`, `movie_grab_of_download`.
denkeeper-api: `MovieQueueResource`. denkeeper-server:
`downloads/movie_poll.rs` (the movie clients in
`RefreshMonitoredDownloads`), `tracked_state::evaluate_movie` (Radarr's
completed and failed checks), the movie judge's queued downloads and
Radarr's `QueueSpecification`, `api/movie_queue_routes.rs`
(`GET /api/v3/queue`, `/queue/details`, `/queue/status`). Tests: the
state checks and the queue specification's cases; a held push in the
queue, its status and details; a blackhole download polled, matched to
its movie and queued apart from the shows'; a push rejected by it.

## 2026-12-20: Failed movie downloads, queue removal and MoviesSearch
Step 17g4b (D139). denkeeper-db: `movie_history_entry`. denkeeper-server:
`downloads/movie_failed.rs` (failing a movie download, the poll's
failed handling), `movie_search/movie_search_commands.rs`
(`MoviesSearch`), `search_movie` shared with the interactive search,
`grab_pending_movie`; `DELETE /api/v3/queue/{id}`, `/queue/bulk`,
`POST /api/v3/queue/grab/{id}`, `/queue/grab/bulk`,
`POST /api/v3/history/failed/{id}`. Tests: a grabbed download
blocklisted from the queue, another ignored, a held release grabbed and
then marked failed from the history (a search pushed), one removed with
a blocklist, unknown ids, and a MoviesSearch run.

## 2026-12-20: RSS sync for movies and the missing movie search
Step 17g4c (D140). denkeeper-server: `movie_search/movie_rss_sync.rs`
(the movie feeds and held releases judged and processed, and Radarr's
`GetRss`), `RssSync` running it after the shows', `MissingMoviesSearch`,
the bulk searches loading judges as they go, `GET /api/v3/release`
without `movieId`. Tests: the missing search, the feeds listed and
mapped to the movie, an RSS sync counting the movie feed.

## 2026-12-20: Movie files and Radarr's naming
Step 17h1 (D141). Migration 64: `movie_naming_config` (Radarr's
defaults) and `movie_files` (one per movie). denkeeper-organizer:
`movie_file_name_builder.rs` (Radarr's `FileNameBuilder`, samples and
format rules) with Radarr's naming fixtures in `tests/movie_naming.rs`
(89 ported, 14 needing media info skipped). denkeeper-parser:
`remove_diacritics` recomposes, so Hangul syllables stay whole;
`simplify_release_title`. denkeeper-db: `movies/movie_naming.rs`,
`movies/movie_file.rs`. denkeeper-server: `/api/v3/config/naming` (get,
put, examples), `/api/v3/moviefile` (list, get, edit, editor, bulk,
delete with history), the file on movie resources (`hasFile`,
`movieFile`, statistics), the judge reading the file, movie release
title conditions reading the simple title, new movies' folders by the
folder format, `MissingMoviesSearch` leaving out movies with a file,
`CutoffUnmetMoviesSearch`. Tests: the naming settings and examples, the
file routes, the judge's file, both searches.

## 2026-12-20: Importing finished movie downloads
Step 17h2 (D142). Migration 65: `download_files.movie_file_id`.
denkeeper-server: `import/movie_import_decision.rs` (Radarr's quality,
language, group, edition and scene name aggregation, the local file's
custom formats before and after renaming, the import specifications),
`import/movie_import_download.rs` (the import: files judged, the biggest
approved one named, placed and recorded with `downloadFolderImported`
history, the old file replaced with an `Upgrade` row, outcomes in
`download_files`, the download imported or blocked); the movie poll
imports when completed download handling is on and removes imported
downloads as the shows' poll does (`remove_imported`, shared);
`deleted_history` shared with the file routes;
`handle_rejected_files_of` taking the library. Tests: the aggregation,
multi-part files, samples, which rejections block; a finished download
imported, replaced by a better one, a worse one skipped, an unknown one
blocked.

## 2026-12-20: Renaming movie files
Step 17h3a (D143). denkeeper-db: `set_movie_file_path`. denkeeper-api:
`RenameMovieResource`. denkeeper-server: `import/movie_rename.rs`
(previews and renaming by the naming settings, `movieFileRenamed`
history), `GET /api/v3/rename`, the `RenameMovie` command and
`RenameFiles` with a `movieId`. Tests: previews (400 without an id),
both commands through the registry, the history row and the file's new
path on the movie.

## 2026-12-20: The movie disk scan
Step 17h3b (D144). denkeeper-db: `set_movie_monitored`,
`set_movie_file_size`. denkeeper-server: `import/movie_disk_scan.rs`
(`scan_movie`: the root folder guard, empty folders made or removed by
the settings, records of vanished files dropped with `MissingFromDisk`
history, sizes updated, a file found in place judged and recorded), the
`RescanMovie` command, `RefreshMovie` scanning after each refresh by
the setting (`isNewMovie` always). Tests: the root folder guard; a size
change, a vanished file and a file put in by hand, through the command.

## 2026-12-20: Moving movie folders
Step 17h3c (D145). Migration 66: `movies.pending_path`. denkeeper-db:
`movie_path_for_move`, `set_movie_pending_path`, `finish_movie_move`;
`update_movie_settings` joins the caller's transaction. denkeeper-server:
`MoveMovie` beside `MoveSeries` in `import/series_folder.rs` (one move
for both libraries), the movie PUT's `moveFiles`. Tests: a folder moved
by the command after the PUT, a second move while one is pending, the
plain path change; the move body read for either library.

## 2026-12-20: Movie extras
Step 17h4a (D146). Migration 67: `movie_extra_files`. denkeeper-db:
`movie_extra_file.rs` (upsert, by movie, by movie file, move, delete).
denkeeper-api: `MovieExtraFileResource`. denkeeper-server:
`import/movie_extras.rs` (Radarr's subtitle and other extra import,
renames, the recycle bin, the existing extras after a scan), hooked into
the movie import, `RenameFiles`/`RenameMovie`, the movie file deletion
and `RescanMovie`; `GET /api/v3/extrafile`. Tests: matching, only-movie
subtitles, copies, rename plans, subtitle titles; the import test follows
a subtitle and an NFO through import, upgrade, renames and a scan.

## 2026-12-20: Movie covers and credits
Step 17h4b1 (D147). Migration 68: `movie_credits`. denkeeper-metadata:
TMDB's `credits` with the movie details, `movie_credits` (Radarr's
`MapCast`, `MapCrew`) stored on each refresh. denkeeper-db:
`movie_credit.rs` (`replace_movie_credits` keeps unchanged roles' ids).
denkeeper-server: covers under `MediaCover/Movies/{movieId}/` fetched
after each movie refresh, removed with the movie, local `url`s on movie
resources; `GET /api/v3/credit`, `/api/v3/credit/{id}`,
`/api/v3/mediacover/{movieId}/{filename}` and the UI's
`/MediaCover/Movies/...`. The v3, UI and Sonarr import suites' TMDB
clients now take images from the fake too. Tests: credit mapping, movie
cover URLs; credits and covers through two refreshes and a delete.

## 2026-12-20: Metadata consumers per library
Step 17h4b2 (D148). Migration 69: `metadata_consumers.library`, names
unique per library, Radarr's four consumers seeded off. denkeeper-db:
the consumer queries take a library. denkeeper-provider and
denkeeper-api: a field's `section` (Radarr's). denkeeper-indexers
exports Radarr's language options. denkeeper-server: the metadata
provider kind per library, Radarr's `/api/v3/metadata` with Radarr's
fields and Emby (Legacy)'s deprecation message; Settings > Metadata
lists and edits both libraries' consumers. Tests: Radarr's schema,
seeded consumers, a save, the libraries kept apart; the movies' Kodi
edited from the page.

## 2026-12-20: Kodi's movie files
Step 17h4b3 (D149). denkeeper-server: `metadata_files/movie_kodi.rs`
renders Radarr's movie NFO (ratings, thumbs, ids, collection, tags,
credits, director, actors) and names its files; `movie_writer.rs`
writes the NFO and copies the kept poster and fanart into the movie
folder, tracked in `movie_extra_files` by hash, after scans, imports
and refreshes, and moves the NFO on renames. `NfoXml` opens elements
with attributes. Tests: the NFO as Radarr writes it, URL-only and empty
NFOs, names and settings; through the API: off then on, a scan, an
unchanged NFO kept, a rename and a file deletion.

## 2026-12-20: The other movie consumers and existing metadata
Step 17h4b4 (D150). denkeeper-server: `metadata_files/movie_consumers.rs`
holds Radarr's four movie consumers side by side (Emby (Legacy)'s
`movie.xml`, Roksbox's and WDTV's XML and images, Kodi's names) and
finds which consumer's an existing file is; `movie_writer.rs` runs every
enabled consumer and moves each one's metadata on renames; the movie
extras scan records the consumers' files it finds first. Tests: the
three players' files, names and images, finding existing files; through
the API: files found with every consumer off, Emby and WDTV writing,
a rename.

## 2026-12-20: Manual import for movies
Step 17h5a (D151). denkeeper-api: Radarr's manual import and reprocess
resources. denkeeper-server: `import/movie_manual_import.rs` lists a
movie's, a download's or a folder's videos with Radarr's decisions,
judges an item again with the user's choices, and imports picks
(`ManualImport` with movie files) and scanned paths
(`DownloadedMoviesScan`); a file already in the movie folder is
recorded in place. `/api/v3/manualimport` serves both. The movie
import's placement works without a download; its decisions take the
user's choices. Download folder deletion guards movie folders too.
Tests: a folder listed (judged, sample, unknown), an item judged again,
a copy import, the movie's own listing, an in-place record, a scan
moving a release in; command bodies told apart, original paths.

## 2026-12-20: The movie pages for files, manual import and naming
Step 17h5b (D152). denkeeper-server: a movie's details page shows its
file with Delete, its extras, and Rescan, Search, Rename and Manual
Import beside Refresh (`ui/movie_pages.rs`). `ui/movie_import_page.rs`
is Movies > Manual Import over `/api/v3/manualimport` and the
`ManualImport` command; `ui/movie_naming_page.rs` is Settings > Movies >
Naming over `/api/v3/config/naming` with its examples. Tests: naming
saved and refused with its messages, the commands queued, a download
folder listed, rechecked and imported, the file shown and deleted.

## 2026-12-20: The movie editor and searches after an add
Step 17i1 (D153). denkeeper-server: `api/movie_editor_routes.rs` serves
Radarr's `/api/v3/movie/editor` (bulk edit with root folder moves, bulk
delete). A new movie queues `RefreshMovie` with `isNewMovie`; after its
scan the add options are spent and `searchForMovie` queues
`MoviesSearch`. The shows' refresh now queues the add's missing or
cutoff unmet searches. denkeeper-db: `take_movie_add_options`. The Add
Movie page asks whether to search. Tests: the refreshes queued and run,
one search for the movie that asked, the bulk edit, its refusals, root
folder changes with and without moving, the bulk delete; a new series'
missing search queued once; the search choices.

## 2026-12-20: The movie calendar, its feed and Wanted
Step 17i2 (D154). denkeeper-server: `api/movie_calendar_routes.rs`
serves Radarr's `/api/v3/calendar`, `/feed/v3/calendar/radarr.ics`,
`/api/v3/wanted/missing` and `/api/v3/wanted/cutoff`; the movie
searches' missing and cutoff unmet selections are shared with them;
`Ical` writes Radarr's product id and all-day ends. Tests: calendar
windows by release kind, monitoring and tag; the feed's events, kinds
and monitoring; missing and cutoff unmet pages, sorting and paging.

## 2026-12-20: Alternative titles and the certification country
Step 17i3 (D155). denkeeper-db: migration 70, `movie_metadata_config`;
`alternative_title`, the certification country read and saved.
denkeeper-api: `MovieMetadataConfigResource`. denkeeper-server:
`api/movie_title_routes.rs` serves Radarr's `/api/v3/alttitle` and
`/api/v3/config/metadata`; refreshes, adds and lookups use the saved
country; Settings > Movies edits it. Tests: titles by movie, metadata
id, all and id; the country read, refused, saved, and used by the next
refresh; the settings form.

## 2026-12-20: Scheduled library refreshes
D156, a fix found during 17i4's reading. denkeeper-db:
`series_refresh_facts`. denkeeper-server: `refresh_rules.rs` holds
Sonarr's and Radarr's should-refresh rules; `RefreshSeries` (12 hours)
and `RefreshMovie` (daily) are scheduled, and a scheduled refresh of
everything fetches only what the rules pick, tagging and scanning the
rest. Tests: the rules; a scheduled refresh skipping a fresh series and
movie, fetching a stale one, and a user's refresh fetching all.

## 2026-12-20: 17i4a, movie collections
D157. Migration 71: `movie_collections`, `movie_collection_tags`,
`movie_collection_parts`, and a trigger removing a collection with its
last library movie. denkeeper-metadata: TMDB's `/collection/{id}` and
`collection_info` (Radarr's `MapCollection`). denkeeper-db:
`movie_collection.rs`. denkeeper-api: `CollectionResource`,
`CollectionMovieResource`. denkeeper-server: `movie_collections.rs`
(kept as a movie refreshes; `RefreshCollections`, scheduled daily) and
`movie_collection_routes.rs` (`/api/v3/collection`, its id route, the
edit and the bulk edit). Tests: the mapping, the refresh rule, add
options in any case; an API test keeping a collection with the movie's
add choices, reading, editing and bulk editing it, refreshing it from
TMDB, removing it when TMDB drops it and with its last movie.

## 2026-12-21: 17i4b, monitored collections add their movies
D158. denkeeper-server: `movie_adding.rs` (the add path `POST
/api/v3/movie` and the sync share), `sync_collection_movies` in
`movie_collections.rs`, run by `RefreshCollections` and queued when a
monitored collection is kept; `ui/movie_collection_page.rs` with
`movie_collections.html` and `movie_collection_edit.html` (Movies >
Collections: the list, an edit, a refresh). Tests: an API test adding a
collection's released sequel with its settings, not the announced one,
and nothing when unmonitored; a UI test listing, editing and refreshing.

## 2026-12-21: 17i5a, movie import list exclusions
D159. Migration 72: `movie_import_list_exclusions`. denkeeper-db:
`movie_exclusion.rs`, `delete_movie_in`. denkeeper-api:
`MovieExclusionResource`. denkeeper-server: `movie_exclusion_routes.rs`
(`/api/v3/exclusions` with paged, bulk and id routes); `remove_movie`
excludes with `addImportExclusion`; collections' `isExcluded` and the
sync skipping excluded movies; the delete page's "Add List Exclusion".
Tests: the exclusions API against the spec; a collection's excluded
sequel left out; the delete page excluding.


## 2026-12-21: 17i5b1, movie import lists
D160. Migration 73: `movie_import_lists`, `movie_import_list_tags`,
`movie_import_list_config`. denkeeper-importlists: `radarr_list.rs`
(another Radarr), `movie_feed_lists.rs` (Custom Lists, StevenLu Custom,
RSS List, Plex Watchlist RSS), `movie_import_list.rs`,
`movie_list_item.rs`, the movie implementations beside the shows'.
denkeeper-db: `movies/movie_import_list.rs`; tag usage lists the movie
lists. denkeeper-api: `MovieImportListConfigResource`. denkeeper-server:
`movie_import_list_provider.rs` (`/api/v3/importlist` as a provider
kind), `movie_list_config_routes.rs` (`/api/v3/config/importlist`).
Tests: the lists against fake servers (filters, test answers, actions,
parsers); an API test of the schema, saving with Radarr's validators,
test, test all, bulk edit, tag details, the sync level and delete.

## 2026-12-21: 17i5b2, the movie list sync
D161. Migration 74: `movie_import_list_items`, `movie_import_list_status`.
denkeeper-db: `movies/movie_list_sync.rs`. denkeeper-server:
`movie_import_lists.rs` (Radarr's `SyncAll` and `SyncList`: lists due,
TMDB matching by TMDB id, IMDb id or title and year with matches and
misses kept, adds through `movie_adding` with the list's options,
exclusions, the clean library levels); `ImportListSync` runs both
libraries' lists (`definitionId` a show list, `movieDefinitionId` a
movie list); a saved movie list queues its sync; `remove_movie` takes a
pool. Tests: an API test syncing two lists against a fake list server
and the fake TMDB (the add, the library and exclusion skips, the
unmonitor level, intervals, one list named, kept matches).

## 2026-12-21: 17i5b3a, discover's API
D162. Migration 75: `movie_list_metadata`. denkeeper-db: the listed
movies' details in `movies/movie_list_sync.rs`. denkeeper-metadata:
TMDB's trending and popular movies (`discover_movies`). denkeeper-api:
`ImportListMoviesResource`. denkeeper-server: the sync keeps each listed
movie's TMDB details (fetched when missing or 30 days old, dropped when
no list names the movie); `movie_discover_routes.rs`
(`GET`/`POST /api/v3/importlist/movie`). Tests: discover with trending,
the lists' movies grouped with their lists, existing and excluded flags,
and adding from it, against the spec.

## 2026-12-21: 17i5b3b, the movie list pages
D163. denkeeper-server: `ProviderKind::MovieImportLists` in
`ui/provider_pages.rs` (Settings > Movies > Import Lists: list, add,
edit, test, remove through `/api/v3/importlist`, Radarr's switches and
selects); `ui/movie_list_pages.rs` (the clean library level, Sync
Lists, the movie exclusions added and removed); a link from Settings >
Movies. Test: a list added, edited and removed, the level saved, an
exclusion added, refused twice and removed, through the pages.

## 2026-12-21: 17i5b4, Movies > Discover
D164. denkeeper-server: `ui/movie_discover_page.rs` and
`templates/movie_discover.html` (Radarr's filters, sorting by
popularity, title, year or TMDb rating, the trending and popular
toggles, the footer adding the ticked movies or excluding them); the
sidebar's Movies > Discover. Test: TMDB's trending and popular movies
sorted and filtered, one added, one excluded, the default filter
leaving both out.

## 2026-12-21: 17i5b5, the TMDb lists
D165. denkeeper-importlists: `tmdb_lists.rs` (TMDb Popular, List,
Company, Keyword and Person: fields, validators, the requests as a
`TmdbPlan`, parsing TMDB's answers), `MovieImportList::tmdb_plan`.
denkeeper-metadata: `TmdbClient::get_json`. denkeeper-server: the sync
and the list test read a TMDb list's pages through the TMDB client;
`ProviderKind::test` gets the `ApiState`. Tests: the plans, validators
and parsing (unit); a TMDb Company list refused, tested, synced over
two pages and its movie added; a TMDb Person test failing (api_v3).

## 2026-12-21: 17i5b6a, Radarr's notification messages
D166. denkeeper-notifications: `NoticeMovie` and the notice's movie
fields; Radarr's Webhook payloads (`webhook_messages.rs`), Discord
embeds (`discord_movie_messages.rs`), Telegram titles, lines and links,
Emby / Jellyfin notifications and library updates by TMDb or IMDb id,
the lines in `upstream_message.rs`; a movie copy's Webhook test sends
Radarr's test payload (`Connection::test_movies`). Nothing queues a
movie notice yet. Tests: each kind's movie messages (unit).

## 2026-12-21: 17i5b6b, movie notices queued
D167. The outbox query takes a library and a movie: a movie's notice
goes to the movies' connections, tags matched by `movie_tags`; health
goes to both libraries, once per linked pair. `notice_builder` builds
movie notices (`movie_notice`, `movie_notice_file`) and queues them at
Radarr's events: grab (`movie_grab.rs`), import with upgrade
(`movie_import_download.rs`, manual import too), file deletes with
their reason (`deleted_history`: manual, upgrade, missing from disk,
manual override), rename, movie added (with its add method) and
deleted, and blocked movie downloads (`announce_blocked_movies`).
Tests: db `movie_events_go_to_the_movie_connections_and_health_once_per_pair`,
api_v3 `movie_connections_hear_radarrs_messages`.

## 2026-12-21: 17i5b7, health for movies
D168. `health_report` takes a library: the movies' runs the checks over
the movies' root folders, clients and indexers, without the empty root
folder warning, with Radarr's `RemovedMovieCheck` and
`MovieCollectionRootFolderCheck`, and Radarr's wiki. `GET
/api/v3/health` serves it as Radarr's resource. `CheckHealth` announces
both libraries' issues merged by source (`merged`). Tests: unit (the
movies' checks, collection roots, the merge), api_v3
`movie_health_is_radarrs`.

## 2026-12-21: 17i5b8a, Radarr's system routes
D169. `/api/v3/log`, `/api/v3/log/file` (contents read through v3),
`/api/v3/log/file/{filename}`, `/api/v3/system/backup` with delete and
restore, `/api/v3/system/restart`, `/api/v3/system/shutdown` and
`/api/v3/system/task` (`DateTime.MinValue` for a task that hasn't run)
through the shows' handlers. Tests: api_v3
`radarrs_system_routes_read_the_shared_state`, ui's log file test reads
Radarr's list too.

## 2026-12-21: 17i5b8b1, Radarr's shared settings routes
D170. `/api/v3/language` (Radarr's languages), `/api/v3/indexerflag`,
`/api/v3/diskspace`, `/api/v3/filesystem` (and `type`, `mediafiles`),
`/api/v3/config/downloadclient` (the shared settings with
`checkForFinishedDownloadInterval`, the download poll's interval, kept
across restarts by `register_scheduled_task`), `/api/v3/remotepathmapping`
(the shared mappings; Location under v3, delete 200). Radarr's backup
delete answers 200 too (D169 had v5's 204). Tests: api_v3
`radarrs_shared_settings_routes`, the system routes test deletes a
backup.

## 2026-12-21: 17i5b8b2, Radarr's host, UI and media management settings
D171. `movie_settings_routes.rs`: `/api/v3/config/host`, `/config/ui`
and `/config/mediamanagement` show the shared settings without
Sonarr's own fields and with Radarr's (stored in the same JSON); saving
goes through the shows' routes, then stores Radarr's fields. The
settings saves merge (`settings || $1`). Radarr's fields in use:
`autoUnmonitorPreviouslyDownloadedMovies` (any movie file delete but an
upgrade, in `deleted_history`), `createEmptyMovieFolders` (the movie
disk scan), `trustCgnatIpAddresses` (the UI's local sign-in rule).
Tests: api_v3 `radarrs_settings_keep_their_own_fields`, the movie file
delete unmonitors; unit tests for the split and CGNAT addresses.

## 2026-12-21: 17i5b8c, Radarr's parse, movie import, folder and custom filters
D172. `GET /api/v3/parse` (`movie_parse_routes.rs`): the title parsed,
the movie found by title, languages by Radarr's aggregation, custom
formats and their score by the movie's profile. `POST
/api/v3/movie/import` checks every movie (the add validators, the same
movie or path twice) before adding any, then adds them as `POST
/api/v3/movie` does (`prepare_add`, `add_prepared`). `GET
/api/v3/movie/{id}/folder`: the folder name by the naming settings.
`/api/v3/customfilter`: the shared filters, v3 Location, 200 on delete.
Test: api_v3 `radarrs_import_parse_folder_and_filters`.

## 2026-12-21: 17i5b8d, auto tagging for movies
D173. Migration 76: `auto_tags.library`, names unique per library.
`rules.rs` takes the library: Radarr's conditions (Keyword, Runtime,
Studio beside the shared ones; its statuses, languages, `movieTag`),
`TagFacts` for series and movies. `apply_movie_auto_tags` runs after a
movie is added, edited (alone or in bulk) and refreshed (not a new
movie's first refresh). `/api/v3/autotagging` (+ `/schema`, `/{id}`)
over the movies' rules; v5 serves the shows' only. Tests: unit
`movie_conditions_are_radarrs`, api_v3 `movie_auto_tagging_has_radarrs_rules`.

## 2026-12-21: 17i5b8e, the movies' auto tagging rules on Settings > Tags
D174. `auto_tag_pages.rs` takes a `RuleLibrary` (`SHOWS`, `MOVIES`):
the movies' rules have their own forms under
`/settings/tags/movieautotagging` over `/api/v3/autotagging`, with
Radarr's conditions and `movieTag` fields as selects. The Tags page
lists them in a Movie Auto Tagging section; a tag's card links each rule
to its library's form. Test: ui `auto_tags_are_built_and_listed_on_the_tags_page`
extended.

## 2026-12-21: 17i5b9, movies on the Calendar and Wanted pages
D175. `calendar_page.rs` reads `/api/v3/calendar` beside the episodes:
each movie on the days its cinema, digital and physical releases fall,
Radarr's statuses in the page's classes, the movies' queue; Search for
Missing also queues `MoviesSearch` for the range's missing movies; a
Movies iCal feed link. `movie_wanted_pages.rs`: `/wanted/movies/missing`
and `/wanted/movies/cutoffunmet` over `/api/v3/wanted/*` (sorting,
paging, unmonitored filter, row search, Search All, Search and
(Un)monitor Selected), linked from the episodes' lists by Episodes /
Movies buttons. Test: ui `movies_show_on_the_calendar_and_wanted_pages`.

## 2026-12-21: 17j1, the Radarr import: reading, the plan, the settings
D176. `src/radarr_import/`: `radarr_model.rs` reads `radarr.db` through
the Sonarr import's `sqlite3` reader and helpers (now `pub(crate)`):
tags, root folders, quality definitions with their sizes, custom
formats, quality profiles (Radarr's stored items, language, scores),
delay and release profiles, naming; counts of what isn't imported yet.
`radarr_plan.rs` plans them against the movies' library and reports;
`radarr_run.rs` applies them (movie root folders, definitions, formats
and profiles in the movies' library, missing qualities added not
allowed, the movies' delay and release profiles, Radarr's naming as
stored). `denkeeper --import-radarr <radarr.db> [--dry-run]` and the
`ImportRadarr` command run it. `tests/fixtures/radarr-schema.sql` is
Radarr's schema (migration 236, from the owner's database, no rows).
Tried on the owner's Radarr: 6 profiles replaced, the root folder, the
default delay profile and naming; a second run is clean. Tests: unit
(stored profile items; the plan on the fixture), db `radarr_import`
(settings applied, a second run, the command).

## 2026-12-21: 17j2, the Radarr import: movies, files, collections
D176. `radarr_model.rs` reads the movies (with `MovieMetadata`, or the
`Movies` row's own columns before Radarr's migration 207), their files,
collections and exclusions; `radarr_plan.rs` plans them (already here
by TMDB id or folder, twice in Radarr, no TMDB id); new
`radarr_library.rs` keeps each collection from TMDB with Radarr's
settings, adds each movie from TMDB with Radarr's folder, monitoring,
availability, profile and tags (`add_imported_movie`: no "movie added"
notice), keeps Radarr's added dates (`set_movie_added`,
`set_movie_file_date_added`) and file record, finds a stale TMDB id
again by IMDb id, and adds the exclusions. The owner's Radarr plans as
213 movies, 184 files, 72 collections. Tests: unit (availability
numbers, the movie plan), db `radarr_import` (movies, files,
collections, exclusions with the fake TMDB, a second run).

## 2026-12-21: 17j3a, the Radarr import: indexers, clients, connections
D176. `radarr_model.rs` reads Radarr's indexers, download clients,
connections (with its `On…` event columns) and remote path mappings;
`radarr_plan.rs` plans them as the Sonarr import does (supported
implementations, names here, the mapping's local folder);
`radarr_providers.rs` reads their settings with the movies' fields and
validators, adds the movies' copies, each joining the shows' copy of
the same provider as Radarr's API does (`link_for`, now `pub(crate)`),
and the mappings. Release profiles now come after the indexers and get
theirs; one whose indexer didn't come is added disabled. The owner's
Radarr: Transmission and its 2 Torznab indexers come, PassThePopcorn
and the torrent RSS indexer are skipped. Tests: the plan (providers),
db `radarr_import` (the movies' copies, events, the client's indexer,
linking with the shows' copy).

## 2026-12-21: 17j3b, the Radarr import: lists, metadata, auto tagging
D176. `radarr_model.rs` reads Radarr's import lists (monitor and
minimum availability as the API names them), metadata consumers and
auto tagging rules; nothing but history and the blocklist is left
uncounted-as-imported. `radarr_plan.rs` plans lists (a movie list
implementation, a name and root folder here), consumers (each updates
the movies' of its kind, or is added; one Denkeeper lacks is skipped)
and rules (Radarr's validators). `radarr_providers.rs` adds the lists
with their profile mapped, applies the consumers' settings and adds
the rules with Radarr's tag and quality profile ids made the movies'.
On the owner's Radarr: its four consumers (all off) are updated;
there are no lists or rules. Tests: the plan, db `radarr_import`
(the list, Kodi's settings, the rule's mapped conditions).

## 2026-12-21: 17j4, Settings > Import from Radarr
D176. `ui/import_page.rs` serves both imports from one template: a
`Source` gives the app, command, path, file name and wording.
`/settings/movies/import` (under Settings > Movies in the sidebar,
listed on the Settings index) queues `ImportRadarr` with the path and
dry run, then shows that command's report, live while it runs; each
page shows only its own command. Tests: ui
`the_radarr_import_page_queues_its_own_command`. Step 17j is done.

## 2026-12-21: 19a, the music plan
D177. Step 19 planned with the owner: Lidarr's API v1, music as the
third library, metadata from MusicBrainz directly, identification by
tags first and fingerprinting later and optional, tag writing off by
default, a Lidarr import last from its schema. Lidarr's reference
commit recorded in AGENTS.md.

## 2026-12-21: 19b1, the third library
D177. `Library::Music` beside `Series` and `Movies`; every match on a
library has its music arm. Music gets Lidarr's four custom format
kinds, its wiki links and `/api/v1` paths; providers take the shows'
fields and validators until Lidarr's names come (19f), connections no
events yet; delay profiles, auto tagging conditions and health give
music nothing until their parts. Migration 77 lets every per-library
table (root folders, custom formats, indexers, download clients,
connections, metadata consumers, auto tags) hold `music`; a link group
holds one copy per library, three now. PLAN's 19b split into four
parts so profiles come before the artists that name them. Tests:
db `downloads` (one copy per library in a link group), the music
format kinds.

## 2026-12-21: 19b2, music qualities and profiles
D177. `denkeeper-parser`'s `music_quality.rs` has Lidarr's 38
qualities (ids 0 to 37, `Quality.All`'s order); `denkeeper-profiles`'
`music_profiles.rs` its default definitions (weights, group weights,
sizes in kilobits a second), `GetDefaultProfile` (grouping by group
weight) and the three default profiles (Any, Lossless, Standard), its
album types and release statuses and the two default metadata
profiles (Standard, None). Migration 78: `music_quality_definitions`,
`music_quality_profiles` (no language, no upgrade score) with their
format scores, `music_metadata_profiles` (unique names), seeded; a
music format's deletion resets music profiles' scores when none is
left. `denkeeper-db`'s `music` module reads them. Tests: the defaults
(units), db `music_profiles` (the seed equals the Rust defaults).

## 2026-12-21: 19b3a, the MusicBrainz client
D177. `denkeeper-metadata`'s `musicbrainz` module: `MusicBrainzClient`
(one request a second shared by every task, the User-Agent naming
Denkeeper and its repository from Cargo.toml, 503s and network errors
retried with `Retry-After`), MusicBrainz's JSON. `music_metadata.rs`
follows Lidarr's `SkyHookProxy` over it: `map_artist`, `map_release`
(non-audio media and data tracks left out, unknown formats Unknown),
`map_album` (the release with most tracks monitored), `FilterAlbums`'
rules, `artist_details` (the artist, its release groups page by page,
then each wanted group's releases page by page, cut at 500 tracks),
`search_artists` (`lidarr:`/`mbid:` ids or escaped text). Tests: the
mapping (units), `tests/musicbrainz.rs` against a fake MusicBrainz
(paging, the filter, a retried 503, the User-Agent, search).

## 2026-12-21: 19b3b, the music tables and artist refresh
D177. Migration 79: `artist_metadata`, `artists` (with `artist_tags`),
`albums`, `album_releases` (one monitored per album, a partial unique
index) and `tracks`. `denkeeper-db`'s `music_artist.rs` adds artists
and writes what a refresh brings; `denkeeper-metadata`'s
`refresh_artist` follows Lidarr's refresh services: fetched first,
written in one transaction, albums gone removed, new ones monitored by
`MonitorNewAlbumService`'s rule, stored flags kept, one release per
album monitored as `MonitorSingleRelease` picks. Release groups are
listed only under their first credited artist. `denkeeper-parser`'s
`clean_artist_name` (Lidarr's `CleanArtistName`);
`denkeeper-profiles`' `allowed_names`. Tests: units for the rules and
names, `tests/music_refresh.rs` (two refreshes against the fake
MusicBrainz and PostgreSQL; a failed fetch writes nothing).

## 2026-12-21: 19b4a, the first `/api/v1` routes
D177. Lidarr's API v1 beside v3 and v5: `system/status` as Lidarr,
the shared `command` queue and `tag`s (details with `artistIds`),
`rootfolder` with Lidarr's name and add defaults (migration 80,
`music_root_folders` and their default tags; POST, PUT but for the
path, DELETE), `qualitydefinition`, `qualityprofile` and
`metadataprofile` read. Lidarr's spec vendored as
`openapi/lidarr-v1.json`; `tests/api_v1.rs` checks every response
against it (201 and 202 against the 200 schema the spec lists).

## 2026-12-21: 19b4b, artists in the API
D177. `/api/v1/artist`: list (`mbId`), get, lookup on MusicBrainz, add
with Lidarr's `ArtistController` rules and `AddArtistService` (folder,
clean and sort names, the refresh queued in the add's transaction),
edit (path, monitoring, profiles, tags), delete (albums with it, the
folder with `deleteFiles`). `music_artists.rs`: the add,
`RefreshArtist` (named artists, or all by `ShouldRefreshArtist`, daily
on the scheduler) and the add options applied after the first refresh
(`AlbumMonitoredService`). The MusicBrainz client joins `ApiState`.
`denkeeper-parser`: Lidarr's `NormalizeTitle`. Tests: units for the
monitoring options, paths and refresh rule; `api_v1`'s artist test
against the fake MusicBrainz.

## 2026-12-21: 19b4c, albums and search in the API
D177. `/api/v1/album`: list (artist, ids, MusicBrainz id), get with the
artist, edit (monitoring, `anyReleaseOk`, the monitored release), bulk
monitoring, delete; `album/lookup` and `/api/v1/search` on
MusicBrainz's release group and artist searches. The artist resource
gains `nextAlbum` and `lastAlbum`. `denkeeper-db`: `music_album.rs`;
`denkeeper-metadata`: release group lookup and search, `search_albums`,
`search_all`. Tests: release formats; `api_v1`'s album test against the
fake MusicBrainz.

## 2026-12-21: 19b4d, album covers and artist images
D177. Album covers from the Cover Art Archive (noted by a refresh when a
release has a front image, kept at 500 px), artist images from fanart.tv
with the user's `fanart_api_key`, after each `RefreshArtist`, under
`MediaCover/Artists/` and `MediaCover/Albums/`. Resources carry the
images with local `url`s; `/api/v1/mediacover/artist|album/{id}/{file}`
and `/MediaCover/Artists|Albums/...` serve them. Migration 81 stores the
images. `denkeeper-metadata`: `cover_art.rs`; `denkeeper-server`:
`music_covers.rs`. Tests: names, fallbacks and removals; fanart.tv's
mapping; the key from config; `api_v1`'s album test with the fake
archive and fanart.tv.

## 2026-12-21: 19c1, the Music pages
D177. Music in the sidebar under Movies: the artist index (type,
profiles, last and next album, tracks), Add New from MusicBrainz with
Lidarr's add options (the root folder's defaults first), the artist's
page at `/music/{mbid}` (albums by primary type with monitoring
toggles, Refresh), Edit, Delete; Settings > Music with the music root
folders and their add defaults. `ui/music_pages.rs` and its templates.
Tests: album grouping and labels; `ui`'s music test adds, views,
monitors, refreshes, edits and deletes an artist with the fake
MusicBrainz.

## 2026-12-21: 19c2, the album's page
D177. `/api/v1/track` and `/api/v1/track/{id}` (Lidarr's `GetTracks`
precedence; tracks by disc and position). The album's page at
`/music/album/{mbid}`: facts, cover, the release choice with Any
release, the monitored release's tracks by disc; album titles on the
artist's page link to it. Tests: durations, release labels and discs;
`api_v1`'s track reads; `ui`'s music test views an album, chooses a
release and flips its monitoring.

## 2026-12-21: 19d1, editing music profiles
D177. Lidarr's `PUT /api/v1/qualitydefinition/{id}` and `/update`, and
`POST`, `PUT`, `DELETE` and `GET /schema` for `/api/v1/qualityprofile`
and `/api/v1/metadataprofile`, with Lidarr's validators and in-use
messages (`music_profile_routes.rs`; the database writes in
`music_profile.rs`; the item and cutoff checks shared with Radarr's as
`validate_profile_items`). Settings > Music links Profiles, Metadata
Profiles (`music_profile_pages.rs`) and Quality Sizes; the profile and
quality pages take a third library. Tests: the defaults pass Lidarr's
validators; `api_v1` edits definitions and both kinds of profile, with
the refusals; `ui` saves a quality profile, sizes and a metadata
profile through the pages.

## 2026-12-21: 19d2, music custom formats
D177. `/api/v1/customformat` (list, get, create, update, delete, schema,
bulk update and delete) over the music library's formats, with Lidarr's
indexer flags (`music_fields_of`, validation by library) and its one
preset; Settings > Music > Custom Formats through the shared format
pages; music profiles score the music formats. Tests: Lidarr's flags;
`api_v1` adds, edits, scores and deletes music formats, apart from the
shows'; `ui` adds and deletes one through the pages.

## 2026-12-21: 19d3, music delay and release profiles
D177. Migration 82: `music_delay_profiles` (default id 1) and
`music_release_profiles` with their tags. `/api/v1/delayprofile` (the
shared delay routes with the music library's tables; reorder by
`afterId`) and `/api/v1/releaseprofile` (Lidarr's: no name, its two
checks). Tags count them in usage and Lidarr's tag details. Settings >
Music > Profiles lists delay and release profiles; the release form has
no name for music. Tests: `api_v1` adds, edits, reorders and deletes
both kinds with the refusals and tag usage; `ui` saves a delay and a
release profile through the music pages.

## 2026-12-21: 19e1, the music quality parser
D177. `denkeeper-parser::music_quality_parser`: Lidarr's
`QualityParser` (codec, bitrate and sample size patterns, `FindQuality`
for a file's audio description, revisions) and its audio extensions.
Tests: Lidarr's `QualityParserFixture` from `corpus/lidarr/` (120 cases;
the ignored VBR-V2 method skipped), its own-name and null-description
cases by hand, and unit tests for the extensions and Opus bitrate ranges.

## 2026-12-21: 19e2, the music title parser
D177. `denkeeper-parser::music_title_parser`: Lidarr's `ParseAlbumTitle`,
`ParseAlbumTitleWithSearchCriteria`, `ParseArtistName`,
`ParseMusicTitle`, `ParseMusicPath`, `ParseReleaseGroup`,
`RemoveFileExtension` and the album and track title cleaning. Tests:
Lidarr's `ParserFixture`, `YearParsingFixture`,
`ReleaseGroupParserFixture`, `NormalizeTitleFixture` (over the existing
`clean_artist_name`), `CrapParserFixture`, `PathParserFixture` and
`ExtendedQualityParserRegex` from `corpus/lidarr/`, their `[Test]`
methods by hand; unit tests for the year confidence, acronyms and the
escaping.

## 2026-12-21: 19e3, matching a music release
D177. `denkeeper-matching::find_music`: Lidarr's `ParsingService`
(`GetArtist`, `Map`, `GetAlbums`, `FindAlbumInSearchCriteria`), the
artist service's `FindByName`, `FindByNameInexact` and `GetCandidates`,
the album service's `FindByTitle`, `FindByTitleAndYear`, their inexact
forms and `GetCandidates`, and `AlbumYearMatcher`;
`denkeeper-matching::fuzzy`: `LevenshteinDistance`,
`LevenshteinDistanceClean`, `FuzzyMatch`, `FuzzyFind` and
`FuzzyContains`. Tests (`tests/music_matching.rs`): Lidarr's
`LevenshteinDistanceFixture`, `FuzzyContainsFixture`,
`FindByNameInexactFixture`, `AlbumServiceFixture`,
`AlbumServiceYearMatchingFixture`, `AlbumYearMatcherFixture`,
`GetArtistFixture`, `GetAlbumsFixture` and `GetAlbumsWithYearFixture`.


## 2026-12-21: 19f1, music indexers
D177. Newznab and Torznab for the music library: Lidarr's
`NewznabSettings` and `TorznabSettings` fields, validators
(`SeedCriteriaSettingsValidator`'s discography seed time) and
`Newznab.DefaultDefinitions` presets; `MusicIndexers` serves
`/api/v1/indexer` with Lidarr's `ProviderControllerBase` (202 on bulk
`PUT`), linked to the shows' and movies' copies;
`/api/v1/indexerflag` and `/api/v1/config/indexer`. Linked saves push
only the shared settings the saved copy has. Tests: `api_v1`'s
`music_indexers_are_lidarrs_and_linked_to_the_other_copies`.

## 2026-12-21: 19f2, music download clients
D177. `denkeeper-download::music_settings`: Lidarr's names, categories
and priority help for every client; `MusicDownloadClients` serves
`/api/v1/downloadclient`, linked to the shows' and movies' copies;
`/api/v1/config/downloadclient` and `/api/v1/remotepathmapping` over
the shared rows; grabs read a music client's settings under Sonarr's
names. A music client row was read back with the shows' library;
fixed. Tests: `music_settings`' unit tests, `api_v1`'s
`music_download_clients_are_lidarrs_and_linked_to_the_other_copies`.

## 2026-12-21: 19f3, music connections
D177. `Event` gains Lidarr's hooks; `denkeeper-notifications::
music_connections` holds Lidarr's fields and validator differences,
`Connection::test_music` its Webhook test payload. `MusicConnections`
serves `/api/v1/notification`, linked to the shows' and movies'
copies; migration 83 lets the music's connections store Lidarr's
events. Tests: `music_connections`' unit tests, `api_v1`'s
`music_connections_have_lidarrs_events_and_link_to_the_other_copies`.

## 2026-12-21: 19f4, the third library on the provider pages
D177. `provider_pages.rs`: the linked kinds span the shows, the movies
and the music; the form's single other-library checkbox became one per
library (`copy.series`, `copy.movies`, `copy.music`), the Add list a
link per library, and a music connection shows Lidarr's triggers.
Tests: `ui`'s `an_indexer_is_kept_for_all_three_libraries_from_one_form`;
the two-library connection test posts `copy.movies`.

## 2026-12-21: 19g1, Lidarr's search requests
D177. `denkeeper-indexers`: `MusicSearchCriteria` and `AlbumQuery`
(Lidarr's artist and album criteria, `GetQueryTitle` as
`music_query_title`), `music_recent_requests` and
`music_search_requests` (its `NewznabRequestGenerator`), `audio-search`
in the caps, `Indexer::fetch_recent_music` and `search_music`.
Tests: `tests/music_requests.rs` with Lidarr's
`AlbumSearchDefinitionFixture` and `NewznabRequestGeneratorFixture`.

## 2026-12-21: 19g2a, Lidarr's decision specifications
D177. `denkeeper-profiles`: `music_upgradable.rs` (Lidarr's
`UpgradableSpecification` over several qualities), and in
`music_profiles.rs` the shared shape of music qualities, models and
profiles. `denkeeper-server`: `music_search/music_specs.rs`, Lidarr's
specifications over `MusicJudgeFacts` and a `MusicSubject`. Tests:
ported cases of Lidarr's `UpgradeSpecificationFixture`,
`AcceptableSize`, `YearMatch`, `Discography`, `EarlyRelease`,
`MonitoredAlbum`, `History`, `Queue`, `Delay`, the search and the disk
fixtures.

## 2026-12-21: 19g2b, a music release's decision and ordering
D177. `music_search/music_decision.rs`: `MusicJudge` (an artist with its
albums, profile, formats, delay profile, blocklist, pending and queued
releases), `decide_music` (Lidarr's `DownloadDecisionMaker` for one
release and its `MusicMatch`), `prioritize_music` (its
`PrioritizeDecisions` and `DownloadDecisionComparer`). Tests: Lidarr's
`PrioritizeDownloadDecisionFixture` cases and its decision maker's
rejections for unparsable and unknown releases.

## 2026-12-21: 19g2c, the music searches and `/api/v1/release`
D177. `denkeeper-db`: `music/music_match_data.rs` (artist identities,
an artist's albums with their release dates and lengths, the judge's
artist row, an album's artist). `denkeeper-server`:
`music_search/music_release_search.rs` (`load_artist`,
`interactive_music_search`, `search_music`, `music_rss_decisions`),
`client_cache::music_indexer`, the release cache's music slot,
`api/music_release_routes.rs` (`GET /api/v1/release`). Tests: an api_v1
test against the fake MusicBrainz and the fake indexer (an album's
search, an artist's, the RSS feed, a missing album), the quality weight.

## 2026-12-21: 19g3a, grabbing a music release
D177. Migration 84 (`tracked_downloads.artist_id`,
`tracked_download_albums`, `music_history`, `music_blocklist`).
`denkeeper-db`: `music/music_history.rs`, `music/music_blocklist.rs`,
`downloads::record_music_grab`. `denkeeper-server`:
`music_search/music_grab.rs` (`grab_music`, `is_recent_album`, Lidarr's
flag names), the judge's blocklist and album events,
`POST /api/v1/release`. Tests: the api_v1 release test grabs through
the music's usenet blackhole (history rows, forced and unknown
releases, validation) and records a tracked grab's albums; Lidarr's
recent albums and flags.

## 2026-12-21: 19g3b, the music's history and blocklist routes
D177. `denkeeper-db`: paged history (filters, Lidarr's sort columns),
since a date, per album; paged blocklist and removal.
`denkeeper-server`: `api/music_history_routes.rs` (`/api/v1/history`,
`/since`, `/artist`, `/api/v1/blocklist`, `/{id}`, `/bulk`),
`music_decision::recorded_formats`. Tests: the api_v1 release test reads
the grab back with its artist and album, filters and sorts it, and
lists and removes blocklist rows; Lidarr's event numbers.

## 2026-12-21: 19g4a, polling music clients
D177. `denkeeper-db`: tracked downloads read and write an artist and
its albums (`MatchUpdate`, `TrackedDownload`), `music_queue_downloads`,
`music_grabs_of_download`. `denkeeper-server`:
`downloads/music_poll.rs`, `tracked_state::evaluate_music`, the music
clients in `RefreshMonitoredDownloads`. Tests: Lidarr's checks; the
api_v1 release test polls the music blackhole's watch folder (an
artist's download and an unknown one).

## 2026-12-21: 19g4b, Lidarr's queue reads
D177. `api/music_queue_routes.rs`: `GET /api/v1/queue` (paged, Lidarr's
filters and sort keys), `/api/v1/queue/status`, `/api/v1/queue/details`;
`RecordedArtists` shared from the history routes. Tests: the api_v1
release test reads the polled downloads through all three, checked
against Lidarr's spec.

## 2026-12-21: 19g4c, the album and artist search commands
D177. Migration 85 (`albums.last_search_time`), `set_album_last_search`.
`music_search/music_process.rs` (Lidarr's `ProcessDecisions` without
pending releases), `music_search/music_search_commands.rs`
(`AlbumSearch`, `ArtistSearch`, registered in `commands.rs`),
`queued_release` shared by the judge's queue and the queue routes.
Tests: the api_v1 release test now sees Second rejected for the queue,
runs both commands (a grab of First, a missing album's failure) and
checks the last search time.

## 2026-12-21: 19g4d, failed music downloads and queue removal
D177. `downloads/music_failed.rs` (blocklist and history rows, the
redownload search, client removal, `process_failed_music` after each
music poll); `music_history_entry`; `DELETE /api/v1/queue/{id}`,
`/api/v1/queue/bulk`, `POST /api/v1/queue/grab/{id}` and `/bulk` (404:
nothing held), `POST /api/v1/history/failed/{id}`. Tests: Lidarr's
blocklist and history rows; the api_v1 release test marks First's grab
failed (blocklist, history, AlbumSearch pushed), ignores Second's
download and removes the unknown one from the blackhole.

## 2026-12-21: 19g5a, music pending releases
D177. Migration 86 (`music_pending_releases`), `music/music_pending.rs`
(Lidarr's `PendingReleaseRepository`, `AddMany`'s matching).
`music_process.rs` holds releases and removes grabbed ones,
`grab_pending_music`; the judge reads the artist's held releases; the
queue lists them, removes them (with a blocklist) and grabs them.
Tests: the api_v1 release test holds Second behind a delay in an
automatic search, sees it in the queue and its status, holds it once
only, grabs it from the queue, holds it again and blocklists it.

## 2026-12-21: 19g5b, RSS sync for music
D177. `music_search/music_rss_sync.rs` (`music_rss_sync`: feeds and held
releases), `fetch_music_feeds` shared with `GET /api/v1/release`'s RSS
read, `RemoveRejected` in `process_music_decisions` after RSS; `RssSync`
runs it after the movies'. Tests: the api_v1 release test syncs with a
long delay (First held, Second's recent grab rejected by the history),
then unmonitors First's album and sees the held release dropped.

## 2026-12-21: 19g6, the missing album search
D177. `missing_albums` (Lidarr's `AlbumsWithoutFiles` as its missing
search filters it), `missing_album_search` registered as
`MissingAlbumSearch`, the add options' `searchForMissingAlbums` pushing
it after the first refresh. Tests: the api_v1 add test sees no search
pushed when not asked; the release test sees one pushed when asked,
then searches both missing albums (each searched again, each grabbed),
polls the grabs into the queue and searches none the second time.

## 2026-12-21: 19h1, identification distances
D177. `denkeeper-matching`: `munkres.rs` (Lidarr's `Munkres`),
`music_distance.rs` (`Distance`, `TrackDistance`,
`AlbumReleaseDistance`, `MapReleaseTracks` and their inputs); the
parser exports `remove_accent`. Tests: `tests/music_identification.rs`
ports `MunkresFixture`, `DistanceFixture`, `TrackDistanceFixture`,
`AlbumDistanceFixture` and `TrackMappingFixture`.

## 2026-12-21: 19h2, reading audio tags
D177. `lofty` 0.26 added (with `lofty_attr`, `ogg_pager`, `paste`).
`music_import/audio_tag.rs` (`read_audio_tag`, `file_track_info`),
`denkeeper-matching`'s `iso_countries.rs`; `/api/v1/album`'s release
countries by name. Tests: FLAC and MP3 files built in the test (CBR and
VBR told apart, tags, quality, duration), the album comment and status
from Vorbis comments and ID3v2 user text, unreadable files, dates;
`IsoCountries.Find`; the api_v1 album and the UI's album page show
"United Kingdom" for `GB`.

## 2026-12-21: 19h3, track files
D177. Migration 87 (`track_files`, `tracks.track_file_id`);
`denkeeper-db`'s `music/track_file.rs`; `api/track_file_routes.rs`
(`/api/v1/trackfile`: list by artist, albums, ids or unmapped; get with
the file's tags; quality and release group edits, one or with the
editor; delete, one or in bulk); `music_import/track_file_deletion.rs`;
album and artist statistics with files and size; tracks' `trackFileId`
and `hasFile`; `DELETE /api/v1/album/{id}?deleteFiles=true`; the judge
and `MissingAlbumSearch` read the files. Tests: the api_v1 album test
lists, reads, edits and deletes files (history, tracks, statistics,
disk, the album's files deleted with it); the release test's FLAC is
rejected once Second's tracks have FLAC files; media info and quality
weight units; empty folder clean-up units.

## 2026-12-21: 19h4a, grouping files
D177. `denkeeper-matching`'s `music_grouping.rs` (`group_tracks`,
`looks_like_single_release`, `is_various_artists`); `LocalTrack` gains
its path and `FileTrackInfo` the album's MusicBrainz id. Tests: Lidarr's
`TrackGroupingServiceFixture` (20 cases, the random ones over 100
seeds), plus `CD_1`-style folders found as a multi-disc set.

## 2026-12-21: 19h4b, identification
D177. `denkeeper-db`'s `music/music_candidates.rs` (a release by its
MusicBrainz id, an album's releases, releases as candidates);
`denkeeper-matching`'s `best_release`; `music_import/identification.rs`
(`identify`: grouping, candidates by tags and overrides, existing
files, the match populated). Tests: api_v1's album test identifies
tagged files as First, a release named by its id, no artist, an album
and an artist override, and one new file with First's two existing
files; `best_release` picks the closest candidate with its existing
files.

## 2026-12-21: 19h5a, names filling missing tags
D177. `denkeeper-matching`'s `music_filename.rs`
(`aggregate_filename_info`), `fancy-regex` as its dependency;
`FileTrackInfo.title`; identification runs it on each group. Tests:
Lidarr's `AggregateFilenameInfoFixture` (the Adele example and its 56
generated cases).

## 2026-12-21: 19h5b, import decisions
D177. `music_import/music_import_decision.rs` (`music_import_decisions`:
files read, identified, judged; the release and track specifications
pure, with an `AlbumJudge` loaded per album); `denkeeper-db`'s
`album_import_facts`; Sonarr's `unpacking` shared. Tests: unit tests
for each specification and Lidarr's texts; api_v1's album test decides
two tagged FLAC files of a download as First's tracks (FLAC, the
download's release group and scene name), one alone as missing a
track, a missing file as unreadable, and a file in the library as fine
alone.

## 2026-12-21: 19h5c, naming
D177. `denkeeper-organizer`'s `track_file_name_builder.rs` (track file
names and paths, artist folders, samples, format rules, the audio
codec and sample rate texts now shared with `/api/v1/trackfile`);
migration 88 `music_naming_config`; `denkeeper-db`'s `music_naming.rs`;
`api/music_naming_routes.rs` (`/api/v1/config/naming`, by id, PUT,
examples). Tests: the builder's samples, tokens, shortening, folders
and rules; the routes' colon numbers and rules; api_v1's
`music_naming_is_lidarrs` (defaults, examples saved and asked, a save,
each rule, a bad colon number).

## 2026-12-21: 19h5d, importing approved files
D177. `music_import/music_import_approved.rs` (`import_approved_tracks`:
ordering, monitored releases, replacing existing files, placing,
recording, recycling the replaced files, file dates and permissions);
`denkeeper-db`'s `release_naming`, `set_monitored_release` and
`track_file_at`; `track_file_deletion.rs`'s history writing shared as
`record_deleted`. Tests: Lidarr's `GetOriginalFilePath` cases; api_v1's
`approved_music_files_are_imported_as_lidarrs` (two tagged FLACs of a
download copied under the default names with their history, imported
again as upgrades with the old records' history, a file already in its
place recorded without history).

## 2026-12-21: 19h5e1, music downloads imported
D177. `music_import/music_import_download.rs` (`process_music_imports`,
`import_music_download`: files listed, decided and imported, their
outcomes in `download_files`, Lidarr's `VerifyImport`, the
`downloadImported` and `albumImportIncomplete` history); the music poll
runs it under completed download handling and removes imported
downloads; `media_files.rs`'s `list_audio_files`; migration 89 adds
`importFailed`; `denkeeper-db`'s `music_history_of_download`. Tests:
`TrackedDownloadAlreadyImported`'s rule; api_v1's
`finished_music_downloads_are_imported_as_lidarrs` (a whole album
moved in under its names with its history, half an album failed with
its messages and history and shown by the queue, a download without
audio left pending with the warning).

## 2026-12-21: 19h5e2, DownloadedAlbumsScan
D177. `music_import/downloaded_albums_scan.rs` (`DownloadedAlbumsScan`:
Lidarr's `ProcessPath`, `ProcessFolder`, `ProcessFile`, import modes,
`CheckEmptyResultForIssue`), registered in `commands.rs`;
`source_folder.rs`'s `should_delete_music_folder` and
`delete_music_folder_if_done` (sharing the deletion with the shows').
Tests: import modes, empty folders' reasons, the music folder rule;
api_v1's import test scans a folder of the artist (imported, the
folder deleted), an unknown artist's, a missing path and no path.

## 2026-12-21: 19h5e3, Wanted and CutoffUnmetAlbumSearch
D177. `api/music_wanted_routes.rs` (`/api/v1/wanted/missing`,
`/api/v1/wanted/cutoff`, both by id); `denkeeper-db`'s
`wanted_missing_albums` and `cutoff_unmet_albums`;
`music_search_commands.rs`'s `cutoff_unmet_album_search`, the profiles'
qualities below the cutoff and the bulk search shared with the
missing search. Tests: Lidarr's sort keys; api_v1's import test reads
both lists (nothing, an album that lost a file, the unmonitored list,
a file below the Lossless profile's cutoff, includeArtist, by id) and
runs the search (the queued album left out, then searched).

## 2026-12-21: 19h5e4, Settings > Music > Naming
D177. `ui/music_naming_page.rs` and `settings_music_naming.html`
(renaming, colon replacement, the track and artist folder formats with
Lidarr's examples), linked from Settings > Music. Tests: ui's
`music_naming_is_shown_with_examples_and_saved` (defaults and examples,
an empty format refused, a save read back through the API).

**Settings > Music > Naming (19h5e4)** (moved from D177): the movies'
naming page (D152) over `/api/v1/config/naming`, with Lidarr's colon
replacement numbers and its three formats; an empty example shows as
none.

## 2026-12-21: 19h6a, renaming track files
D177. `music_import/track_naming.rs` (a stored or imported file's place,
now used by the import too), `music_import/track_rename.rs` (previews,
`rename_track_files`), `api/music_rename_routes.rs`
(`/api/v1/rename`); `commands.rs`: `RenameFiles` with an `artistId`,
`RenameArtist`; `denkeeper-db`'s `release_of_track` and
`set_track_file_path`. Tests: stored media info read for the audio
tokens; api_v1's import test previews a new format (artist and album,
an unknown artist), renames one file by `RenameFiles` with its history
and the rest by `RenameArtist`, nothing left to rename after.

## 2026-12-21: 19h6b1, the music disk scan
D177. `music_import/music_disk_scan.rs` (Lidarr's `Scan`, `Clean` and
`FilterUnchangedFiles`; the `RescanFolders` command, a daily task);
`denkeeper-db`: track files under a path (`TrackFileSelection::UnderPath`),
`ScannedTrackFile`; `media_settings.rs`: the music's own option,
`createEmptyArtistFolders`. Tests: the unchanged-file filters; api_v1's
import test scans the artist's folder with a new file, a deleted one, a
stray one and a hidden one, then again with nothing new.

## 2026-12-21: 19h6b2, what queues a music scan
D177. `music_artists.rs`: Lidarr's `RescanArtists` after `RefreshArtist`
(`isNewArtist` read); `api/lidarr_routes.rs`: a new music root folder
queues a whole scan; `api/album_routes.rs`: a changed monitored release
or "any release ok" turned on unlinks the album's files and queues a
scan of the artist's folder (`music_disk_scan::rescan_album_files`,
`queue_rescan`); `denkeeper-db`'s `unlink_album_track_files`. Tests:
the rescan rule; api_v1 checks the scans queued by a root folder and a
new artist, and an album's files unlinked by an edit and matched again
by the queued scan.

## 2026-12-21: downloads found by their id per library
D177 (a fix). `tracked_download_by_download_id` takes the library; the
movies' manual import and `DownloadedMoviesScan`, and
`DownloadedAlbumsScan`, look among their own clients' downloads. Test:
the database suite finds a movie client's download among the movies'
and not among the shows'.

## 2026-12-21: 19h7a, music manual import's listing
D177. `music_import/music_manual_import.rs` (Lidarr's `GetMediaFiles`,
`ProcessFolder`, `UpdateItems`, `MapItem`), `api/music_manual_import_routes.rs`
(`GET` and `POST /api/v1/manualimport`, Lidarr's `ManualImportResource`
with its quality weight and audio tags). Test: api_v1's import test
lists a folder (checked against the spec), the album's library files
with them, a single file, a missing path and download, and reprocesses
a file matched by hand.

## 2026-12-21: 19h7b, ManualImport for music
D177. `music_import/music_manual_import.rs`: `is_music_import`,
`run_music_manual_import` (Lidarr's `Execute`); `commands.rs` sends a
music body there; `music_import_download.rs`: `all_tracks_imported`
and `mark_imported` split out of `verify_import`;
`music_import_decision.rs`: `read_music_file`; `denkeeper-db`'s
`set_album_any_release_ok`. Tests: which bodies are the music's;
api_v1's import test copies a file in by hand and brings a download's
files in, the download imported and its folder gone.

## 2026-12-21: 19h7c, Music > Manual Import
D177. `ui/music_import_page.rs` and `templates/music_manual_import.html`
(a folder's or download's files, an album per row, Recheck, Import
queuing `ManualImport`); the Music sidebar's Manual Import. Tests: rows
read back by index; the ui suite's music test lists a folder's files
matched to the album's tracks, refuses an unchecked album change and
queues the import.

## 2026-12-22: 19h8a, music extra files
D177. Migration 90 `music_extra_files`; `denkeeper-db`'s
`music/music_extra_file.rs`; `music_import/music_extras.rs` (Lidarr's
`ExtraService.ImportExtraFiles`, `LyricService`, `OtherExtraService`,
the existing importers' clean step). Hooks: imports (new extras, the
replaced files' recycled, a re-recorded file's kept), track file
deletion and the scan's missing files (`record_deleted` returns the
extras), album deletion with files, renames, the disk scan. Tests: the
pick and the rename plan; the api_v1 music import test brings extras in
with `DownloadedAlbumsScan`, moves them with `RenameArtist`, and a scan
recycles a vanished track's extra and forgets one removed by hand.

## 2026-12-22: 19h8b1, Lidarr's metadata consumers
D177. Migration 91 seeds Kodi (XBMC) / Emby, Roksbox and WDTV for the
music, off; `api/metadata_provider.rs` serves them at
`/api/v1/metadata` with Lidarr's fields (`MetadataKind<const KIND: u8>`);
Settings > Metadata lists the music's too. Tests: api_v1's schema,
list and save against Lidarr's spec; the ui metadata test saves the
music's WDTV.

## 2026-12-22: 19h8b2a, the music consumers' texts
D177. `metadata_files/music_consumers.rs`: `MusicConsumer` over the
stored settings; Kodi's `artist.nfo` and `album.nfo`, Roksbox's and
WDTV's track `.xml`, the artist and album images' names,
`find_music_metadata_file`; `NfoXml::text_element`. Unit tests for each
text, the images and the existing files.

## 2026-12-22: 19h8b2b, writing the music metadata files
D177. Migration 92 (`music_extra_files`: `metadata`, consumer, type,
hash); `metadata_files/music_writer.rs` (`write_artist`,
`write_artist_images`, `write_imported_track`,
`move_music_metadata_after_rename`, `import_existing_music_metadata`);
`music_covers::kept_images`; `album_nfo_facts`, `track_nfo_rows`.
Hooks: imports, the disk scan, refreshes that keep new covers,
renames. Tests: the api_v1 music import test turns Kodi and WDTV on and
follows `album.nfo` and the `.xml`s through an import, a rename and a
scan (with `artist.nfo`), and an image put in by hand being recorded.

## 2026-12-22: 19i1, Lidarr's settings routes
D177. `api/music_settings_routes.rs`: `/api/v1/config/host`, `ui`,
`mediamanagement`, `metadataprovider` (and `/{id}`), over the shared
settings with Lidarr's own fields stored beside them;
`movie_settings_routes.rs` gained `Section`, `view` and `save` for both
libraries and the `On` and `Text` field kinds. `media_settings::
music_placing`: track imports and renames take Lidarr's `fileDate`.
Test: api_v1 `music_settings_are_lidarrs` (spec shapes, defaults,
shared and own fields, the metadata source's URL rule).

## 2026-12-22: 19i2, Lidarr's calendar
D177. `api/music_calendar_routes.rs`: `/api/v1/calendar` (start, end,
unmonitored, includeArtist, tags), `/api/v1/calendar/{id}`,
`/feed/v1/calendar/lidarr.ics`; `AlbumSelection` gained release date
bounds and `monitored_only`; `ical::Event::confirmed` optional. Test:
api_v1 `the_music_calendar_is_lidarrs`.

## 2026-12-22: 19i3a, moving artists and the artist editor
D177. Migration 93 (`artists.pending_path`); `MoveArtist` beside
`MoveMovie` in `import/series_folder.rs`; `music::artist_path_for_move`,
`set_artist_pending_path`, `repath_track_files`, `finish_artist_move`;
`update_artist` now in the caller's transaction. `PUT
/api/v1/artist/{id}?moveFiles`, `api/artist_editor_routes.rs`
(`PUT`/`DELETE /api/v1/artist/editor`). Folder deletes mind artists'
folders and music root folders. Test: api_v1
`artists_are_moved_and_edited_in_bulk`.

## 2026-12-22: 19i3b, Album Studio
D177. `api/album_studio_routes.rs` (`POST /api/v1/albumstudio`);
`music_artists::set_album_monitored_status`, `monitoring_changes` with
the albums that have files. Tests: api_v1
`album_studio_monitors_artists_and_albums`, the unit test's Album
Studio cases.

## 2026-12-22: 19i3c, the artist folder by the naming settings
D177. `music_artists::artist_folder` builds Lidarr's `GetArtistFolder`
from the naming settings; `ArtistContext` carries them for
`lookup_resource`. Test: api_v1 `artists_are_moved_and_edited_in_bulk`
sets `{Artist.Name}` and checks the lookup, the add and the editor's
move.

## 2026-12-22: 19i4, Lidarr's system routes
D177. `/api/v1/log`, `/log/file`, `/system/backup` and restore,
`/system/restart`, `/system/shutdown`, `/system/task`, `/diskspace`,
`/filesystem` (with `filesystem_routes::audio_files`), `/customfilter`
(`create_v1`), `/language` (`language_routes::list_music`,
`get_music`). Test: api_v1 `lidarrs_system_routes_read_the_shared_state`.

## 2026-12-22: 19i5, Lidarr's parse
D177. `api/music_parse_routes.rs`: `GET /api/v1/parse` over
`music_release_search::map` (now `pub(crate)` with `Mapped`), the
artist's judge for formats. Test: api_v1
`release_titles_are_parsed_as_lidarrs`.

## 2026-12-22: 19i6, Lidarr's health
D177. Migration 94 (`artist_metadata.status` may be `deleted`),
`music::set_artist_metadata_status`, `refresh_artist` marking an artist
MusicBrainz answers 404 for (`ArtistRefreshReport::removed`),
`health_report` for `Library::Music` with `removed_artist_check`,
`health_routes::list_music`, `CheckHealth` merging the three reports.
Tests: unit `the_music_report_has_lidarrs_checks`, api_v1
`music_health_is_lidarrs`.

## 2026-12-22: 19i7a, Lidarr's import list exclusions
D177. Migration 95 `music_import_list_exclusions`,
`db/music/music_exclusion.rs`, `api/music_exclusion_routes.rs`,
`remove_artist(.., exclude)`, the album delete's exclusion,
`refresh_artist` leaving excluded albums out. Tests: api_v1
`music_exclusions_are_lidarrs`, unit `guids_are_read_as_dotnet_reads_them`.

## 2026-12-22: 19i7b, Lidarr's import lists stored and served
D177. Migration 96 `music_import_lists` (and tags), denkeeper-importlists'
`music_lists.rs`, `MusicImportList`, `MusicListItem`, the music
implementations (`App` in `Implementation`, `ListType::Spotify` and
`LastFm`), `db/music/music_import_list.rs`,
`api/music_import_list_provider.rs`, the tag usage's
`music_import_list_ids`. Tests: importlists `tests/music_lists.rs` (4)
and unit (2), api_v1 `music_import_lists_are_lidarrs`.
Also: a refresh removes gone cover folders only with a cover client, so
parallel tests' refreshes no longer remove the covers test's folders
under the shared cover root (a flake seen in the full suite).

## 2026-12-22: 19i7c, the music list sync
D177. Migration 97 `music_import_list_status`; `src/music_import_lists.rs`;
`ImportListSync` (registered again with MusicBrainz by
`commands::register_import_list_sync`) with `musicDefinitionId`; the
music list provider's `saved` and MusicBrainz Series test; the
MusicBrainz client's `series`, `series_albums`, `search_albums_by`.
Tests: metadata `series_and_album_searches_for_the_music_lists`, api_v1
`music_lists_sync_as_lidarrs`.

## 2026-12-22: 19i7d, the music list pages
D177. `ProviderKind::MusicImportLists` (`/settings/music/importlists`),
`ui/music_list_pages.rs` (exclusions), the providers template's music
exclusions, Settings > Music's Import Lists link, Add List Exclusion on
the artist delete page. Tests: ui `music_import_lists_are_managed_through_the_pages`,
the artist pages test deleting with an exclusion.

## 2026-12-22: 19i8a, music auto tagging
D177. `MUSIC_IMPLEMENTATIONS` and Lidarr's fields in `auto_tagging/rules.rs`
(`Test::MetadataProfile`, `TagFacts::of_artist`), `apply_artist_auto_tags`
run by `RefreshArtist`, `music::change_artist_tags`, the `/api/v1/autotagging`
routes. Test: api_v1 `music_auto_tagging_has_lidarrs_rules`.

## 2026-12-22: 19i8b, music auto tagging on Settings > Tags
D177. `auto_tag_pages::MUSIC` (metadata profiles as a select), the
`/settings/tags/musicautotagging` routes, Music Auto Tagging on the Tags
page; the form's help names its thing with its article. Test: ui
`auto_tags_are_built_and_listed_on_the_tags_page` (the music's part).

## 2026-12-22: 19i9, music release push
D177. `api/music_release_push.rs`: Lidarr's `ReleasePushController`
(indexer and download client resolved by name or id, its protocol
names, the push lock) over the music decisions and `process_music_decisions`
with `ReleasePush`. Tests: api_v1 `album_and_artist_releases_are_searched_and_decided_as_lidarrs`
(the push part), unit `lidarrs_protocol_names_are_read`.

## 2026-12-22: 19i10a, albums kept by refreshes, RefreshAlbum
D177. Migration 98 (`albums.add_type`, `search_on_add`); `album_details`
(Lidarr's `GetAlbumInfo`); `refresh_artist` keeps and refreshes albums
added by hand or with files, reports the albums it adds; `refresh_album`;
`RefreshAlbum` and `search_after_refresh` in `music_artists.rs`; db
`kept_albums`, `album_for_refresh`, `delete_album_row`,
`take_albums_to_search`. Tests: metadata `albums_added_by_hand_or_with_files_stay`;
api_v1 `artists_are_looked_up_added_refreshed_edited_and_deleted` (the
later refresh and `RefreshAlbum`).

## 2026-12-22: 19i10b, POST /api/v1/album
D177. `music_artists::add_album` (Lidarr's `AddAlbumService`), `album_routes::create`
with the artist's rules shared from `artist_routes.rs` (`album_artist_failures`,
`add_choices`, `add_failure`, `check_profiles` with a prefix);
`write_album_details` in the metadata crate (also `refresh_album`'s write);
db `album_id_by_foreign`, `mark_album_added`, `unexclude_music`. Test:
api_v1 `albums_are_added_as_lidarrs`.

## 2026-12-22: 19i10c, the music list sync's album adds
D177. `music_import_lists.rs`: listed albums gathered (`ListedAlbum`) and
added after the artists (`add_albums`, Lidarr's `AddAlbums`), a refresh
for the library artists given albums; `music_artists::lookup_album` and
`store_added_album` split out of `add_album`. Test: api_v1
`music_lists_sync_as_lidarrs` (a listed single for the library artist).

## 2026-12-22: 19i10d, albums on Music > Add New
D177. `music_pages.rs`: `album_rows` from `/api/v1/album/lookup`,
`add_album` (`POST /music/add/album`), the album page's "added" notice;
the albums section of `add_artist.html`. `album_artist_failures` lets the
library's artist send its own path. Test: ui
`an_artist_is_looked_up_and_added_through_the_music_pages` (the album part).

## 2026-12-22: 19i11a, albums on the Calendar
D177. `calendar_page.rs`: `place_albums` over `/api/v1/calendar` with
the artist and `/api/v1/queue/details`, `album_status` (Lidarr's
`getStatusStyle`), the missing albums' `AlbumSearch`, the music feed's
link; `calendar.html` draws them in the grid and the agenda; a
`partial` colour. Tests: unit `album_statuses_follow_lidarr`, ui
`an_artist_is_looked_up_and_added_through_the_music_pages` (the
calendar part).

## 2026-12-22: 19i11b, the music's Wanted lists
D177. `music_wanted_pages.rs` with `music_wanted.html`:
`/wanted/music/missing` and `/cutoffunmet` over `/api/v1/wanted/*`
with the artist, `/wanted/music/search` and `/selected`; Music buttons
on the episodes' and movies' lists. Test: ui
`an_artist_is_looked_up_and_added_through_the_music_pages` (the Wanted
part).

**The music's Wanted lists (19i11b)** (moved from D177): their own
pages (`/wanted/music/...`), as the movies' are, with Lidarr's visible
columns (artist, album, type, release date), its Search All
(`MissingAlbumSearch`, `CutoffUnmetAlbumSearch`), row searches and
Search / (Un)monitor Selected; Episodes / Movies / Music buttons on
every list.

## 2026-12-22: 19j1, writing a file's tags
D177. `music_import/audio_tag_write.rs`: `write_audio_tag` (each
format's tag split into `lofty`'s common one, set, merged back, then
Lidarr's per-format fields), `remove_all_tags`, `tag_diff` (Lidarr's
`Diff`); `audio_tag.rs`'s made-up FLAC and MP3 files moved into a
shared `test_files` module. Tests: `flac_tags_are_written_and_others_kept`,
`mp3_tags_are_written_and_others_kept`, `unreadable_files_are_refused`,
`diffs_follow_lidarrs`.

## 2026-12-22: 19j2, tags written by the setting
D177. `music_import/track_retag.rs`: `tag_settings`, `track_metadata`
(Lidarr's `GetTrackMetadata`), `write_tags` (its `WriteTags`: setting,
single track, diff, scrub, write, size and `trackFileRetagged` history),
`write_file_tags` after imports (new downloads and files in place),
`sync_tags` after `RefreshArtist` and `RefreshAlbum`. db:
`track_tag_facts`, `set_track_file_size`. Test: api_v1
`approved_music_files_are_imported_as_lidarrs` (the tagging and sync
parts).

## 2026-12-22: 19j3, retag previews and commands
D177. `track_retag.rs`: `retag_previews` (Lidarr's
`GetRetagPreviewsByArtist` / `ByAlbum`), `retag_files`,
`retag_artists`, the write's plan shared with the previews;
`api/music_retag_routes.rs` (`GET /api/v1/retag`); `RetagFiles` and
`RetagArtist` registered. Test: api_v1
`approved_music_files_are_imported_as_lidarrs` (the retag part); the
route in `ROUTES`.

## 2026-12-22: 19j4, Preview Rename and Preview Retag
D177. `ui/music_organize_page.rs` with `music_organize.html`:
`/music/{mbid}/rename` and `/retag` over `/api/v1/rename` and
`/api/v1/retag`, posting `RenameFiles` or `RetagFiles` for the checked
files; the artist page's buttons and notices. Test: ui
`an_artist_is_looked_up_and_added_through_the_music_pages` (the preview
part).

## 2026-12-22: 19i12a, Lidarr's notification messages
D177. denkeeper-notifications: `Notice` gains `artist` (`NoticeArtist`),
`albums`, `tracks`, `failure_message`, `tag_changes`;
`music_messages.rs` (Lidarr's titles, lines and Webhook payloads),
`discord_music_messages.rs` (its embeds), Telegram's and Emby /
Jellyfin's music branches (`update_music`). The fake receiver answers
JSON set per path. Tests: `music_messages`' and
`discord_music_messages`' units, telegram `music_messages_are_lidarrs`,
connections `emby_updates_the_music_folders_for_lidarrs_events`.

## 2026-12-22: 19i12b, music notices queued
D177. denkeeper-db: `artist_for_notice`, `albums_for_notice`,
`tracks_for_notice`; the outbox's `artist_id` and artist tags.
`notice_builder`: `artist_notice`, `track_notice_file`,
`add_track_files`, the music's library. Queued by `music_grab`,
`music_import_approved` (per album, with the replaced files),
`music_import_download` (incomplete), `music_failed`, `track_rename`,
`music_artists` (the add), the artist and album deletes and
`track_retag`; `ImportedDownload` gains the client's type. Tests: api_v1
`music_hook` on five tests (add, delete, grab, import, incomplete
import, rename, album delete, retag payloads delivered).

## 2026-12-22: 19k0, fingerprinting's dependencies
D177. denkeeper-server gains `rusty-chromaprint` 0.3.0 and `symphonia`
0.6.1 (default features off; FLAC, MP3, AAC, ALAC, MP4, Ogg Vorbis,
WAV, AIFF, PCM), 24 crates in all, every one MIT, Apache-2.0, Zlib or
MPL-2.0, none linking a native library. Not used yet.

## 2026-12-22: 19k1, a file's fingerprint
D177. `music_import/fingerprint.rs`: `fingerprint_file` (decode with
`symphonia`, 120 seconds into `rusty-chromaprint`'s `preset_test2`,
compressed, Chromaprint's base64), `AcoustIdPrint`, `FingerprintError`.
Tests: base64, a generated WAV against `fpcalc -raw` where installed
(2 of 2400 bits differ here), non-audio refused. Checked by hand with
ffmpeg-made FLAC, MP3, Ogg and AAC copies of it (1, 1, 1 and 81 bits).

## 2026-12-22: 19k2, the AcoustID client
D177. denkeeper-metadata `acoustid.rs`: `AcoustIdClient` (`lookup` of
`FingerprintQuery`s against a threshold), `AcoustIdError` without the
key. Server config `[metadata] acoustid_api_key` /
`DENKEEPER_ACOUSTID_API_KEY`, redacted in `Debug`, in
`docs/config.example.toml`. Tests: the request body, a fake service
(scores, distinct ids, retries on code 14, refusals, empty batches),
the config key.

## 2026-12-22: 19k3, identification by fingerprints
D177. `identification.rs`: `identify_with` (an AcoustID client when
allowed), `Fingerprints` (print once, look up together, results by
path), `should_fingerprint`, `candidates_from_fingerprints`; db
`releases_by_recording_ids` with the index of migration 99.
`fingerprint.rs`: `AllowFingerprinting`, `Fingerprinting`, the client
set at startup from `acoustid_api_key`; `MusicImportSettings` carries
it. The AcoustID client now tells no results (`None`) from none over
the threshold. Tests: the setting, `should_fingerprint`, api_v1 untagged
WAVs found by a fake AcoustID's recordings (none without it).

## 2026-12-22: 19l1, the Lidarr import: reading, the plan, the settings
D177. `lidarr_import/`: `lidarr_model.rs` (`read_lidarr`: tags, root
folders with their defaults, quality definitions, custom formats,
quality and metadata profiles, delay profiles from protocol items,
release profiles, naming; counts of the tables not imported),
`lidarr_plan.rs` (`plan_lidarr_import`, `MusicExisting`, the report),
`lidarr_run.rs` (`run_lidarr_import`, `music_existing`,
`apply_music_settings`), `test_fixture.rs` with
`tests/fixtures/lidarr-schema.sql` (derived from Lidarr's migrations
1–81 by a helper agent, spot-checked against Lidarr's models).
`--import-lidarr` on the command line. The Radarr reader's
`profile_items` and `music_naming_routes` became crate-visible. Tests:
reading and planning the fixture, monitoring option names, metadata
lists, the command line, and `tests/lidarr_import.rs` (settings
written, a second run adding nothing, a dry run writing nothing).

## 2026-12-22: 19l2, the Lidarr import's artists, albums and files
D177. `lidarr_model.rs` reads artists with their metadata, albums with
the monitored release, track files with the MusicBrainz ids of their
tracks, and exclusions; `lidarr_plan.rs` plans artists (by MusicBrainz
id and folder) and exclusions; new `lidarr_library.rs`
(`apply_music_library`: each artist added, refreshed, its albums'
monitoring and files applied; exclusions). `run_lidarr_import` takes
the MusicBrainz client; `--import-lidarr` makes one. New queries:
`tracks_by_foreign_ids`, `set_track_file_date_added`,
`set_artist_added`. Tests: `tests/lidarr_import.rs`'s
`lidarrs_artists_come_with_their_albums_and_files` (the fake
MusicBrainz; the plan, a run without MusicBrainz, the artist's
settings, albums' monitoring, files and their fields, exclusions, a
second run adding nothing).

## 2026-12-22: 19l3, the Lidarr import's providers
D177. `lidarr_model.rs` reads indexers, download clients, connections
(Lidarr's `On…` events), remote path mappings, import lists (monitor
types and profiles), metadata consumers and auto tagging rules, on the
Radarr reader's provider columns (now crate-visible);
`lidarr_plan.rs` plans them; new `lidarr_providers.rs`
(`apply_music_providers`, `apply_music_lists_and_rules`, Radarr's
ported to `Library::Music`). Release profiles moved after the
indexers and map theirs. Test: `tests/lidarr_import.rs`'s
`lidarrs_providers_come_into_the_music` with the fixture's
`PROVIDER_ROWS`.

## 2026-12-22: 19l4, Import from Lidarr
D177. `ui/import_page.rs`: the Lidarr source (`/settings/music/import`,
under Settings > Music; listed on the Settings index), each source
naming what adding needs. `lidarr_run::register` registers
`ImportLidarr`, called from `main.rs` with the MusicBrainz client.
Tests: `tests/ui.rs`'s `the_lidarr_import_page_queues_its_own_command`,
`tests/lidarr_import.rs`'s
`the_lidarr_import_command_reports_as_its_message`. Step 19l, and with
it step 19, is done.

**Import from Lidarr (19l4)** (moved from D177): Settings > Import from
Lidarr at `/settings/music/import`, the Radarr page's form and live
report for `ImportLidarr` (`path`, `dryRun`; long running), registered
with the MusicBrainz client the music's refreshes use. The page says it
needs MusicBrainz reachable rather than a TMDB key. The import stays
checked only against the derived schema until the owner's own
`lidarr.db` comes.

## 2026-12-22: Dry run mode
D178. Migration 100: `host_settings.dry_run`, `planned_actions`
(`denkeeper-db`'s `planned_action.rs`). New `dry_run.rs` (the mode,
`Planned`, `plan`, `instead`, `writes_allowed`), `write_sandbox.rs`
(Landlock, the `landlock` crate), `dry_run_supervisor.rs` (the
supervisor and its sandboxed child; `main.rs` supervises, and a
sandboxed child restarts through it), `ui/dry_run_page.rs` (System >
Dry Run, Settings > General's switch), the banner in `base.html`.
Grabs, imports, renames, moves, deletions, client removals, the
download cleanup, metadata, tags, folder creation, backups and the
recycle bin cleanup plan in the mode; the file helpers refuse.
`remove_imported` and `delete_series_folder` take the library; a
planned grab is `GrabError::Planned`, so held releases stay held. Tests:
`tests/dry_run.rs` (its own binary, the mode on: a pushed grab, a
rename, deletions, the file helpers, the banner and page),
`tests/ui.rs`'s `dry_run_mode_is_chosen_with_a_restart_and_its_plans_listed`,
`write_sandbox`'s unit test (a restricted thread, where the kernel has
Landlock).

## 2026-12-22: The code audit
D179. Read-only reviews (security, correctness, performance), each
finding checked against the code before it was fixed.
- `NewCommand::updates_scheduled_task`, stored by `push`: refreshes of
  a few items no longer put off the library's refresh.
- `heartbeat` and `finish` take the run's attempt; the worker stops a
  run once its lease ran out unextended.
- `refresh_monitored_downloads` takes a lock: one poll at a time.
- Imports recycle a replaced file of the new one's name before moving
  it in (series and music); `recycle_subfolder` for music. Test:
  `api_v5`'s `an_upgrade_of_the_same_name_recycles_the_old_file`.
- The series queue's paging saturates; `api_v5`'s queue test asks for
  the largest page size.
- `credentials::hashing` limits argon2; `LoginLockout::begin_attempt`
  counts attempts up front and forgets quiet addresses;
  `safe_return_path` refuses control characters.
- `config_file::save_to` keeps the file's permissions; restore uploads
  are 0600.
- `denkeeper-profiles`' `regex_cache` (`Options` is `Hash`).
- Maps instead of searches per item: `album_views`, `movie_routes::resources`,
  `music_disk_scan`'s `changed_files`, scan records and `known_files`,
  `disk::folder_details`, `movies_below_cutoff`.
- Migration 101: `music_history_track`. `music::removed_artists` for
  health.

## 2026-12-22: The audit's leftovers
D180. The findings D179 left, fixed one commit each.
- `transfer::take_name` and `remove_moved_source`,
  `recycle_bin::recycle_file_to`: the importers (series, movies,
  music) get their record uncommitted, name the file, then commit or
  roll back.
- `ClientInfo::via_trusted_proxy`: External sign-in counts only for
  requests through the socket or a trusted proxy; `ui`'s
  `local_addresses_and_external_sign_in_skip_the_form` checks both.
- `login_lockout::bucket` (IPv6 by /64) and the unknown-address warning.
- `auth::session` reads, extending an hour behind;
  `auth::delete_expired_sessions` in `MessagingCleanup`. Test: `ui`'s
  `sessions_extend_only_once_behind_and_expired_ones_are_swept`.
- `library::series_names` for the Manual Import and Tags pages.
- `backup_restore::restricts_scripts` and `postgres_version`, at upload
  and before a staged restore.
- `movies::movie_grabs_of_downloads`, `music::music_latest_grabs`,
  `queued_releases`, `library::series_quality_profiles`.
- `apply_poll`'s `IS DISTINCT FROM`, `MatchUpdate::same_as`, the pollers'
  maps by download id. Test: `denkeeper-db`'s
  `a_poll_that_changes_nothing_writes_nothing`.
- `MovieShared`, `MovieBulk`, `load_movie_in`, `search_movie_in`;
  `MusicShared`, `MusicBulk`, `load_artist_in`, `search_music_in`.
- `movies::movies_released_between`, `movies::movies_by_file`.
- `server.allowed_hosts`, `UiState::allowed_hosts`,
  `ui_access::host_allowed`; `ui`'s local-address test checks a
  rebound name.
- `ui_access::same_authority` and `port_of`; the nginx example's
  `X-Forwarded-Host $http_host`. The audit's leftovers are done.

## 2026-12-22: The final audit's fixes

- `ClientInfo::named_hosts` and `unix_socket`; `ui_access::hosts_allowed`
  for the local-address exemption and External sign-in over TCP.
- `search_criteria::strip_the`; `str::get` in SABnzbd's error check and the lookup's IMDb id.
- The recycle bin validated against `series_folder::all_root_folders` and `folders_in_use` (now on `artist_paths`); `RecycleBinValidator` on root folder adds; `clean_up_recycle_bin` refuses a bin over a library folder.
- `music_import_approved::import_one` refuses a taken destination; `approved_music_files_are_imported_as_lidarrs` checks it.
- `source_folder::library_folders` for both deletes; `a_music_import_never_deletes_another_librarys_folder`.
- `import_download::import_failed` for all three libraries' import loops; the poll goes on past a client's database error.
- `commands::DISK_ACCESS`: held by the worker for disk-access commands and taken by the three libraries' `process_*imports`, `RescanSeries` and `RescanMovie`; `a_disk_access_command_holds_the_disk_lock`.
- `track_retag::rewrite_file` writes a copy and renames it over; `audio_tag_write::probed` reads the kind by content.
- `ImportListError: From<reqwest::Error>` with `without_url`.
- `media_files::list_downloaded_video_files` and `list_downloaded_audio_files` for the automatic imports.
- `rename::move_file` by device and inode, through a hard link; `transfer::copy_checked`.
- `media_files::MUSIC_EXCLUDED_FOLDERS` for the audio listings.
- `backup_restore::restore_waits`; `connect_then`'s step takes the pool.
- `transfer::SetAside` (recycle after the commit, restore on failure) replaces `RecycleFirst` in all three importers.
- `series_folder::move_refused` before every folder move.
- `movies::movies_by_ids`; `RecordedMovies::from_rows`.
- `music::artist_views_of`, `artist_briefs`, `next_and_last_albums(only)`; `ArtistContext::load_for`.
- `downloads::tracked_downloads_for_poll`, `tracked_downloads_in_state`, `delete_gone_tracked_downloads` (in `MessagingCleanup`); migration 102's partial indexes.
- `movies::removed_movies`; `backup::program_problem` cached five minutes.
- The artist and album lists' resources built in `spawn_blocking`.
- The movie and music polls' title matching made lazy; `music::music_grabs_of_downloads`.
- `MusicArtistIdentity::new` with `clean_names`; the parser's `AlbumSearchPattern`; `music_release_search::Searched`.
- `delivery::deliver_due` sends per connection in parallel; the api_v5 connection test checks a silent one.
- `downloads::blocked_downloads_to_announce`; shared clients in `torrent_fetch` and the notifications' `http`; qBittorrent's cache trimmed; collection parts grouped.
- `cleanup::all_clients`, outcomes by link group; `download_files.track_file_id` (migration 103); `library_file_paths` with movie and track files.
- `music_pages::save_tags` (`POST /settings/music/tags`) and the section in `settings_music.html`.
- `docs/install.md` and `docs/usage.md`, linked from the README; the AGENTS map notes `DISK_ACCESS`, `SetAside`, `move_refused` and the links left out of downloads.

## 2026-12-22: The by-library audit's fixes

- `torrent_info::skip_value` as a loop, `deep_nesting_is_an_error_not_a_crash`; `torrent_fetch::MAX_TORRENT_BYTES`.
- `recycle_bin::touch` best-effort; `clean_up` by `recycled_at` (modification, change and folder change times); `a_file_whose_time_cant_be_set_is_recycled_and_kept`.
- `backup_page::restore` refuses in dry run mode; `every_page_says_so_and_the_page_lists_the_plans` checks it.
- `script_import::kept_from_scripts`, removed from the script's environment; `denkeepers_settings_are_kept_from_scripts`.
- `MissingSearchArguments` defaults `monitored` to true; `a_missing_search_is_of_monitored_episodes_unless_asked`.
- `library::new_items_monitored`, `sync_ordering_seasons(…, new_seasons)`, `monitor_added_episodes`; `a_refresh_monitors_new_seasons_and_episodes_as_the_series_says`; api_v5's show monitors its special itself.
- `movie_disk_scan::better_than`, `record_found` replacing with `ManualOverride`; `rescan_movies` goes on past a movie's error; `finished_movie_downloads_are_imported` checks both copies.
- `commands::scan_movie_locked` and `scan_series_locked` in the refreshes; `music_artists` holds `DISK_ACCESS` around `sync_tags`; `track_retag` copies to `.retag.partial~`; `movie_collections_are_kept_refreshed_and_edited` checks the wait.
- `calendar_feed::feed_window` for the three feeds; `calendar_page::parse_day` in years 1 to 9999; each feed test and the UI calendar test check it.
- `media_files::list_files_where` follows linked folders by device and inode and passes dangling links; `library_scans_walk_linked_folders_once_and_pass_dangling_links`.
- `music_import_approved::import_approved_tracks` ranks by artist, then quality and size.
- `MediaInfo::from_json`; `music_import_decision::additional_file` keeps the row's media info; `finished_music_downloads_are_imported_as_lidarrs` checks it after `RescanFolders`.
- `track_file_deletion::delete_track_files` on `artist_views_of`, `downloaded_albums_scan::process_folder` on `artist_paths`, `music_covers::remove_gone_covers` on `artist_briefs`.

## 2026-12-23: The UX pass

- `denkeeper.css`: toolbars and season headers wrap, tool buttons stay on one line, phone menus span the screen; the series index totals, status details and Discover filters fit a phone; `system_log_files.html` scrolls its table.
- `calendar.html`: the iCal feeds in one menu.
- `movie_pages::file_state` and a Size column on the Movies list; `a_movie_is_added_viewed_edited_and_deleted_through_the_pages` and `a_movie_file_is_imported_shown_and_named_through_the_pages` check both states.
- `music_pages::search` (`POST /music/{mbid}/search`, `ArtistSearch`) and `search_album` (`POST /music/album/{mbid}/search`, `AlbumSearch`); `an_artist_is_looked_up_and_added_through_the_music_pages` checks both.
- `interactive_search_page::has_search_indexer`; `interactive_search_lists_judges_and_grabs` checks the message before an indexer exists.
- `manual_import_page::folder_missing` for the three Manual Import pages; `manual_import_lists_rechecks_and_queues` checks it.
- `provider_pages::new` sends a bare add link to the list; one add card per implementation (`default_for`); `an_indexer_is_kept_for_all_three_libraries_from_one_form` checks both.
- `music_pages::AlbumLabel` keeps dates on one line; settings toolbars for the movie and music settings; profile cutoffs on one line; count styling in section headings; the Add New hints left-aligned.

## 2026-12-23: The feature research and the owner's order

- `docs/feature-research.md`: upstream users' requests with links and votes, and the D183 pass's gaps; D184 records the owner's order and choices.


## 2026-12-23: The UX pass's gaps

- `music_pages::album`: each track's state and the album's files (`AlbumFileRow`), Manual Import on the artist's folder (also on the artist page); `delete_track_file` (`POST /music/album/{mbid}/file/{file_id}/delete`).
- `interactive_search_page::show_album` and `grab_album` (`/music/album/{mbid}/search`, GET and `/grab`); `an_artist_is_looked_up_and_added_through_the_music_pages` checks the search page, the files and a delete.
- `movie_pages::index`: `sort`, `dir`, `filter` and `select` (`MOVIE_SORTS`, `MOVIE_FILTERS`); `movie_select_pages` (`POST /movies/select` and `/movies/select/apply`, `movie_select.html`); `a_movie_is_added_viewed_edited_and_deleted_through_the_pages` checks the filter, sorting, a search and an edit.
- `denkeeper.css`: failed posters as a plain panel.
- `series_select_pages::reopen` and `movie_select_pages::reopen` answer a GET of the select pages with the list in select mode; `select_mode_edits_tags_monitors_renames_and_deletes` checks it.

## 2026-12-23: Movie versions stored (20a)

- Migration `20261223000104_movie_versions.sql`: `movie_versions` (name by the D186 rule, unique per movie ignoring case; profile; monitored) and `movie_version_files` (`movie_files`' columns, one per version).
- `denkeeper_db::movies::movie_version`: `movie_versions`, `add_movie_version`, `update_movie_version`, `delete_movie_version`, `movie_version_files`, `SaveMovieVersionError`.
- `denkeeper_organizer::versions`: `valid_version_name`, `versioned_stem`, `version_in_stem`, with unit tests.
- `movie_disk_scan::belongs_to_version`: the main scan leaves version files alone; `finished_movie_downloads_are_imported` checks a better file named for a version is left, then taken once the version goes.
- `ui::movie_version_pages` (`POST /movies/{slug}/versions`, `/versions/{id}`, `/versions/{id}/delete`) and the Versions section of `movie_details.html`; `a_movie_is_added_viewed_edited_and_deleted_through_the_pages` checks adding, a taken and a bad name, editing, the API not showing it, and removing.

## 2026-12-23: A movie version searched and grabbed (20b)

- Migration `20261223000105_movie_version_downloads.sql`: `tracked_download_versions`, `movie_history_versions`.
- `denkeeper_db::movies::movie_version`: `movie_version`, `link_download_version`, `link_history_version`, `download_versions`, `version_downloads_in_queue`, `movie_version_history`; `delete_movie_version` removes the version's history and downloads; `movie_history_of` is the main version's.
- `movie_release_search::load_movie_version` (`load_judge_in`): the version's profile, file, downloads and history; `MovieGrabRequest::version_id` links the grab's download and history row.
- `ui::api_client::ApiClient::releases`: the API's release cache; `interactive_search_page::show_movie_version` and `grab_movie_version` (`/movies/{slug}/versions/{id}/search`, `/grab`); removing a version is refused while it has downloads in the queue.
- `a_movie_is_searched_as_radarr_searches` checks each judge's downloads and history and a version's removal; `a_movie_is_added_viewed_edited_and_deleted_through_the_pages` checks the version's search page and a stale grab.

## 2026-12-23: A movie version's downloads imported (20c1)

- `movie_import_download::import_movie_download` loads the version's judge for a linked download; `Placement` names the file with `versioned_stem`, replaces only the version's file and records it with `insert_movie_version_file`, linked history, and no extras or metadata files.
- `denkeeper_db::movies`: `insert_movie_version_file`, `delete_movie_version_files`, `set_movie_version_file_path`, `set_movie_version_file_size`; `delete_movie_version` keeps the version's tracked downloads, unlinked.
- `movie_file_routes::deleted_history_of`, `delete_files_of` and `forget_of` for a version's file (no auto unmonitoring); `api_error` visible in the crate.
- `movie_disk_scan`: a version's file missing from disk loses its record (`MissingFromDisk`, linked); sizes kept up to date.
- `movie_version_pages::delete_file` (`POST /movies/{slug}/versions/{id}/file/delete`); removing a version deletes its file first.
- `finished_movie_downloads_are_imported` checks a version's import, the main file untouched, the version's history, a scan keeping then dropping it; `a_movie_is_added_viewed_edited_and_deleted_through_the_pages` checks the file shown and deleted.

## 2026-12-23: Movie version files scanned, renamed and failed (20c2)

- `movie_disk_scan::adopt_version_files`: files named for a version judged by its judge and recorded (`record_found` takes the version); `denkeeper_db::movies::history_versions`.
- `movie_rename::rename_movie_files` renames version files (`versioned_path`, unit tested) with linked `movieFileRenamed` history; previews stay the main file's.
- `movie_failed::mark_movie_failed` links a version's failure and doesn't queue the main search.
- `finished_movie_downloads_are_imported` checks a found version file, the rename, a settled scan and a failed version grab.

## 2026-12-23: Movie versions searched automatically (20d)

- `movie_search/movie_version_search.rs`: `process_versions` judges a movie's search or RSS decisions again per monitored version and grabs the best for it, skipping guids already grabbed in the run (`MovieProcessed.grabbed_guids`); `movies_with_wanted_versions` for the missing and cutoff unmet searches; `MovieVersionsSearch` (`versionIds`).
- `MoviesSearch`, `MissingMoviesSearch`, `CutoffUnmetMoviesSearch` and the movie RSS sync process versions after the movie; movies wanted only for a version are searched for their versions alone.
- A failed version download queues `MovieVersionsSearch`; the version's row on the movie page has an automatic Search beside Interactive.
- Tests: the movie search test runs a version's search (linked grab, main history unchanged); the import test checks the failed version's redownload; the UI test the Search button.

## 2026-12-23: Series versions stored and kept on the series page (20e1)

- Migration 106: `series_versions`, `episode_version_files`, `episode_version_file_coverage` (whole-or-parts trigger), `tracked_download_series_versions`, `history_series_versions` (no key to `history`, so archived rows keep their links).
- `denkeeper_db::library::series_version`: versions (add, update, delete with their history), version files with coverage, links; `NewHistory::insert_ids`; refreshes keep episodes a version's file holds.
- `import/episode_version_files.rs`: deleting a version's files to the recycle bin with linked history, `version_of_found`; `RescanSeries` leaves version files out of the main's and forgets vanished ones.
- `ui/series_version_pages.rs` and the series page's Versions section (add, edit, remove).
- Tests: `series_versions_keep_their_files_apart` (api_v5), the series page test's versions, unit tests.

## 2026-12-23: A series version searched and grabbed on its own (20e2)

- `SeriesJudge::load_for` with a version: its profile, files (episodes' file ids replaced), linked queue and history (`history::latest_events_for`), no pending; the main judge leaves version-linked downloads and history out.
- `release_search::interactive_search_for`; `GrabRequest.version_id` links the tracked download and the grab's history rows (`NewHistory::insert_ids`).
- UI: `/series/{slug}/versions/{id}/search?season=|episode=` and its grab; the series page's version rows pick a season to search.
- Tests: `series_versions_keep_their_files_apart` searches and grabs for a version (fake indexer and Transmission), checks the judges and history apart; the series page test opens a version's search.

## 2026-12-23: A series version's downloads imported into its files (20e3)

- `import_download`: a download linked to a version loads the version's judge and files (`stored_files`), and `Placement.version` names the file with the version's ending (`movie_rename::versioned_path`), records it with `replace_episode_version_files` and linked history, and skips the script, extras, metadata files and notices.
- `series_versions_keep_their_files_apart` imports the version's finished download and checks the file, its name, the linked history and a settled scan.

## 2026-12-23: Series version files scanned, renamed and failed (20e4)

- `RescanSeries` adds files named for a version as the version's (`replace_episode_version_files`) when the version holds none of their episodes.
- `rename_series_files` renames version files (`versioned_path`, `record_version` with linked `episodeFileRenamed` history) when the whole series is renamed.
- `mark_failed` links a version's failure (`series_history_versions`) and queues no main search.
- `series_versions_keep_their_files_apart` checks the adoption, a rename and a failed version grab.

## 2026-12-23: Series versions searched automatically (20e5); step 20 done

- `search/series_version_search.rs`: `grab_for_version`, `search_versions` (the same searches with the version's judge, answered by the run's memos), `rss_versions`, `SeriesVersionsSearch` (`versionIds`, `seasonNumber`, `episodeIds`).
- `search_group` (episode, season, series, missing and cutoff unmet searches) and `rss_sync` process monitored versions after the main version, skipping guids it grabbed (`Processed.grabbed_guids`); a failed version download queues `SeriesVersionsSearch`; the version row's Search button.
- `docs/usage.md`: several versions of a series or movie.
- Tests: `series_versions_keep_their_files_apart` runs the version's search, an episode search serving both versions and an RSS sync; the series page test the Search button.

## 2026-12-23: Stalled downloads (21a, D187)

- Migration 107: `tracked_downloads.progress_at`, kept by a trigger on `remaining_size` and `client_status`; `download_client_config.stalled_download_minutes` (0 to 10,080, default 0).
- `denkeeper-db` `downloads/stalled.rs`: the setting, `mark_stalled_downloads` (grabbed, downloading, not moving: `failedPending` with the message).
- `downloads/stalled.rs`: `fail_stalled` after each poll, through each library's failed download handling.
- Settings > Download Clients > Options: Stalled Download Handling, saved beside Sonarr's resource.
- Tests: `stalled_downloads_are_failed_once_the_setting_allows` (off by default, the clock kept by unchanged polls, queued ones left, blocklist and redownload); the options page test saves, shows and refuses the setting.

## 2026-12-23: A deleted item's downloads removed (21b, D188)

- Migration 108: `download_client_config.remove_deleted_downloads` (default on).
- `denkeeper-db` `downloads/deleted_downloads.rs`: the setting, `item_download_ids`.
- `downloads/cleanup.rs`: `queue_deleted_downloads` in the deletes' transactions (`remove_movie`, `delete_series`, `remove_artist`); `RemoveDeletedDownloads` builds the cleanup list with those downloads counted as removed from the library in any state and removes them through the cleanup's removal.
- Settings > Download Clients > Options: Remove Downloads of Deleted Items.
- Tests: `a_deleted_series_downloads_leave_the_client` (downloading and finished ones removed with their data, a stranger kept, nothing queued when off); the movie import test deletes its movie and checks the blackhole download is gone and the unknown one kept; the options page saves the toggle.

## 2026-12-23: OR in the series' custom filters (21c1, D189)

- `series_custom_filter::keeps`: rows grouped by their optional `group`; an item passes every row of any one group.
- `/series/filters`: an and/or select before each row after the first, "or" starting a new group; stored `group` only on rows after an "or"; the list shows "or" before a group's first row.
- Tests: `groups_are_ored_and_their_rows_anded`, `a_new_group_reads_back_as_or`; `series_custom_filters_are_built_and_applied` saves and applies an OR filter.

## 2026-12-23: The Movies list's custom filters (21c2, D189)

- `series_custom_filter`: `Subject` and `keeps_as`; Radarr's `filterPredicates` for movies (`movie_special`), `MOVIE_TYPE` (`movieIndex`).
- `series_filter_pages`: one builder over a `Scope` (type, fields, API, list); Radarr's `movieIndex` fields; a decimal value kind; `/movies/filters` routes; the form's id, label and rows as a `Draft`.
- `/movies`: saved movie filters in the Filter menu, `?filter=<id>` applied to the movie resources.
- `docs/usage.md`: custom filters.
- Tests: `movies_use_radarrs_predicates`; the movie page test builds, saves and applies movie filters with OR.

## 2026-12-23: Health issues dismissed or snoozed (21c3, D190)

- Migration 109: `health_dismissals` (library, source, message, `until`).
- `denkeeper-db` `health_dismissals.rs`: read (run-out snoozes deleted), dismiss or snooze, restore.
- `health_checks::visible_health` for the three APIs' `/health`; `CheckHealth` passes the hidden checks to `health_announce::announce` as quiet sources.
- System > Status: every library's issues with Hide (a day, a week, for good), Hidden issues with Restore; `POST /system/health/dismiss`, `/system/health/{id}/restore`.
- Tests: `health_lists_failing_checks` hides, snoozes and restores, and checks quiet sources aren't announced; `system_and_calendar_pages` hides and restores on the page.

## 2026-12-23: RSS sync up to once a day (21d1, D191)

- Migration 110: `indexer_config.rss_sync_interval` checked 10 to 1,440 (or 0).
- The indexer settings' validator allows up to 1,440; Settings > Indexers > Options says so and why past 120 is a trade.
- Test: `indexer_and_download_client_settings_are_kept_and_used` saves 720 and refuses 1,441.

## 2026-12-23: Hardlinks Only (21d2, D191)

- `transfer::Mode::Hardlink` and `Mode::strict`; `place` refuses to copy for it.
- `media_settings::hardlinks_only` (`hardlinksOnly` in the media management JSON), applied where the series', movies' and music's imports and manual imports choose their mode.
- Settings > Media Management > Options: Hardlinks Only, saved beside Sonarr's resource.
- Tests: `hardlinks_only_refuses_a_copy`; `options_pages_save_through_the_settings_api` saves and shows it.

## 2026-12-23: Unsaved-form warning (21d3, D191)

- `static/denkeeper.js`: edit forms (POST, with a `.form-actions` bar) changed and not submitted make the browser ask before leaving.
- Test: `the_pages_render` fetches the script and checks it carries the warning.

## 2026-12-23: Pause tasks, cancel the queued ones (21d4, D191)

- Migration 111: `command_queue_state` (one row, `paused`); `queue::claim` starts nothing while paused; `paused`, `set_paused` (resuming wakes the workers), `cancel_queued`.
- Health: `TasksPausedCheck` in every library's report while paused.
- System > Tasks: Pause Tasks / Resume Tasks, Cancel Queued (N); `POST /system/tasks/pause`, `/resume`, `/cancel`.
- Tests: `a_paused_queue_starts_nothing_and_queued_commands_cancel_together` (denkeeper-db), `paused_tasks_are_a_warning_in_every_library`, `system_and_calendar_pages` pauses, cancels and resumes.

## 2026-12-23: System > Recycle Bin (21d5, D191)

- `recycle_bin.rs`: `bin_files`, `restore`, `delete`, `library_folder_in` (the cleanup's check, shared).
- `denkeeper-db` `item_folders`: every series', movie's and artist's folder with its library and id.
- `ui/recycle_bin_page.rs` and `system_recycle_bin.html`: the list, Restore (then the item's rescan), Delete, Empty; in the System menu.
- Tests: `bin_files_are_listed_restored_and_deleted`, `a_file_goes_back_to_the_one_item_with_its_folder_name`, `the_recycle_bin_page_restores_deletes_and_empties`.

## 2026-12-23: The Indexer custom format condition (21d6, D191)

- `denkeeper-profiles`: `Condition::Indexer`, `IndexerSpecification` in the series' and movies' schema (`SERIES_IMPLEMENTATIONS`), `FormatInput::indexer`.
- Migration 112: `indexer` on `episode_files`, `episode_version_files`, `movie_files`, `movie_version_files`, written at import from the tracked download (series) or the grab (movies).
- Scored with the indexer: releases, queue items, history and blocklist rows, stored files, incoming files.
- Tests: `the_indexer_condition_reads_the_indexer_name`, `an_indexer_format_scores_its_releases_grabs_and_files`; the import tests check the file keeps its indexer; the schema tests expect it.

## 2026-12-23: Blocklisting from search results (21d7, D191)

- `interactive_search_page::blocklist` and `blocklist_movie`: a cached result written to the series' or movie's blocklist; `POST /series/{slug}/search/blocklist`, `/movies/{slug}/search/blocklist`; a Blocklist button beside Grab.
- Tests: `interactive_search_lists_judges_and_grabs` and the movie page test blocklist a result and see it rejected on the next search.

## 2026-12-23: Mass rename previews (21d8, D191)

- `series_select_pages::rename_previews`: the planned renames of the checked items, shown on both lists' Rename Files confirmation.
- The Movies list's select mode: Rename Files, queuing `RenameMovie` with `movieIds`.
- Tests: the movie page test previews a misnamed file and queues the rename; the series select test sees "nothing to rename".

## 2026-12-23: A movie's chosen title (21d9, D191)

- Migration 113: `movies.title_choice`, `movies.tmdb_title`; `movies::title_choices`, `set_title_choice`; refreshes keep the choice.
- The movie edit page's Title select; searches add TMDB's title.
- Tests: `movies_are_looked_up_added_and_refreshed` (a refresh keeps the choice; clearing it), the movie page test (choosing, refusing an unknown title, clearing).

## 2026-12-23: Artist aliases in searches (21d10, D191)

- `MusicSearchCriteria.aliases`, `alias_queries`, `MAX_ALIAS_SEARCHES`; `music_search_requests` adds the alias tier; `map_release` takes the searched artist by an alias.
- Tests: `aliases_are_a_last_tier` (music_requests), `an_alias_maps_to_the_searched_artist` (music_matching).

## 2026-12-23: Monitoring by release type (21d11, D191)

- `music_pages::monitor_album_type`, `POST /music/{mbid}/albums/monitor`; Monitor All and Unmonitor All per group on the artist page.
- Test: `an_artist_is_looked_up_and_added_through_the_music_pages` unmonitors the EPs and leaves the album.

## 2026-12-23: MusicBrainz links in Add New (21d12, D191)

- `parse_artist_term` reads artist and release group links as ids; Add New's hint says so.
- Tests: `terms_are_ids_or_text` (links and other pages), the music pages test looks an artist up by its link.

## 2026-12-23: The DSD quality (21d13, D191)

- `MusicQuality::DSD` (38), `Codec::Dsd`, `.dsf` and `.dff`, its definition above WAV; migration 114 (its definition row, an unallowed item in every music profile).
- Tests: `dsd_is_its_own_quality` (music_quality_parser), the profile and quality id tests, api_v1's definitions list, the Lidarr import's profile fill.

## 2026-12-23: More release statuses (21d14, D191)

- `RELEASE_STATUSES` gains Withdrawn, Expunged, Cancelled and Unknown; `with_every_status` (Unknown as Official); a release without a status is Unknown; migration 115 fills stored profiles.
- Tests: `missing_statuses_are_added`, `a_release_without_a_status_is_unknown`, the metadata profile order, api_v1's Standard profile, the Lidarr import's filled profile.

## 2026-12-23: A MusicBrainz mirror (21d15, D191)

- `MetadataConfig.musicbrainz_url` (`DENKEEPER_MUSICBRAINZ_URL`), checked as an http(s) URL; `MusicBrainzClient::configured` (a mirror unpaced, musicbrainz.org paced); `docs/config.example.toml`.
- Tests: `a_musicbrainz_mirror_comes_from_file_or_environment`, `mirrors_are_unpaced_and_musicbrainz_org_is_not`.

## 2026-12-23: Why an indexer rests (21d16, D191)

- Migration 116 `indexer_status.last_failure`; `record_indexer_failure` takes the error; `IndexerStatusCheck` names each resting indexer with it.
- Tests: `indexers_none_enabled_or_all_backed_off`, `a_failing_indexer_rests_then_recovers` (the 503 kept, in the health report, forgotten on recovery).

## 2026-12-23: A search's own query (21d17, D191)

- `SearchKind::Text` (one `t=search&q=` request); `release_search::interactive_search_text`; the series search page's query box (`q`), its results cached for Grab and Blocklist (`series_rows`, shared with the versions' page).
- Tests: `a_text_search_sends_the_users_words` (requests), `interactive_search_lists_judges_and_grabs` searches by its own words.

## 2026-12-23: Previous and next episode (21d18, D191)

- `interactive_search_page::neighbours`; the episode search's previous and next links.
- Tests: `neighbours_by_season_and_number`, `interactive_search_lists_judges_and_grabs` (the first episode links 1x02, no previous).

## 2026-12-23: Album type tokens (21d19, D191)

- `NamingAlbum.secondary_types` (read by `release_naming`); `{Album PrimaryType}`, `{Album SecondaryTypes}`; Settings > Music > Naming lists them.
- Test: `album_types_have_their_own_tokens`.

## 2026-12-23: Artist folders by sort name (21d20, D191)

- `NamingArtist.sort_name` (the release naming inputs, adds and moves); `{Artist SortName}`; the artist folder rule takes it.
- Test: `artist_folders_by_sort_name`.

## 2026-12-23: Cue sheets read (21e1, D191)

- `denkeeper-parser::cue_sheet`: `parse_cue_sheet` (album and track titles and performers, `REM GENRE`/`DATE`/`DISCNUMBER`, each audio track's `INDEX 01` in CD frames, data tracks left out, errors by line), `decode_cue_text` (UTF-8, else Windows-1252).
- Tests: five unit tests (a sheet, times, broken sheets, a file per track, encodings).

## 2026-12-23: An image cut into FLAC tracks (21e2, D191)

- `music_import::cue_split`: `find_cue_images` (a sheet's FILE by name or stem, two or more tracks, a lossless kind), `split_image` (cut under `.denkeeper-split/`, tagged; nothing left on failure), `TrackWriter` (flacenc a frame at a time). New dependency: `flacenc` 0.5.1.
- Tests: `an_image_is_cut_losslessly` (16-bit WAV: every sample, the cut points, tags), `a_24_bit_flac_image_is_cut_losslessly`, `images_are_found_by_name_or_stem`, `a_track_past_the_end_fails_cleanly`. The cut files also pass `flac -t`, checked by hand.

## 2026-12-23: Cue sheet images imported (21e3, D191)

- `music_import::cue_import` (`cut_images`, `CutImages`, `is_cut_track`); `media_files::list_cue_sheets`; `PlannedKind::CutImage`; cut tracks always moved (`music_import_approved::transfer_mode`); the poll's import and `process_folder` cut images, the image's `download_files` row from its tracks' outcomes.
- Tests: `a_cue_sheet_image_is_cut_and_imported` (api_v1: a WAV image by Downloaded Albums Scan and by a finished download), `cut_tracks_replace_their_image_and_are_always_moved`.

## 2026-12-23: The fourth audit's fixes (D192)

- Fixed in seven branches made in parallel (no builds), merged and tested once: downloads (stalled check on watched clients only, `client_on_hold`, `RemoveDeletedDownloads` per client and copy with the item's kept files, recycle bin links and errors; migration 117), movie versions (every import path, one path per table by trigger, grab owners, deletes, renames, extras, ids, `MovieQueue`; migration 125), series versions (grab owners, side files, RSS once per sync, dry run deletes, 255-byte names, `fileId`, archived history, quality-named versions, the queue's manual import; migration 128), search and health (`indexer_rss_marks`, remembered failures, `cleanse_message`, `ProcessPendingReleases`, dismissals by current issue and `md5(message)`; migrations 120, 121), UI (filter caps and buckets, filter scope, cross-site search GETs, bulk rename preview, blocklist episodes, query length), music (MusicBrainz sort name, missing qualities ranked, one alias in bulk, mirror redirects and 404s, alias matching, link kinds, the artist delete's transaction), cue sheets (fresh staging folders, limits, names, overflow, disc folders, flacenc's limits, fsync, verified decode, exact cut paths, UTF-16).
- Tests: per fix, among them `the_stall_clock_counts_only_what_could_move`, `only_watched_time_stalls_a_download`, `stopped_and_checking_torrents_are_on_hold`, `rss_pages_only_back_to_the_last_sync`, `a_search_run_asks_a_failing_indexer_once`, `errors_hold_no_key_or_tracker_url`, `held_releases_go_when_due_without_an_rss_sync`, `a_deleted_versions_history_goes_with_it_archived_too`, `a_versions_removal_is_planned_and_it_stays`, `staging_never_follows_a_downloads_links`, `a_flac_image_failing_its_md5_is_left_whole`, `a_mirror_follows_no_redirect_elsewhere`, and the extended version, filter, search and cue tests.

## 2026-12-24: The README for the public repository

- `README.md` rewritten for readers: why a rewrite, what Denkeeper does that Sonarr, Radarr and Lidarr don't (with the upstream requests it answers), how it works, what it doesn't do (no Sonarr v3, Linux and PostgreSQL 19 only, no TVDB, fewer integrations), getting started, contributor notes, credits.
- Clean-up: an old run's log file (`log/sonarr-rs.2026-12-14.txt`, from a throwaway test database) taken out of the tree; `/log/` and `/denkeeper-restore/` (runtime folders) ignored.

## 2026-12-24: The README's orderings section

- `README.md`: "Shows whose numbering doesn't agree": orderings kept side by side (D14), releases read in each (D21), no guessing at import, multi-part anime seasons, absolute numbers, declared contents kept to the import.

## 2026-12-24: The README's stuck-download entry

- `README.md`: "No more 'already imported' downloads stuck in the queue" (D8, D28): each file's outcome kept, a download done once no file needs the user.

## 2026-12-24: AGENTS.md for contributors

- `AGENTS.md` rewritten for outside contributors and their agents, after Foxden's: fixed decisions, files and when to read them, upstream references, working notes in `.agent-tmp/`, making a change (issues, pull requests, checks, AI use stated), what never to do, style and project notes. The maintainer's own working arrangements are left out.
- The code map moved to `docs/code-map.md`; the toolchain, test database, database suites, migrations and upstream clones to `docs/dev-environment.md`. README's contributor section points to them.

## 2026-12-25: The dry run's sandbox proved (D194, 22a)

- `write_sandbox::{prove, ProbeFolder}`: the supervisor's restricted thread tries a write it must refuse before starting the child; one that goes through makes the mode Unavailable.
- Tests: `a_write_that_goes_through_disproves_the_sandbox`, `a_probe_folder_is_removed_with_what_was_written`, `a_probe_folder_isnt_made_in_the_log_folder`, and the restricted-thread test proving its sandbox.

## 2026-12-25: The install guide's gaps (D194, 22b)

- `docs/install.md`: several PostgreSQL servers, socket URLs with a port and percent-encoded passwords, quoted `trusted_networks`, an absolute log folder. `docs/config.example.toml` says the same at each key; `docs/denkeeper.example.service` sets `StateDirectory=` and `WorkingDirectory=`.

## 2026-12-25: TMDB just below its limit (D194, 22d)

- `tmdb_client::DEFAULT_SPACING`: 28 ms (about 36 requests a second), from 50.


## 2026-12-25: Imports in the background, one import page, progress (D194, 22c, 22e, 22f)

- Migration 129: `import_runs` (a run's stage, what it's on, its report) and `import_items` (staged library items), announced as `imports` on the live events. `denkeeper_db::imports` reads and writes them.
- `import_job::import_progress::ImportProgress` records a run from the page; `import_job::library_job` is `ImportLibrary`, which adds the staged series, movies, collections and artists four at a time, resumes after a restart and keeps a second import of the same program waiting.
- The three imports stage their library when tracked (`stage_library`, `stage_movie_library`, `stage_music_library`, each with `add_staged`); the CLI still adds it inline. Each refuses another program's database (`Database::program`).
- Settings > Import for all three programs, with the run's stage, bar, current items, problems, report, Continue and recent runs; the old Radarr and Lidarr pages redirect there; Settings lists it once. The live script throttles and can reload on a timer (`data-live-every`).
- Tests: `a_page_import_stages_its_series_for_the_background`, `another_programs_database_is_refused`, `a_page_import_stages_movies_then_collections`, `the_lidarr_import_command_leaves_its_artists_to_the_background`, the Lidarr command's runs recorded, `the_import_page_queues_radarrs_and_lidarrs_commands`, `the_import_page_shows_a_runs_progress`.

## 2026-12-25: Season packs before episodes (D195, 22g)

- `release_search::DecisionOrder`: season searches (any search of more than one episode, versions' too) rank releases covering the season's wanted episodes first; RSS, episode, pending, pushed and interactive keep upstream's order. `process.rs`'s grab loop as `Run` and `Step`: covered singles skipped, and not held while the covering pack waits out the delay; the anime per-episode step leaves those episodes to it.
- `profile_specs::queue`: a release is rejected only when every one of its episodes is queued at equal or better preference.
- Tests: `a_season_search_ranks_the_pack_above_a_better_lone_episode`, `what_covers_a_season`, `a_season_search_grabs_the_pack_and_not_the_better_lone_episode`, `rss_and_episode_searches_keep_upstreams_order`, `a_delayed_pack_keeps_the_singles_it_covers_back`, `a_later_step_leaves_what_an_earlier_one_covers`, `a_release_bringing_episodes_the_queue_lacks_goes_ahead`.
- Written by a sub-agent in its own branch without builds; merged, built and tested once by the lead (as D192).

## 2026-12-25: Music > Library Import (D196, 22h)

- Migration 130: `music_folder_matches`; `denkeeper_db::music::music_folder_match`.
- `music_library_import`: `folder_identity` (tags, then names, then the folder's name; candidates ranked, proposals), `IdentifyMusicFolders` and `AddMusicFolders`, both resumed at start.
- `/music/libraryimport`: root folders, progress, the folders with their candidates, confirm, pick, search, leave out, confirm the sure ones, add; in the Music sidebar and the index's toolbar. The live script waits while a field in the live block has the focus.
- Tests: `folder_identity`'s unit tests, `artists_come_with_the_root_folders_defaults_and_their_folder`, `every_status_has_words`, `notices_say_what_was_done`, `tests/music_library_import.rs` (`unmapped_folders_are_identified_by_their_tags_and_names`, `confirmed_folders_are_added_with_the_root_folders_defaults`), `the_music_library_import_page_reviews_folders_before_adding`.
- Written by a sub-agent in its own branch without builds; merged, built and tested once by the lead.


## 2026-12-25: The docs brought up to date

- `PROGRESS.md` rewritten: State says what Denkeeper does now (steps 0 to 22, D1 to D196), Next what is left; the old running list lives on in this file.
- `PLAN.md`: the crates as built in place of the first plan's list; steps 8, 10, 13, 14, 16 to 22 and the later steps marked done.
- `docs/code-map.md`: every module, test file and tool named (the API resources, provider, download, indexer, import list and profile files, the database folders' files, XEM, the tools' scripts); checked both ways against the tree.
- `README.md`: imports from one page in the background, season packs first, Music > Library Import, the dry run's proof. `docs/usage.md`: the page list.

## 2026-12-25: Cleanup's long lists (D197)

- Activity > Cleanup: pages of 50 in a stable order, the reason filter with counts, Pick All on This Page, Clean All (every item the filter shows, through the confirmation, which shows 200 and names all).
- Tests: `a_long_cleanup_list_pages_filters_and_cleans_all`; unit tests `reasons_are_named_both_ways`, `list_links_carry_the_filter_then_the_page` and the form's `all` and `reason`.

## 2026-12-25: Step 23, album-first music (D198)

- Library Import walks for album folders (disc folders, containers, copies split by format) and identifies each as a MusicBrainz release by Lidarr's distance, or proposes a local album; the review is paged and filtered.
- Adding imports the best copy into the album (moved, renamed, tagged, cover embedded), carries scans, logs and cue sheets, leaves `cover.jpg`, removes the spent folder, and lists the other copies on Cleanup.
- Local albums and artists: never refreshed from MusicBrainz, searched, grabbed or on Wanted; no MusicBrainz ids in their tags or NFOs.
- The Everything metadata profile (migration 131); Various Artists gets None.
- Music's Albums view and the artist page's "Albums with files".
- Work split three ways in worktrees without builds, then merged and tested once (the owner's way).
- Tests: `tests/music_library_import.rs` (rewritten for albums), `tests/music_library_add.rs`, `tests/music_albums_view.rs`, `library_import_leftovers_are_listed_and_removed` and the Library Import page's UI test; unit tests beside the code.


## 2026-12-25: Step 24, a limited API key (D199)

- Settings > General makes, replaces or removes a limited API key (`host_settings.limited_api_key`, migration 132), for Foxden's gap check before autoplay: it reads the library in all three APIs and queues searches, and gets 403 elsewhere. Changes apply at once.
- Agreed with the Foxden project's agent: Foxden pulls episode state with this key (optional on its side); Denkeeper's NFOs stay the id contract.
- Foxden's side pushed (its P33.1 to P33.3): it reads the search message and command statuses, so D199 records them as a contract.
- Tests: `the_limited_key_reads_the_library_and_queues_searches_only` (api_v5, every allowed route), `the_limited_api_key_is_made_replaced_and_removed_at_once` (ui), unit tests in `limited_key.rs` and `api_key.rs`.

## 2026-12-25: Drift between the TV, movie and music copies, fixed

A duplication audit compared each library's copy of shared logic against the others and upstream; these differences were bugs:
- TV's queue estimated a held release's time with a fixed 15-minute RSS interval; it now adds the interval as set, as the movie and music queues and upstream do.
- `GET /api/v3/release` without a movie paged each feed back to the RSS mark; it fetches one page, as D192 says and as music's does.
- A stalled movie or music download (D187) was failed with "Failed download detected" instead of the stall's message, as TV's is.
- Renaming a series' extra version files skipped the permissions and file date (D93) the main files and movie versions get.
- A pushed TV release of an unknown indexer had priority 25; upstream's push leaves 0, as the movie and music pushes had it (D76 corrected).
- A dry run's planned movie-version grab was logged as a failure.
- The Radarr import said a provider was linked "with the shows' copy" when it may be the music copy's.
- Tests: `a_held_releases_estimate_adds_the_rss_interval_as_set`, `a_look_at_the_movie_feeds_fetches_one_page`, the version file's permissions in `series_versions_keep_their_files_apart`, `a_failure_keeps_the_clients_or_the_stalls_message`; each new test fails without its fix.

## 2026-12-25: Shared code across the libraries (D200)

- From the duplication audit: release checks and upgrade rejection messages (`search/common_specs.rs`), failing a download (`downloads/failed_common.rs`), the Radarr and Lidarr imports' providers and settings (`upstream_import.rs`), the bulk editors (`api/editor_common.rs`), the queues (`api/queue_common.rs`), paging, sorting and protocols (`api/query.rs`). About 680 lines fewer, no behaviour changed.
- Written by four worktree agents without builds, merged and tested once (the owner's way). The editors' tag unit test, which existed twice, is one test in `editor_common.rs` with every assertion.
- Left for later: the search pipeline, the Wanted pages, imports and renames, extras, the remaining API and UI helpers.

## 2026-12-25: Shared code across the libraries, second round (D200)

- Search: one indexer list and dispatch for the three libraries, the feed fetchers (paged to the mark, or the first page), the release cache's timed store, the ordering helpers, the held releases' sources.
- UI: the three Wanted pages from one `WantedKind` each and `wanted_base.html`; the rendered HTML is unchanged.
- Import: one file's rename step, the staged place-record-commit (`transfer::Staged`), the extras' rename and recycle plan, the downloaded-files scans' shared steps, `unpacking` and `cleaned_folder_name` once.
- Parser, organizer and profiles: revision, resolution and extension helpers, custom format and original-name tokens, title dedupe, stored and default profiles.
- About 320 lines fewer (about 1,000 across both rounds), no behaviour changed.

## 2026-12-26: Behaviour audit, first fixes (D201)

An audit checked that settings and functions do what they say and are called where they should be. These were bugs:
- Downloads: torrents moved to the client's post-import category after an import only from the queue's "change category" removal; now once per imported download in every library. Torznab's "Reject Blocklisted Torrent Hashes While Grabbing" was never read, and "Reject Torrent Files with Blocked Extensions" was ignored while TV always checked; music's Discography Seed Time was unused; a pushed TV torrent skipped its indexer's minimum seeders.
- Settings: movies and music skipped the grab's free-space check on the shows' "when grabbing" switch, hidden from their APIs, instead of the importing one; chmod Folder wasn't checked on saving, and a bad mask turned permissions off silently; `allowedHosts` was stored but never applied.
- Decisions: propers set to Do Not Prefer still counted as upgrades, and TV ranked them above a better custom format score; the movie comparer read only one side's revision setting.
- Manual import: the v5 command dropped each file's release type; the UI pages dropped the grab's indexer flags; a series file already in its folder was imported as a new download, with import history and a Download notice; `POST /api/v5/release` ignored the override's quality and languages.
- Side effects: ClearBlocklist from Radarr's or Lidarr's API cleared the shows' blocklist; the SeriesDelete notice always said the files were kept; a series scan wrote no history for files found gone; ignoring a v5 queue item wrote no history; series from a Sonarr import skipped an added series' refresh (covers, XEM, auto tags, metadata files); a movie file gone from disk left its extras; a music rescan didn't re-date files; `RescanFolders` with artists alone scanned every root folder.
- Written by five worktree agents without builds, merged and tested once. Each fix has a test; the 20 HTTP and database tests changed or added for them were run against the old source and fail there on the behaviour fixed (the rest are unit tests of new or changed functions). Still open from the audit: the unported Sonarr checks and the ignored API inputs.

## 2026-12-26: Behaviour audit, second round (D202)

- TV now runs Sonarr's checks it lacked. Release checks: propers for old files in RSS, raw discs, anime versions from another group, a release while its episode's file is missing from disk, season packs in a single-episode search, a release while one for the same episodes is pending, a push from a backed-off indexer (also for movies and music). Import checks: the multi-season pack check completed, anime episodes without an absolute number, episodes the folder doesn't name, unverified XEM numbering.
- Fixes found on the way: a series file's custom format score now counts in whether it is still wanted (the anime fallback and season coverage scored every file 0); with "Episode Title Required" an untitled TMDB episode was held from import however long ago it aired.
- Movies and music run the import script (Radarr's variables and output; Lidarr's variables and exit codes); Settings > Media Management shows the movies' and music's own options.
- Written by five worktree agents without builds, merged and tested once. The 12 changed or added HTTP tests fail against the old source on the behaviour changed; the rest are unit tests of new checks.

## 2026-12-26: Behaviour audit, third round (D203)

- API inputs that were read and ignored now apply: the v5 RSS listing (`GET /api/v5/release` alone), releases' grab history, history's language, quality and sort, `qualityCutoffNotMet`, `/history/season`, the Wanted lists' `seriesTags`, the import list bulk editor's `tagExisting` and `language`, `episode/monitor`'s images, `/series/{id}/folder`, `GET /api/v3/movie`'s `languageId` and `excludeLocalCovers`; Lidarr's `monitorNewItems` refuses unknown values, and stored add options are read field by field.
- Notices: music failures without a known artist reach the music's connections; AlbumDelete is sent for albums a refresh removes; webhooks carry the Application URL.
- Health: the recycle bin not writable, completed download handling off, the proxy not reachable.
- Delete Empty Folders after an upgrade (shows and movies); the scheduled refresh writes metadata files for series it only rescans; syncing one movie or music list no longer pushes back the scheduled sync; three unused functions and two stale comments gone.
- Lidarr's artist resource answers `addOptions` under Lidarr's names, as read (the field-by-field reading let a PascalCase body through to the answer).
- Written by five worktree agents without builds, merged and tested once. The 20 changed or added HTTP tests fail against the old source on the behaviour changed.

## 2026-12-26: Data safety audit, first fixes (D204)

- An audit of five areas (file operations, deletes, saves, downloads, backups and migrations) for data lost, misplaced or deleted wrongly; its findings are ranked in three rounds. This round fixes the four that destroyed data.
- A restore whose `pg_restore` fails leaves the database as it was (G6); staging refuses a dump `pg_restore --list` can't read.
- Activity > Cleanup reads a movie or music client copy's own category, and offers downloads it didn't grab only from a copy with a category.
- Music Library Import lists another copy's files only for tracks the library has; a kept-back file reads "The library already has this track"; leftovers are checked again before removal and go to the recycle bin (migration 134 drops the older unchecked rows).
- A folder or file moved onto itself through a symlink, bind mount or letter case is left in place; symlinks in moved folders move as links.
- Written by four worktree agents without builds, merged and tested once. Against the old code (or with each fix taken out), the restore, both Cleanup, both move and the leftover re-check tests fail.

## 2026-12-26: Data safety audit, second round (D205)

- A music import replacing an album keeps the old files until the new ones are in.
- A download grabbed again after its file was deleted is imported again, not removed as settled.
- A held release survives a temporary indexer error; only a 404 or 410 drops it.
- A music refresh moves track files with a release MusicBrainz moves to another album, and hands a dropped release's files to a matching one (or keeps it).
- Disk scans keep the records of files behind broken symlinks (an offline disk).
- Cleanup and RemoveDeletedDownloads see version files (migration 135 links a download's files to them).
- A tracked download lost with its client is rebuilt from its grab history, for the shows too; movie rows get their version link back.
- A held release dated to the nanosecond (a push) now matches its held row, so it is dropped when rejected (all three libraries).
- Written by six worktree agents without builds, merged and tested once. The 13 new HTTP and refresh tests fail on the old code on their assertions.

## 2026-12-27: Data safety audit, third round (D206)

- Backups: retention after the write, the newest backup with the database always kept while dumps are on, stale partial files cleaned.
- Restores: staged all or nothing, the last one wins, a config-only backup without a config file refused, a 30-second lock timeout on the drops (G7), the config file put in place between settings saves.
- Settings: changes taken against the config file (a change back before the restart is written), fields left out kept (a v5 PUT without `port` asked for TCP on every address), saves one at a time; UI deletes show a refusal.
- Imports from the originals: the Radarr and Lidarr imports queue the refresh after the files; the Sonarr import keeps file languages, dates, origin, release type and flags, and the series' Added date.
- Edits: unknown episode file qualities and languages and movie file languages refused; a disabled linked provider copy validated when its link is enabled.
- The history archive's rewrites lock the series first (migration 136).
- Files: extras and metadata never renamed over another file; script renames recycle the replaced file; folders merged into the recycle bin never overwrite it; empty artist folders removed folder by folder; a file outside its root recycled under its folder's name; a version deleted before its files.
- Downloads: never removed from the client before it finished; a poll doesn't undo a queue action; "grab now" under the held releases' lock; a version-held grab refused before sending; grab fetch failures put the indexer in back-off; a rebuilt download takes its history's state; a music root folder's tag counts as in use.
- Written by seven worktree agents without builds, merged and tested once; 1,743 tests. Against the old code the new tests of six binaries fail, and the archive test fails without its migration; the other three binaries' tests need this round's functions.

## 2026-12-27: The data safety audit's open items (D207)

- Movie custom formats' Language conditions take Radarr's languages, checked and offered in the v3 schema; stored formats still load.
- Restores run one at a time, each upload in its own file; a restore cut short is undone or finished before the next one and at start.
- The history archive keeps open grabs and a tracked download's outcomes (migration 137), so a lost download can be rebuilt.
- A unit test fails while a test has left a staging folder in the server crate.
- Three worktree agents without builds, merged and tested once.

## 2026-12-27: Maintainability, first round (D208)

- Drift between the libraries' copies fixed: TV script imports refuse a missing placed file; TV's version check matches titles; music's revision compare; held-release counts and log levels.
- One outbound HTTP client builder in denkeeper-http; no deprecated call, no `#[allow]`; rustls dropped from five crates.
- `blocking::run` logs panics of blocking work; free space read off the runtime; a restore waits when dry run can't be read.
- Inert lint attributes removed; shared helpers moved to their own modules; four dead functions deleted; repeated numbers named.
- Tests: the restore lock test takes 1 s, not 30; spec validators cached; a reverse check of the ROUTES lists.
- DECISIONS.md in number order with an index and "Amended by" lines.
- Six worktree agents without builds, merged and tested once.

## 2026-12-27: Maintainability, second round (D209)

- Tracked download state, history event types (the PostgreSQL enums), download protocol (one enum, in denkeeper-profiles) and command names are types and consts, not strings.
- The tracked download and history readers name their columns once; `apply_poll` is two smaller statements.
- Constraint violations are told apart by name (G8); one exclusion `save_error`.
- STYLE.md: a database access rule; the `delete_*_in` twins are gone.
- `crates/denkeeper-db/schema.sql`, generated and checked by a db test.
- Four worktree agents without builds, merged and tested once; 97 binaries, 1,771 tests.

## 2026-12-27: Maintainability, third round (D210)

- Shared cores for the three libraries' held releases (`search/held_common.rs`) and polls (`downloads/poll_common.rs`); the shows' queue removal through `queue_common`.
- Domain logic out of the API route files: movie file deletion, cutoff qualities, movie removal, Radarr's quality JSON, one blocklist builder.
- The importers' shared code in `upstream_import/`, one reader per table; search no longer depends on import.
- The API and UI routers split by program and area (route set compared); commands registered by area; the series and movie commands in their own modules; the start as named steps.
- Six worktree agents without builds, merged and tested once; 97 binaries, 1,786 tests.

## 2026-12-27: Maintainability, fourth round (D211)

- `denkeeper-fakes` (the fake servers, no workspace dependencies) and `denkeeper-test-support` (`TestApp`, requests, `Spec`, fixtures, `html` element checks) replace the copied helpers and 23 `#[path]` includes.
- The covers root and the restore staging folder are explicit state (`Folders`); tests no longer shift id sequences.
- `api_v5`, `api_v3`, `api_v1` and `ui` are folders of modules, one binary each; the three longest tests split into named parts; 189 raw-markup checks read by element.

## 2026-12-27: Data integrity, first round (D212)

- From the data-integrity audit: a downloads scan deletes only the release's own folder, never a client's; a deleted item takes only Denkeeper's grabs; a provider form unlinks only what it showed; v5 settings PUTs are partial; unreadable settings never delete permanently.
- New queue state "waiting for removal" for downloads none of whose files was an upgrade (migration 138): import anyway, remove now, remove later on the seed goal or a date; a health warning after 7 days; an optional seed-goal default.
- Library scans keep records they can't read; Music Library Import removes only what it listed; metadata files never take a name another file holds.
- Each fix's tests fail with it reverted; 101 binaries, 1,851 tests. A flaky restore test (ETXTBSY on stand-in scripts) fixed.

## 2026-12-27: Data integrity, second round (D213)

- TV refresh: an episode TMDB re-creates is re-keyed by its number, a withdrawn display ordering gives way to one of its kind, an empty answer deletes nothing, a series gone from TMDB is marked deleted.
- Add choices wait for the first scan, for series and artists, each add finished in one transaction.
- Music: albums MusicBrainz merged keep their rows, moved releases take their history, RefreshAlbum deletes nothing that gained a file, Library Import refuses an empty root.
- TV Manual Import leaves versions' files alone (migration 139, `episode_file_path_once`) and can import into a chosen version.
- Each fix's tests fail with it switched off; 101 binaries, 1,874 tests.

## 2026-12-27: Data integrity, third round (D214)

- Sonarr, Radarr and Lidarr imports: items record their step (migration 140) and resume from it; a run's items and stage are one transaction; values that can't come over are reported as warnings.
- One transaction each for an album's add, an album's or artist's delete with its exclusion, a provider bulk PUT, the UI movie edit and a library import's adds.
- Downloads: a poll leaves a grab made while it ran alone; a queue action during an import stands; a failed TMDB lookup on a movie list cleans nothing.
- Each fix's tests fail with it switched off; 101 binaries, 1,892 tests.

## 2026-12-27: Data integrity, fourth round (D215)

- The audit's low findings, each checked first: file moves, renames and replaces that keep what they touch; music links, nested artists, numbered extras, linked tracks and a Cleanup page that deletes nothing on view; dry run plans four more actions; queue removals that match upstream or are narrower; partial naming PUTs, the unreadable recycle bin shown and guarded, provider saves, tag deletes, XEM and Recheck.
- Tests write stand-in programs through a child process everywhere.
- Each fix's tests fail with it switched off (the hard-link error test only fails to build); 101 binaries, 1,918 tests. Findings kept as upstream are listed in D215.

## 2026-12-27: Reflinks (D216)

- Use Reflinks (off by default): a file placed into the library is cloned first, then hardlinked or copied.
- A task and a button replace hardlinked library files with reflinks; dry run plans them.
- Activity > Cleanup keeps downloads Denkeeper reflinked (migration 141, `reflinked_sources`), through renames.
- Tests probe the target folder's filesystem; 101 binaries, 1,935 tests.

## 2026-12-27: Music library reset (D217)

- System > Library Reset clears every music record after a backup, keeping files, root folders, profiles, settings and client downloads, so Library Import can start over.
- Typed confirmation, exclusive command, refused in dry run and while Library Import adds.
- 101 binaries, 1,939 tests.

## 2026-12-28: WMA tags, and a busy MusicBrainz waited out (D218)

- WMA files' tags, durations and streams are read from their ASF headers (lofty reads none).
- Library Import pauses up to about 18 minutes through MusicBrainz's busy spells instead of stopping.

## 2026-12-28: Sidebar activity and interactive search opening first (D219, D220)

- Every signed-in page's sidebar shows the running commands and the queued count, live over `/events`.
- Interactive search pages open at once; their results load into the page (`results=1`), with a no-script variant (`run=1`).
- 101 binaries, 1,947 tests.

## 2026-12-28: Cleanup knows reflinks made outside Denkeeper (D221)

- Activity > Cleanup keeps a download whose blocks are shared with a library file's, read through FIEMAP from the middle of each file; a plain copy is still listed.
- The workspace's one `unsafe` code (two expressions, `import/shared_extents.rs`); the lint is `deny` with an `expect` there.
- 101 binaries, 1,951 tests.

## 2026-12-28: Absolute-numbered titles in a standard series' episode search (D222)

- `[Grp] Show - 12` matched to the searched episode of a standard series is no longer turned down as "Wrong season" for the parser's placeholder season 0.
- 101 binaries, 1,952 tests.

## 2026-12-28: Cleanup opens before its list (D223)

- Activity > Cleanup opens at once, saying it is reading the clients and folders, and its list loads into the page (`list=1`), with a no-script variant (`run=1`).
- 101 binaries, 1,952 tests.

## 2026-12-28: The README brought up to date

- `README.md`: reflinks and Cleanup's reflink check, downloads waiting for removal, the album-first music Library Import and local albums, the music library reset, absolute-numbered releases in standard series, the sidebar's running tasks, interactive search opening at once, the limited API key.

## 2026-12-28: Hardlinks Only's help names reflinks

- Settings > Media Management: Hardlinks Only says an import fails only when neither a hardlink nor (with Use Reflinks on) a reflink can be made, as D216 decided.

## 2026-12-28: Library Import lists the files a disk scan left unmapped (D224)

- Music > Library Import no longer takes the daily disk scan's files of no track for library files, which had emptied its list; adding such a file forgets its old record.
- 101 binaries, 1,954 tests.

## 2026-12-29: Music audit fixes (D225)

- Library Import adds a file already at its name in place; a folder the walk can't read keeps its albums and choices; a search during a busy pause stands; records of no track no longer fail an import or vanish under a copy.
- The music library reset pauses the music import lists (Library Import turns them back on) and leaves its downloads counted as in the library.

## 2026-12-29: Search and UI audit fixes (D226)

- D222's reading only for a series of one regular season; the event stream closed in hidden tabs; the sidebar fetching at most once a second; Cleanup's no-script links; interactive search's flags.

## 2026-12-29: Reflink audit fixes (D227)

- Conversions recorded batch by batch; a file that is its own destination not cloned; EINVAL one file's failure; btrfs subvolumes' spans shared; extended attributes kept; an offline library keeping its reflink records.
- 101 binaries, 1,971 tests.

## 2026-12-29: The audit's last items (D228)

- RSS sync and import read `Show S2 - 03` as season 2's third episode, never another season's; Cleanup offers Library Import leftovers a disk scan recorded, and forgets that record with the file.

## 2026-12-29: Settings > Metadata, one row per kind (D229)

- Each kind of metadata consumer is listed once, and its form has a box per library and each library's own settings, as indexers and download clients do.

## 2026-12-30: Root folders imported from Sonarr stored clean (D231)

- Sonarr's trailing slash is dropped from imported root folders, and migration 143 cleans those already stored, so adding a series to one no longer fails with "does not exist".

## 2026-12-30: A new migration rebuilds the database crate (G5)

- `denkeeper-db` has a build script watching its migrations, so a build after `git pull` includes a new migration; the owner's server had built without migration 143.

## 2026-12-30: Sonarr's API v3 under /sonarr/api/v3 (step 25, D232)

- Every API is also under its program's prefix; Sonarr's v3 is served at `/sonarr/api/v3` by forwarding to the v5 handlers, with bodies, statuses and `Location` converted and answers pruned to the v3 schema.
- Ombi's spellings (capitals, trailing slashes, `PUT` with the id in the body) reach their routes, as on upstream's ASP.NET.
- `tests/api_sonarr_v3/`: the routes against Sonarr's v3 spec both ways, and Ombi's calls end to end.

## 2026-12-30: The README and guides say Sonarr's v3 is served

- `README.md` and `docs/install.md` list Sonarr's v3 at `/sonarr/api/v3` with the other APIs and drop the old "no Sonarr v3" limit; D2 and D98 note D232.

## 2026-12-30: Audit round 1, urgent fixes (D233)

- A v3 series update no longer switches the series to aired order; a series update keeps the type, new-item monitoring and season type it leaves out (owner's choice).
- Cleanup no longer offers download folders it doesn't own (a category without its own folder, the temp folder, jobs past a usenet client's history) and recycles leftovers instead of deleting them.
- The database password stays off pg_dump's command line, and backups over a socket URL work again; the first generated password is printed to the journal, not logged.

## 2026-12-30: Audit round 2, data integrity (D234)

- Cleanup no longer lists a download as never imported when its import records were lost but the history has it.
- A music refresh no longer deletes an album an import is giving a file; old import runs no longer take half-added series with them; an empty XEM answer no longer clears scene titles.
- The recycle bin and folder deletes and moves keep clear of the download clients' folders; manual file deletes wait for imports; a download client an indexer uses can't be deleted.

## 2026-12-30: Audit round 3, security (D235)

- Responses are no longer cacheable or sniffable unless they say so; an unreadable forwarded address no longer counts as local.
- Headphones' API key, Discord webhook URLs and webhook headers are masked; a masked secret is dropped when the provider's address changes; the calendar's feed links use the limited key.
- The add, import and Cleanup pages refuse other sites; the queue's back link stays on the site; Sonarr v3 buffers smaller requests.

## 2026-12-30: Audit round 4, performance (D236)

- Open pages no longer refetch their activity every few seconds when no command changed.
- The movie index and manual import read less; music lookups and `artist?mbId` read only the artists and albums they show; track file folder queries use an index.

## 2026-12-30: Audit round 5, the UI on desktop and mobile (D237)

- No page is wider than a phone's screen; the banner and toolbars take less room; touch targets are bigger; the drawer closes with a tap outside or Escape.
- Unmonitored rows stay readable; form labels name their controls; a new profile offers a cutoff; the calendar stacks named days on a phone.
- The series index has an A–Z bar when sorted by title.

## 2026-12-30: Ombi connects to Sonarr v3 (D238)

Sonarr v3's `system/status` reports `/sonarr` (after any `url_base`) as
its URL base, which Ombi's connection test compares with the base URL it
was given.

## 2026-12-30: Episode Numbering on the series Edit page (D239)

- The Edit page picks the display ordering (TMDB's aired order or an
  episode group) when a series has more than one.
- A displayed ordering other than the aired order is the user's choice:
  when orderings read a file name differently, it decides, so scans and
  imports link the file instead of leaving it ambiguous.

## 2026-12-30: Recheck keeps the listed size (D240)

Manual Import's Recheck showed 0 B for every row: the reprocess answer
has no size. The listed size now goes back with the row.

## 2026-12-30: Media info from ffprobe (D241)

When ffprobe is installed, imports, Manual Import and disk scans read the
video's resolution and the audio's languages, as Sonarr and Radarr do,
and keep the media info on the file's row. System > Status says whether
ffprobe was found. Without it nothing changes.

## 2026-12-30: Library Import's adds wait out a busy MusicBrainz (D242)

Confirmed albums failed as "Not added" when MusicBrainz was busy. Adding
now pauses and tries the same album again for up to about 55 minutes,
then leaves the rest queued, and `Retry-After` no longer shortens the
client's backoff.

## 2026-12-30: Scans move files an earlier numbering linked (D243)

After choosing an Episode Numbering, files matched before the change
stayed on the episodes the old numbering read them as. Changing the
numbering now scans the series, and a scan moves such files to the
episodes the chosen numbering reads their names as.

## 2026-12-30: Manual Import from the series page (D244)

Series pages had no Manual Import, though movies and music do. The
toolbar now opens one on the series' files: those left out are checked,
those already stored unchecked.

## 2026-12-30: Library Import's actions come back to the row (D245)

Confirm and the other album actions on Music > Library Import came back
at the top of the page. They now come back to the row above the album,
so the next one to review is in view.

## 2026-12-30: The aired order can be picked (D246)

Files the numberings read differently waited for Manual Import even
when the aired order was what the user wanted, and their rows there had
empty Episodes boxes. Episode Numbering now offers Not picked and the
aired order as a pick, which settles such files; Manual Import rows show
the aired order's reading and each numbering's.

## 2026-12-30: Library Import's album actions act in place (D247)

Confirm and the other album buttons on Music > Library Import reloaded
the page, which flashed and jumped. With script they now post in the
background and swap in the updated list; the bulk buttons still reload.

## 2026-12-30: An absolute number several episodes hold reads nothing (D248)

A series XEM numbers from 1 each season had its number-only files left
unmatched: the scene ordering read `- 01` as every season's first
episode. As upstream, such a number now reads nothing in that ordering.

## 2026-12-30: A group of specials alone doesn't compete in matching (D249)

A TMDB group holding only a show's OADs, numbered as its own season 1,
made `S01E01` to `S01E05` ambiguous. Such a group now reads releases only
when picked as the series' Episode Numbering.

## 2026-12-30: Simple buttons act in place (D250)

Monitor toggles and one-click commands reloaded the page, jumping to the
top and collapsing the series page's seasons. With script they now post
in the background and swap only the part they change (a header, a
season, an album type, the tasks or health list, or just the notice);
open seasons, unsent fields and the scroll position are kept. Without
script they post and reload as before.

## 2026-12-30: One import lists page for the three libraries (D251)

Settings > Import Lists showed only the shows' lists; the movies' and
the music's were on pages of their own. It now has a TV, a Movies and a
Music section, and the old pages forward to theirs. Settings > Import,
the database imports, is in the sidebar too.

## 2026-12-30: The movie index's Posters view (D252)

Movies has a View menu with Table and Posters, like the series index;
the choice is kept for the next visit.

## 2026-12-30: Episode-only file names in a season pack's folder (D253)

Files named only `E01.Title.mkv` inside a season pack's folder
(`Show.S03.2160p-GROUP`) read as that season's episodes instead of the
whole season, which the import refused.

## 2026-12-30: A file's episode title finds or questions its episode (D254)

Files on disk are also matched by the episode title in their name: one
read as the whole season is the episode its title names, and one whose
number and title name different episodes is left for Manual Import with
both shown. Titles the library spells otherwise change nothing. An audit
on a real library's file names found no regression from the matching
changes since D239; it fixed the title check's false alarms and the
season pack files' quality (D253).

## 2026-12-31: With no default reading, the one most orderings share (D255)

When neither the displayed nor the aired order reads a file, Manual
Import now shows the reading most episode groups agree on first, rather
than the first group's.

## 2026-12-31: A large cleanup runs in the background (D256)

Removing more than ten items from Activity > Cleanup now queues a
`CleanUpDownloads` command and shows its progress on the page, which
can be left; it goes on after a restart too.

## 2026-12-31: Issue forms

GitHub issue forms for bug reports, matching problems (exact file names,
the series' numbering, what it matched and what is right), download and
import problems, client apps and feature requests, each asking for
System > Status > About, the commit and the log, with a reminder to
strip keys, passkeys and passwords. Blank issues are off; setup
questions go to the guides.

## 2026-12-31: A season missing an episode moves onto its season pack (D257)

A new Media Management option grabs the season pack for a season that
lacks an episode the tracker merged into it, after a wait, once the
season's singles have seeded, or at once. The pack replaces the season's
files, and each single is removed from its client once it has seeded
its indexer's seed time plus a margin (7 days by default).

## 2026-12-31: Replace with Season Pack (D258)

A season's menu offers Replace with Season Pack: a page with each of the
season's downloads, its seed time against its goal plus the margin and
the shortest seed time so far, the packs that lose nothing against the
season's files, and the grab that moves the season onto the one picked.

## 2027-01-01: Episode titles in release names from a word's start (D259)

An episode titled "Rem" no longer matches "Remux" in a file name, which
had read a season's file as another season's episode over the ordering
the user picked.

## 2027-01-01: Audit round 1, season pack fill (D260)

Two reviewers read D257 and D258. Fixed: a pack single's goal (the
season pack seed time), a season grabbed again daily, extras and parts
taken as the season, repacks and languages lost, the import trusting the
grab's judgement, replacements stuck for ever, singles removed while a
file still comes from them or shared by a cross-seed, unbounded searches,
and the pack list's GET open to other sites.

## 2027-01-01: Audit round 2, background work and removal (D261)

The leftover scan no longer offers a folder holding a library; long
cleanups read the list again as they go; a read-only torrent blackhole
is never removed; "remove later at the seed goal" works with Remove
Completed off; rTorrent's missing finish time isn't seed time; Sonarr
v3 clients can remove queue items; a worker slot is kept for the
download poll.

## 2027-01-01: Audit round 3, matching and import (D262)

Episode titles decide between readings only where a name puts them, with
apostrophes dropped: tags and release groups no longer pass for titles.
Daily parts follow upstream. DownloadedEpisodesScan imports one file per
episode, the best first. A file delete reads its row again under the
disk lock. Manual Import refuses `..` paths.

## 2027-01-01: Audit round 4, security (D263)

Feeds that declare XML entities are refused; indexer feeds and NZBs have
size caps; Discover and the rename and retag previews refuse cross-site
navigation; the External sign-in docs say what TCP access lets in.

## 2027-01-01: Audit round 5, performance (D264)

The download poll waits at most 30 s for disk work; RSS syncs lock held
releases only after the feeds arrive; refreshes skip unchanged episode
and track rows; music grouping uses maps; movie adds read folders only;
history and leftovers indexes.

## 2027-01-01: Manual Import placements kept by scans (D265)

A file placed in Manual Import on episodes its name doesn't read as is
marked, and scans no longer move it back to another numbering's reading.

## 2027-01-01: Part titles naming no season (D266)

A season titled only "Part N" decides a part pack only when no other
season is titled as the same part.

## 2027-01-01: Rescan locks per item, RSS judging off the runtime (D267)

Rescans of every series or movie lock one folder at a time; RSS syncs
match and decide releases on the blocking pool and read the shared
settings once; the music import picker reads one slim query.

## 2027-01-01: XEM confirms the display ordering (D268)

A held file whose XEM scene numbering reads it as the displayed
numbering does is settled; XEM against the display decides nothing.
186 of the owner's held files are settled, none moved.

## 2027-01-01: Settings categories with a tab per library (D269)

Settings > Movies and Settings > Music are gone from the sidebar: Media
Management (All, Series, Movies, Music), Profiles, Quality, Custom
Formats and Import Lists show their libraries as tabs. The shared file
handling options are on the All tab, each library's own options on its
tab's Options page; the movies' certification country and the music's
tag writing are on Metadata.

## 2027-01-01: Settings tabs audit (D269)

A code review and a browser pass over every settings page. A refused
metadata save comes back on Metadata; a library's Options refused for a
shared setting names it and the All tab; old pointers and series-only
help texts updated.

## 2027-01-01: README features brought up to date

The README now lists season pack replacement (D257, D258), media info
from ffprobe (D241), the settings tabs (D269), episode titles checked
against file numbers (D254), background cleanups (D256) and in-place
buttons (D250), and says how picked numberings and XEM settle readings
(D246, D268).

## 2027-01-01: Music tags read by content, implausible years ignored (D270)

A user's report: Opus files named `.ogg` lost every tag (read by
extension as Vorbis) and a `0001-01-01` tag date showed as year 1 over
the folder's year. Tags are now read by content, and tag years outside
1860 to next year count as none.

## 2027-01-01: A movie folder's only file found without a year (D271)

A user's report: RescanMovie passed over a movie's only video file when
its name and folder carried no year, saying nothing. Such a file is now
the movie's, read by the folder's name or the movie's title and year; a
file a rescan refuses is logged and named in the command's message.
