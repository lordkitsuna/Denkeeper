//! The names commands are registered, queued and stored under: upstream's
//! command names without the `Command` suffix (`RefreshSeriesCommand` is
//! `RefreshSeries`). They are wire names, sent by clients and kept in the
//! `commands` and `scheduled_tasks` tables, so a value never changes.

// Shared by every library.
pub const MESSAGING_CLEANUP: &str = "MessagingCleanup";
pub const CLEAR_LOG: &str = "ClearLog";
pub const ARCHIVE_LOG_FILES: &str = "ArchiveLogFiles";
pub const ARCHIVE_HISTORY: &str = "ArchiveHistory";
pub const CHECK_HEALTH: &str = "CheckHealth";
pub const BACKUP: &str = "Backup";
pub const CLEAN_UP_RECYCLE_BIN: &str = "CleanUpRecycleBin";
pub const CLEAR_BLOCKLIST: &str = "ClearBlocklist";
pub const RSS_SYNC: &str = "RssSync";
pub const PROCESS_PENDING_RELEASES: &str = "ProcessPendingReleases";
pub const REFRESH_MONITORED_DOWNLOADS: &str = "RefreshMonitoredDownloads";
/// The deprecated name of [`REFRESH_MONITORED_DOWNLOADS`] that third-party
/// apps still send.
pub const CHECK_FOR_FINISHED_DOWNLOAD: &str = "CheckForFinishedDownload";
pub const REMOVE_DELETED_DOWNLOADS: &str = "RemoveDeletedDownloads";
/// Removing what was picked on Activity > Cleanup (D256), Denkeeper's
/// own.
pub const CLEAN_UP_DOWNLOADS: &str = "CleanUpDownloads";
/// Moving seasons missing episodes onto their season pack (D257),
/// Denkeeper's own.
pub const FILL_SEASON_PACKS: &str = "FillSeasonPacks";
pub const IMPORT_LIST_SYNC: &str = "ImportListSync";
pub const MANUAL_IMPORT: &str = "ManualImport";
pub const RENAME_FILES: &str = "RenameFiles";
/// Replacing the library's hardlinked files with reflinks (D216),
/// Denkeeper's own.
pub const CONVERT_HARDLINKS_TO_REFLINKS: &str = "ConvertHardlinksToReflinks";
/// Clearing the music library's records, its files kept (D217),
/// Denkeeper's own.
pub const RESET_MUSIC_LIBRARY: &str = "ResetMusicLibrary";
/// Importing a Sonarr database (D35).
pub const IMPORT_SONARR: &str = "ImportSonarr";
/// Importing a Radarr database (D176).
pub const IMPORT_RADARR: &str = "ImportRadarr";
/// Importing a Lidarr database (D177).
pub const IMPORT_LIDARR: &str = "ImportLidarr";

// Series (Sonarr).
pub const REFRESH_SERIES: &str = "RefreshSeries";
pub const RESCAN_SERIES: &str = "RescanSeries";
pub const MOVE_SERIES: &str = "MoveSeries";
pub const RENAME_SERIES: &str = "RenameSeries";
pub const DOWNLOADED_EPISODES_SCAN: &str = "DownloadedEpisodesScan";
pub const EPISODE_SEARCH: &str = "EpisodeSearch";
pub const SEASON_SEARCH: &str = "SeasonSearch";
pub const SERIES_SEARCH: &str = "SeriesSearch";
pub const MISSING_EPISODE_SEARCH: &str = "MissingEpisodeSearch";
pub const CUTOFF_UNMET_EPISODE_SEARCH: &str = "CutoffUnmetEpisodeSearch";
/// A search for series versions (D186), Denkeeper's own.
pub const SERIES_VERSIONS_SEARCH: &str = "SeriesVersionsSearch";

// Movies (Radarr).
pub const REFRESH_MOVIE: &str = "RefreshMovie";
pub const RESCAN_MOVIE: &str = "RescanMovie";
pub const MOVE_MOVIE: &str = "MoveMovie";
pub const RENAME_MOVIE: &str = "RenameMovie";
pub const DOWNLOADED_MOVIES_SCAN: &str = "DownloadedMoviesScan";
pub const MOVIES_SEARCH: &str = "MoviesSearch";
pub const MISSING_MOVIES_SEARCH: &str = "MissingMoviesSearch";
pub const CUTOFF_UNMET_MOVIES_SEARCH: &str = "CutoffUnmetMoviesSearch";
/// A search for movie versions (D186), Denkeeper's own.
pub const MOVIE_VERSIONS_SEARCH: &str = "MovieVersionsSearch";
pub const REFRESH_COLLECTIONS: &str = "RefreshCollections";

// Music (Lidarr).
pub const REFRESH_ARTIST: &str = "RefreshArtist";
pub const REFRESH_ALBUM: &str = "RefreshAlbum";
pub const RESCAN_FOLDERS: &str = "RescanFolders";
pub const MOVE_ARTIST: &str = "MoveArtist";
pub const RENAME_ARTIST: &str = "RenameArtist";
pub const RETAG_FILES: &str = "RetagFiles";
pub const RETAG_ARTIST: &str = "RetagArtist";
pub const DOWNLOADED_ALBUMS_SCAN: &str = "DownloadedAlbumsScan";
pub const ALBUM_SEARCH: &str = "AlbumSearch";
pub const MISSING_ALBUM_SEARCH: &str = "MissingAlbumSearch";
pub const CUTOFF_UNMET_ALBUM_SEARCH: &str = "CutoffUnmetAlbumSearch";
pub const ARTIST_SEARCH: &str = "ArtistSearch";
