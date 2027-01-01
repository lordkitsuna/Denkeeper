# Code map

Where things are, crate by crate and module by module. Keep it current:
a change that adds, moves or removes a module, a test file or a route
file updates its line here. Decision numbers (`D186`) point into
`docs/DECISIONS.md`.

- `crates/denkeeper-server/`: the `denkeeper` binary and its library.
  - `src/main.rs`: arguments (`--print-api-key`, `--reset-password`,
    `--import-sonarr`, `--import-radarr`, `--import-lidarr`), logging, runtime, SIGINT/SIGTERM,
    and the start as steps: the database, the one-shot modes, dry run, the
    clients, the command registry, the background services, the listeners.
  - `src/config.rs`: TOML file plus `DENKEEPER_*` environment overrides.
  - `src/config_file.rs`: the config file in use, what it holds now, and
    rewriting it for `/settings/general`, one save at a time (D56, D206).
  - `src/credentials.rs`: passwords (argon2id), session tokens, the first
    account and the password reset (D29), for the UI's sign-in and the
    general settings' API.
  - `src/listen.rs`: Unix socket (stale-file handling, mode, `SocketFile` cleanup) and TCP binding.
  - `src/server.rs`: serves one router on every listener, graceful shutdown.
  - `src/app.rs`: the router, URL base handling, the program prefixes
    (`/sonarr`, `/radarr`, `/lidarr`; D230).
  - `src/backup.rs`: backups, the optional `pg_dump`, the `Backup`
    command (D60); `src/backup_restore.rs`: restoring one, the dump at
    the next start before the migrations, staged all or nothing (D61,
    D206), in the staging folder it is given.
  - `src/folders.rs`: `Folders`, the server's own folders beside the
    config file (the covers' `MediaCover/`, the restore staging folder),
    worked out once by `main` and carried by `ApiState`, `UiState` and
    the commands' context; `Folders::under` puts them in a test's
    temporary folder.
  - `src/media_info/`: media info from ffprobe, when installed (D241):
    `probe.rs` (finding and running it), `model.rs` (upstream's
    `MediaInfoModel` from its answer), `augment.rs` (resolution and audio
    languages for the import decisions), `infos.rs` (the files of one
    decision, read before judging them).
  - `src/media_cover.rs`: series and movie posters and fanart kept under
    `MediaCover/` (D67; movies in `MediaCover/Movies/`, D147);
    `src/music_covers.rs`: artist images and album covers in
    `MediaCover/Artists/` and `MediaCover/Albums/` (D177). Both take the
    covers' root from their callers (`Folders::covers`).
  - `src/metadata_files/`: the Kodi (XBMC) / Emby consumer's NFOs and
    images in series folders (`kodi.rs` renders with `nfo_xml.rs`, the
    NFOs' XML indented as upstream's `XmlWriter`; `writer.rs` writes and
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
  - `src/test_program.rs` (unit tests only): `stand_in_program`, a
    stand-in script written by a child process (no ETXTBSY), as
    `denkeeper-test-support`'s `src/program.rs`.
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
    and socket folders, proved by a refused write (`prove`,
    `ProbeFolder`); `src/dry_run_supervisor.rs`: the unsandboxed
    supervisor and its sandboxed child.
  - `src/blocking.rs`: `run`, blocking work on tokio's blocking pool,
    awaited, a panic logged with the task's name instead of dropped (D208).
  - `src/client_cache.rs`: download clients and indexers kept per id until
    their settings change (D48).
  - `src/media_settings.rs`: the media management settings over upstream's
    defaults (D54).
  - `src/season_packs/`: a season missing an episode moved onto its season
    pack (D257): `fill_settings.rs` (the options, stored beside the media
    management ones), `seed_status.rs` (the season's downloads' seed time
    against their indexer's goal and the margin, read from the clients),
    `replacement.rs` (the replacement written before the grab, the pack's
    replacement found at its import, grabbed replacements settled by their
    pack's download, the singles removed once seeded by the poll; D260).
  - `src/outbound_proxy.rs`: the general settings' proxy put in use (D97).
  - `src/client_info.rs`: connection peer and trusted `X-Forwarded-*` → `ClientInfo`.
  - `src/ping.rs`: `GET`/`HEAD /ping`, database health cached 5 s.
  - `src/disk.rs`: path rules and root folder disk details (D17), free
    space where a folder is or would be.
  - `src/rejected_files.rs`: dangerous, executable and user-rejected files,
    Fail Downloads (D95), for imports and grabs alike.
  - `src/naming.rs`: `CleanFileName` with upstream's defaults and the
    series-folder-as-root-folder check; `src/naming_inputs.rs`: stored
    series, episodes and quality titles as `denkeeper-organizer` inputs, and
    the series folder by the settings (D43).
  - `src/commands.rs`: built-in command registry: `CommandContext` (the
    pool, clients and `Folders` each handler gets), the flag sets, and
    registration by area. Here: `MessagingCleanup`, `ClearLog`,
    `CleanUpRecycleBin`,
    `Backup`, `ClearBlocklist`, `RefreshMonitoredDownloads`,
    `RemoveDeletedDownloads` (D188), `RssSync` (every library, D140, D177),
    `ProcessPendingReleases` (D192), every library's search commands
    (the movies' D139 to D141, the music's D177, the versions' D186),
    `ImportSonarr`, `ImportRadarr` (D176), `ImportListSync`,
    `ArchiveLogFiles`, `ArchiveHistory`, `CheckHealth`, `RenameFiles` and
    `ManualImport` (every library; D151, D177), `ConvertHardlinksToReflinks`
    (D216), and the music commands
    that need only the pool (`ResetMusicLibrary`, D217; `MoveArtist`, `DownloadedAlbumsScan`,
    `RescanFolders`, `RenameArtist`, `RetagFiles`, `RetagArtist`; D177).
    Elsewhere: `ImportLidarr` (`lidarr_import/lidarr_run.rs`),
    `RefreshArtist` and `RefreshAlbum` (`music_artists.rs`).
  - `src/series_commands.rs`: the shows' commands: `RefreshSeries`,
    `RescanSeries` (D28), `RenameSeries` (D44), `MoveSeries` (D49),
    `DownloadedEpisodesScan` (D68), and what a refresh does after it (add
    notice and searches, XEM, covers, metadata files).
  - `src/movie_commands.rs`: the movies' commands: `RefreshMovie` (D101),
    `RefreshCollections` (D157), `RescanMovie` (D144), `RenameMovie`
    (D143), `MoveMovie` (D145), `DownloadedMoviesScan` (D151), and what a
    refresh does after it (tags, collections, covers, the add's search).
  - `src/command_queue.rs`: `queued`, a command the server's own work
    queues (as upstream's event handlers push one).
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
  - `src/music_library_reset.rs`: `ResetMusicLibrary` (D217): a manual
    backup, then the music library's records cleared in one
    transaction, files kept, music import lists paused (D225).
  - `src/music_artists.rs`: adding an artist from MusicBrainz, adding
    an album (with its artist when new), `RefreshArtist` with Lidarr's
    should-refresh rule, `RefreshAlbum`, the add options after the
    first refresh (D177).
  - `src/movie_adding.rs`: adding a movie from TMDB with the add
    choices, shared by `POST /api/v3/movie`, the collection sync
    (D158) and the Radarr import (without a notice; D176).
  - `src/movie_removal.rs`: removing a movie (its exclusion, notice,
    downloads, covers and folder), shared by `DELETE /api/v3/movie`, the
    movie editor and the list sync's clean library (D159, D161).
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
    (the specifications; D24, D25; the queue check over every episode,
    D195; the RSS proper, raw disc, anime version and deleted file checks,
    D202), `common_specs.rs` (the checks the TV, movie and music
    specifications word alike, `raw_disk`, and the upgrade rejections'
    messages; D200, D202), `process.rs` (grabbing approved releases; `Run` and `Step`,
    the skip and hold rules), `release_search.rs`'s `DecisionOrder`
    (season searches rank releases covering the season first; D195),
    `rss_sync.rs` (also every library's feed fetchers, paged to the mark
    or the first page; D192, D200), `indexer_dispatch.rs` (the three
    libraries' indexer lists and searches sent to them; D200),
    `season_pack_fill.rs` (`FillSeasonPacks`, hourly: each season gap's
    wait, its search and the pack that loses nothing; D257),
    `search_commands.rs` (episode, season,
    series and missing searches; D10), `cutoff_unmet.rs` (the
    qualities below each profile's cutoff, for the cutoff unmet list and
    search), `indexer_health.rs` (back-off
    around indexer requests, and `blocked_till` for pushes; D26, D202), `release_cache.rs` (results kept 30 minutes),
    `grab.rs` (client choice, torrent or magnet, recording the grab; D23),
    `release_blocklist.rs` (a searched release's blocklist row, for an
    interactive search result and a refused torrent; D191),
    `languages.rs` (upstream's language aggregation, releases and files;
    D27), `pending.rs` (the delay and pending releases, and what a release
    overlaps for upstream's `PendingSpecification`; D38, D202),
    `held_common.rs` (what processing decisions does alike for shows,
    movies and music: the split into tried and rejected, `Holds` with the
    `fallback` rule, a grab's `GrabOutcome`, the stored release, and
    `HeldKey` matching held releases to rejected ones; D200),
    `release_comparer.rs` (upstream's `ReleaseComparer` and
    `Blocklisted`, both libraries; a release's grab history, D136, D203).
  - `src/music_library_import/`: Music > Library Import, album-first
    (D198; D196 before it): `folder_walk.rs` (a root folder walked for
    album folders, disc folders and containers; groups split by format;
    the folders it couldn't read, D225; blocking), `folder_names.rs` (disc markers, what a folder name says
    of album, artist and year; pure), `album_identity.rs` (MusicBrainz's
    releases as candidates, ranked by Lidarr's distance; verdicts; pure),
    `identify_job.rs` (`IdentifyMusicFolders`: the groups listed and
    identified in the background), `add_job.rs` (`AddMusicFolders`: the
    confirmed albums added, their best copy imported, moved, renamed and
    tagged, copies left over), `local_album.rs` (local albums from tags
    and file names), `folder_files.rs` (which of a folder's other files
    go with the album, and removing a spent folder), `album_cover.rs`
    (the album's cover kept and `cover.jpg` left in its folder).
  - `src/music_import/`: importing tracks (D177): `audio_tag.rs`
    (Lidarr's `AudioTag` read with `lofty`, TagLib's codec
    descriptions, the identification's track info), `asf_tag.rs`
    (WMA's tags and stream read from its ASF header, which `lofty`
    can't; D218),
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
    placing, upgrades, track files and their history; an album's files
    replaced only once the new ones are in, D205),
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
    (RSS sync for movies; D140), `movie_json.rs` (Radarr's quality and
    language JSON, shared by the API and the `ManualImport` files).
  - `src/downloads/`: `monitor.rs` (the `RefreshMonitoredDownloads` poll),
    `movie_poll.rs` (a movie client's poll; D138; its imports, D142),
    `music_poll.rs` (a music client's poll and its imports; D177), `music_failed.rs`
    (failing a music download; D177), `movie_failed.rs`
    (failing a movie download; D139),
    `failed.rs` (failing a download: blocklist, history, redownload; D26),
    `failed_common.rs` (what failing a download does in every library:
    the message, removal from the client, the redownload gate; D200),
    `poll_common.rs` (what the three polls share: history rows by
    download, a lost download's state from its history, D206, the row
    written for each download, and the steps after a poll, each
    library's own given as `PollHooks`; D200),
    `release_match.rs` (a title to series and episodes), `tracked_state.rs`
    (upstream's checks deciding a tracked download's state; D8, D22),
    `cleanup.rs` (the download folder cleanup list, D15; each copy by its
    own category, Library Import leftovers checked again and recycled,
    D204; downloads Denkeeper reflinked into the library kept, D216, and
    those sharing blocks with a library file, D221; a deleted
    item's downloads removed by `RemoveDeletedDownloads`, D188; what the
    page confirmed removed by `CleanUpDownloads` with its progress,
    D256), `stalled.rs`
    (stalled downloads failed after each poll; D187), `awaiting_removal.rs`
    (downloads nothing of which was imported as no file was an upgrade:
    waiting for removal, their later removal after each poll, and the
    queue's import anyway, remove now and remove later),
    `path_mappings.rs` (the stored remote path mappings for the clients;
    D41).
  - `src/notifications/`: `notice_builder.rs` (a `Notice` from the
    library, queued with upstream's rules; movies' too, to the movies'
    connections, D167; artists' to the music's, D177), `delivery.rs` (the outbox
    loop: send, retry, trim), `health_announce.rs` (health issues that
    start or end), `manual_interaction.rs` (blocked downloads, announced
    once; the movie clients' too); D37.
  - `src/health/health_checks.rs`: upstream's health checks over stored
    state, run on each `GET /api/v5/health` (D36); per library, with
    Radarr's own for `GET /api/v3/health` (D168) and Lidarr's for
    `GET /api/v1/health` (D177); `proxy_probe.rs` (the proxy check's
    resolve and connect, kept five minutes; D203).
  - `src/import/`: `media_files.rs` (video and audio files of a folder, samples;
    a download's without its links, D181; a library's through linked
    folders, D182, keeping what broken links hide, `LibraryListing`, D205),
    `scene_name.rs` (upstream's scene name; D43), `series_folder.rs`
    (`MoveSeries`, `MoveMovie` and `MoveArtist`, D49, D145, D177;
    deleting a deleted series', movie's or artist's folder; `move_refused`
    keeps moves out of other folders, D181), `recycle_bin.rs` (the recycle bin and
    `CleanUpRecycleBin`; D54; listing, restoring and deleting its files, D191),
    `reflink.rs` (a file cloned with `FICLONE`, the reflink every placing
    tries first with Use Reflinks on; D216), `reflink_conversion.rs`
    (`ConvertHardlinksToReflinks`: hardlinked library files replaced by
    reflinks in recorded batches; D216, D227), `shared_extents.rs` (a
    file's shared blocks through FIEMAP, sampled from its middle, keyed
    by the mount's superblock; the workspace's one `unsafe` code; D221,
    D227), `rename.rs` (rename
    previews and the rename commands; D44), `rename_step.rs` (one file's
    rename in every library: plan, move, record or put back, permissions;
    D200), `import_decision.rs` (upstream's import
    specifications per file), `transfer.rs` (reflink, hardlink or copy, move, via a
    destination told by device, inode and name, D204; via a
    `.partial~` name, named before the import's record commits; D180;
    a replaced file `SetAside` and recycled after the commit, D181), `import_download.rs` (importing `importPending`
    downloads with `download_files` outcomes, named by the naming
    settings; D8, D28, D43), `manual_import.rs` (manual import's listing,
    reprocessing, the `ManualImport` and `DownloadedEpisodesScan`
    commands; D62, D63, D68), `manual_command.rs` (what the
    `DownloadedEpisodesScan` and `DownloadedMoviesScan` commands share;
    D200), `extra_files.rs` (subtitles and other extras
    with their episode; D69), `existing_extras.rs` (extras already in a
    series folder, after a scan; D87), `file_attributes.rs` (permissions,
    file dates, empty folders; D93),
    `script_import.rs` (the import script for all three libraries: Sonarr's
    and Radarr's output, Lidarr's exit codes; D96, D202),
    `movie_import_decision.rs` (Radarr's aggregation and import
    specifications per file; D142), `movie_import_download.rs`
    (importing finished movie downloads; D142), `movie_manual_import.rs`
    (listing, reprocessing, `ManualImport` for movies and
    `DownloadedMoviesScan`; D151), `movie_rename.rs`
    (renaming movie files; D143), `movie_disk_scan.rs` (`RescanMovie`;
    D144), `movie_file_deletion.rs` (deleting movie files and an extra
    version with its file, and a deleted file's history; D141, D186),
    `movie_extras.rs` (a movie file's subtitles and other
    extras, and the consumers' files found by a scan; D146, D150), `source_folder.rs` (deleting a
    download folder once only samples are left, D89; a music one once no
    audio is, D177), `disk_scan.rs`
    (`RescanSeries`: files added, removed, and moved to the chosen
    numbering's episodes, D243), `episode_version_files.rs`
    (a series version's files deleted, the root folder guard the main
    files' deletion shares, a found file's version; D186).
  - `src/ui/`: the web UI (D29): `ui_state.rs` (`UiState`, what the
    handlers share), `ui_router/` (routes and which need a
    viewer: `app.rs` merges the areas behind the viewer check and adds the
    open routes; one file per area, `series.rs`, `movies.rs`, `music.rs`,
    `activity.rs` with Wanted and Calendar, `settings.rs`,
    `movie_settings.rs`, `music_settings.rs`, `system.rs`, and
    `shared.rs` for live events, posters and sign-out), `ui_access.rs` (sessions, local addresses and allowed hosts,
    external sign-in through a trusted proxy, same-origin POSTs, cookies; D180), `login_lockout.rs`,
    `sign_in_pages.rs` (`/login`, `/logout`), `page_frame.rs` (layout data,
    sidebar, a settings category's library tabs, D269, rendering with
    security headers), `sidebar_activity.rs` (the
    running commands at the sidebar's foot, read with the viewer, and
    `GET /system/activity`, the block alone for the live refresh; D219), `assets.rs` (compiled-in
    static files), `api_client.rs` (the API v5 router in process, D30),
    `series_summary.rs` (series fields the pages read, lookup by slug),
    `series_index_page.rs` with `series_index_options.rs` (views, filters, sorting, columns; D109, D111) and `series_custom_filter.rs` (custom filters applied; D110; OR groups, D189), `series_select_pages.rs` (select mode's actions; D116), `series_filter_pages.rs` (the filter builder; D110; the movies' too, D189), `series_details_page.rs` (details, files,
    folding seasons, links, monitor toggles, refresh and search buttons; D112),
    `episode_details_page.rs` (episode details, Delete File, series
    history; D113), `interactive_search_page.rs` (interactive search and
    grabbing; D114; a movie or series version's, D186; blocklisting a
    result, D191; the page opens before its results, which
    `templates/interactive_search_results.html` renders, D220), `series_edit_page.rs` (edit,
    delete), `add_series_page.rs` (lookup and add), `add_import_page.rs` (Library
    Import; D66), `music_pages.rs` (Music: index, Add New (artists and
    albums), the artist's and album's pages with their searches, edit, delete, Media Management's Music tab; D177, D183, D269;
    the Albums view with `templates/music_albums.html` and the artist
    page's albums filter, D198),
    `music_organize_page.rs` (the artist's Preview Rename and Preview
    Retag; D177),
    `music_profile_pages.rs` (the music's metadata profiles;
    D177), `movie_pages.rs` (Movies: index as a table or posters (D252) with sorting, filters and custom filters (D189), details, add, edit,
    delete, Media Management's Movies tab, D269; D102; the movie's file and commands,
    D152), `movie_select_pages.rs` (the Movies list's select mode; D185;
    Rename Files with its preview, D191),
    `movie_version_pages.rs` (a movie's extra versions on its page; D186),
    `series_version_pages.rs` (a series' on its; D186), `movie_import_page.rs` (Movies > Manual Import; D152),
    `movie_naming_page.rs` (the movies' naming; D152),
    `music_naming_page.rs` (the music's naming; D177),
    `music_import_page.rs` (Music > Manual Import; D177),
    `music_library_import_page.rs` with `templates/music_library_import.html`
    (Music > Library Import at `/music/libraryimport`: the albums'
    review, paged and filtered; D198),
    `movie_collection_page.rs` (Movies > Collections; D158),
    `movie_discover_page.rs` (Movies > Discover; D164),
    `music_list_pages.rs` (the music's import list exclusions;
    the lists themselves through `provider_pages.rs`; D177),
    `movie_list_pages.rs` (the movies' import list options and
    exclusions; the lists themselves through `provider_pages.rs`; D163),
    `activity_pages.rs`
    (queue with sorting and bulk actions, D118; history with filters,
    details and Mark as Failed, blocklist with bulk removal, D119), `live_events.rs` (`sonarr_ui`
    notifications to `GET /events`), `wanted_pages.rs` (missing, cutoff
    unmet; sorting and selected episodes, D120), `wanted_common.rs` (the
    three libraries' Wanted pages: a `WantedKind` each, one search and
    selection, `templates/wanted_base.html`; D200), `movie_wanted_pages.rs`
    (the movies' Wanted lists; D175), `music_wanted_pages.rs` (the
    music's; D177), `manual_import_page.rs` (Wanted > Manual Import, and a series' files by `seriesId`; D64, D244), `settings_pages.rs` (settings index, the series' root
    folders and naming on Media Management's Series tab, general: sign-in, account, API key), `provider_pages.rs`
    (indexers, download clients, connections and import lists, forms from field lists;
    each library's import lists a tab of Import Lists, D269;
    one entry per linked provider, a checkbox per library, D132; the
    music's too, D177), `metadata_pages.rs` (Settings > Metadata: one
    row and one form per kind of consumer, a box and a section per
    library, D72, D229; the movies' certification country and the
    music's audio tag writing, D269),
    `profile_pages.rs` (quality profiles, quality titles; the shows',
    the movies' or the music's by `Library`, D103, D177),
    `delay_profile_pages.rs` (delay profiles with tags; D38),
    `release_profile_pages.rs` (release profiles; D40; both also the
    movies' by `Library`, D105),
    `remote_path_pages.rs` (remote path mappings; D41), `exclusion_pages.rs`
    (import list exclusions; D46), `list_sync_pages.rs` (the list sync
    options and Sync Now; D47), `options_pages.rs` (the indexer, download
    client and media management options and the UI page, each section's
    parts saved through its library's API; D92, D202; Media Management's
    All tab and each library's options, D269), `naming_form.rs`
    (the Episode Naming section; D42), `season_pack_page.rs` (Replace with
    Season Pack on a season's menu: its downloads' seed time, the packs
    that lose nothing, fetched by the script with `?list=1`, and the grab
    that starts the replacement; D258), `series_organize_page.rs` (Organize;
    D44),
    `custom_format_pages.rs` (formats and their conditions; the shows',
    the movies' or the music's by `Library`, D104, D177),
    `import_page.rs` (Settings > Import for Sonarr, Radarr and Lidarr,
    D35, D176, D177: the program chosen, a run's progress, recent runs,
    Continue; the old `/settings/movies/import` and
    `/settings/music/import` lead there; D194),
    `cleanup_page.rs` (Activity > Cleanup: pick, confirm, remove; D15;
    pages, the reason filter, a page picked at once, Clean All; D197;
    Library Import's leftover copies, D198; the page opens at once and
    its script fetches the list, `?list=1`, which
    `templates/activity_cleanup_list.html` renders, D223; more than ten
    items queued as `CleanUpDownloads` and followed at `?task=`, D256),
    `dry_run_page.rs` (System > Dry Run and Settings > General's switch;
    D178),
    `field_form.rs` (controls from API field lists and reading them back,
    shared by provider and condition forms), `form.rs` (posted form
    bodies: the pairs, a field, a number), `format.rs` (values formatted
    for pages: sizes as upstream's `formatBytes`), `system_pages.rs` (status
    with every library's health and hiding issues, D190; tasks, paused or
    cancelled, D191; log files), `calendar_page.rs` (the calendar's views; D117; movies, D175; albums, D177), `events_page.rs` (System > Events; D124),
    `tag_settings_page.rs` (Settings > Tags; D121), `auto_tag_pages.rs`
    (its Auto Tagging rules and their form; D123; the movies', D174;
    the music's, D177), `backup_page.rs` (System > Backup; D60),
    `library_reset_page.rs` (System > Library Reset for music, with
    `templates/system_library_reset.html`; D217),
    `recycle_bin_page.rs` (System > Recycle Bin; D191),
    `appearance.rs` (the UI settings' theme, header colour and
    colour-impaired mode on every page; D125),
    `other_pages.rs`
    (home, not-built pages, 404).
  - `templates/`: askama templates (`base.html` is the layout); `static/`:
    the stylesheet (Foxden's Ember tokens, D86, light and dark, D125),
    script (with `data-inline` buttons that post in place and swap their
    `data-inline-region`, D247, D250) and logo.
  - `src/logs/`: log files and `archive.log.zst` (D33): `zstd_frames.rs`,
    `log_archive.rs`, `log_files.rs` (list, read, `ArchiveLogFiles`);
    `database_log.rs`, the database log's `tracing` layer and writer (D124).
  - `src/sonarr_import/`: importing a Sonarr database (D35), on
    `upstream_import/`'s reader and plan items:
    `sonarr_model.rs` (Sonarr's own tables typed),
    `import_plan.rs` (the plan: create, update or skip per item, and its
    report), `dry_run.rs` (reading, TMDB ids from TVDB ids, what
    Denkeeper has), `apply_settings.rs` (tags, root folders, titles,
    formats, profiles; `IdMap`), `episode_match.rs` (Sonarr's
    episodes to ours), `apply_library.rs` (series added and refreshed,
    monitoring, files), `apply_providers.rs` (indexers, download
    clients and connections, validated as the API saves them), `import_run.rs` (a whole
    import and its report; `--import-sonarr`), `test_fixture.rs` (a Sonarr v4 schema,
    `tests/fixtures/sonarr-v4-schema.sql`, with sample rows).
  - `src/import_job/`: an import's progress and its library added in
    the background (D194): `import_progress.rs` (`ImportProgress`: the
    run's stage and what it's on, written to `import_runs`; untracked
    for the CLI and tests), `library_job.rs` (`ImportLibrary`: the
    staged series, movies and artists added four at a time, resumed
    after a restart; a second import refused meanwhile).
  - `src/upstream_import/`: what the Sonarr, Radarr and Lidarr imports
    share: `sqlite_reader.rs` (the `sqlite3` program, read-only, JSON
    rows; which program a database is from), `row_values.rs` (upstream's
    column encodings decoded, Radarr's and Lidarr's profile items),
    `upstream_model.rs` (the rows the three read alike typed: tags,
    quality definitions, custom formats, delay profiles, path mappings,
    providers, auto tagging rules), `upstream_tables.rs` (a table's rows by
    name, and a reader per table two or three of the programs store
    alike; each program's model reads its own tables one function each),
    `plan_item.rs` (`Action`, `PlanItem`, the implementations
    brought over, provider plans), `import_log.rs` (`ImportLog`),
    `import_error.rs` (`ImportError`), `provider_settings.rs` (a
    provider's settings read and validated as the API saves them),
    `shared_apply.rs` (what they apply alike: providers linked across
    libraries, metadata consumers, auto tagging, custom formats, tag ids,
    delay profiles; D200).
  - `src/radarr_import/`: importing a Radarr database into the movies'
    library (D176), on `upstream_import/`'s reader and plan items:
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
  - `src/api/`: `/api` routes: `api_state.rs` (`ApiState`, what the
    handlers share), `api_info.rs` (`GET /api`), `router/` (the route table:
    `app.rs` merges the areas behind the key check, `v5.rs`, `v3.rs` and
    `v1.rs` one function per area, `sonarr_v3.rs` Sonarr's v3 under
    `/sonarr/api/v3` (D232), `provider_router.rs` a provider kind's
    routes), `sonarr_v3.rs` (v3 to v5 paths, the forward, Ombi's
    spellings), `sonarr_v3_convert.rs` (bodies and statuses that differ),
    `sonarr_v3_schema.rs` (answers pruned to the v3 schema),
    `language_profile_routes.rs` (v3's deprecated language profile),
    `api_key.rs` (the key check, full or limited), `limited_key.rs` (what
    the limited key may do, D199), `api_error.rs` (Sonarr error shapes), `body.rs` (JSON
    bodies read case-insensitively, as upstream's binder), `query.rs` (ASP.NET-style
    query strings; paging, sort keys and directions, protocols),
    `editor_common.rs` (the bulk editors' tags, root folder and tag checks,
    rehoming; D200), `queue_common.rs` (the three queues' RSS schedule,
    bulk bodies, removal steps and grab errors; D200), `exclusion_common.rs`
    (the three exclusion routes' already-added answer), `command_routes.rs`, `series_routes.rs` (incl. lookup), `series_add.rs` (add, import, delete; D18, D65),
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
    `release_routes.rs` (search, the RSS listing and grab; D203), `release_push.rs` (D76), `history_routes.rs` (incl. season history; D203),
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
  - `tests/ui/`: the UI against PostgreSQL (`db-tests`), one binary
    (`--test ui`): `main.rs` builds the app and holds the shared helpers
    (`setup`, `signed_in`, `api_json`, `add_series`, `serve_show`);
    one module per area: `sign_in.rs` (sign-in, lockout, sessions,
    access rules, the pages' frame), `series.rs`, `movies.rs`,
    `music.rs` (pages added, viewed, edited and deleted with the fake
    TMDB and MusicBrainz), `activity.rs` (queue, history, manual
    import), `search.rs` (interactive search, wanted), `tags.rs`,
    `import_lists.rs`, `profiles.rs` (quality, delay and release
    profiles, custom formats), `providers.rs` (connections, indexers,
    remote path mappings), `settings.rs` (general, media management,
    naming, metadata, options), `system.rs` (events, dry run, status,
    calendar, logs, backups, recycle bin, the events stream),
    `upstream_import.rs` (the Sonarr, Radarr and Lidarr imports' page),
    `cleanup.rs`, `library_reset.rs` (System > Library Reset; D217),
    `sidebar_activity.rs` (the sidebar's running commands and
    `/system/activity`; D219).
  - `tests/sonarr_import.rs`: the Sonarr import against PostgreSQL and
    the fake TMDB (`db-tests`; needs `sqlite3`); `tests/radarr_import.rs`
    the same for the Radarr import (D176), `tests/lidarr_import.rs` for
    the Lidarr import (D177). `tests/music_library_import.rs`: Music >
    Library Import's walk and identification on the fake MusicBrainz
    (unmapped track files listed, D224);
    `tests/music_library_add.rs`: its adds (albums from MusicBrainz and
    local ones, files moved and tagged, copies left over per track, D204);
    `tests/music_albums_view.rs`: the Albums view, the artist page's
    filter, and local albums left alone by refreshes and searches; all
    against PostgreSQL (D198).
  - `tests/dry_run.rs`: dry run mode (D178), its own binary since the
    mode is on for the whole process.
  - `tests/media_info.rs`: media info from a stand-in ffprobe (D241),
    its own binary since the ffprobe in use is the process's.
  - `tests/db_bench.rs`: query budgets on a seeded database (`db-bench`
    feature, opt-in; `tools/db-perf/run.sh`, `docs/db-performance.md`).
  - `tests/api_v5/`: API against PostgreSQL, responses checked against the
    spec (`db-tests` feature); one binary, `main.rs` holding `SPEC`, its
    `ROUTES` list, which must name every served route and which
    `every_operation_served_is_listed` checks against the API router
    (`UNLISTED_BUT_ROUTED` names the exceptions; api_v3 and api_v1 the
    same), `common.rs` the helpers several modules share (the app
    builders, `send`, the library fixtures, the indexer and client
    feeds), and one module per area: `commands`, `series`, `versions`,
    `episodes`, `root_folders`, `tags`, `profiles`, `download_clients`,
    `indexers`, `search`, `push`, `delays`, `queue`, `import`,
    `disk_scan`, `manual_import`, `naming`, `metadata`, `history`,
    `wanted`, `calendar`, `health`, `connections`, `import_lists`,
    `settings`, `system` and `backup`.
    `tests/api_v3/`: the same for Radarr's `/api/v3` (D101), one binary:
    `main.rs` holds `ROUTES`, the two route checks and the shared
    helpers, and a module per area (`system`, `settings`, `movies`,
    `profiles`, `providers`, `import_lists`, `metadata`, `files`,
    `downloads_import`, `manual_import`, `collections`, `calendar`,
    `search`) holds its tests;
    `tests/api_v1/` for Lidarr's `/api/v1` (D177): `main.rs` holds
    `ROUTES`, the spec, the two route checks and the helpers several
    areas use; one module per area (`profiles`, `settings`, `artists`,
    `albums`, `providers`, `releases`, `import_lists`, `system`,
    `approved_import`, `downloads_import`, `rescan`).
    `tests/api_sonarr_v3/` for Sonarr's v3 under `/sonarr/api/v3` (D232):
    `main.rs` holds `ROUTES`, the spec and the two route checks;
    `flows` Ombi's calls and the other areas.
  - The test binaries build their app with `denkeeper-test-support`'s
    `TestApp` (none writes an `AppState` itself), send API and page
    requests with its `http` and `page` modules (`dry_run.rs` keeps its
    own: Unix-socket requests to both), take shared fixtures from its
    `fixtures` (each keeps the shows, movies and artists it serves), read
    the pages' markup with its `html` (the option selected, a cell, a
    link, an input's value; not raw markup), and use `denkeeper-fakes`'
    fakes.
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
    `release_resource.rs`, `history_resource.rs`, `system_resource.rs`, `health_resource.rs`, `quality_profile_resource.rs`, `blocklist_resource.rs`, `custom_format_resource.rs`,
    `episode_file_resource.rs`, `tag_resource.rs`, `auto_tagging_resource.rs`,
    `custom_filter_resource.rs` (with the most rows a filter takes, D192), `delay_profile_resource.rs`,
    `release_profile_resource.rs`, `remote_path_mapping_resource.rs`,
    `rename_episode_resource.rs`, `naming_settings_resource.rs`,
    `media_management_settings_resource.rs`, `general_settings_resource.rs`,
    `ui_settings_resource.rs`, `client_settings_resource.rs` (indexer and
    download client settings), `import_list_exclusion_resource.rs`,
    `import_list_settings_resource.rs`, `manual_import_resource.rs`,
    `filesystem_resource.rs` (disk space, browsing), `backup_resource.rs`,
    `language_resource.rs`, `log_file_resource.rs`; Radarr's
    `movie_release_resource.rs` and `movie_manual_import_resource.rs`:
    resources; `series_request.rs`, `episode_request.rs`:
    request bodies. `src/spec.rs`: the vendored v5 spec, loaded for the
    contract tests.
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
  - `src/xem/`: TheXEM client (`xem_client.rs`), `scene_entries`
    (`scene_numbers.rs`: upstream's mapping and extrapolation, pure) and
    `update_scene_numbering` (`update.rs`: the scene ordering, run after
    each refresh; D77).
  - `tests/refresh.rs`, `tests/movies.rs` and `tests/music_refresh.rs`
    (`db-tests`); `tests/musicbrainz.rs`; `tests/tmdb_client.rs` (the
    TMDB client against the fake: auth, pacing, retries, errors); the
    fakes are `denkeeper-fakes`'.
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
    readings per ordering and the choice between them; `src/file_match.rs`:
    files on disk also matched by their episode title (D254); `src/season_parts.rs`;
    `src/title_season.rs`: the season a fansub title names (D226, D228).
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
  matching and the release profile rules; D40), `src/regex_cache.rs`
  (users' patterns compiled once per process; D179),
  `src/download_protocol.rs` (`DownloadProtocol`, usenet or torrent: the
  releases', clients' and tracked downloads' one type).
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
  `src/import_list_error.rs`;
  `tests/lists.rs`, `tests/movie_lists.rs` and `tests/music_lists.rs`
  against fake servers.
- `crates/denkeeper-http/`: outbound HTTP settings every client shares:
  `src/client_builder.rs` (the ring crypto provider, `USER_AGENT` and
  `client_builder()`, which every reqwest client starts from; D208);
  `src/outbound_proxy.rs` (the proxy in use, bypass rules; D97);
  `tests/proxied.rs` (fake HTTP and SOCKS5 proxies).
- `crates/denkeeper-provider/`: provider settings as upstream's field lists,
  shared by download clients, indexers, connections and lists:
  `src/field_definition.rs` (`FieldDefinition`, one field),
  `src/settings_fields.rs` (to and from field lists, masking,
  `read_fields`; upstream's `SchemaBuilder`), `src/settings_failure.rs`
  (a value failing validation), `src/settings_rules.rs` (upstream's host
  and URL base rules).
- `crates/denkeeper-download/`: download clients (D22). `src/download_client.rs`
  (the client enum), `src/implementation.rs` (what `schema` lists),
  `src/download_client_item.rs` (one download as a client reports it),
  `src/download_client_error.rs`, `src/fetch_error.rs` (a release's torrent
  or NZB gone, 404 or 410, or another fetch failure; D205), `src/os_path.rs` (comparing a client's
  paths, which may be another machine's),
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
  `tests/transmission.rs` runs against `denkeeper-fakes`' Transmission;
  `tests/qbittorrent.rs`, `tests/sabnzbd.rs`, `tests/nzbget.rs`,
  `tests/deluge.rs` and `tests/rtorrent.rs` have their own fakes.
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
  event); `tests/connections.rs` against `denkeeper-fakes`' webhook
  receiver.
- `crates/denkeeper-indexers/`: Newznab and Torznab (D23). `src/request_generator.rs`
  (search and feed URLs), `src/rss_parser.rs` (feeds), `src/newznab_capabilities.rs`,
  `src/newznab_settings.rs` (fields, validators; Sonarr's and Radarr's,
  the settings linked copies share; D129), `src/newznab_indexer.rs`
  (fetching, paging, test; RSS paged back to the last release seen,
  failures remembered per run; D192), `src/rss_mark.rs` (that mark),
  `src/cleanse_message.rs` (keys and tracker URLs out of errors; D192),
  `src/search_criteria.rs` (Lidarr's `MusicSearchCriteria` too; D177),
  `src/release_info.rs` (one release from a feed), `src/xml_dates.rs`
  (feed dates as upstream reads them), `src/indexer_error.rs`;
  `tests/indexers.rs` (against the fake indexer), `tests/requests.rs`,
  `tests/movie_requests.rs` and `tests/music_requests.rs` (upstream's
  search and feed URL cases); `tests/fixtures/` holds
  upstream's feed files; the fake indexer is `denkeeper-fakes`'.
- `crates/denkeeper-fakes/`: fake outside services for tests (dev-only,
  `publish = false`, no workspace crates, so every crate's tests can use
  it): `src/tmdb.rs` (`FakeTmdb`, also a fake XEM and image host),
  `src/music_brainz.rs` (`FakeMusicBrainz`, also the Cover Art Archive
  and fanart.tv), `src/transmission.rs` (`FakeTransmission`),
  `src/indexer.rs` (`FakeIndexer`, Newznab/Torznab) and
  `src/webhook.rs` (`FakeReceiver`). Used by the metadata, download,
  indexer, notification and server tests.
- `crates/denkeeper-test-support/`: what the server's test binaries
  share (dev-only, `publish = false`; it depends on the server, so only
  the server's `tests/` use it): `src/app.rs` (`TestApp`, the one place
  tests build an `AppState`: key, limited key, stub commands or a
  registry, URL base, allowed hosts, TMDB, MusicBrainz, log files,
  lifecycle, UI state, folders (by default a temporary folder of its
  own, kept by the router); `TestFolders`, a test's own folders for the
  commands it runs and its app; `KEY`; `api_router_alone`, which names
  the route that answered); `src/http.rs` (API requests: `send`, `Caller` for
  another key or a `User-Agent`, `status_with`, `Reply` with the body as
  JSON); `src/page.rs` (UI requests: `Call`, `send`, `sign_in`,
  `PASSWORD`, `REMOTE`, `Reply` with the page as text); `src/spec.rs`
  (`Spec`: a vendored OpenAPI spec prepared once per binary, each
  response's validator compiled once, D208; `Statuses` for Lidarr's
  201/202 fallback to 200; `to_json_schema`; each API suite keeps its
  own `static SPEC` with its spec and patches); `src/fixtures.rs` (the
  made-up ids `SHOW`, `MOVIE`, `ARTIST`; `tmdb_client` of the fake;
  `command`, a command as the worker hands it out; `tagged_flac` with
  `FlacTags`, a minimal tagged FLAC file); `src/html.rs` (a page's
  markup read by element, whatever the attributes' order, quoting or
  whitespace: `elements` and `Element`, `selected_option`, `option`,
  `select_options`, `has_option_value`, `has_cell`, `has_text`,
  `has_link`, `has_link_text`, `input_value(s)`, `checkbox_checked`,
  `choice_checked`, `textarea_value`, `form_method`, `description`;
  plain string scanning, no parser dependency); `src/program.rs`
  (`stand_in_program`: a stand-in script for PostgreSQL's tools or an
  import script, written by a child process so running it never fails
  as busy, ETXTBSY).
- `crates/denkeeper-db/`: PostgreSQL access.
  - `build.rs`: rebuilds the crate when a migration is added (G5).
  - `src/database.rs`: `Database::connect` (retry, version gate, migrations;
    `connect_then` runs a step before the migrations).
  - `src/secret.rs`: `Secret`, a string kept out of logs.
  - `src/host_settings.rs`: the API key row (D11), the dry run choice
    (D178); `src/planned_action.rs`: what dry run mode planned; `src/naming_settings.rs`:
    the naming settings row (D42); `src/client_settings.rs`: the indexer and download
    client settings rows (D53); `src/custom_filter.rs`: saved filters
    (D110); `src/auth.rs`: UI
    accounts, sessions and sign-in settings (D29).
  - `src/library/`: tags (`tag.rs`), auto tagging rules (`auto_tag.rs`, D122), series, episodes (`episode.rs`: content without numbers; the
    `display_*`, `episode_file_id` and `episode_file_quality_id` columns
    are trigger-kept copies, migrations 19 and 22; `season_statistics` and `ordering_statistics` are
    trigger-kept too, migration 21), orderings and their entries (`ordering.rs`;
    scene numbering's storage, `scene_numbering.rs`, D77), episode files and
    coverage (`episode_file.rs`), extra files (`extra_file.rs`, D69)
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
    definitions and profiles; D100), `movie_history.rs` (D135; its event types in
    `movie_history_event.rs`),
    `movie_blocklist.rs` (D136), `movie_pending.rs` (D137),
    `movie_file.rs` and `movie_naming.rs` (movie files, Radarr's naming
    settings; D141; its metadata settings, D155), `movie_extra_file.rs` (their extras; D146),
    `movie_collection.rs` (collections, their tags and movies; D157),
    `movie_exclusion.rs` (import list exclusions; D159),
    `movie_delay_profile.rs` and `movie_release_profile.rs` (D105),
    `movie_import_list.rs` (import lists, the sync level; D160),
    `movie_list_sync.rs` (their items and statuses, D161; the listed
    movies' TMDB details, D162),
    `movie_credit.rs` (cast and crew; D147), `movie_version.rs` (extra
    versions and their files, beside `movie_files`, their downloads'
    and history's links; D186).
  - `src/music/`: the music library (D177): `music_profile.rs` (Lidarr's
    quality definitions, quality and metadata profiles),
    `music_folder_album.rs` (Music > Library Import's album groups,
    `music_folder_albums`, migration 131; D198),
    `music_local_album.rs` (storing a local album with its artist,
    release and tracks; D198), `music_leftover.rs` (the copies Library
    Import left, for Cleanup, each naming its track; D198, D204),
    `music_library_reset.rs` (the music library's records counted and
    cleared at once; D217), `music_album_card.rs` (the Albums
    view's cards; D198),
    `music_artist.rs` (artists, their metadata, albums, releases and
    tracks; what a refresh writes), `music_album.rs` (albums as the
    API shows and edits them), `music_root_folder.rs` (music root
    folders with Lidarr's settings), `music_delay_profile.rs` and
    `music_release_profile.rs` (Lidarr's delay and release profiles),
    `music_exclusion.rs` (Lidarr's import list exclusions),
    `music_import_list.rs` (Lidarr's import lists),
    `music_match_data.rs` (what music matching and decisions read, the
    Wanted lists),
    `music_history.rs` (its event types in `music_history_event.rs`) and
    `music_blocklist.rs` (Lidarr's history and
    blocklist), `music_pending.rs` (its pending releases),
    `track_file.rs` (track files and the tracks they hold),
    `music_candidates.rs` (library releases as identification reads
    them, an album's import facts, a release's naming inputs),
    `music_extra_file.rs` (track files' lyric and other extra files,
    the metadata consumers' files),
    `music_naming.rs` (Lidarr's naming
    settings row).
  - `src/imports.rs`: import runs and their staged library items
    (`import_runs`, `import_items`, migration 129; D194): claimed with
    `SKIP LOCKED`, counts and outcomes for the page.
  - `src/commands/command.rs`: `Command` rows, status/priority/trigger enums, `NewCommand`.
  - `src/commands/command_activity.rs`: the running commands and the queued
    count for the UI's sidebar, housekeeping left out, in one statement (D219).
  - `src/commands/command_names.rs`: one `const` per command name (the wire
    names every crate registers, queues and matches).
  - `src/commands/queue.rs`: queue SQL (push, claim, lease, finish, recover, cancel, trim;
    pausing and cancelling all, D191).
  - `src/commands/registry.rs`: `Registry` of command definitions and handlers.
  - `src/commands/worker.rs`: the `Worker` loop; `DISK_ACCESS`, held by
    disk commands, the poll's imports and the rescans (D181).
  - `src/commands/scheduled_task.rs`: scheduled task rows and claiming due ones.
  - `src/downloads/`: download client rows (one copy per library, linked;
    D130), stalled downloads and their setting (`stalled.rs`, D187), a deleted
    item's downloads (`deleted_downloads.rs`, D188), downloads waiting for
    removal, their later removal and its setting (`awaiting_removal.rs`),
    the library files Denkeeper made by a reflink with their sources'
    device, inode and size, for the cleanup (`reflinked_source.rs`,
    migration 141, D216), the downloads a season's files came from
    (`season_downloads.rs`) and seasons moved onto their pack, with their
    singles, gaps and the once-a-day search mark (`season_replacement.rs`,
    migration 147, D257),
    and tracked downloads (one poll per
    transaction, the queue read, state changes, grabs), remote path
    mappings (D41); by file: `tracked_download.rs`, `tracked_state.rs`
    (`TrackedState`, the stored and API state), `download_file.rs` (a
    download's files and what became of each; D8, D28),
    `pending_release.rs` (D38), `remote_path_mapping.rs`.
  - `src/indexers/`: indexer rows, one copy per library, linked (D129),
    and back-off status (`indexer_status.rs`); `src/history/`:
    history rows (`history_entry.rs`; event types in
    `history_event_type.rs`; incl. a download's grabs for a lost
    tracked row, D205; (event type an enum, quality as id and
    revision, JSON rebuilt from `qualities`, migration 23; older rows
    packed per series and year in `history_archive`, migration 24, read
    together with recent ones; filtered and sorted pages scan both, D203;
    rewrites lock the series first, migration 136, D206; open grabs stay,
    migration 137, D207); `src/blocklist/`: blocklist rows
    (`blocklist_entry.rs`);
    `src/profiles/`: quality definition, profile (with format scores),
    custom format, delay profile (D38) and release profile (D40) rows; `src/import_lists/`: import list rows (D45), exclusions (D46) and what
    the sync keeps: items, statuses, the clean library settings (D47); `src/connections/`: connection rows (one copy per library, linked;
    D131), the notification outbox (`outbox.rs`), notice data
    (`notice_data.rs`) and announced health issues (`health_state.rs`; D37); `src/metadata/`: metadata
    consumer rows, per library (`consumer.rs`; D70, D148); `src/log_events.rs`: the database log (D124);
    `src/health_dismissals.rs`: health issues hidden (D190);
    `src/save_provider_error.rs`; `src/constraint.rs`: the constraints a
    violation is told apart by, by name, and `violates`.
  - `lib.rs` and `commands/mod.rs` only declare modules and re-export (STYLE.md).
  - `migrations/`: embedded SQL migrations.
  - `schema.sql`: the schema the migrations build, generated by
    `tools/schema-snapshot.sh` (`pg_dump`, normalised); the current
    definition of every table, function and trigger. Never hand-edit.
  - `tools/schema-snapshot.sh`: writes `schema.sql` from a migrated
    database (`docs/dev-environment.md`, "The schema snapshot").
  - `tests/commands.rs`, `tests/library.rs`, `tests/downloads.rs`,
    `tests/profiles.rs`, `tests/import_lists.rs`, `tests/movie_qualities.rs`,
    `tests/music_profiles.rs`, `tests/connections.rs` (connections and
    the notification outbox), `tests/naming.rs`: database suites
    (`db-tests` feature). `tests/schema_snapshot.rs` runs the snapshot
    script against its migrated database and compares with `schema.sql`.
- `tools/db-perf/`: synthetic library seed (`seed.sql`) and the bench runner (D34).
- `tools/compare/`: timing and memory scripts (`bench.py`, `mem.py`) against upstream Sonarr
  (`docs/upstream-comparison.md`).
- `.github/ISSUE_TEMPLATE/`: the issue forms (bug, matching, download
  or import, client app, feature request) and `config.yml`, which sends
  setup questions to the guides.
- `.sqlx/`: offline query data for the sqlx macros; regenerate, never hand-edit.
- `docs/feature-research.md`: what upstream users ask for, with links and
  votes, and the gaps the D183 UX pass found (the order chosen: D184).
- `docs/install.md` (installing, upgrading, backups) and `docs/usage.md`
  (using it: libraries, imports, dry run mode, sign-in, other programs).
- `docs/config.example.toml`, `docs/nginx.example.conf`,
  `docs/denkeeper.example.service`: deployment examples.
- `docs/DECISIONS.md`: architecture decisions and lasting gotchas.
- `PLAN.md`: roadmap; read only the section for the current step.
- `FINDINGS.md`: upstream Sonarr behaviour with `file:line` evidence.
- `PROGRESS.md`: `## State` and `## Next` only.
- `HISTORY.md`: one "as built" entry per finished step. Search it, don't read it whole.
- `STYLE.md`: the Rust style guide; read in full before the first code edit.
- `clippy.toml`: clippy settings for STYLE.md's [lint] rules.

Add each new crate, module and test file to this map in the change that adds it.
