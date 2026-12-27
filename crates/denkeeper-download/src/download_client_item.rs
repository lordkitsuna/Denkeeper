//! [`DownloadClientItem`]: one download as the client reports it.

use std::str::FromStr;
use std::time::{Duration, SystemTime};

/// Upstream's `DownloadClientItem`, without the client info it carries
/// (the caller knows which client it asked).
#[derive(Debug, Clone, PartialEq)]
pub struct DownloadClientItem {
    /// The client's id for it; for torrents the info hash in upper case.
    pub download_id: String,
    pub title: String,
    pub category: Option<String>,
    /// Where the download's files are, as the client sees the path.
    pub output_path: String,
    /// Bytes.
    pub total_size: i64,
    /// Bytes still to download.
    pub remaining_size: i64,
    pub remaining_time: Option<Duration>,
    pub seed_ratio: Option<f64>,
    /// When the client got it.
    pub added: Option<SystemTime>,
    /// How long it has seeded.
    pub seeding_time: Option<Duration>,
    pub status: DownloadItemStatus,
    /// The client's error or warning text.
    pub message: Option<String>,
    /// Seeding goals are met and removal of completed downloads is on.
    pub can_be_removed: bool,
    /// Can be removed and the client has stopped it, so files may move.
    pub can_move_files: bool,
    /// The client can move it to a post-import category (upstream's
    /// `DownloadClientInfo.HasPostImportCategory`).
    pub has_post_import_category: bool,
    /// The client keeps it from moving on purpose, with data left: stopped
    /// or checking its data. Transmission reports these as downloading,
    /// as upstream does; the stalled check leaves them alone (D192).
    pub on_hold: bool,
}

/// Upstream's `DownloadItemStatus`; also the queue's `status` values.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DownloadItemStatus {
    Queued,
    Paused,
    Downloading,
    Completed,
    Failed,
    Warning,
}

impl DownloadItemStatus {
    /// The API's spelling (`QueueStatus`).
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Queued => "queued",
            Self::Paused => "paused",
            Self::Downloading => "downloading",
            Self::Completed => "completed",
            Self::Failed => "failed",
            Self::Warning => "warning",
        }
    }
}

impl FromStr for DownloadItemStatus {
    type Err = UnknownItemStatus;

    /// The API's spelling, as [`as_str`](Self::as_str) writes it (and
    /// `tracked_downloads.client_status` stores it).
    fn from_str(text: &str) -> Result<Self, Self::Err> {
        [
            Self::Queued,
            Self::Paused,
            Self::Downloading,
            Self::Completed,
            Self::Failed,
            Self::Warning,
        ]
        .into_iter()
        .find(|status| status.as_str() == text)
        .ok_or_else(|| UnknownItemStatus(text.to_owned()))
    }
}

/// A status no [`DownloadItemStatus`] is spelled as.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("unknown download item status {0:?}")]
pub struct UnknownItemStatus(pub String);

/// The folders a client keeps Denkeeper's downloads in, as the client sees
/// them (D15): `completed` only when a directory or category folder is
/// set, so it holds nothing else.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ClientFolders {
    pub completed: Option<String>,
    /// Where unfinished downloads sit (Transmission's incomplete folder),
    /// shared with everything else in the client.
    pub incomplete: Option<String>,
    /// The name of every download in the client, Denkeeper's or not: what an
    /// entry of `incomplete` may belong to.
    pub all_names: Vec<String>,
    /// Downloads inside `completed` that aren't Denkeeper's (another label
    /// or category): the folder is shared (a D15 health check).
    pub foreign_in_completed: Vec<String>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_status_reads_back_as_it_is_spelled() {
        for status in [
            DownloadItemStatus::Queued,
            DownloadItemStatus::Paused,
            DownloadItemStatus::Downloading,
            DownloadItemStatus::Completed,
            DownloadItemStatus::Failed,
            DownloadItemStatus::Warning,
        ] {
            assert_eq!(
                status.as_str().parse::<DownloadItemStatus>(),
                Ok(status),
                "{status:?}"
            );
        }
        assert_eq!(
            "Downloading".parse::<DownloadItemStatus>(),
            Err(UnknownItemStatus("Downloading".to_owned())),
            "the API's spelling only"
        );
    }
}
