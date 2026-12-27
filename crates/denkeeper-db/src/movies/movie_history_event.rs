//! [`MovieHistoryEvent`]: what a movie history row records.

/// Radarr's `MovieHistoryEventType` without Unknown, stored as the
/// `movie_history_event` enum (migration 62). Its labels are Radarr's API
/// `eventType` strings.
#[derive(Debug, Clone, Copy, PartialEq, Eq, sqlx::Type)]
#[sqlx(type_name = "movie_history_event", rename_all = "camelCase")]
pub enum MovieHistoryEvent {
    Grabbed,
    DownloadFolderImported,
    DownloadFailed,
    MovieFileDeleted,
    MovieFolderImported,
    MovieFileRenamed,
    DownloadIgnored,
}

impl MovieHistoryEvent {
    /// Every type, in Radarr's numbering order (1, 3, 4, 6, 7, 8, 9).
    pub const ALL: [Self; 7] = [
        Self::Grabbed,
        Self::DownloadFolderImported,
        Self::DownloadFailed,
        Self::MovieFileDeleted,
        Self::MovieFolderImported,
        Self::MovieFileRenamed,
        Self::DownloadIgnored,
    ];

    /// The camelCase label, as the database enum and Radarr's API spell it.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Grabbed => "grabbed",
            Self::DownloadFolderImported => "downloadFolderImported",
            Self::DownloadFailed => "downloadFailed",
            Self::MovieFileDeleted => "movieFileDeleted",
            Self::MovieFolderImported => "movieFolderImported",
            Self::MovieFileRenamed => "movieFileRenamed",
            Self::DownloadIgnored => "downloadIgnored",
        }
    }
}
