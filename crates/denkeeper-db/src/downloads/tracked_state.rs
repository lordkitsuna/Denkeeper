//! [`TrackedState`]: what Denkeeper makes of a tracked download (D8).

/// API v5's `TrackedDownloadState`, as `tracked_downloads.state` stores it
/// (the column's CHECK lists the same values). `importFailed` is Lidarr's
/// (D177); Lidarr's API names two of the others its own way, at its edge.
/// `awaitingRemoval` is Denkeeper's own: the APIs show it as
/// `importBlocked` ([`Self::api_str`]).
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
    /// Nothing of it was imported, as none of its files was an upgrade:
    /// kept in the client, never removed on its own, until the user
    /// imports it anyway or removes it, now or later (Denkeeper's own;
    /// upstream marks it imported, and its client removes it).
    AwaitingRemoval,
}

impl TrackedState {
    /// The stored spelling.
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
            Self::AwaitingRemoval => "awaitingRemoval",
        }
    }

    /// The APIs' spelling: as stored, but a download waiting for removal
    /// is `importBlocked`, the state upstream's clients know for one that
    /// needs the user.
    #[must_use]
    pub fn api_str(self) -> &'static str {
        match self {
            Self::AwaitingRemoval => Self::ImportBlocked.as_str(),
            other => other.as_str(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_download_waiting_for_removal_is_import_blocked_to_the_apis() {
        assert_eq!(TrackedState::AwaitingRemoval.as_str(), "awaitingRemoval");
        assert_eq!(TrackedState::AwaitingRemoval.api_str(), "importBlocked");
        assert_eq!(TrackedState::Imported.api_str(), "imported");
    }
}
