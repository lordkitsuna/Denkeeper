//! [`DownloadClient`]: one configured client, whatever its implementation.

use serde_json::Map;
use serde_json::Value;
use sonarr_provider::SettingsFailure;

use crate::DownloadClientError;
use crate::nzbget::Nzbget;
use crate::qbittorrent::QBittorrent;
use crate::sabnzbd::Sabnzbd;
use crate::transmission::Transmission;
use crate::{ClientFolders, DownloadClientItem};

/// A client built from its stored definition. One variant per
/// implementation this build has.
pub enum DownloadClient {
    Transmission(Transmission),
    QBittorrent(QBittorrent),
    Sabnzbd(Sabnzbd),
    Nzbget(Nzbget),
}

/// What to add and how.
#[derive(Debug, Clone)]
pub struct AddRequest {
    /// The torrent's info hash, the download id a torrent client will
    /// report; empty for an NZB (the usenet client gives the id).
    pub hash: String,
    pub source: DownloadSource,
    /// The episodes aired in the last 14 days, which picks the client's
    /// recent priority instead of the older one.
    pub recent: bool,
    /// The indexer's seed goals (upstream's `TorrentSeedConfiguration`).
    pub seed: SeedGoal,
    /// The torrent or NZB file's name (`{title}.torrent`, `{title}.nzb`).
    pub file_name: String,
    /// The series' tag labels, for clients that can tag downloads.
    pub series_tag_labels: Vec<String>,
}

/// When the client should stop seeding; `None` leaves the client's own
/// setting.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct SeedGoal {
    pub ratio: Option<f64>,
    /// The indexer's seed time, minutes (Transmission's `seedIdleLimit`,
    /// qBittorrent's seeding or inactive seeding time limit).
    pub idle_minutes: Option<i32>,
}

#[derive(Debug, Clone)]
pub enum DownloadSource {
    Magnet(String),
    TorrentFile(Vec<u8>),
    /// A validated NZB.
    Nzb(Vec<u8>),
}

/// Whether removing a download also deletes its files.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RemoveData {
    Keep,
    Delete,
}

impl DownloadClient {
    /// The client for `implementation` (upstream's name, any letter case)
    /// with `settings` as stored.
    pub fn new(
        implementation: &str,
        settings: &Map<String, Value>,
        remove_completed_downloads: bool,
    ) -> Result<Self, DownloadClientError> {
        if implementation.eq_ignore_ascii_case("Transmission") {
            return Ok(Self::Transmission(Transmission::new(
                settings,
                remove_completed_downloads,
            )?));
        }
        if implementation.eq_ignore_ascii_case("Nzbget") {
            return Ok(Self::Nzbget(Nzbget::new(settings)?));
        }
        if implementation.eq_ignore_ascii_case("Sabnzbd") {
            return Ok(Self::Sabnzbd(Sabnzbd::new(settings)?));
        }
        if implementation.eq_ignore_ascii_case("QBittorrent") {
            return Ok(Self::QBittorrent(QBittorrent::new(
                settings,
                remove_completed_downloads,
            )?));
        }
        Err(DownloadClientError::Settings(format!(
            "unknown download client implementation {implementation}"
        )))
    }

    /// Everything the client holds for sonarr-rs (its category or
    /// directory).
    pub async fn items(&self) -> Result<Vec<DownloadClientItem>, DownloadClientError> {
        match self {
            Self::Transmission(client) => client.items().await,
            Self::QBittorrent(client) => client.items().await,
            Self::Sabnzbd(client) => client.items().await,
            Self::Nzbget(client) => client.items().await,
        }
    }

    /// Where the client keeps downloads (D15's cleanup list).
    pub async fn folders(&self) -> Result<ClientFolders, DownloadClientError> {
        match self {
            Self::Transmission(client) => client.folders().await,
            Self::QBittorrent(client) => client.folders().await,
            Self::Sabnzbd(client) => client.folders().await,
            Self::Nzbget(client) => client.folders().await,
        }
    }

    /// Adds a download; returns its download id.
    pub async fn add(&self, request: &AddRequest) -> Result<String, DownloadClientError> {
        match self {
            Self::Transmission(client) => client.add(request).await,
            Self::QBittorrent(client) => client.add(request).await,
            Self::Sabnzbd(client) => client.add(request).await,
            Self::Nzbget(client) => client.add(request).await,
        }
    }

    pub async fn remove(
        &self,
        download_id: &str,
        data: RemoveData,
    ) -> Result<(), DownloadClientError> {
        match self {
            Self::Transmission(client) => {
                client.remove(download_id, data == RemoveData::Delete).await
            }
            Self::QBittorrent(client) => {
                client.remove(download_id, data == RemoveData::Delete).await
            }
            Self::Sabnzbd(client) => client.remove(download_id, data == RemoveData::Delete).await,
            Self::Nzbget(client) => client.remove(download_id, data == RemoveData::Delete).await,
        }
    }

    /// Moves the download to the post-import category, where the client has one.
    pub async fn mark_imported(&self, download_id: &str) -> Result<(), DownloadClientError> {
        match self {
            Self::Transmission(client) => client.mark_imported(download_id).await,
            Self::QBittorrent(client) => client.mark_imported(download_id).await,
            // No post-import category: never asked.
            Self::Sabnzbd(_) | Self::Nzbget(_) => Ok(()),
        }
    }

    /// Upstream's `Test()`: what stops the client from working. Empty when
    /// it works.
    pub async fn test(&self) -> Vec<SettingsFailure> {
        match self {
            Self::Transmission(client) => client.test().await,
            Self::QBittorrent(client) => client.test().await,
            Self::Sabnzbd(client) => client.test().await,
            Self::Nzbget(client) => client.test().await,
        }
    }
}
