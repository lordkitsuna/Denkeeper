//! Commands built into the server. Later steps register theirs here too.

use std::future::Future;
use std::sync::Arc;
use std::time::Duration;

use denkeeper_db::commands::command_names;
use denkeeper_db::commands::{self, Command, CommandError, CommandFlags, HandlerResult, Registry};
use denkeeper_db::sqlx::PgPool;
use denkeeper_metadata::musicbrainz::mb_client::MusicBrainzClient;
use denkeeper_metadata::tmdb::TmdbClient;
use denkeeper_metadata::xem::XemClient;
use serde::Deserialize;
use serde_json::Value;

use crate::downloads;
use crate::folders::Folders;
use crate::import_job::import_progress::ImportProgress;
use crate::import_lists;
use crate::logs::log_files::LogFiles;
use crate::search::{rss_sync, search_commands};
use crate::{movie_commands, series_commands};

/// How long finished commands are kept (Sonarr: one day).
const KEEP_FINISHED: Duration = Duration::from_secs(24 * 60 * 60);

pub(crate) const NO_TMDB_KEY: &str =
    "No TMDB API key configured: set [metadata] tmdb_api_key or DENKEEPER_TMDB_API_KEY";

/// A refresh, rescan or import: long running, so exclusive commands wait
/// (Sonarr's `RefreshSeriesCommand`).
pub(crate) const LONG_RUNNING: CommandFlags = CommandFlags {
    requires_disk_access: false,
    is_exclusive: false,
    is_long_running: true,
};

/// A rename, move, retag or other file work: never two at once.
pub(crate) const DISK: CommandFlags = CommandFlags {
    requires_disk_access: true,
    is_exclusive: false,
    is_long_running: false,
};

/// A scan of downloads or folders: disk work that runs long.
pub(crate) const DISK_LONG_RUNNING: CommandFlags = CommandFlags {
    requires_disk_access: true,
    is_exclusive: false,
    is_long_running: true,
};

/// What the built-in commands' handlers are given. `tmdb` is `None` when
/// no TMDB key is configured; refreshes then fail with a message saying
/// so. `xem` is TheXEM for scene numbering after a refresh (D77); `None`
/// skips it. `folders` are where the covers are kept.
#[derive(Clone)]
pub(crate) struct CommandContext {
    pub(crate) pool: PgPool,
    pub(crate) tmdb: Option<Arc<TmdbClient>>,
    pub(crate) xem: Option<Arc<XemClient>>,
    pub(crate) folders: Folders,
}

impl CommandContext {
    /// Registers `handler` as `name`; each run gets its own copy of the
    /// context (a pool handle and the clients' `Arc`s).
    pub(crate) fn register<F, Fut>(
        &self,
        registry: &mut Registry,
        name: &str,
        flags: CommandFlags,
        handler: F,
    ) where
        F: Fn(Self, Command) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = HandlerResult> + Send + 'static,
    {
        let context = self.clone();
        registry.register(name, flags, move |command| {
            handler(context.clone(), command)
        });
    }
}

/// The registry of every command this build can run; see
/// [`CommandContext`] for `tmdb`, `xem` and `folders`. The server's start
/// adds the commands that need more (log files, MusicBrainz, the
/// settings).
pub fn registry(
    pool: PgPool,
    tmdb: Option<Arc<TmdbClient>>,
    xem: Option<Arc<XemClient>>,
    folders: Folders,
) -> Registry {
    crate::search::indexer_health::mark_started();
    let context = CommandContext {
        pool,
        tmdb,
        xem,
        folders,
    };
    let mut registry = Registry::new();
    register_housekeeping(&mut registry, &context);
    series_commands::register(&mut registry, &context);
    movie_commands::register(&mut registry, &context);
    register_music(&mut registry, &context);
    register_any_library(&mut registry, &context);
    register_downloads(&mut registry, &context);
    register_searches(&mut registry, &context);
    register_imports(&mut registry, &context);
    registry
}

/// The upkeep commands: the queue, the log, the recycle bin, backups and
/// the blocklist.
fn register_housekeeping(registry: &mut Registry, context: &CommandContext) {
    // Sonarr's `MessagingCleanupCommand`, every 5 minutes as Sonarr's
    // (the scheduler's `TASKS`).
    context.register(
        registry,
        command_names::MESSAGING_CLEANUP,
        CommandFlags::default(),
        |context, _| async move { messaging_cleanup(&context.pool).await },
    );
    // Upstream's `ClearLogCommand`: System > Events' Clear (D124).
    context.register(
        registry,
        command_names::CLEAR_LOG,
        CommandFlags::default(),
        |context, _| async move { clear_log(&context.pool).await },
    );
    // Upstream's `CleanUpRecycleBinCommand`, daily (D54).
    context.register(
        registry,
        command_names::CLEAN_UP_RECYCLE_BIN,
        DISK,
        |context, _| async move {
            crate::import::recycle_bin::clean_up_recycle_bin(&context.pool).await
        },
    );
    // Upstream's `BackupCommand` (D60).
    context.register(
        registry,
        command_names::BACKUP,
        DISK,
        |context, command| async move { crate::backup::run_backup(&context.pool, &command).await },
    );
    // Upstream's `ClearBlocklistCommand` (D26).
    context.register(
        registry,
        command_names::CLEAR_BLOCKLIST,
        CommandFlags::default(),
        |context, command| async move { clear_blocklist(&context.pool, &command).await },
    );
}

/// The music commands whose handlers need only the pool; `RefreshArtist`
/// and `RefreshAlbum` need MusicBrainz (`music_artists::register`).
fn register_music(registry: &mut Registry, context: &CommandContext) {
    // Denkeeper's own (D217): the music library's records cleared, a
    // backup first, from System > Library Reset.
    context.register(
        registry,
        command_names::RESET_MUSIC_LIBRARY,
        crate::music_library_reset::FLAGS,
        |context, command| async move {
            crate::music_library_reset::run(&context.pool, &command).await
        },
    );
    // Lidarr's `MoveArtistCommand`, queued by an artist PUT with
    // `moveFiles=true` and the artist editor (D177).
    context.register(
        registry,
        command_names::MOVE_ARTIST,
        DISK,
        |context, command| async move {
            crate::import::series_folder::move_artist(&context.pool, &command).await
        },
    );
    // Lidarr's `DownloadedAlbumsScanCommand` (D177), as scripts send it.
    context.register(
        registry,
        command_names::DOWNLOADED_ALBUMS_SCAN,
        DISK_LONG_RUNNING,
        |context, command| async move {
            crate::music_import::downloaded_albums_scan::run_downloaded_albums_scan(
                &context.pool,
                &context.folders,
                &command,
            )
            .await
        },
    );
    // Lidarr's `RescanFoldersCommand` (D177): its defaults are the
    // scheduled task's, every music root folder for changed files.
    context.register(
        registry,
        command_names::RESCAN_FOLDERS,
        DISK_LONG_RUNNING,
        |context, command| async move {
            crate::music_import::music_disk_scan::rescan_folders(
                &context.pool,
                &context.folders,
                &command,
            )
            .await
            .map_err(CommandError::new)
        },
    );
    // Lidarr's `RenameArtistCommand` (D177); its `RenameFilesCommand` is
    // the shows' `RenameFiles` with an `artistId`.
    context.register(
        registry,
        command_names::RENAME_ARTIST,
        DISK,
        |context, command| async move { rename_artist(&context.pool, &command).await },
    );
    // Lidarr's `RetagFilesCommand` and `RetagArtistCommand` (D177).
    context.register(
        registry,
        command_names::RETAG_FILES,
        DISK,
        |context, command| async move {
            crate::music_import::track_retag::retag_files(&context.pool, &context.folders, &command)
                .await
        },
    );
    context.register(
        registry,
        command_names::RETAG_ARTIST,
        DISK,
        |context, command| async move {
            crate::music_import::track_retag::retag_artists(
                &context.pool,
                &context.folders,
                &command,
            )
            .await
        },
    );
}

/// The file commands every library shares, told apart by their bodies.
fn register_any_library(registry: &mut Registry, context: &CommandContext) {
    // Upstream's `RenameFilesCommand` (D44), Radarr's with a `movieId`
    // (D143), Lidarr's with an `artistId` (D177).
    context.register(
        registry,
        command_names::RENAME_FILES,
        DISK,
        |context, command| async move { rename_files(&context.pool, &command).await },
    );
    // Upstream's `ManualImportCommand` (D63); Radarr's when its files
    // name movies (D151), Lidarr's when they name an artist (D177).
    context.register(
        registry,
        command_names::MANUAL_IMPORT,
        DISK,
        |context, command| async move {
            manual_import(&context.pool, &context.folders, &command).await
        },
    );
    // Denkeeper's own (D216): the library's hardlinked files replaced by
    // reflinks, from Media Management > Options.
    context.register(
        registry,
        command_names::CONVERT_HARDLINKS_TO_REFLINKS,
        DISK_LONG_RUNNING,
        |context, _| async move {
            crate::import::reflink_conversion::convert_hardlinks_to_reflinks(&context.pool).await
        },
    );
}

/// The download clients' polling and the cleanup after a deletion.
fn register_downloads(registry: &mut Registry, context: &CommandContext) {
    // Sonarr's `RefreshMonitoredDownloadsCommand`, and the deprecated
    // `CheckForFinishedDownload` that third-party apps still send.
    for name in [
        command_names::REFRESH_MONITORED_DOWNLOADS,
        command_names::CHECK_FOR_FINISHED_DOWNLOAD,
    ] {
        context.register(
            registry,
            name,
            CommandFlags::default(),
            |context, _| async move {
                downloads::monitor::refresh_monitored_downloads(&context.pool, &context.folders)
                    .await
            },
        );
    }
    // Denkeeper's removal of a deleted item's downloads (D188).
    context.register(
        registry,
        command_names::REMOVE_DELETED_DOWNLOADS,
        CommandFlags::default(),
        |context, command| async move {
            crate::downloads::cleanup::remove_deleted_downloads(&context.pool, &command).await
        },
    );
    // Removing what Activity > Cleanup confirmed, in the background (D256).
    context.register(
        registry,
        command_names::CLEAN_UP_DOWNLOADS,
        CommandFlags::default(),
        |context, command| async move {
            crate::downloads::cleanup::clean_up_downloads(&context.pool, &command).await
        },
    );
}

/// RSS sync, the held releases and every library's searches (D25).
fn register_searches(registry: &mut Registry, context: &CommandContext) {
    // Upstream's `RssSyncCommand`.
    context.register(
        registry,
        command_names::RSS_SYNC,
        CommandFlags::default(),
        |context, _| async move { rss_sync::rss_sync(&context.pool).await },
    );
    // Denkeeper's: seasons missing episodes moved onto their pack (D257).
    context.register(
        registry,
        command_names::FILL_SEASON_PACKS,
        CommandFlags::default(),
        |context, command| async move {
            crate::search::season_pack_fill::fill_season_packs(&context.pool, &command).await
        },
    );
    // Denkeeper's: the held releases on their own schedule, whatever the
    // RSS interval (D192).
    context.register(
        registry,
        command_names::PROCESS_PENDING_RELEASES,
        CommandFlags::default(),
        |context, _| async move { rss_sync::process_pending_releases(&context.pool).await },
    );
    context.register(
        registry,
        command_names::EPISODE_SEARCH,
        CommandFlags::default(),
        |context, command| async move {
            search_commands::episode_search(&context.pool, &command).await
        },
    );
    context.register(
        registry,
        command_names::SEASON_SEARCH,
        CommandFlags::default(),
        |context, command| async move {
            search_commands::season_search(&context.pool, &command).await
        },
    );
    context.register(
        registry,
        command_names::SERIES_SEARCH,
        CommandFlags::default(),
        |context, command| async move {
            search_commands::series_search(&context.pool, &command).await
        },
    );
    context.register(
        registry,
        command_names::MISSING_EPISODE_SEARCH,
        CommandFlags::default(),
        |context, command| async move {
            search_commands::missing_episode_search(&context.pool, &command).await
        },
    );
    context.register(
        registry,
        command_names::CUTOFF_UNMET_EPISODE_SEARCH,
        CommandFlags::default(),
        |context, command| async move {
            search_commands::cutoff_unmet_episode_search(&context.pool, &command).await
        },
    );
    // Denkeeper's search for a series' extra versions (D186).
    context.register(
        registry,
        command_names::SERIES_VERSIONS_SEARCH,
        CommandFlags::default(),
        |context, command| async move {
            crate::search::series_version_search::series_versions_search(&context.pool, &command)
                .await
        },
    );
    // Radarr's `MoviesSearchCommand` (D139).
    context.register(
        registry,
        command_names::MOVIES_SEARCH,
        CommandFlags::default(),
        |context, command| async move {
            crate::movie_search::movie_search_commands::movies_search(&context.pool, &command).await
        },
    );
    // Radarr's `MissingMoviesSearchCommand` (D140).
    context.register(
        registry,
        command_names::MISSING_MOVIES_SEARCH,
        CommandFlags::default(),
        |context, command| async move {
            crate::movie_search::movie_search_commands::missing_movies_search(
                &context.pool,
                &command,
            )
            .await
        },
    );
    // Radarr's `CutoffUnmetMoviesSearchCommand` (D141).
    context.register(
        registry,
        command_names::CUTOFF_UNMET_MOVIES_SEARCH,
        CommandFlags::default(),
        |context, command| async move {
            crate::movie_search::movie_search_commands::cutoff_unmet_movies_search(
                &context.pool,
                &command,
            )
            .await
        },
    );
    // Denkeeper's search for a movie's extra versions (D186).
    context.register(
        registry,
        command_names::MOVIE_VERSIONS_SEARCH,
        CommandFlags::default(),
        |context, command| async move {
            crate::movie_search::movie_version_search::movie_versions_search(
                &context.pool,
                &command,
            )
            .await
        },
    );
    // Lidarr's `AlbumSearchCommand`, `MissingAlbumSearchCommand`,
    // `CutoffUnmetAlbumSearchCommand` and `ArtistSearchCommand` (D177).
    context.register(
        registry,
        command_names::ALBUM_SEARCH,
        CommandFlags::default(),
        |context, command| async move {
            crate::music_search::music_search_commands::album_search(&context.pool, &command).await
        },
    );
    context.register(
        registry,
        command_names::MISSING_ALBUM_SEARCH,
        CommandFlags::default(),
        |context, command| async move {
            crate::music_search::music_search_commands::missing_album_search(
                &context.pool,
                &command,
            )
            .await
        },
    );
    context.register(
        registry,
        command_names::CUTOFF_UNMET_ALBUM_SEARCH,
        CommandFlags::default(),
        |context, command| async move {
            crate::music_search::music_search_commands::cutoff_unmet_album_search(
                &context.pool,
                &command,
            )
            .await
        },
    );
    context.register(
        registry,
        command_names::ARTIST_SEARCH,
        CommandFlags::default(),
        |context, command| async move {
            crate::music_search::music_search_commands::artist_search(&context.pool, &command).await
        },
    );
}

/// The Sonarr and Radarr imports and the import lists; the Lidarr import
/// needs MusicBrainz (`lidarr_import::lidarr_run::register`).
fn register_imports(registry: &mut Registry, context: &CommandContext) {
    // D35: importing a Sonarr database; the report is the message.
    context.register(
        registry,
        command_names::IMPORT_SONARR,
        LONG_RUNNING,
        |context, command| async move {
            import_sonarr(&context.pool, context.tmdb.as_deref(), &command).await
        },
    );
    // The Radarr import (D176), as `ImportSonarr`.
    context.register(
        registry,
        command_names::IMPORT_RADARR,
        LONG_RUNNING,
        |context, command| async move {
            import_radarr(&context.pool, context.tmdb.as_deref(), &command).await
        },
    );
    // `ImportListSync` (D47) without MusicBrainz; the server's start
    // registers it again with its client, for the music lists (D177).
    register_import_list_sync(
        registry,
        context.pool.clone(),
        context.tmdb.clone(),
        None,
        context.folders.clone(),
    );
}

/// Sonarr's `MessagingCleanupCommand`: finished commands past a day,
/// expired sign-in sessions and downloads long gone.
async fn messaging_cleanup(pool: &PgPool) -> HandlerResult {
    let removed = commands::trim(pool, KEEP_FINISHED)
        .await
        .map_err(|error| CommandError::new(format!("Could not trim commands: {error}")))?;
    // Expired sign-in sessions go too, rather than on each request.
    let sessions = denkeeper_db::auth::delete_expired_sessions(pool, chrono::Utc::now())
        .await
        .map_err(|error| CommandError::new(format!("Could not delete sessions: {error}")))?;
    // Downloads gone from their clients 30 days ago (D181).
    let gone = denkeeper_db::downloads::delete_gone_tracked_downloads(
        pool,
        chrono::Utc::now() - chrono::TimeDelta::days(30),
    )
    .await
    .map_err(|error| CommandError::new(format!("Could not forget downloads: {error}")))?;
    Ok(Some(format!(
        "Removed {removed} finished commands, {sessions} expired sessions and {gone} downloads gone long ago"
    )))
}

async fn clear_log(pool: &PgPool) -> HandlerResult {
    let removed = denkeeper_db::log_events::clear_log_events(pool)
        .await
        .map_err(|error| CommandError::new(format!("Could not clear the log: {error}")))?;
    Ok(Some(format!("Removed {removed} log events")))
}

/// Clears the blocklist of the API the command was sent to
/// (`api::command_routes`); the shows' without one, as the UI's Clear
/// button sends it.
async fn clear_blocklist(pool: &PgPool, command: &Command) -> HandlerResult {
    use denkeeper_db::blocklist::BlocklistLibrary;
    let library = match command.body.get("library").and_then(Value::as_str) {
        Some("movies") => BlocklistLibrary::Movies,
        Some("music") => BlocklistLibrary::Music,
        _ => BlocklistLibrary::Series,
    };
    let removed = denkeeper_db::blocklist::clear_blocklist(pool, library)
        .await
        .map_err(|error| CommandError::new(format!("Database error: {error}")))?;
    Ok(Some(format!("{removed} blocklist item(s) removed")))
}

/// `ManualImport` for the library its files name: music, movies, or the
/// shows. `folders` has the covers the metadata files copy.
async fn manual_import(pool: &PgPool, folders: &Folders, command: &Command) -> HandlerResult {
    if crate::music_import::music_manual_import::is_music_import(&command.body) {
        crate::music_import::music_manual_import::run_music_manual_import(pool, folders, command)
            .await
    } else if crate::import::movie_manual_import::is_movie_import(&command.body) {
        crate::import::movie_manual_import::run_movie_manual_import(pool, folders, command).await
    } else {
        crate::import::manual_import::run_manual_import(pool, folders, command).await
    }
}

/// Registers `ArchiveLogFiles` (D33): moves daily log files past their
/// retention into `archive.log.zst`. Without a log folder it does nothing.
pub fn register_log_archive(registry: &mut Registry, log_files: Option<LogFiles>) {
    registry.register(command_names::ARCHIVE_LOG_FILES, CommandFlags::default(), move |_| {
        let log_files = log_files.clone();
        async move {
            let Some(files) = log_files else {
                return Ok(Some("Log files are off".to_owned()));
            };
            let report = files
                .archive_old(chrono::Utc::now().date_naive())
                .await
                .map_err(|error| CommandError::new(format!("Archiving log files failed: {error}")))?;
            Ok(Some(match report.fallback {
                0 => format!("{} log file(s) archived", report.archived),
                fallback => format!(
                    "{} log file(s) archived ({fallback} with the built-in compressor: install zstd for smaller archives)",
                    report.archived
                ),
            }))
        }
    });
}

/// Registers `ArchiveHistory` (D34, migration 24): packs history older
/// than `archive_after_days` into the compressed archive; 0 turns it off.
pub fn register_history_archive(registry: &mut Registry, pool: PgPool, archive_after_days: u32) {
    registry.register(
        command_names::ARCHIVE_HISTORY,
        CommandFlags::default(),
        move |_| {
            let pool = pool.clone();
            async move {
                if archive_after_days == 0 {
                    return Ok(Some("History archiving is off".to_owned()));
                }
                let cutoff = chrono::Utc::now() - chrono::Days::new(u64::from(archive_after_days));
                let moved = denkeeper_db::history::archive_history(&pool, cutoff)
                    .await
                    .map_err(|error| {
                        CommandError::new(format!("Archiving history failed: {error}"))
                    })?;
                Ok(Some(format!("{moved} history event(s) archived")))
            }
        },
    );
}

/// Registers `ImportListSync` (upstream's `ImportListSyncCommand`, D47):
/// every list due, or the one its body names. The music lists sync
/// through `musicbrainz` (D177); none leaves them unsynced. A movie the
/// lists' clean removes loses its covers from `folders`.
pub fn register_import_list_sync(
    registry: &mut Registry,
    pool: PgPool,
    tmdb: Option<Arc<TmdbClient>>,
    musicbrainz: Option<Arc<MusicBrainzClient>>,
    folders: Folders,
) {
    registry.register(
        command_names::IMPORT_LIST_SYNC,
        CommandFlags::default(),
        move |command| {
            let pool = pool.clone();
            let tmdb = tmdb.clone();
            let musicbrainz = musicbrainz.clone();
            let folders = folders.clone();
            async move {
                import_lists::list_sync::import_list_sync(
                    &pool,
                    tmdb.as_deref(),
                    musicbrainz.as_deref(),
                    &folders,
                    &command,
                )
                .await
            }
        },
    );
}

/// Registers `CheckHealth` (upstream's `CheckHealthCommand`). Checks run
/// on every `GET /api/v5/health`; this one also tells connections about
/// issues that started or ended since the last run (D37).
pub fn register_health_check(registry: &mut Registry, pool: PgPool, api_key_length: usize) {
    registry.register(
        command_names::CHECK_HEALTH,
        CommandFlags::default(),
        move |_| {
            let pool = pool.clone();
            async move {
                let database = |error: denkeeper_db::sqlx::Error| {
                    CommandError::new(format!("Database error: {error}"))
                };
                // One Denkeeper, one announcement: every library's issues,
                // merged by source (D168, D177).
                let shows = crate::health::health_checks::health_report(
                    &pool,
                    api_key_length,
                    denkeeper_profiles::Library::Series,
                )
                .await
                .map_err(database)?;
                let movies = crate::health::health_checks::health_report(
                    &pool,
                    api_key_length,
                    denkeeper_profiles::Library::Movies,
                )
                .await
                .map_err(database)?;
                let music = crate::health::health_checks::health_report(
                    &pool,
                    api_key_length,
                    denkeeper_profiles::Library::Music,
                )
                .await
                .map_err(database)?;
                // Quiet: the checks with a current issue the user dismissed or
                // snoozed; a dismissal for good whose issue is gone is deleted,
                // so the issue's return is a new one (D192).
                let dismissals = denkeeper_db::health_dismissals::health_dismissals(&pool)
                    .await
                    .map_err(database)?;
                let quiet = crate::notifications::health_announce::quiet_sources(
                    &dismissals,
                    &[
                        (denkeeper_profiles::Library::Series, shows.as_slice()),
                        (denkeeper_profiles::Library::Movies, movies.as_slice()),
                        (denkeeper_profiles::Library::Music, music.as_slice()),
                    ],
                );
                let stale = &quiet.stale_dismissals;
                denkeeper_db::health_dismissals::prune_health_dismissals(&pool, stale)
                    .await
                    .map_err(database)?;
                let quiet = quiet.sources;
                let issues = crate::health::health_checks::merged(
                    crate::health::health_checks::merged(shows, movies),
                    music,
                );
                let in_grace = chrono::Utc::now() - crate::api::system_routes::started()
                    < chrono::Duration::minutes(
                        crate::notifications::health_announce::GRACE_MINUTES,
                    );
                let (started, ended) = crate::notifications::health_announce::announce(
                    &pool, &issues, in_grace, &quiet,
                )
                .await
                .map_err(database)?;
                for issue in &issues {
                    tracing::debug!(
                        source = issue.source,
                        reason = issue.reason,
                        "{}",
                        issue.message
                    );
                }
                if started + ended > 0 {
                    tracing::info!(started, ended, "health changed");
                }
                Ok(Some(format!("{} health issue(s)", issues.len())))
            }
        },
    );
}

/// `ImportSonarr`'s arguments: `path` to `sonarr.db` and `dryRun`.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ImportArguments {
    pub(crate) path: String,
    #[serde(default)]
    pub(crate) dry_run: bool,
}

/// Runs the import (D35); its report is the command's message. A report
/// with failed items is still a result: the report says which. The run's
/// progress is recorded, and its series are added in the background
/// (D194).
async fn import_sonarr(
    pool: &PgPool,
    tmdb: Option<&TmdbClient>,
    command: &Command,
) -> HandlerResult {
    let arguments: ImportArguments = serde_json::from_value(command.body.clone())
        .map_err(|error| CommandError::new(format!("ImportSonarr needs a path: {error}")))?;
    let progress = start_import(pool, "sonarr", &arguments, command).await?;
    let result = crate::sonarr_import::import_run::run_import_with(
        pool,
        tmdb,
        std::path::Path::new(&arguments.path),
        "sqlite3",
        arguments.dry_run,
        &progress,
    )
    .await
    .map(|report| (report.text(), report.items));
    end_import(pool, &progress, "Sonarr", result).await
}

/// Runs the Radarr import (D176), as [`import_sonarr`]; same arguments.
async fn import_radarr(
    pool: &PgPool,
    tmdb: Option<&TmdbClient>,
    command: &Command,
) -> HandlerResult {
    let arguments: ImportArguments = serde_json::from_value(command.body.clone())
        .map_err(|error| CommandError::new(format!("ImportRadarr needs a path: {error}")))?;
    let progress = start_import(pool, "radarr", &arguments, command).await?;
    let result = crate::radarr_import::radarr_run::run_radarr_import_with(
        pool,
        tmdb,
        std::path::Path::new(&arguments.path),
        "sqlite3",
        arguments.dry_run,
        &progress,
    )
    .await
    .map(|report| (report.text(), report.items));
    end_import(pool, &progress, "Radarr", result).await
}

/// An import command's run (D194); refused while an earlier import from
/// the same program is still adding its library.
pub(crate) async fn start_import(
    pool: &PgPool,
    program: &str,
    arguments: &ImportArguments,
    command: &Command,
) -> Result<ImportProgress, CommandError> {
    if !arguments.dry_run {
        crate::import_job::library_job::refuse_while_adding(pool, program).await?;
    }
    ImportProgress::start(
        pool,
        program,
        arguments.dry_run,
        Some(command.id),
        &arguments.path,
    )
    .await
    .map_err(|error| CommandError::new(format!("Starting the import failed: {error}")))
}

/// Ends an import command: its report and staged items, or its error,
/// into the run and the command's message.
pub(crate) async fn end_import<E: std::fmt::Display>(
    pool: &PgPool,
    progress: &ImportProgress,
    app: &str,
    result: Result<(String, Vec<(String, Value)>), E>,
) -> HandlerResult {
    match result {
        Ok((report, items)) => {
            match crate::import_job::library_job::after_import(pool, progress, &report, &items)
                .await
            {
                Ok(report) => Ok(Some(report)),
                Err(error) => {
                    let message = format!("Queuing the library to add failed: {error}");
                    progress.finish(true, &message).await;
                    Err(CommandError::new(message))
                }
            }
        }
        Err(error) => {
            let message = format!("Importing from {app} failed: {error}");
            progress.finish(true, &message).await;
            Err(CommandError::new(message))
        }
    }
}

/// A command a handler queues after its own work, as upstream's event
/// handlers push one: unspecified trigger, the registered defaults of
/// the searches queued this way.
pub(crate) fn follow_up(name: &str, body: Value) -> commands::NewCommand {
    commands::NewCommand {
        name: name.to_owned(),
        body,
        priority: commands::Priority::Normal,
        trigger: commands::Trigger::Unspecified,
        flags: CommandFlags::default(),
        send_updates_to_client: false,
        update_scheduled_task: true,
        client_user_agent: None,
        max_attempts: 2,
        suppress_messages: false,
    }
}

/// `RenameFilesCommand`'s arguments.
#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct RenameFilesArguments {
    #[serde(default)]
    series_id: i32,
    /// Radarr's `RenameFilesCommand` names a movie instead (D143).
    #[serde(default)]
    movie_id: i32,
    /// Lidarr's names an artist (D177).
    #[serde(default)]
    artist_id: i32,
    #[serde(default)]
    files: Vec<i32>,
}

async fn rename_files(pool: &PgPool, command: &Command) -> HandlerResult {
    let arguments =
        denkeeper_api::case_insensitive::from_value::<RenameFilesArguments>(command.body.clone())
            .map_err(|error| CommandError::new(format!("Invalid RenameFiles arguments: {error}")))?;
    if arguments.artist_id != 0 && arguments.series_id == 0 && arguments.movie_id == 0 {
        let result = crate::music_import::track_rename::rename_track_files(
            pool,
            arguments.artist_id,
            Some(&arguments.files),
        )
        .await
        .map_err(|error| CommandError::new(format!("Database error: {error}")))?
        .ok_or_else(|| {
            CommandError::new(format!("Artist {} doesn't exist", arguments.artist_id))
        })?;
        return Ok(Some(format!(
            "{} selected track files renamed for {}",
            result.renamed, result.title
        )));
    }
    if arguments.movie_id != 0 && arguments.series_id == 0 {
        let result = crate::import::movie_rename::rename_movie_files(
            pool,
            arguments.movie_id,
            Some(&arguments.files),
        )
        .await
        .map_err(|error| CommandError::new(format!("Database error: {error}")))?
        .ok_or_else(|| CommandError::new(format!("Movie {} doesn't exist", arguments.movie_id)))?;
        return Ok(Some(format!(
            "{} selected movie files renamed for {}",
            result.renamed, result.title
        )));
    }
    let result = crate::import::rename::rename_series_files(
        pool,
        arguments.series_id,
        Some(&arguments.files),
    )
    .await
    .map_err(|error| CommandError::new(format!("Database error: {error}")))?
    .ok_or_else(|| CommandError::new(format!("Series {} doesn't exist", arguments.series_id)))?;
    Ok(Some(format!(
        "{} selected episode files renamed for {}",
        result.renamed, result.title
    )))
}

/// `RenameArtistCommand`'s arguments.
#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct RenameArtistArguments {
    #[serde(default)]
    artist_ids: Vec<i32>,
}

/// Lidarr's `RenameArtistCommand` (D177): every file of each artist; its
/// message is the last artist's.
async fn rename_artist(pool: &PgPool, command: &Command) -> HandlerResult {
    let arguments =
        denkeeper_api::case_insensitive::from_value::<RenameArtistArguments>(command.body.clone())
            .map_err(|error| {
                CommandError::new(format!("Invalid RenameArtist arguments: {error}"))
            })?;
    let mut message = None;
    for id in arguments.artist_ids {
        let result = crate::music_import::track_rename::rename_track_files(pool, id, None)
            .await
            .map_err(|error| CommandError::new(format!("Database error: {error}")))?;
        if let Some(result) = result {
            message = Some(format!(
                "{} track files renamed for {}",
                result.renamed, result.title
            ));
        }
    }
    Ok(message)
}

/// Upstream's `RescanAfterRefreshType`: `always`, `afterManual` (a refresh
/// a user started) or `never`. The shows' and the movies' refreshes
/// share it.
pub(crate) fn rescan_after_refresh(
    setting: &str,
    trigger: denkeeper_db::commands::Trigger,
) -> bool {
    match setting {
        "never" => false,
        "afterManual" => trigger == denkeeper_db::commands::Trigger::Manual,
        _ => true,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Utc;
    use denkeeper_db::commands::{CommandResult, Priority, Status, Trigger};
    use denkeeper_db::sqlx::postgres::PgPoolOptions;
    use serde_json::json;

    #[test]
    fn rescans_after_refresh_follow_the_setting() {
        assert!(
            rescan_after_refresh("always", Trigger::Scheduled),
            "always rescans after a scheduled refresh"
        );
        assert!(
            rescan_after_refresh("afterManual", Trigger::Manual),
            "afterManual rescans after a manual refresh"
        );
        assert!(
            !rescan_after_refresh("afterManual", Trigger::Scheduled),
            "afterManual skips the rescan after a scheduled refresh"
        );
        assert!(
            !rescan_after_refresh("never", Trigger::Manual),
            "never skips the rescan even after a manual refresh"
        );
    }

    #[tokio::test]
    async fn refresh_without_a_tmdb_key_fails_with_instructions() {
        let pool = PgPoolOptions::new()
            .connect_lazy("postgres://127.0.0.1:1/unused")
            .unwrap();
        // Never touched: the command fails before any file is written.
        let folders = crate::folders::Folders::under(std::path::Path::new("/unused"));
        let registry = registry(pool, None, None, folders);
        let command = Command {
            id: 1,
            name: "RefreshSeries".to_owned(),
            body: json!({}),
            priority: Priority::Normal,
            trigger: Trigger::Manual,
            status: Status::Started,
            result: CommandResult::Unknown,
            message: None,
            exception: None,
            requires_disk_access: false,
            is_exclusive: false,
            is_long_running: true,
            send_updates_to_client: true,
            update_scheduled_task: true,
            client_user_agent: None,
            queued_at: Utc::now(),
            started_at: None,
            ended_at: None,
            state_changed_at: Utc::now(),
            attempts: 1,
            max_attempts: 2,
            suppress_messages: false,
        };
        let definition = registry.get("refreshseries").unwrap();
        assert!(
            definition.flags.is_long_running,
            "long running, as upstream"
        );
        let error = definition.start(command).await.unwrap_err();
        assert!(error.message.contains("tmdb_api_key"), "{}", error.message);
    }
}
