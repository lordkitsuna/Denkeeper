# AGENTS.md: Denkeeper

## What this is
A GPLv3 rewrite of Sonarr in Rust, named Denkeeper (formerly sonarr-rs; D85),
sister project of Foxden. **Denkeeper** in prose, `denkeeper` for the program,
crates (`denkeeper-*`), files and `DENKEEPER_*` variables. Names that clients,
download clients or old installs rely on keep their old form (D85). Compatibility target: **Sonarr API v5**
(`/api/v5`, from Sonarr v5). Main differences from Sonarr: PostgreSQL 19 as the
only database, persistent and explicit state tracking (downloads, commands,
imports), a server-rendered web UI (axum, minimal JS), and deployment behind
nginx on a Unix socket with TCP HTTP/1.1 as the fallback. Pure Rust where
reasonably possible. Decisions and their reasons: `docs/DECISIONS.md`.

## Branches and commits
- Base branch: `main`. Since 2026-12-19 the owner has the primary agent
  commit each step straight to `main` and push it: no feature branches or
  PRs unless the owner asks for one. Run every check in "Build and test"
  (the database suites included) before each push; CI is disabled.
- Conventional-commit titles (`feat(api): ...`). Body says what and why.
- Each step's commit also updates `PROGRESS.md`, adds a `HISTORY.md` entry,
  records decisions in `docs/DECISIONS.md` and keeps this file's map current.
- Never force-push, never rewrite pushed history.
- Rust: latest stable only, never nightly or unstable features (D31).

## Build and test
Run from the repo root:
```
cargo fmt --all --check
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo test --workspace --locked
```
With no database around, prefix with `SQLX_OFFLINE=true` so the sqlx macros use
the committed `.sqlx/` query data. Clippy in CI also gets `--all-features`.
CI (`.github/workflows/ci.yml`) runs these, plus a `database` job.

Baseline (Sonarr import 11g): fmt clean, clippy 0 warnings, 316 tests
passed (9 adds zstd_frames 2, log_archive 2, log_files 4, config 1
unit), 0 failed. Database suites: denkeeper-db 35 (commands 15, downloads
4, library 13, profiles 3), denkeeper-metadata refresh 7, api_v5 40, ui 18,
sonarr_import 6 passed. The `zstd` program is used where installed (the log tests check
`zstdcat` compatibility and level-19 compression only then); likewise
`sqlite3` for the Sonarr import's reader tests. No test calls TMDB,
an indexer or a real download client: `tests/support` in denkeeper-metadata is
a fake TMDB, in denkeeper-download a fake Transmission and in denkeeper-indexers a
fake Newznab/Torznab server; `api_v5` includes all three by path.

Database suite: needs a PostgreSQL 19 server; never commit connection details.
Run them separately from the regular suite, never in parallel with it:
```
DATABASE_URL=postgres://... cargo test -p denkeeper-db --features db-tests --locked
DATABASE_URL=postgres://... cargo test -p denkeeper-server --features db-tests --test api_v5 --locked
DATABASE_URL=postgres://... cargo test -p denkeeper-server --features db-tests --test ui --locked
DATABASE_URL=postgres://... cargo test -p denkeeper-server --features db-tests --test sonarr_import --locked
DATABASE_URL=postgres://... cargo test -p denkeeper-server --features db-tests --test radarr_import --locked
DATABASE_URL=postgres://... cargo test -p denkeeper-server --features db-tests --test lidarr_import --locked
DATABASE_URL=postgres://... cargo test -p denkeeper-server --features db-tests --test api_v1 --locked
DATABASE_URL=postgres://... cargo test -p denkeeper-server --features db-tests --test dry_run --locked
DATABASE_URL=postgres://... cargo test -p denkeeper-metadata --features db-tests --test refresh --locked
```
Each `#[sqlx::test]` creates and drops its own database, so the role needs
`CREATEDB`. `api_v5`'s backup restore test runs PostgreSQL's own
`pg_dump`, `pg_restore` and `psql` from `PG_BIN` (default
`/usr/lib/postgresql/19/bin`; `PATH`'s may be an older major version) and
is skipped without them. In a cloud session, install `postgresql-19` from apt.postgresql.org
and start a throwaway cluster with `initdb -A trust` on a spare port.

After adding a migration, touch `crates/denkeeper-db/src/database.rs` so
the embedded migrator is rebuilt (G5). After changing any `sqlx::query!` /
`query_as!` or a migration, regenerate the
offline data against a migrated database and commit `.sqlx/`:
```
cargo install sqlx-cli --no-default-features --features rustls,postgres --locked
sqlx database create && sqlx migrate run --source crates/denkeeper-db/migrations
cargo sqlx prepare --workspace -- --all-targets --all-features
```

## Codebase map
- `crates/denkeeper-server/`: the `denkeeper` binary and its library.
  - `src/main.rs`: arguments (`--print-api-key`, `--reset-password`,
    `--import-sonarr`, `--import-radarr`, `--import-lidarr`), logging, runtime, SIGINT/SIGTERM.
  - `src/config.rs`: TOML file plus `DENKEEPER_*` environment overrides.
  - `src/config_file.rs`: the config file in use and rewriting it for
    `/settings/general` (D56).
  - `src/listen.rs`: Unix socket (stale-file handling, mode, `SocketFile` cleanup) and TCP binding.
  - `src/server.rs`: serves one router on every listener, graceful shutdown.
  - `src/app.rs`: the router, URL base handling.
  - `src/backup.rs`: backups, the optional `pg_dump`, the `Backup`
    command (D60); `src/backup_restore.rs`: restoring one, the dump at
    the next start before the migrations (D61).
  - `src/media_cover.rs`: series and movie posters and fanart kept under
    `MediaCover/` (D67; movies in `MediaCover/Movies/`, D147);
    `src/music_covers.rs`: artist images and album covers in
    `MediaCover/Artists/` and `MediaCover/Albums/` (D177).
  - `src/metadata_files/`: the Kodi (XBMC) / Emby consumer's NFOs and
    images in series folders (`kodi.rs` renders, `writer.rs` writes and
    tracks them in `extra_files`; D71), and the Roksbox, WDTV and Plex
    consumers' files (`other_consumers.rs`; D91); Radarr's movie
    consumers' files (`movie_kodi.rs` renders Kodi's NFO,
    `movie_consumers.rs` the four side by side and finds existing ones,
    `movie_writer.rs` writes and tracks them in `movie_extra_files`;
    D149, D150); Lidarr's music consumers' files
    (`music_consumers.rs`: names, texts, images, existing ones;
    `music_writer.rs` writes and tracks them in `music_extra_files`;
    D177).
  - `src/upstream_hash.rs`: upstream's `GetHashInt31` ids.
  - `src/auto_tagging/`: auto tagging (D122): `rules.rs` (upstream's
    conditions, validators, `GetTagChanges`; Radarr's for the movies'
    rules, D173; Lidarr's for the music's, D177), `apply.rs` (the rules
    on stored series and movies, after adds, refreshes and edits; on
    artists by their refresh), `countries.rs` (ISO
    3166-1 alpha-2 to alpha-3).
  - `src/lifecycle.rs`: the stop switch the API's shutdown and restart flip
    (D59).
  - `src/dry_run.rs`: dry run mode (D178): on for the process, the
    planned actions kept, `writes_allowed` for the file helpers;
    `src/write_sandbox.rs`: Landlock refusing writes outside the log
    and socket folders; `src/dry_run_supervisor.rs`: the unsandboxed
    supervisor and its sandboxed child.
  - `src/client_cache.rs`: download clients and indexers kept per id until
    their settings change (D48).
  - `src/media_settings.rs`: the media management settings over upstream's
    defaults (D54).
  - `src/outbound_proxy.rs`: the general settings' proxy put in use (D97).
  - `src/client_info.rs`: connection peer and trusted `X-Forwarded-*` → `ClientInfo`.
  - `src/ping.rs`: `GET`/`HEAD /ping`, database health cached 5 s.
  - `src/disk.rs`: path rules and root folder disk details (D17).
  - `src/naming.rs`: `CleanFileName` with upstream's defaults and the
    series-folder-as-root-folder check; `src/naming_inputs.rs`: stored
    series, episodes and quality titles as `denkeeper-organizer` inputs, and
    the series folder by the settings (D43).
  - `src/commands.rs`: built-in command registry (`MessagingCleanup`, `RefreshSeries`,
    `RefreshMonitoredDownloads`, `RssSync` (every library, D140, D177), the
    search commands (the movies' too),
    `ClearBlocklist`, `RescanSeries`, `ArchiveLogFiles`, `ArchiveHistory`,
    `ImportSonarr`, `ImportRadarr` (D176), `ImportLidarr` (D177,
    registered by `lidarr_import/lidarr_run.rs`), `RefreshArtist` and `RefreshAlbum` (D177,
    registered by `music_artists.rs`), `AlbumSearch`, `MissingAlbumSearch`,
    `CutoffUnmetAlbumSearch` and `ArtistSearch` (D177), `CheckHealth`, `ImportListSync`, `MoveSeries`,
    `RenameFiles` and `ManualImport` (every library; D151, D177),
    `DownloadedMoviesScan` (D151), `DownloadedAlbumsScan` and `RescanFolders` (D177),
    `RenameMovie` (D143), `RenameArtist`, `RetagFiles` and `RetagArtist` (D177), `RescanMovie`
    (D144), `MoveMovie` (D145), `MoveArtist` (D177), `RefreshCollections` (D157),
    `MovieVersionsSearch` and `SeriesVersionsSearch` (D186),
    `RemoveDeletedDownloads` (D188), `ProcessPendingReleases` (D192),
    `CleanUpRecycleBin`, `Backup`, `ManualImport`, `DownloadedEpisodesScan`,
    `ClearLog`).
  - `src/scheduler.rs`: pushes scheduled commands when due (`scheduled_tasks`).
  - `src/refresh_rules.rs`: which series and movies a scheduled refresh
    fetches (upstream's should-refresh rules; D156).
  - `src/movie_collections.rs`: collections kept as movies refresh,
    `RefreshCollections` (D157), monitored ones adding their movies
    (D158).
  - `src/movie_import_lists.rs`: the movie list sync (fetch, TMDB
    matching, adds, the clean library; D161), run by `ImportListSync`
    beside the shows' (`import_lists/list_sync.rs`).
  - `src/music_import_lists.rs`: the music list sync (fetch, MusicBrainz
    mapping, exclusions, artists added and monitoring; D177), run by
    `ImportListSync` beside the others.
  - `src/music_artists.rs`: adding an artist from MusicBrainz, adding
    an album (with its artist when new), `RefreshArtist` with Lidarr's
    should-refresh rule, `RefreshAlbum`, the add options after the
    first refresh (D177).
  - `src/movie_adding.rs`: adding a movie from TMDB with the add
    choices, shared by `POST /api/v3/movie`, the collection sync
    (D158) and the Radarr import (without a notice; D176).
  - `src/series_adding.rs`: adding a series from TMDB details with the
    add choices, shared by `POST /api/v5/series` and the list sync.
  - `src/import_lists/`: the import list sync (D47): `list_fetch.rs`
    (lists due, items stored, back-off), `list_sync.rs` (the
    `ImportListSync` handler: TMDB matching, exclusions, adds),
    `list_tags.rs` (tags on existing series, `sync` tag removal),
    `library_clean.rs` (the clean library levels).
  - `src/search/`: `series_version_search.rs` (a series' extra versions
    judged on its searches and RSS, `SeriesVersionsSearch`; D186),
    `release_search.rs` (criteria, dispatch, decisions by
    mode, interactive search, upstream's ordering), `series_judge.rs` (what
    a series brings to decisions), `profile_specs.rs` and `release_specs.rs`
    (the specifications; D24, D25), `process.rs` (grabbing approved
    releases), `rss_sync.rs`, `search_commands.rs` (episode, season,
    series and missing searches; D10), `indexer_health.rs` (back-off
    around indexer requests; D26), `release_cache.rs` (results kept 30 minutes),
    `grab.rs` (client choice, torrent or magnet, recording the grab; D23),
    `languages.rs` (upstream's language aggregation, releases and files;
    D27), `pending.rs` (the delay and pending releases; D38),
    `release_comparer.rs` (upstream's `ReleaseComparer` and
    `Blocklisted`, both libraries; D136).
  - `src/music_import/`: importing tracks (D177): `audio_tag.rs`
    (Lidarr's `AudioTag` read with `lofty`, TagLib's codec
    descriptions, the identification's track info),
    `fingerprint.rs` (a file's AcoustID fingerprint: `symphonia`
    decodes, `rusty-chromaprint` prints, as `fpcalc`),
    `audio_tag_write.rs` (Lidarr's `AudioTag.Write` and `Diff`, each
    format's own tag edited in place; removing all tags),
    `track_retag.rs` (Lidarr's `AudioTagService`: the tags a track file
    should carry, written by the setting after imports and refreshes;
    retag previews, `RetagFiles`, `RetagArtist`),
    `track_file_deletion.rs` (deleting track files and a deleted
    album's, folders left empty), `identification.rs` (files grouped and
    matched to a library release: Lidarr's `IdentificationService` and
    `CandidateService`, by AcoustID's recordings too), `music_import_decision.rs` (Lidarr's
    `ImportDecisionMaker` and its import specifications),
    `music_import_approved.rs` (Lidarr's `ImportApprovedTracks`:
    placing, upgrades, track files and their history),
    `music_import_download.rs` (finished music downloads imported:
    Lidarr's `CompletedDownloadService.Import` and `VerifyImport`),
    `downloaded_albums_scan.rs` (`DownloadedAlbumsScan`: Lidarr's
    `ProcessPath` for a folder or file), `track_naming.rs` (a track
    file's place by the naming settings, for imports and renames),
    `track_rename.rs` (Lidarr's `RenameTrackFileService`: previews,
    `RenameFiles` with an `artistId`, `RenameArtist`),
    `cue_split.rs` (a cue sheet image cut into FLAC tracks with
    `flacenc`, tagged from the sheet; D191), `cue_import.rs` (the
    images cut before a download's or scanned folder's import),
    `music_disk_scan.rs` (Lidarr's `DiskScanService`: `RescanFolders`),
    `music_manual_import.rs` (Lidarr's manual import: listing,
    reprocessing, `ManualImport` with an artist), `music_extras.rs`
    (Lidarr's lyric and other extra files: imported with a track,
    moved on renames, recycled with it, forgotten by scans).
  - `src/music_search/`: Lidarr's release decisions (D177):
    `music_specs.rs` (its specifications over an artist and albums),
    `music_decision.rs` (a release's decision, `DownloadDecisionComparer`),
    `music_release_search.rs` (an artist's judge from the library, the
    album and artist searches, the RSS feed's decisions),
    `music_grab.rs` (grabbing a music release, its history rows),
    `music_process.rs` (Lidarr's `ProcessDecisions`, pending releases),
    `music_search_commands.rs` (`AlbumSearch`, `MissingAlbumSearch`,
    `ArtistSearch`),
    `music_rss_sync.rs` (RSS sync for music).
  - `src/movie_search/`: Radarr's release decisions (D133):
    `movie_languages.rs` (`AggregateLanguages`), `movie_specs.rs` (the
    specifications without download state), `movie_decision.rs` (a
    decision per release, Radarr's ordering), `movie_release_search.rs`
    (a movie's judge from the library, its interactive search; D134),
    `movie_grab.rs` (grabbing a movie release; D135; its judge reads the
    movie's blocklist and history, D136), `movie_process.rs` (Radarr's
    `ProcessDecisions`, pending releases; D137), `movie_search_commands.rs`
    (`MoviesSearch`, D139; `MissingMoviesSearch`, D140;
    `CutoffUnmetMoviesSearch`, D141), `movie_version_search.rs`
    (extra versions judged on a movie's search and RSS results,
    `MovieVersionsSearch`; D186), `movie_rss_sync.rs`
    (RSS sync for movies; D140).
  - `src/downloads/`: `monitor.rs` (the `RefreshMonitoredDownloads` poll),
    `movie_poll.rs` (a movie client's poll; D138; its imports, D142),
    `music_poll.rs` (a music client's poll and its imports; D177), `music_failed.rs`
    (failing a music download; D177), `movie_failed.rs`
    (failing a movie download; D139),
    `failed.rs` (failing a download: blocklist, history, redownload; D26),
    `release_match.rs` (a title to series and episodes), `tracked_state.rs`
    (upstream's checks deciding a tracked download's state; D8, D22),
    `cleanup.rs` (the download folder cleanup list, D15; a deleted
    item's downloads removed by `RemoveDeletedDownloads`, D188), `stalled.rs`
    (stalled downloads failed after each poll; D187), `path_mappings.rs`
    (the stored remote path mappings for the clients; D41).
  - `src/notifications/`: `notice_builder.rs` (a `Notice` from the
    library, queued with upstream's rules; movies' too, to the movies'
    connections, D167; artists' to the music's, D177), `delivery.rs` (the outbox
    loop: send, retry, trim), `health_announce.rs` (health issues that
    start or end), `manual_interaction.rs` (blocked downloads, announced
    once; the movie clients' too); D37.
  - `src/health/health_checks.rs`: upstream's health checks over stored
    state, run on each `GET /api/v5/health` (D36); per library, with
    Radarr's own for `GET /api/v3/health` (D168) and Lidarr's for
    `GET /api/v1/health` (D177).
  - `src/import/`: `media_files.rs` (video and audio files of a folder, samples;
    a download's without its links, D181; a library's through linked
    folders, D182),
    `scene_name.rs` (upstream's scene name; D43), `series_folder.rs`
    (`MoveSeries`, `MoveMovie` and `MoveArtist`, D49, D145, D177;
    deleting a deleted series', movie's or artist's folder; `move_refused`
    keeps moves out of other folders, D181), `recycle_bin.rs` (the recycle bin and
    `CleanUpRecycleBin`; D54; listing, restoring and deleting its files, D191), `rename.rs` (rename
    previews and the rename commands; D44), `import_decision.rs` (upstream's import
    specifications per file), `transfer.rs` (hardlink or copy, move, via a
    `.partial~` name, named before the import's record commits; D180;
    a replaced file `SetAside` and recycled after the commit, D181), `import_download.rs` (importing `importPending`
    downloads with `download_files` outcomes, named by the naming
    settings; D8, D28, D43), `manual_import.rs` (manual import's listing,
    reprocessing, the `ManualImport` and `DownloadedEpisodesScan`
    commands; D62, D63, D68), `extra_files.rs` (subtitles and other extras
    with their episode; D69), `existing_extras.rs` (extras already in a
    series folder, after a scan; D87), `file_attributes.rs` (permissions,
    file dates, empty folders; D93), `rejected_files.rs` (dangerous,
    executable and user-rejected files, Fail Downloads; D95),
    `script_import.rs` (the import script and its output; D96),
    `movie_import_decision.rs` (Radarr's aggregation and import
    specifications per file; D142), `movie_import_download.rs`
    (importing finished movie downloads; D142), `movie_manual_import.rs`
    (listing, reprocessing, `ManualImport` for movies and
    `DownloadedMoviesScan`; D151), `movie_rename.rs`
    (renaming movie files; D143), `movie_disk_scan.rs` (`RescanMovie`;
    D144), `movie_extras.rs` (a movie file's subtitles and other
    extras, and the consumers' files found by a scan; D146, D150), `source_folder.rs` (deleting a
    download folder once only samples are left, D89; a music one once no
    audio is, D177), `disk_scan.rs`
    (`RescanSeries`: files added and removed), `episode_version_files.rs`
    (a series version's files deleted, a found file's version; D186).
  - `src/ui/`: the web UI (D29): `ui_router.rs` (routes and which need a
    viewer), `ui_access.rs` (sessions, local addresses and allowed hosts,
    external sign-in through a trusted proxy, same-origin POSTs, cookies; D180), `credentials.rs` (argon2id, session tokens,
    the first account, password reset), `login_lockout.rs`,
    `sign_in_pages.rs` (`/login`, `/logout`), `page_frame.rs` (layout data,
    sidebar, rendering with security headers), `assets.rs` (compiled-in
    static files), `api_client.rs` (the API v5 router in process, D30),
    `series_summary.rs` (series fields the pages read, lookup by slug),
    `series_index_page.rs` with `series_index_options.rs` (views, filters, sorting, columns; D109, D111) and `series_custom_filter.rs` (custom filters applied; D110; OR groups, D189), `series_select_pages.rs` (select mode's actions; D116), `series_filter_pages.rs` (the filter builder; D110; the movies' too, D189), `series_details_page.rs` (details, files,
    folding seasons, links, monitor toggles, refresh and search buttons; D112),
    `episode_details_page.rs` (episode details, Delete File, series
    history; D113), `interactive_search_page.rs` (interactive search and
    grabbing; D114; a movie or series version's, D186; blocklisting a
    result, D191), `series_edit_page.rs` (edit,
    delete), `add_series_page.rs` (lookup and add), `add_import_page.rs` (Library
    Import; D66), `music_pages.rs` (Music: index, Add New (artists and
    albums), the artist's and album's pages with their searches, edit, delete, Settings > Music; D177, D183),
    `music_organize_page.rs` (the artist's Preview Rename and Preview
    Retag; D177),
    `music_profile_pages.rs` (Settings > Music's metadata profiles;
    D177), `movie_pages.rs` (Movies: index with sorting, filters and custom filters (D189), details, add, edit,
    delete, Settings > Movies; D102; the movie's file and commands,
    D152), `movie_select_pages.rs` (the Movies list's select mode; D185;
    Rename Files with its preview, D191),
    `movie_version_pages.rs` (a movie's extra versions on its page; D186),
    `series_version_pages.rs` (a series' on its; D186), `movie_import_page.rs` (Movies > Manual Import; D152),
    `movie_naming_page.rs` (Settings > Movies > Naming; D152),
    `music_naming_page.rs` (Settings > Music > Naming; D177),
    `music_import_page.rs` (Music > Manual Import; D177),
    `movie_collection_page.rs` (Movies > Collections; D158),
    `movie_discover_page.rs` (Movies > Discover; D164),
    `music_list_pages.rs` (Settings > Music > Import Lists' exclusions;
    the lists themselves through `provider_pages.rs`; D177),
    `movie_list_pages.rs` (Settings > Movies > Import Lists' options and
    exclusions; the lists themselves through `provider_pages.rs`; D163),
    `activity_pages.rs`
    (queue with sorting and bulk actions, D118; history with filters,
    details and Mark as Failed, blocklist with bulk removal, D119), `live_events.rs` (`sonarr_ui`
    notifications to `GET /events`), `wanted_pages.rs` (missing, cutoff
    unmet; sorting and selected episodes, D120), `movie_wanted_pages.rs`
    (the movies' Wanted lists; D175), `music_wanted_pages.rs` (the
    music's; D177), `manual_import_page.rs` (Wanted > Manual Import; D64), `settings_pages.rs` (settings index, media management root
    folders, general: sign-in, account, API key), `provider_pages.rs`
    (indexers, download clients, connections, import lists and metadata (D72), forms from field lists;
    one entry per linked provider, a checkbox per library, D132; the
    music's too, D177),
    `profile_pages.rs` (quality profiles, quality titles; the shows',
    the movies' or the music's by `Library`, D103, D177),
    `delay_profile_pages.rs` (delay profiles with tags; D38),
    `release_profile_pages.rs` (release profiles; D40; both also the
    movies' by `Library`, D105),
    `remote_path_pages.rs` (remote path mappings; D41), `exclusion_pages.rs`
    (import list exclusions; D46), `list_sync_pages.rs` (the list sync
    options and Sync Now; D47), `options_pages.rs` (the indexer, download
    client and media management options and the UI page; D92), `naming_form.rs`
    (the Episode Naming section; D42), `series_organize_page.rs` (Organize;
    D44),
    `custom_format_pages.rs` (formats and their conditions; the shows',
    the movies' or the music's by `Library`, D104, D177),
    `import_page.rs` (Settings > Import from Sonarr, D35; from
    Radarr at `/settings/movies/import`, D176; from Lidarr at
    `/settings/music/import`, D177),
    `cleanup_page.rs` (Activity > Cleanup: pick, confirm, remove; D15),
    `dry_run_page.rs` (System > Dry Run and Settings > General's switch;
    D178),
    `field_form.rs` (controls from API field lists and reading them back,
    shared by provider and condition forms), `system_pages.rs` (status
    with every library's health and hiding issues, D190; tasks, paused or
    cancelled, D191; log files), `calendar_page.rs` (the calendar's views; D117; movies, D175; albums, D177), `events_page.rs` (System > Events; D124),
    `tag_settings_page.rs` (Settings > Tags; D121), `auto_tag_pages.rs`
    (its Auto Tagging rules and their form; D123; the movies', D174;
    the music's, D177), `backup_page.rs` (System > Backup; D60),
    `recycle_bin_page.rs` (System > Recycle Bin; D191),
    `appearance.rs` (the UI settings' theme, header colour and
    colour-impaired mode on every page; D125),
    `other_pages.rs`
    (home, not-built pages, 404).
  - `templates/`: askama templates (`base.html` is the layout); `static/`:
    the stylesheet (Foxden's Ember tokens, D86, light and dark, D125),
    script and logo.
  - `src/logs/`: log files and `archive.log.zst` (D33): `zstd_frames.rs`,
    `log_archive.rs`, `log_files.rs` (list, read, `ArchiveLogFiles`);
    `database_log.rs`, the database log's `tracing` layer and writer (D124).
  - `src/sonarr_import/`: importing a Sonarr database (D35):
    `sqlite_reader.rs` (the `sqlite3` program, read-only, JSON rows),
    `sonarr_model.rs` (Sonarr's tables typed, its encodings decoded),
    `import_plan.rs` (the plan: create, update or skip per item, and its
    report), `dry_run.rs` (reading, TMDB ids from TVDB ids, what
    Denkeeper has), `apply_settings.rs` (tags, root folders, titles,
    formats, profiles; `IdMap`, `ImportLog`), `episode_match.rs` (Sonarr's
    episodes to ours), `apply_library.rs` (series added and refreshed,
    monitoring, files), `apply_providers.rs` (indexers, download
    clients and connections, validated as the API saves them), `import_run.rs` (a whole
    import and its report; `--import-sonarr`), `test_fixture.rs` (the owner's v4 schema,
    `tests/fixtures/sonarr-v4-schema.sql`, with sample rows).
  - `src/radarr_import/`: importing a Radarr database into the movies'
    library (D176), on the Sonarr import's reader and plan items:
    `radarr_model.rs` (Radarr's tables typed), `radarr_plan.rs` (the
    plan and its report), `radarr_run.rs` (a whole import:
    `--import-radarr`, `ImportRadarr`; the settings applied),
    `radarr_library.rs` (movies from TMDB with their files and dates,
    collections, exclusions), `radarr_providers.rs` (indexers, download
    clients, connections, path mappings, linked as the API links;
    import lists, metadata consumers, auto tagging rules),
    `test_fixture.rs` (Radarr's schema at migration 236,
    `tests/fixtures/radarr-schema.sql`, with made-up rows).
  - `src/lidarr_import/`: importing a Lidarr database into the music
    library (D177, 19l), on the same reader and plan items:
    `lidarr_model.rs` (Lidarr's tables typed), `lidarr_plan.rs` (the
    plan and its report), `lidarr_run.rs` (a whole import:
    `--import-lidarr`, `ImportLidarr`; the settings applied), `lidarr_library.rs`
    (artists added from MusicBrainz and refreshed, their albums'
    monitoring and track files, exclusions), `lidarr_providers.rs`
    (indexers, download clients, connections, path mappings, import
    lists, metadata consumers, auto tagging), `test_fixture.rs`
    (Lidarr's schema at migration 81 derived from its migrations,
    `tests/fixtures/lidarr-schema.sql`, with made-up rows).
  - `src/app_state.rs`: `AppState` (health check, `ApiState`, `UiState`).
  - `src/api/`: `/api` routes: `router.rs` (route table, key check),
    `api_key.rs`, `api_error.rs` (Sonarr error shapes), `query.rs` (ASP.NET-style
    query strings), `command_routes.rs`, `series_routes.rs` (incl. lookup), `series_add.rs` (add, import, delete; D18, D65),
    `series_edit.rs` (series, season and episode PUTs; D19),
    `series_editor_routes.rs` (bulk edit and delete; D52),
    `season_pass_routes.rs` (`/seasonpass`; D115),
    `root_folder_routes.rs`, `parse_routes.rs` (`/api/v5/parse`, D21),
    `episode_routes.rs`, `episode_file_routes.rs` (D50), `provider_routes.rs` (generic provider routes, v5 and Radarr's v3) with
    `download_client_provider.rs`, `indexer_provider.rs` and
    `connection_provider.rs` (D37), `metadata_provider.rs` (D70; Radarr's `/api/v3/metadata`, D148;
    Lidarr's `/api/v1/metadata`, D177); the
    indexers, download clients and connections also as Radarr's
    `/api/v3/indexer`, `/api/v3/downloadclient` and `/api/v3/notification`
    (D129, D130, D131); all three also as Lidarr's `/api/v1/indexer`,
    `/api/v1/downloadclient` and `/api/v1/notification` (D177),
    `queue_routes.rs`,
    `release_routes.rs` (search and grab), `release_push.rs` (D76), `history_routes.rs`,
    `quality_routes.rs` (quality definitions and profiles),
    `delay_profile_routes.rs` (D38), `calendar_feed.rs` with `ical.rs`
    (`/feed/v5/calendar/sonarr.ics`; D75), `release_profile_routes.rs` (D40),
    `remote_path_mapping_routes.rs` (D41), `naming_routes.rs` (naming
    settings and examples; D42), `rename_routes.rs` (rename previews;
    D44), `import_list_provider.rs` (import lists as providers; D45),
    `import_list_exclusion_routes.rs` (D46),
    `import_list_settings_routes.rs` (`/api/v5/settings/importlist`; D47),
    `client_settings_routes.rs` (`/settings/indexer`, `/settings/downloadclient`; D53;
    Radarr's `/api/v3/config/indexer`, D134),
    `media_management_routes.rs` (`/settings/mediamanagement`; D54),
    `ui_settings_routes.rs` (`/settings/ui`; D55),
    `general_settings_routes.rs` (`/settings/general`; D56),
    `filesystem_routes.rs` (`/diskspace`, `/filesystem`; D57; Lidarr's
    audio `mediafiles`, D177),
    `language_routes.rs` (`/language`; D58; Radarr's languages and
    indexer flags, D170; Lidarr's languages, D177),
    `manual_import_routes.rs` (`/manualimport`; D62),
    `media_cover_routes.rs` (`/mediacover`; D67; Radarr's, D147;
    Lidarr's artist and album ones, D177),
    `backup_routes.rs` (`/system/backup`, restore; D60, D61),
    `custom_filter_routes.rs` (`/customfilter`; D110; Radarr's, D172),
    `auto_tagging_routes.rs` (`/autotagging`; D122; Radarr's, D173;
    Lidarr's, D177),
    `tag_routes.rs` (tags and their
    usage),
    `blocklist_routes.rs`, `custom_format_routes.rs`, `format_scores.rs`
    (formats and scores for history and queue resources),
    `movie_routes.rs` and `radarr_routes.rs` (Radarr's `/api/v3`: movies,
    status, root folders, tags, qualities; D101),
    `artist_editor_routes.rs` (Lidarr's `/api/v1/artist/editor`; D177),
    `album_studio_routes.rs` (Lidarr's `/api/v1/albumstudio`; D177),
    `lidarr_routes.rs` (Lidarr's `/api/v1`: status, commands, tags, music
    root folders, qualities, metadata profiles; D177),
    `music_profile_routes.rs` (editing them; D177),
    `music_calendar_routes.rs` (Lidarr's `/api/v1/calendar` and
    `/feed/v1/calendar/lidarr.ics`; D177),
    `music_parse_routes.rs` (Lidarr's `/api/v1/parse`; D177),
    `music_settings_routes.rs` (Lidarr's `/api/v1/config/host`, `ui`,
    `mediamanagement` and `metadataprovider`; D177),
    `music_release_profile_routes.rs` (Lidarr's `/api/v1/releaseprofile`;
    D177; its delay profiles are `delay_profile_routes.rs`'), `artist_routes.rs`
    (Lidarr's `/api/v1/artist`; D177), `music_release_routes.rs` (its
    `/api/v1/release`: search and grab; D177), `music_release_push.rs`
    (its `/api/v1/release/push`; D177), `music_history_routes.rs`
    (its `/api/v1/history` and `/api/v1/blocklist`; D177),
    `music_queue_routes.rs` (its `/api/v1/queue`: reads, removal, held
    releases' grabs; D177), `album_routes.rs` (its
    `/api/v1/album` (adding one too), `/api/v1/track` and
    `/api/v1/search`; D177),
    `track_file_routes.rs` (its `/api/v1/trackfile`; D177),
    `music_naming_routes.rs` (its `/api/v1/config/naming`; D177),
    `music_wanted_routes.rs` (its `/api/v1/wanted/missing` and
    `/cutoff`; D177), `music_rename_routes.rs` (its `/api/v1/rename`;
    D177), `music_retag_routes.rs` (its `/api/v1/retag`;
    D177), `music_manual_import_routes.rs` (its `/api/v1/manualimport`;
    D177),
    `movie_release_routes.rs` (Radarr's `/api/v3/release`: search and
    grab; D134, D135), `movie_release_push.rs` (Radarr's push; D137),
    `movie_queue_routes.rs` (Radarr's queue; D138; removal and grabs,
    D139), `movie_file_routes.rs` (Radarr's `/api/v3/moviefile`; D141),
    `movie_manual_import_routes.rs` (Radarr's `/api/v3/manualimport`;
    D151), `movie_editor_routes.rs` (Radarr's `/api/v3/movie/editor`;
    D153), `movie_calendar_routes.rs` (Radarr's calendar, its iCal
    feed and Wanted; D154), `movie_title_routes.rs` (Radarr's
    `/api/v3/alttitle` and `/api/v3/config/metadata`; D155),
    `movie_collection_routes.rs` (Radarr's `/api/v3/collection`; D157),
    `movie_exclusion_routes.rs` (Radarr's `/api/v3/exclusions`; D159),
    `music_exclusion_routes.rs` (Lidarr's `/api/v1/importlistexclusion`;
    D177),
    `music_import_list_provider.rs` (Lidarr's `/api/v1/importlist`; D177),
    `movie_import_list_provider.rs` (Radarr's `/api/v3/importlist`) and
    `movie_list_config_routes.rs` (`/api/v3/config/importlist`; D160),
    `movie_discover_routes.rs` (`/api/v3/importlist/movie`; D162),
    `movie_naming_routes.rs` (Radarr's `/api/v3/config/naming`; D141),
    `movie_settings_routes.rs` (Radarr's `/api/v3/config/host`, `ui`
    and `mediamanagement` over the shared settings; D171),
    `movie_parse_routes.rs` (Radarr's `/api/v3/parse`; D172),
    `movie_rename_routes.rs` (Radarr's `/api/v3/rename`; D143),
    `movie_extra_file_routes.rs` (Radarr's `/api/v3/extrafile`; D146),
    `movie_credit_routes.rs` (Radarr's `/api/v3/credit`; D147),
    `movie_history_routes.rs` and
    `movie_blocklist_routes.rs` (Radarr's history and blocklist; D136),
    `movie_release_profile_routes.rs` (Radarr's release profiles; the
    custom format and delay profile routes serve both libraries; D104,
    D105),
    `wanted_routes.rs` (missing and cutoff unmet), `system_routes.rs`
    (status, tasks, restart, shutdown; D32, D59; also Radarr's, D169),
    `health_routes.rs` (D36;
    Radarr's, D168; Lidarr's, D177), `calendar_routes.rs` (the feeds' day counts bounded by
    `calendar_feed::feed_window`, D182), `log_routes.rs` (the
    database log, D124; log files, archived days included; D33).
  - `tests/listeners.rs`: end-to-end over a real socket and TCP port.
  - `tests/ui.rs`: the UI against PostgreSQL (`db-tests`): sign-in,
    lockout, access rules, pages; series added, viewed, edited and
    deleted through the pages with the fake TMDB; wanted and settings
    pages.
  - `tests/sonarr_import.rs`: the Sonarr import against PostgreSQL and
    the fake TMDB (`db-tests`; needs `sqlite3`); `tests/radarr_import.rs`
    the same for the Radarr import (D176), `tests/lidarr_import.rs` for
    the Lidarr import (D177).
  - `tests/dry_run.rs`: dry run mode (D178), its own binary since the
    mode is on for the whole process.
  - `tests/db_bench.rs`: query budgets on a seeded database (`db-bench`
    feature, opt-in; `tools/db-perf/run.sh`, `docs/db-performance.md`).
  - `tests/api_v5.rs`: API against PostgreSQL, responses checked against the
    spec (`db-tests` feature); its `ROUTES` list must name every served route.
    `tests/api_v3.rs`: the same for Radarr's `/api/v3` (D101);
    `tests/api_v1.rs` for Lidarr's `/api/v1` (D177).
- `crates/denkeeper-api/`: API v5 resources and JSON rules.
  - `openapi/v5.json`: Sonarr's spec, vendored (see `openapi/README.md`);
    `openapi/radarr-v3.json`: Radarr's (D101); `openapi/lidarr-v1.json`:
    Lidarr's (D177). `src/movie_resource.rs`:
    the movie resources; `src/movie_history_resource.rs`: Radarr's
    history and blocklist resources (D136); `src/movie_queue_resource.rs`:
    Radarr's queue resource (D138); `src/movie_file_resource.rs`: Radarr's
    movie file and naming resources (D141).
  - `src/case_insensitive.rs`: case-insensitive JSON input, as Sonarr's STJson.
  - `src/command_resource.rs`, `error_model.rs`, `validation_failure.rs`,
    `api_info_resource.rs`, `series_resource.rs`, `episode_resource.rs`,
    `root_folder_resource.rs`, `parse_resource.rs`, `provider_resource.rs`
    (with field lists), `queue_resource.rs`, `paging_resource.rs`,
    `release_resource.rs`, `history_resource.rs`, `system_resource.rs`, `health_resource.rs`, `quality_profile_resource.rs`, `blocklist_resource.rs`, `custom_format_resource.rs`: resources; `series_request.rs`, `episode_request.rs`:
    request bodies.
- `crates/denkeeper-metadata/`: metadata providers (D13).
  - `src/tmdb/tmdb_client.rs`: TMDB v3 client (pacing, bounded retries,
    errors without the key); `src/tmdb/models.rs`: the response fields used.
  - `src/lookup.rs`: `lookup_series` (search terms and id prefixes, D16).
  - `src/refresh.rs`: `refresh_series`: fetch everything, then one
    transaction (metadata, external ids, episodes, aired + episode-group orderings).
  - `src/movie_metadata.rs`: movies from TMDB (upstream Radarr's
    `MapMovie`), `lookup_movies`, `refresh_movie` (D99).
  - `src/movie_collection.rs`: collections from TMDB (Radarr's
    `MapCollection`; D157).
  - `src/musicbrainz/`: MusicBrainz's web service (D177):
    `mb_client.rs` (one request a second, the User-Agent, retries),
    `mb_models.rs` (its JSON); `src/music_metadata.rs`: artists with
    their wanted albums, releases and tracks, and artist search, as
    Lidarr's `SkyHookProxy` maps them; `src/music_refresh.rs`:
    `refresh_artist` (Lidarr's refresh services, one transaction; albums
    added by hand or with files kept) and `refresh_album`;
    `src/acoustid.rs`: AcoustID's lookup with the user's key (19k);
    `tests/acoustid.rs` against a fake;
    `src/cover_art.rs`: the Cover Art Archive's album covers and
    fanart.tv's artist images (with the user's key).
  - `src/xem/`: TheXEM client, `scene_entries` (upstream's mapping and
    extrapolation, pure) and `update_scene_numbering` (the scene ordering,
    run after each refresh; D77).
  - `tests/support/`: fake TMDB server (also serves as a fake XEM) and
    `music_brainz.rs`, a fake MusicBrainz; `tests/refresh.rs`,
    `tests/movies.rs` and `tests/music_refresh.rs` (`db-tests`);
    `tests/musicbrainz.rs`.
- `crates/denkeeper-parser/`: release and file name parsing, ported from
  upstream (D20). Pure functions, no I/O.
  - `src/upstream_regex.rs`: upstream's .NET patterns on fancy-regex, with
    capture history, duplicate names, .NET numbering and extended mode.
  - `src/quality.rs`, `src/language.rs`: upstream's quality and language
    tables; `src/movie_quality.rs`: Radarr's qualities (D100);
    `src/movie_language.rs`: Radarr's languages and ISO table (D126);
    `src/quality_parser.rs`, `src/language_parser.rs`: the parsers;
    `src/movie_language_parser.rs`: Radarr's language parser (D126);
    `src/music_quality.rs`: Lidarr's qualities (D177);
    `src/music_quality_parser.rs`: Lidarr's quality parser and audio
    extensions; `src/music_title_parser.rs`: Lidarr's album, track and
    release group parser;
    `src/music_title.rs`: Lidarr's `CleanArtistName` and `NormalizeTitle`;
    `src/cue_sheet.rs`: cue sheets read for their tracks (D191);
    `src/movie_quality_parser.rs`: Radarr's quality parser (D106);
    `src/movie_title_parser.rs`: Radarr's title parser, clean titles,
    slugs, scene names; `src/movie_release_group_parser.rs`;
    `src/parsed_movie_info.rs` (D107).
  - `src/title_parser.rs`: `parse_title`, `parse_path` and friends;
    `src/parsed_episode_info.rs`: what they return; `src/release_group_parser.rs`.
  - `src/patterns.rs`: upstream's parser patterns, generated by
    `tools/generate_patterns.py` (don't edit by hand); `src/text.rs`: .NET
    string behaviours (UTF-16 indices, Unicode digits, diacritics).
  - `examples/smoke.rs`: prints what the parser reads from its arguments.
  - `corpus/`: upstream's test cases as JSON (`convert.py` re-converts them;
    Radarr's under `corpus/radarr/`, Lidarr's under `corpus/lidarr/`),
    `DIFFERENCES.md` lists any case that doesn't run and why.
  - `tests/`: one file per upstream fixture; `tests/corpus/mod.rs` runs a
    fixture and lists every failing case.
- `crates/denkeeper-matching/`: from a parsed release to a series and episodes
  (D14, D21). Pure functions over data the caller loads.
  - `src/library.rs`: the data matching reads (identities, episodes,
    orderings with seasons and entries).
  - `src/find_series.rs`: upstream's series finding; `src/episode_match.rs`:
    readings per ordering and the choice between them; `src/season_parts.rs`.
  - `src/find_movie.rs`: Radarr's movie finding (`Map`, `GetMovie`,
    `FindByTitle`; D128).
  - `tests/matching.rs`: scenarios on small fictional libraries;
    `tests/movie_matching.rs`: Radarr's movie matching fixtures.
  - `src/find_music.rs`: Lidarr's parsing service (`GetArtist`, `Map`,
    `GetAlbums`), its artist and album finders and `AlbumYearMatcher`
    (D177); `src/fuzzy.rs`: Levenshtein, `FuzzyMatch` and Bitap's
    `FuzzyContains`; `tests/music_matching.rs`: their fixtures.
  - `src/iso_countries.rs`: Lidarr's `IsoCountries` and `Find`.
  - `src/munkres.rs`: the Munkres assignment (Lidarr's, MIT notice
    kept); `src/music_distance.rs`: Lidarr's identification distances
    and `MapReleaseTracks`, `GetBestRelease` (D177);
    `tests/music_identification.rs`:
    their fixtures; `src/music_grouping.rs`: Lidarr's
    `TrackGroupingService`, with `tests/music_grouping.rs`;
    `src/music_filename.rs`: its `AggregateFilenameInfo`, with
    `tests/music_filename.rs`.
- `crates/denkeeper-profiles/`: quality definitions and profiles (D24):
  `src/quality_definition.rs` (upstream's defaults), `src/quality_profile.rs`
  (model, index, comparer, default profiles; jsonb shape),
  `src/movie_profiles.rs` (Radarr's definitions and default profiles;
  D100), `src/music_profiles.rs` (Lidarr's definitions, default quality
  and metadata profiles, album types and release statuses; D177; the
  shared quality shape of its qualities and profiles),
  `src/music_upgradable.rs` (Lidarr's `UpgradableSpecification` over
  several files' qualities), `src/profile_validation.rs`, `src/upgradable.rs`
  (`UpgradableSpecification`), `src/custom_format.rs` (conditions,
  matching, stored shape, presets; D27), `src/release_profile.rs` (term
  matching and the release profile rules; D40).
- `crates/denkeeper-organizer/`: naming (D42): `src/naming_config.rs`
  (settings and their enums), `src/file_name_builder.rs` (upstream's
  `FileNameBuilder`), `src/title_forms.rs` (title forms and name
  cleaning), `src/token_match.rs` (the token table),
  `src/file_name_sample.rs` and `src/file_name_validation.rs` (samples and
  validation), `src/naming_input.rs` (what names are built from),
  `src/movie_file_name_builder.rs` (Radarr's builder, samples and format
  rules; D141), `src/track_file_name_builder.rs` (Lidarr's track names,
  artist folders, samples and format rules; D177), `src/versions.rs`
  (extra versions' names in file names; D186);
  `tests/movie_naming.rs` (Radarr's naming fixtures).
- `crates/denkeeper-importlists/`: import lists (D45):
  `src/implementation.rs` (what `schema` lists), `src/import_list.rs`
  (the list enum: fetch, test, actions), `src/sonarr_list.rs`,
  `src/custom_list.rs`, `src/plex_rss_list.rs`, `src/list_http.rs`,
  `src/import_list_item.rs` (what a list gives); Radarr's lists (D160):
  `src/radarr_list.rs`, `src/movie_feed_lists.rs` (Custom Lists,
  StevenLu, RSS List, Plex Watchlist RSS), `src/movie_import_list.rs`,
  `src/movie_list_item.rs`, `src/tmdb_lists.rs` (the TMDb lists'
  settings, requests and parsing, read through the server's TMDB
  client; D165); Lidarr's lists (D177): `src/music_lists.rs` (Lidarr,
  Custom, Headphones, Last.fm User and Tag, MusicBrainz Series),
  `src/music_import_list.rs`, `src/music_list_item.rs`;
  `tests/lists.rs`, `tests/movie_lists.rs` and `tests/music_lists.rs`
  against fake servers.
- `crates/denkeeper-http/`: outbound HTTP settings every client shares:
  `src/outbound_proxy.rs` (the proxy in use, bypass rules; D97);
  `tests/proxied.rs` (fake HTTP and SOCKS5 proxies).
- `crates/denkeeper-provider/`: provider settings as upstream's field lists
  (`FieldDefinition`, masking, `read_fields`), shared by download clients and
  indexers; `src/settings_rules.rs` (upstream's host and URL base rules).
- `crates/denkeeper-download/`: download clients (D22). `src/download_client.rs`
  (the client enum), `src/implementation.rs` (what `schema` lists),
  `src/transmission/` (RPC, settings and validator, item mapping),
  `src/qbittorrent/` (Web API v2, settings and validator, item mapping;
  D39), `src/sabnzbd/` (JSON API, settings and validator, item mapping;
  D39), `src/nzbget/` (JSON-RPC, settings and validator, item mapping;
  D39), `src/movie_settings.rs` (Radarr's names for the clients'
  settings; D130), `src/music_settings.rs` (Lidarr's; D177),
  `src/deluge/` (web JSON RPC, settings and validator, item
  mapping; D80), `src/rtorrent/` (XML-RPC, settings and validator, item
  mapping; D81), `src/blackhole/` (torrent and usenet blackholes, the
  watch folder scan; D82), `src/nzb_fetch.rs` (fetching and checking NZBs),
  `src/remote_path.rs` (remote path mappings; D41),
  `src/torrent_info.rs` (info hashes, file names), `src/torrent_fetch.rs`;
  `tests/support/` is the fake Transmission, `tests/qbittorrent.rs`,
  `tests/sabnzbd.rs`, `tests/nzbget.rs`, `tests/deluge.rs` and
  `tests/rtorrent.rs` have their own fakes.
- `crates/denkeeper-notifications/`: connections (D37). `src/implementation.rs`
  (what `schema` lists, supported events), `src/discord.rs`,
  `src/telegram.rs` (D83), `src/media_browser.rs` (Emby / Jellyfin,
  D84), `src/webhook.rs` (fields, validators,
  payloads, sending), `src/upstream_message.rs` (upstream's plain titles
  and `GetMessage` lines),
  `src/discord_movie_messages.rs` (Radarr's embeds; D166),
  `src/music_messages.rs` (Lidarr's titles, lines and Webhook payloads;
  D177), `src/discord_music_messages.rs` (Lidarr's embeds; D177),
  `src/connection.rs` (test and send), `src/events.rs` (Sonarr's and
  Radarr's), `src/movie_connections.rs` (Radarr's fields and validators;
  D131), `src/music_connections.rs` (Lidarr's; D177), `src/notice.rs`
  (what a message says, stored in the outbox), `src/discord_messages.rs`
  and `src/webhook_messages.rs` (upstream's embeds and payloads per
  event); `tests/support/`
  is a fake webhook receiver.
- `crates/denkeeper-indexers/`: Newznab and Torznab (D23). `src/request_generator.rs`
  (search and feed URLs), `src/rss_parser.rs` (feeds), `src/newznab_capabilities.rs`,
  `src/newznab_settings.rs` (fields, validators; Sonarr's and Radarr's,
  the settings linked copies share; D129), `src/newznab_indexer.rs`
  (fetching, paging, test; RSS paged back to the last release seen,
  failures remembered per run; D192), `src/rss_mark.rs` (that mark),
  `src/cleanse_message.rs` (keys and tracker URLs out of errors; D192),
  `src/search_criteria.rs` (Lidarr's `MusicSearchCriteria` too; D177); `tests/fixtures/` holds
  upstream's feed files, `tests/support/` the fake indexer.
- `crates/denkeeper-db/`: PostgreSQL access.
  - `src/database.rs`: `Database::connect` (retry, version gate, migrations;
    `connect_then` runs a step before the migrations).
  - `src/secret.rs`: `Secret`, a string kept out of logs.
  - `src/host_settings.rs`: the API key row (D11), the dry run choice
    (D178); `src/planned_action.rs`: what dry run mode planned; `src/naming_settings.rs`:
    the naming settings row (D42); `src/client_settings.rs`: the indexer and download
    client settings rows (D53); `src/custom_filter.rs`: saved filters
    (D110); `src/auth.rs`: UI
    accounts, sessions and sign-in settings (D29).
  - `src/library/`: tags (`tag.rs`), auto tagging rules (`auto_tag.rs`, D122), series, episodes (content without numbers; the
    `display_*`, `episode_file_id` and `episode_file_quality_id` columns
    are trigger-kept copies, migrations 19 and 22; `season_statistics` and `ordering_statistics` are
    trigger-kept too, migration 21), orderings and their entries, episode files and coverage,
    extra files (`extra_file.rs`, D69)
    (D13, D14); `displayed_episodes`
    reads episodes through the display ordering; `library_view.rs` holds the
    batched API read views (D16); `root_folder.rs` the root folder rows (D17); `pending_add.rs` the add
    choices and upstream's monitoring rules (D18); `monitoring.rs` season and
    episode flags and the display ordering by kind (D19); `match_data.rs`
    loads what matching reads (D21); `wanted.rs` the Wanted lists' pages
    (filtered, sorted and paged in SQL); `calendar.rs` episodes airing in a window.
  - `src/library/series_version.rs`: a series' extra versions, their
    episode files and the download and history links (D186).
  - `src/movies/`: the movie library (D98, D99): `movie.rs` (movie rows,
    tags, alternative titles, translations; D127; the chosen title,
    D191), `movie_match_data.rs`
    (what movie matching loads; D128), `movie_quality.rs` (movie quality
    definitions and profiles; D100), `movie_history.rs` (D135),
    `movie_blocklist.rs` (D136), `movie_pending.rs` (D137),
    `movie_file.rs` and `movie_naming.rs` (movie files, Radarr's naming
    settings; D141; its metadata settings, D155), `movie_extra_file.rs` (their extras; D146),
    `movie_collection.rs` (collections, their tags and movies; D157),
    `movie_exclusion.rs` (import list exclusions; D159),
    `movie_import_list.rs` (import lists, the sync level; D160),
    `movie_list_sync.rs` (their items and statuses, D161; the listed
    movies' TMDB details, D162),
    `movie_credit.rs` (cast and crew; D147), `movie_version.rs` (extra
    versions and their files, beside `movie_files`, their downloads'
    and history's links; D186).
  - `src/music/`: the music library (D177): `music_profile.rs` (Lidarr's
    quality definitions, quality and metadata profiles),
    `music_artist.rs` (artists, their metadata, albums, releases and
    tracks; what a refresh writes), `music_album.rs` (albums as the
    API shows and edits them), `music_root_folder.rs` (music root
    folders with Lidarr's settings), `music_delay_profile.rs` and
    `music_release_profile.rs` (Lidarr's delay and release profiles),
    `music_exclusion.rs` (Lidarr's import list exclusions),
    `music_import_list.rs` (Lidarr's import lists),
    `music_match_data.rs` (what music matching and decisions read, the
    Wanted lists),
    `music_history.rs` and `music_blocklist.rs` (Lidarr's history and
    blocklist), `music_pending.rs` (its pending releases),
    `track_file.rs` (track files and the tracks they hold),
    `music_candidates.rs` (library releases as identification reads
    them, an album's import facts, a release's naming inputs),
    `music_extra_file.rs` (track files' lyric and other extra files,
    the metadata consumers' files),
    `music_naming.rs` (Lidarr's naming
    settings row).
  - `src/commands/command.rs`: `Command` rows, status/priority/trigger enums, `NewCommand`.
  - `src/commands/queue.rs`: queue SQL (push, claim, lease, finish, recover, cancel, trim;
    pausing and cancelling all, D191).
  - `src/commands/registry.rs`: `Registry` of command definitions and handlers.
  - `src/commands/worker.rs`: the `Worker` loop; `DISK_ACCESS`, held by
    disk commands, the poll's imports and the rescans (D181).
  - `src/commands/scheduled_task.rs`: scheduled task rows and claiming due ones.
  - `src/downloads/`: download client rows (one copy per library, linked;
    D130), stalled downloads and their setting (`stalled.rs`, D187), a deleted
    item's downloads (`deleted_downloads.rs`, D188), and tracked downloads (one poll per
    transaction, the queue read, state changes, grabs), remote path
    mappings (D41).
  - `src/indexers/`: indexer rows, one copy per library, linked (D129),
    and back-off status; `src/history/`:
    history rows (event type an enum, quality as id and
    revision, JSON rebuilt from `qualities`, migration 23; older rows
    packed per series and year in `history_archive`, migration 24, read
    together with recent ones); `src/blocklist/`: blocklist rows;
    `src/profiles/`: quality definition, profile (with format scores),
    custom format, delay profile (D38) and release profile (D40) rows; `src/import_lists/`: import list rows (D45), exclusions (D46) and what
    the sync keeps: items, statuses, the clean library settings (D47); `src/connections/`: connection rows (one copy per library, linked;
    D131), the notification outbox, notice data and announced health issues (D37); `src/metadata/`: metadata
    consumer rows, per library (D70, D148); `src/log_events.rs`: the database log (D124);
    `src/health_dismissals.rs`: health issues hidden (D190);
    `src/save_provider_error.rs`.
  - `lib.rs` and `commands/mod.rs` only declare modules and re-export (STYLE.md).
  - `migrations/`: embedded SQL migrations.
  - `tests/commands.rs`, `tests/library.rs`, `tests/downloads.rs`,
    `tests/profiles.rs`, `tests/import_lists.rs`, `tests/movie_qualities.rs`,
    `tests/music_profiles.rs`: database suites
    (`db-tests` feature).
- `tools/db-perf/`: synthetic library seed and the bench runner (D34).
- `tools/compare/`: timing and memory scripts against upstream Sonarr
  (`docs/upstream-comparison.md`).
- `.sqlx/`: offline query data for the sqlx macros; regenerate, never hand-edit.
- `docs/feature-research.md`: what upstream users ask for, with links and
  votes, and the gaps the D183 UX pass found (the owner's order: D184).
- `docs/install.md` (installing, upgrading, backups) and `docs/usage.md`
  (using it: libraries, imports, dry run mode, sign-in, other programs).
- `docs/config.example.toml`, `docs/nginx.example.conf`,
  `docs/denkeeper.example.service`: deployment examples.
- `docs/DECISIONS.md`: architecture decisions and lasting gotchas.
- `PLAN.md`: roadmap; read only the section for the current step.
- `FINDINGS.md`: upstream Sonarr behaviour with `file:line` evidence.
- `PROGRESS.md`: `## State` and `## Next` only.
- `HISTORY.md`: one "as built" entry per finished step. Search it, don't read it whole.
- `STYLE.md`: the owner's Rust style guide; read in full before the first code edit.
- `clippy.toml`: clippy settings for STYLE.md's [lint] rules.

Planned crates are listed in `PLAN.md`; add each to this map when it exists.

## Reference: upstream Sonarr and Radarr
- Behaviour and the API contract come from Sonarr's `develop` branch (v5).
  Reference commit: `03f822c78293981e6e1459fbce59d11476b2107f` (2026-11-22).
- Get it read-only: `git clone --depth 1 --branch develop https://github.com/Sonarr/Sonarr ../sonarr-ref`
  (outside this repo; never vendor the whole tree).
- Movies (D98) follow Radarr's `develop` branch, API v3. Reference commit:
  `6aaf5d3880c5a8bf090c00e437ac3b313c8f2425` (2026-12-14). Get it read-only:
  `git clone --depth 1 --branch develop https://github.com/Radarr/Radarr ../radarr-ref`.
  Its contract: `src/Radarr.Api.V3/openapi.json` (166 paths, 239
  operations, 160 schemas). Radarr is GPLv3 too.
- Music (D177) follows Lidarr's `develop` branch, API v1. Reference
  commit: `f6025269321d67784e22215ec97e108a37d8099c` (2026-12-20). Get
  it read-only:
  `git clone --depth 1 --branch develop https://github.com/Lidarr/Lidarr ../lidarr-ref`.
  Its contract: `src/Lidarr.Api.V1/openapi.json` (161 paths, 235
  operations, 141 schemas). Lidarr is GPLv3 too.
- The v5 contract: `src/Sonarr.Api.V5/openapi.json` (169 paths, 241 operations,
  183 schemas at the reference commit).
- Sonarr is GPLv3, as is this repo, so porting logic and test cases is allowed.
  Keep upstream's copyright notices on anything ported nearly verbatim and
  say in the commit body what was ported from where.

## Project conventions
`STYLE.md` is the owner's general Rust style guide; read it in full before the
first code edit of a session. Its **[lint]** rules are enforced through
`[workspace.lints]` in `Cargo.toml` and `clippy.toml`; review the rest by hand
against the diff before each commit (in a cloud session there is no helper job:
do that review yourself). Project-specific additions:
- Errors: `thiserror` enums in library crates, `anyhow` only at the binary's
  top level.
- Async: tokio. No blocking calls on the runtime; `spawn_blocking` for
  filesystem walks and other blocking work.
- State that must survive a restart is written to PostgreSQL in a transaction
  before anything acts on it. Memory holds only caches that can be rebuilt.
- SQL through the checked `sqlx` macros, offline data committed. Integrity rules
  live in the schema (constraints, foreign keys), not in housekeeping jobs.
- API DTOs match `openapi.json` field names and casing exactly; internal types
  may differ. Convert at the edge.
- Logging: `tracing` with structured fields; never secrets.
- Unit tests beside the code (`mod tests`); cross-crate and HTTP tests in `tests/`.
- Doc comments (review rule, not a lint; the owner chose this over
  `missing_docs`): document an item when its name and type leave something
  out: units, invariants, why it exists, how it maps to Sonarr or API v5, edge
  cases, what it does on failure, when it panics. Every module gets a `//!`
  line, and public functions with real behaviour get a `///`. Don't write a doc
  that restates the name (`/// When it was queued.` on `queued_at`); delete such
  docs in review.

## Rules
- Never print, copy or commit secrets (`.env`, API keys, connection strings).
- `unsafe` is forbidden workspace-wide; needing it is a decision for
  `docs/DECISIONS.md` first.
- Prefer pure-Rust crates: rustls, not OpenSSL; no C libraries unless a
  decision records why.
- Dependency upgrades are separate changes with their own test plan.
- Minimal diffs: no drive-by reformatting, refactors or renames.
- Never weaken or delete tests to get a pass.
