//! Commands built into the server. Later steps register theirs here too.

use std::future::Future;
use std::sync::Arc;
use std::time::Duration;

use denkeeper_db::commands::command_names;
use denkeeper_db::commands::{self, Command, CommandError, CommandFlags, HandlerResult, Registry};
use denkeeper_db::library::{self, MetadataProvider};
use denkeeper_db::sqlx::PgPool;
use denkeeper_metadata::musicbrainz::mb_client::MusicBrainzClient;
use denkeeper_metadata::tmdb::TmdbClient;
use denkeeper_metadata::xem::XemClient;
use serde::Deserialize;
use serde_json::Value;

use crate::downloads;
use crate::import_job::import_progress::ImportProgress;
use crate::import_lists;
use crate::logs::log_files::LogFiles;
use crate::search::{rss_sync, search_commands};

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
/// skips it.
#[derive(Clone)]
pub(crate) struct CommandContext {
    pub(crate) pool: PgPool,
    pub(crate) tmdb: Option<Arc<TmdbClient>>,
    pub(crate) xem: Option<Arc<XemClient>>,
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
/// [`CommandContext`] for `tmdb` and `xem`. The server's start adds the
/// commands that need more (log files, MusicBrainz, the settings).
pub fn registry(
    pool: PgPool,
    tmdb: Option<Arc<TmdbClient>>,
    xem: Option<Arc<XemClient>>,
) -> Registry {
    crate::search::indexer_health::mark_started();
    let context = CommandContext { pool, tmdb, xem };
    let mut registry = Registry::new();
    register_housekeeping(&mut registry, &context);
    register_series(&mut registry, &context);
    register_movies(&mut registry, &context);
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

/// The shows' refresh, rescan, rename, move and download scan.
fn register_series(registry: &mut Registry, context: &CommandContext) {
    // Sonarr's `RefreshSeriesCommand`.
    context.register(
        registry,
        command_names::REFRESH_SERIES,
        LONG_RUNNING,
        |context, command| async move {
            refresh(
                &context.pool,
                context.tmdb.as_deref(),
                context.xem.as_deref(),
                &command,
            )
            .await
        },
    );
    // Upstream's `RescanSeriesCommand`: one series, or all (D28).
    context.register(
        registry,
        command_names::RESCAN_SERIES,
        LONG_RUNNING,
        |context, command| async move {
            rescan(&context.pool, context.tmdb.as_deref(), &command).await
        },
    );
    // Upstream's `RenameSeriesCommand` (D44).
    context.register(
        registry,
        command_names::RENAME_SERIES,
        DISK,
        |context, command| async move { rename_series(&context.pool, &command).await },
    );
    // Upstream's `MoveSeriesCommand`, queued by a series PUT with
    // `moveFiles=true` (D49).
    context.register(
        registry,
        command_names::MOVE_SERIES,
        DISK,
        |context, command| async move {
            crate::import::series_folder::move_series(&context.pool, &command).await
        },
    );
    // Upstream's `DownloadedEpisodesScanCommand` (D68), as scripts send it.
    context.register(
        registry,
        command_names::DOWNLOADED_EPISODES_SCAN,
        DISK_LONG_RUNNING,
        |context, command| async move {
            crate::import::manual_import::run_downloaded_episodes_scan(&context.pool, &command)
                .await
        },
    );
}

/// The movies' refresh, collections, rescan, rename, move and download
/// scan.
fn register_movies(registry: &mut Registry, context: &CommandContext) {
    // Radarr's `RefreshMovieCommand` (D101): `movieIds`, or every movie.
    context.register(
        registry,
        command_names::REFRESH_MOVIE,
        LONG_RUNNING,
        |context, command| async move {
            refresh_movies(&context.pool, context.tmdb.as_deref(), &command).await
        },
    );
    // Radarr's `RefreshCollectionsCommand` (D157).
    context.register(
        registry,
        command_names::REFRESH_COLLECTIONS,
        LONG_RUNNING,
        |context, command| async move {
            crate::movie_collections::refresh_collections(
                &context.pool,
                context.tmdb.as_deref(),
                &command,
            )
            .await
        },
    );
    // Radarr's `RescanMovieCommand` (D144).
    context.register(
        registry,
        command_names::RESCAN_MOVIE,
        LONG_RUNNING,
        |context, command| async move { rescan_movies(&context.pool, &command).await },
    );
    // Radarr's `RenameMovieCommand` (D143); its `RenameFilesCommand` is
    // the shows' `RenameFiles` with a `movieId`.
    context.register(
        registry,
        command_names::RENAME_MOVIE,
        DISK,
        |context, command| async move { rename_movie(&context.pool, &command).await },
    );
    // Radarr's `MoveMovieCommand`, queued by a movie PUT with
    // `moveFiles=true` (D145).
    context.register(
        registry,
        command_names::MOVE_MOVIE,
        DISK,
        |context, command| async move {
            crate::import::series_folder::move_movie(&context.pool, &command).await
        },
    );
    // Radarr's `DownloadedMoviesScanCommand` (D151), as scripts send it.
    context.register(
        registry,
        command_names::DOWNLOADED_MOVIES_SCAN,
        DISK_LONG_RUNNING,
        |context, command| async move {
            crate::import::movie_manual_import::run_downloaded_movies_scan(&context.pool, &command)
                .await
        },
    );
}

/// The music commands whose handlers need only the pool; `RefreshArtist`
/// and `RefreshAlbum` need MusicBrainz (`music_artists::register`).
fn register_music(registry: &mut Registry, context: &CommandContext) {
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
            crate::music_import::music_disk_scan::rescan_folders(&context.pool, &command)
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
            crate::music_import::track_retag::retag_files(&context.pool, &command).await
        },
    );
    context.register(
        registry,
        command_names::RETAG_ARTIST,
        DISK,
        |context, command| async move {
            crate::music_import::track_retag::retag_artists(&context.pool, &command).await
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
        |context, command| async move { manual_import(&context.pool, &command).await },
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
                downloads::monitor::refresh_monitored_downloads(&context.pool).await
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
    register_import_list_sync(registry, context.pool.clone(), context.tmdb.clone(), None);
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
/// shows.
async fn manual_import(pool: &PgPool, command: &Command) -> HandlerResult {
    if crate::music_import::music_manual_import::is_music_import(&command.body) {
        crate::music_import::music_manual_import::run_music_manual_import(pool, command).await
    } else if crate::import::movie_manual_import::is_movie_import(&command.body) {
        crate::import::movie_manual_import::run_movie_manual_import(pool, command).await
    } else {
        crate::import::manual_import::run_manual_import(pool, command).await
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
/// through `musicbrainz` (D177); none leaves them unsynced.
pub fn register_import_list_sync(
    registry: &mut Registry,
    pool: PgPool,
    tmdb: Option<Arc<TmdbClient>>,
    musicbrainz: Option<Arc<MusicBrainzClient>>,
) {
    registry.register(
        command_names::IMPORT_LIST_SYNC,
        CommandFlags::default(),
        move |command| {
            let pool = pool.clone();
            let tmdb = tmdb.clone();
            let musicbrainz = musicbrainz.clone();
            async move {
                import_lists::list_sync::import_list_sync(
                    &pool,
                    tmdb.as_deref(),
                    musicbrainz.as_deref(),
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

async fn queue_series_added(
    pool: &PgPool,
    series_id: i32,
) -> Result<(), denkeeper_db::sqlx::Error> {
    use crate::notifications::notice_builder;
    let mut transaction = pool.begin().await?;
    let notice = notice_builder::series_notice(
        &mut transaction,
        denkeeper_notifications::Event::SeriesAdd,
        series_id,
        &[],
    )
    .await?;
    notice_builder::queue(&mut transaction, &notice).await?;
    transaction.commit().await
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
    .map(|report| (report.text(), report.staged));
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
    .map(|report| (report.text(), report.staged));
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

/// Ends an import command: its report and staged count, or its error,
/// into the run and the command's message.
pub(crate) async fn end_import<E: std::fmt::Display>(
    pool: &PgPool,
    progress: &ImportProgress,
    app: &str,
    result: Result<(String, usize), E>,
) -> HandlerResult {
    match result {
        Ok((report, staged)) => {
            crate::import_job::library_job::after_import(pool, progress, &report, staged)
                .await
                .map_err(|error| {
                    CommandError::new(format!("Queuing the library to add failed: {error}"))
                })?;
            Ok(Some(report))
        }
        Err(error) => {
            let message = format!("Importing from {app} failed: {error}");
            progress.finish(true, &message).await;
            Err(CommandError::new(message))
        }
    }
}

/// `RefreshSeriesCommand`'s arguments: `seriesIds`, or the older single
/// `seriesId`, in any letter case. Neither means every series.
#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct RefreshArguments {
    #[serde(default)]
    series_ids: Vec<i32>,
    #[serde(default)]
    series_id: Option<i32>,
}

fn series_to_refresh(body: &Value) -> Result<Vec<i32>, CommandError> {
    let arguments = denkeeper_api::case_insensitive::from_value::<RefreshArguments>(body.clone())
        .map_err(|error| {
        CommandError::new(format!("Invalid RefreshSeries arguments: {error}"))
    })?;
    let mut ids = arguments.series_ids;
    if ids.is_empty() {
        ids.extend(arguments.series_id.filter(|id| *id > 0));
    }
    Ok(ids)
}

/// `RefreshMovieCommand`'s arguments, in any letter case.
#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct RefreshMovieArguments {
    #[serde(default)]
    movie_ids: Vec<i32>,
    /// Radarr's `IsNewMovie`: a new movie's folder is always scanned.
    #[serde(default)]
    is_new_movie: bool,
}

/// Refreshes the movies named, or every movie; one failing doesn't stop
/// the others, and the command fails at the end naming them.
async fn refresh_movies(
    pool: &PgPool,
    tmdb: Option<&TmdbClient>,
    command: &Command,
) -> HandlerResult {
    let Some(tmdb) = tmdb else {
        return Err(CommandError::new(NO_TMDB_KEY.to_owned()));
    };
    let arguments =
        denkeeper_api::case_insensitive::from_value::<RefreshMovieArguments>(command.body.clone())
            .map_err(|error| {
                CommandError::new(format!("Invalid RefreshMovie arguments: {error}"))
            })?;
    let mut ids = arguments.movie_ids;
    // Every movie: a user's refresh fetches all, a scheduled one those
    // Radarr's `ShouldRefreshMovie` picks; the rest are scanned as after a
    // refresh (D156).
    if ids.is_empty() {
        let now = chrono::Utc::now();
        let mut skipped = Vec::new();
        for movie in denkeeper_db::movies::movies(pool)
            .await
            .map_err(|error| CommandError::new(format!("Could not list movies: {error}")))?
        {
            if command.trigger == commands::Trigger::Manual
                || crate::refresh_rules::should_refresh_movie(&movie, now)
            {
                ids.push(movie.id);
            } else {
                skipped.push(movie.id);
            }
        }
        let rescan = crate::media_settings::media_management(pool)
            .await
            .is_ok_and(|media| rescan_after_refresh(&media.rescan_after_refresh, command.trigger));
        // Radarr's `UpdateTags` for the movies not refreshed too.
        if let Err(error) = crate::auto_tagging::apply::apply_movie_auto_tags(pool, &skipped).await
        {
            tracing::warn!(%error, "auto tags not applied");
        }
        for id in skipped.iter().filter(|_| rescan) {
            if let Err(error) = scan_movie_locked(pool, *id).await {
                tracing::warn!(movie_id = id, %error, "movie rescan failed");
            }
        }
    }
    // Radarr's `CertificationCountry` (D155).
    let country = denkeeper_db::movies::movie_certification_country(pool)
        .await
        .map_err(|error| CommandError::new(format!("Database error: {error}")))?;
    let mut failures = Vec::new();
    for id in &ids {
        let refreshed = denkeeper_metadata::refresh_movie(pool, tmdb, *id, &country).await;
        // Radarr's `UpdateTags` after a refresh, failed or not, but not
        // for a new movie: its add did (D173).
        if !arguments.is_new_movie
            && let Err(error) =
                crate::auto_tagging::apply::apply_movie_auto_tags(pool, &[*id]).await
        {
            tracing::warn!(movie_id = id, %error, "auto tags not applied");
        }
        if let Err(error) = refreshed {
            tracing::warn!(movie_id = id, %error, "movie refresh failed");
            failures.push(format!("movie {id}: {error}"));
        } else if let Ok(Some(movie)) = denkeeper_db::movies::movie(pool, *id).await {
            // Radarr's `AddMovieCollection` in `RefreshMovieInfo` (D157).
            if let Err(error) =
                crate::movie_collections::ensure_movie_collection(pool, tmdb, &movie).await
            {
                tracing::warn!(movie_id = id, %error, "movie collection not kept");
            }
            // Radarr's `MediaCoverService` on `MovieUpdatedEvent` (D147).
            let root = crate::media_cover::movie_root(&crate::media_cover::root_folder());
            let written = crate::media_cover::ensure_covers(tmdb, &root, *id, &movie.images).await;
            // Radarr's `CreateAfterMediaCoverUpdate` (D149).
            if written > 0
                && let Err(error) = crate::metadata_files::write_movie_images(pool, *id).await
            {
                tracing::warn!(movie_id = id, %error, "movie metadata images not written");
            }
        }
        // Radarr's `RescanMovie` after each refresh, by the setting (D144).
        let rescan = arguments.is_new_movie
            || crate::media_settings::media_management(pool)
                .await
                .is_ok_and(|media| {
                    rescan_after_refresh(&media.rescan_after_refresh, command.trigger)
                });
        if rescan && let Err(error) = scan_movie_locked(pool, *id).await {
            tracing::warn!(movie_id = id, %error, "movie rescan failed");
            continue;
        }
        // Radarr's `MovieScannedHandler`, scanned or not (D153).
        if let Err(error) = finish_movie_add(pool, *id).await {
            tracing::warn!(movie_id = id, %error, "post-add actions not queued");
        }
    }
    if failures.is_empty() {
        Ok(Some(format!("Refreshed {} movies", ids.len())))
    } else {
        Err(CommandError::new(format!(
            "Refresh failed for {}",
            failures.join("; ")
        )))
    }
}

/// A command a handler queues after its own work, as upstream's event
/// handlers push one: unspecified trigger, the registered defaults of
/// the searches queued this way.
fn follow_up(name: &str, body: Value) -> commands::NewCommand {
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

/// Radarr's `MovieScannedHandler.HandleScanEvents` for a new movie: with
/// `searchForMovie`, `MoviesSearch` for it; the add options are cleared
/// in the same transaction, so this happens once. `true` when a search
/// was queued. (`movieAndCollection` monitoring waits for collections.)
async fn finish_movie_add(pool: &PgPool, id: i32) -> Result<bool, denkeeper_db::sqlx::Error> {
    let mut transaction = pool.begin().await?;
    let Some(options) = denkeeper_db::movies::take_movie_add_options(&mut transaction, id).await?
    else {
        return Ok(false);
    };
    let search = search_for_movie(&options);
    if search {
        commands::push_in(
            &mut transaction,
            &follow_up(
                command_names::MOVIES_SEARCH,
                serde_json::json!({"movieIds": [id]}),
            ),
        )
        .await?;
    }
    transaction.commit().await?;
    tracing::info!(
        movie_id = id,
        search,
        "recently added movie: post-add actions done"
    );
    Ok(search)
}

/// `searchForMovie` in stored add options, in any letter case.
fn search_for_movie(options: &Value) -> bool {
    options.as_object().is_some_and(|options| {
        options
            .iter()
            .any(|(key, value)| key.eq_ignore_ascii_case("searchForMovie") && *value == true)
    })
}

/// Sonarr's `SeriesScannedHandler` for a new series: both searches are
/// one `SeriesSearch`, else `MissingEpisodeSearch` or
/// `CutoffUnmetEpisodeSearch` for the series (D153).
fn post_add_searches(
    series_id: i32,
    missing: bool,
    cutoff_unmet: bool,
) -> Vec<commands::NewCommand> {
    let body = serde_json::json!({"seriesId": series_id});
    match (missing, cutoff_unmet) {
        (true, true) => vec![follow_up(command_names::SERIES_SEARCH, body)],
        (true, false) => vec![follow_up(command_names::MISSING_EPISODE_SEARCH, body)],
        (false, true) => vec![follow_up(command_names::CUTOFF_UNMET_EPISODE_SEARCH, body)],
        (false, false) => Vec::new(),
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

/// Upstream's message is the last series' count.
async fn rename_series(pool: &PgPool, command: &Command) -> HandlerResult {
    let ids = series_to_refresh(&command.body)?;
    let mut message = None;
    for id in ids {
        let result = crate::import::rename::rename_series_files(pool, id, None)
            .await
            .map_err(|error| CommandError::new(format!("Database error: {error}")))?;
        if let Some(result) = result {
            message = Some(format!(
                "{} episode files renamed for {}",
                result.renamed, result.title
            ));
        }
    }
    Ok(message)
}

/// `RenameMovieCommand`'s arguments.
#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct RenameMovieArguments {
    #[serde(default)]
    movie_ids: Vec<i32>,
}

/// Radarr's `RenameMovieCommand` (D143); its message is the last movie's
/// count.
async fn rename_movie(pool: &PgPool, command: &Command) -> HandlerResult {
    let arguments =
        denkeeper_api::case_insensitive::from_value::<RenameMovieArguments>(command.body.clone())
            .map_err(|error| CommandError::new(format!("Invalid RenameMovie arguments: {error}")))?;
    let mut message = None;
    for id in arguments.movie_ids {
        let result = crate::import::movie_rename::rename_movie_files(pool, id, None)
            .await
            .map_err(|error| CommandError::new(format!("Database error: {error}")))?;
        if let Some(result) = result {
            message = Some(format!(
                "{} movie files renamed for {}",
                result.renamed, result.title
            ));
        }
    }
    Ok(message)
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

/// A refresh's scan of one movie, holding the disk lock for it: a
/// refresh isn't a disk command, and its scan beside a move or rename
/// half done would forget a file it can't see at its recorded place
/// (D182). Not for a handler that holds the lock already.
async fn scan_movie_locked(
    pool: &PgPool,
    movie_id: i32,
) -> Result<crate::import::movie_disk_scan::MovieScanResult, denkeeper_db::sqlx::Error> {
    let _disk = denkeeper_db::commands::DISK_ACCESS.lock().await;
    crate::import::movie_disk_scan::scan_movie(pool, movie_id).await
}

/// [`scan_movie_locked`] for a series.
async fn scan_series_locked(
    pool: &PgPool,
    series_id: i32,
) -> Result<crate::import::disk_scan::ScanResult, denkeeper_db::sqlx::Error> {
    let _disk = denkeeper_db::commands::DISK_ACCESS.lock().await;
    crate::import::disk_scan::scan_series(pool, series_id).await
}

/// `RescanMovieCommand`'s arguments.
#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct RescanMovieArguments {
    movie_id: Option<i32>,
}

/// Radarr's `RescanMovieCommand` (D144): one movie, or every movie.
async fn rescan_movies(pool: &PgPool, command: &Command) -> HandlerResult {
    // Not beside a rename or move half done (D181).
    let _disk = denkeeper_db::commands::DISK_ACCESS.lock().await;
    let database =
        |error: denkeeper_db::sqlx::Error| CommandError::new(format!("Database error: {error}"));
    let arguments =
        denkeeper_api::case_insensitive::from_value::<RescanMovieArguments>(command.body.clone())
            .map_err(|error| CommandError::new(format!("Invalid RescanMovie arguments: {error}")))?;
    let ids = match arguments.movie_id {
        Some(id) => vec![id],
        None => denkeeper_db::movies::movies(pool)
            .await
            .map_err(database)?
            .iter()
            .map(|movie| movie.id)
            .collect(),
    };
    let (mut added, mut removed) = (0, 0);
    // One movie failing doesn't stop the others; the command fails at the
    // end if any did, naming them.
    let mut failures = Vec::new();
    for id in ids {
        match crate::import::movie_disk_scan::scan_movie(pool, id).await {
            Ok(result) => {
                added += result.added;
                removed += result.removed;
            }
            Err(error) => {
                tracing::warn!(movie_id = id, %error, "movie rescan failed");
                failures.push(format!("movie {id}: {error}"));
            }
        }
    }
    if !failures.is_empty() {
        return Err(CommandError::new(format!(
            "Rescan failed for {}",
            failures.join("; ")
        )));
    }
    Ok(Some(format!("{added} file(s) found, {removed} removed")))
}

/// Scans one series' folder (the `RescanSeries` work for one series).
///
/// # Errors
/// A database error.
pub async fn rescan_series(
    pool: &PgPool,
    series_id: i32,
) -> Result<crate::import::disk_scan::ScanResult, denkeeper_db::sqlx::Error> {
    crate::import::disk_scan::scan_series(pool, series_id).await
}

/// Upstream's `RescanSeriesCommand`: the series named, or every series,
/// each with its metadata files after the scan.
async fn rescan(pool: &PgPool, tmdb: Option<&TmdbClient>, command: &Command) -> HandlerResult {
    // Not beside a rename or move half done (D181).
    let _disk = denkeeper_db::commands::DISK_ACCESS.lock().await;
    let database =
        |error: denkeeper_db::sqlx::Error| CommandError::new(format!("Database error: {error}"));
    let mut ids = series_to_refresh(&command.body)?;
    if ids.is_empty() {
        ids = library::series_ids_by_provider(pool, MetadataProvider::Tmdb)
            .await
            .map_err(database)?;
    }
    let (mut added, mut removed) = (0, 0);
    for id in ids {
        let result = crate::import::disk_scan::scan_series(pool, id)
            .await
            .map_err(database)?;
        added += result.added;
        removed += result.removed;
        // Upstream's `MetadataService.CreateAfterSeriesScan` (D71).
        crate::metadata_files::write_series(pool, id, tmdb)
            .await
            .map_err(database)?;
    }
    Ok(Some(format!("{added} file(s) found, {removed} removed")))
}

/// Upstream's `RescanAfterRefreshType`: `always`, `afterManual` (a refresh
/// a user started) or `never`.
fn rescan_after_refresh(setting: &str, trigger: denkeeper_db::commands::Trigger) -> bool {
    match setting {
        "never" => false,
        "afterManual" => trigger == denkeeper_db::commands::Trigger::Manual,
        _ => true,
    }
}

async fn refresh(
    pool: &PgPool,
    tmdb: Option<&TmdbClient>,
    xem: Option<&XemClient>,
    command: &Command,
) -> HandlerResult {
    let Some(tmdb) = tmdb else {
        return Err(CommandError::new(NO_TMDB_KEY.to_owned()));
    };
    let mut ids = series_to_refresh(&command.body)?;
    // Every series: a user's refresh fetches all, a scheduled one those
    // upstream's `ShouldRefreshSeries` picks; the rest are tagged and
    // scanned as after a refresh (D156).
    let mut skipped = Vec::new();
    if ids.is_empty() {
        let now = chrono::Utc::now();
        for facts in library::series_refresh_facts(pool, MetadataProvider::Tmdb)
            .await
            .map_err(|error| CommandError::new(format!("Could not list series: {error}")))?
        {
            if command.trigger == commands::Trigger::Manual
                || crate::refresh_rules::should_refresh_series(&facts, now)
            {
                ids.push(facts.id);
            } else {
                skipped.push(facts.id);
            }
        }
    }
    for id in &skipped {
        tracing::debug!(series_id = id, "skipping refresh of series");
        if let Err(error) = crate::auto_tagging::apply::apply_auto_tags(pool, &[*id]).await {
            tracing::warn!(series_id = id, %error, "auto tags not applied");
        }
        let rescan = crate::media_settings::media_management(pool)
            .await
            .is_ok_and(|media| rescan_after_refresh(&media.rescan_after_refresh, command.trigger));
        if !rescan {
            continue;
        }
        if let Err(error) = scan_series_locked(pool, *id).await {
            tracing::warn!(series_id = id, %error, "series scan failed");
            continue;
        }
        // Upstream's `MetadataService.CreateAfterSeriesScan` on the
        // scan's `SeriesScannedEvent` (D71), as for a refreshed series.
        if let Err(error) = crate::metadata_files::write_series(pool, *id, Some(tmdb)).await {
            tracing::warn!(series_id = id, %error, "metadata files not written");
        }
    }
    // One series failing doesn't stop the others; the command fails at the end
    // if any did, naming them.
    let mut failures = Vec::new();
    for id in &ids {
        let refreshed = denkeeper_metadata::refresh_series(pool, tmdb, *id).await;
        // Upstream's `UpdateTags` after a refresh, failed or not (D122).
        if let Err(error) = crate::auto_tagging::apply::apply_auto_tags(pool, &[*id]).await {
            tracing::warn!(series_id = id, %error, "auto tags not applied");
        }
        let report = match refreshed {
            Ok(report) => report,
            Err(error) => {
                tracing::warn!(series_id = id, %error, "series refresh failed");
                failures.push(format!("series {id}: {error}"));
                continue;
            }
        };
        // The first refresh completes an add (upstream's
        // `SeriesAddCompletedEvent`): connections hear of it now, with the
        // series' details filled in. Queued after the refresh's own
        // transaction, so a crash between the two loses this one notice.
        if report.applied_add.is_some()
            && let Err(error) = queue_series_added(pool, *id).await
        {
            tracing::warn!(series_id = id, %error, "series add notification not queued");
        }
        // Upstream's `XemService` on `SeriesUpdatedEvent` (D77).
        if let Some(xem) = xem
            && let Err(error) =
                denkeeper_metadata::xem::update_scene_numbering(pool, xem, *id).await
        {
            tracing::warn!(series_id = id, %error, "scene numbering not updated");
        }
        // Upstream's `RescanSeries` after a refresh: always for a new
        // series, else as "Rescan Series Folder after Refresh" says (D93).
        let rescan = report.applied_add.is_some()
            || match crate::media_settings::media_management(pool).await {
                Ok(media) => rescan_after_refresh(&media.rescan_after_refresh, command.trigger),
                Err(error) => {
                    tracing::warn!(%error, "media management settings unreadable");
                    true
                }
            };
        if !rescan {
            tracing::debug!(
                series_id = id,
                "rescan after refresh skipped by the settings"
            );
        } else if let Err(error) = scan_series_locked(pool, *id).await {
            tracing::warn!(series_id = id, %error, "series scan failed");
        }
        // The add's searches, after the scan as upstream's
        // `SeriesScannedHandler`. Queued after the refresh's transaction,
        // as the add notice is: a crash between the two loses them.
        if let Some(applied) = &report.applied_add {
            for search in post_add_searches(
                *id,
                applied.search_for_missing_episodes,
                applied.search_for_cutoff_unmet_episodes,
            ) {
                if let Err(error) = commands::push(pool, &search).await {
                    tracing::warn!(series_id = id, %error, "search after add not queued");
                }
            }
        }
        // Upstream's `MediaCoverService` on `SeriesUpdatedEvent` (D67).
        match library::series_views(pool, Some(&[*id])).await {
            Ok(views) => {
                if let Some(view) = views.first() {
                    let root = crate::media_cover::root_folder();
                    crate::media_cover::ensure_covers(tmdb, &root, *id, &view.images).await;
                }
            }
            Err(error) => tracing::warn!(series_id = id, %error, "covers not checked"),
        }
        // Upstream's `MetadataService.CreateAfterSeriesScan` (D71).
        if let Err(error) = crate::metadata_files::write_series(pool, *id, Some(tmdb)).await {
            tracing::warn!(series_id = id, %error, "metadata files not written");
        }
    }
    if failures.is_empty() {
        return Ok(Some("Completed".to_owned()));
    }
    Err(CommandError {
        message: format!(
            "Refreshed {} of {} series",
            ids.len() - failures.len(),
            ids.len()
        ),
        detail: Some(failures.join("\n")),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Utc;
    use denkeeper_db::commands::{CommandResult, Priority, Status, Trigger};
    use denkeeper_db::sqlx::postgres::PgPoolOptions;
    use serde_json::json;

    #[test]
    fn searches_after_an_add_follow_the_choices() {
        let names = |missing, cutoff| -> Vec<String> {
            post_add_searches(7, missing, cutoff)
                .into_iter()
                .map(|command| {
                    assert_eq!(command.body, json!({"seriesId": 7}));
                    assert_eq!(command.trigger, Trigger::Unspecified);
                    command.name
                })
                .collect()
        };
        assert_eq!(names(true, true), ["SeriesSearch"]);
        assert_eq!(names(true, false), ["MissingEpisodeSearch"]);
        assert_eq!(names(false, true), ["CutoffUnmetEpisodeSearch"]);
        assert!(names(false, false).is_empty());
        assert!(search_for_movie(&json!({"searchForMovie": true})));
        assert!(search_for_movie(&json!({"SearchForMovie": true})));
        assert!(!search_for_movie(&json!({"searchForMovie": false})));
        assert!(!search_for_movie(&json!(null)));
    }

    #[test]
    fn rescans_after_refresh_follow_the_setting() {
        assert!(rescan_after_refresh("always", Trigger::Scheduled));
        assert!(rescan_after_refresh("afterManual", Trigger::Manual));
        assert!(!rescan_after_refresh("afterManual", Trigger::Scheduled));
        assert!(!rescan_after_refresh("never", Trigger::Manual));
    }

    #[test]
    fn series_ids_come_from_either_upstream_spelling() {
        assert_eq!(
            series_to_refresh(&json!({"seriesIds": [3, 1]})).unwrap(),
            vec![3, 1]
        );
        assert_eq!(series_to_refresh(&json!({"SeriesId": 7})).unwrap(), vec![7]);
        assert_eq!(
            series_to_refresh(&json!({"seriesId": 0})).unwrap(),
            Vec::<i32>::new()
        );
        assert_eq!(series_to_refresh(&json!({})).unwrap(), Vec::<i32>::new());
        assert!(series_to_refresh(&json!({"seriesIds": "all"})).is_err());
    }

    #[tokio::test]
    async fn refresh_without_a_tmdb_key_fails_with_instructions() {
        let pool = PgPoolOptions::new()
            .connect_lazy("postgres://127.0.0.1:1/unused")
            .unwrap();
        let registry = registry(pool, None, None);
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
