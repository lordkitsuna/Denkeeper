//! [`MusicHistoryEvent`]: what a music history row records.

/// Lidarr's `EntityHistoryEventType` without Unknown, stored as the
/// `music_history_event` enum (migration 84). Its labels are Lidarr's API
/// `eventType` strings.
#[derive(Debug, Clone, Copy, PartialEq, Eq, sqlx::Type)]
#[sqlx(type_name = "music_history_event", rename_all = "camelCase")]
pub enum MusicHistoryEvent {
    Grabbed,
    ArtistFolderImported,
    TrackFileImported,
    DownloadFailed,
    TrackFileDeleted,
    TrackFileRenamed,
    AlbumImportIncomplete,
    DownloadImported,
    TrackFileRetagged,
    DownloadIgnored,
}

impl MusicHistoryEvent {
    /// Every type, in Lidarr's numbering (1 to 10).
    pub const ALL: [Self; 10] = [
        Self::Grabbed,
        Self::ArtistFolderImported,
        Self::TrackFileImported,
        Self::DownloadFailed,
        Self::TrackFileDeleted,
        Self::TrackFileRenamed,
        Self::AlbumImportIncomplete,
        Self::DownloadImported,
        Self::TrackFileRetagged,
        Self::DownloadIgnored,
    ];

    /// The camelCase label, as the database enum and Lidarr's API spell it.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Grabbed => "grabbed",
            Self::ArtistFolderImported => "artistFolderImported",
            Self::TrackFileImported => "trackFileImported",
            Self::DownloadFailed => "downloadFailed",
            Self::TrackFileDeleted => "trackFileDeleted",
            Self::TrackFileRenamed => "trackFileRenamed",
            Self::AlbumImportIncomplete => "albumImportIncomplete",
            Self::DownloadImported => "downloadImported",
            Self::TrackFileRetagged => "trackFileRetagged",
            Self::DownloadIgnored => "downloadIgnored",
        }
    }
}
