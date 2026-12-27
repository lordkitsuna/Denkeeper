//! [`TrackedState`]: what Denkeeper makes of a tracked download (D8).

/// API v5's `TrackedDownloadState`, as `tracked_downloads.state` stores it
/// (the column's CHECK lists the same values). `importFailed` is Lidarr's
/// (D177); Lidarr's API names two of the others its own way, at its edge.
#[derive(Debug, Clone, Copy, PartialEq, Eq, sqlx::Type)]
#[sqlx(type_name = "text", rename_all = "camelCase")]
pub enum TrackedState {
    /// In the client, or finished but not under the import's checks yet.
    Downloading,
    /// Finished, and the checks found something a user must settle.
    ImportBlocked,
    /// Finished and matched: the next import step takes it.
    ImportPending,
    Importing,
    Imported,
    /// Imported in part (Lidarr's): not tried again.
    ImportFailed,
    /// Failed in the client: the failed download handling takes it.
    FailedPending,
    Failed,
    /// The user removed it from the queue without acting on it.
    Ignored,
}

impl TrackedState {
    /// The stored and API spelling.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Downloading => "downloading",
            Self::ImportBlocked => "importBlocked",
            Self::ImportPending => "importPending",
            Self::Importing => "importing",
            Self::Imported => "imported",
            Self::ImportFailed => "importFailed",
            Self::FailedPending => "failedPending",
            Self::Failed => "failed",
            Self::Ignored => "ignored",
        }
    }
}
