//! [`HistoryEventType`]: what an episode history row records.

/// Sonarr's `EpisodeHistoryEventType` without Unknown, stored as the
/// `history_event_type` enum (migration 23). Its labels are API v5's
/// `eventType` strings; the archive (migration 24) packs the same labels
/// as text and casts them back in SQL, so an archived row always reads as
/// one of these.
#[derive(Debug, Clone, Copy, PartialEq, Eq, sqlx::Type)]
#[sqlx(type_name = "history_event_type", rename_all = "camelCase")]
pub enum HistoryEventType {
    Grabbed,
    SeriesFolderImported,
    DownloadFolderImported,
    DownloadFailed,
    EpisodeFileDeleted,
    EpisodeFileRenamed,
    DownloadIgnored,
}

impl HistoryEventType {
    /// Every type, in upstream's numbering (1 to 7).
    pub const ALL: [Self; 7] = [
        Self::Grabbed,
        Self::SeriesFolderImported,
        Self::DownloadFolderImported,
        Self::DownloadFailed,
        Self::EpisodeFileDeleted,
        Self::EpisodeFileRenamed,
        Self::DownloadIgnored,
    ];

    /// The camelCase label, as the database enum and API v5 spell it.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Grabbed => "grabbed",
            Self::SeriesFolderImported => "seriesFolderImported",
            Self::DownloadFolderImported => "downloadFolderImported",
            Self::DownloadFailed => "downloadFailed",
            Self::EpisodeFileDeleted => "episodeFileDeleted",
            Self::EpisodeFileRenamed => "episodeFileRenamed",
            Self::DownloadIgnored => "downloadIgnored",
        }
    }
}
