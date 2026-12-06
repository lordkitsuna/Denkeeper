//! Download clients and tracked downloads (docs/DECISIONS.md D8, D22).

mod download_client;
mod tracked_download;

pub use download_client::{
    DownloadClientDefinition, DownloadClientRow, SaveDownloadClientError, delete_download_clients,
    download_client, download_clients, insert_download_client, record_poll, update_download_client,
};
pub use tracked_download::{
    ClientView, MatchUpdate, StatusMessage, TrackedDownload, TrackedUpdate, apply_poll,
    queue_downloads, set_tracked_state, stop_tracking, tracked_download,
    tracked_downloads_of_client,
};
