//! [`DownloadClient`]: one configured client, whatever its implementation.

use std::sync::Arc;

use denkeeper_provider::SettingsFailure;
use serde_json::Map;
use serde_json::Value;

use crate::DownloadClientError;
use crate::blackhole::{Blackhole, BlackholeKind};
use crate::deluge::Deluge;
use crate::nzbget::Nzbget;
use crate::qbittorrent::QBittorrent;
use crate::remote_path::{RemotePathMapping, remap_remote_to_local};
use crate::rtorrent::RTorrent;
use crate::sabnzbd::Sabnzbd;
use crate::transmission::Transmission;
use crate::{ClientFolders, DownloadClientItem};

/// A client built from its stored definition, with the remote path
/// mappings for its host (D41). Clones share one connection (HTTP client,
/// session cookie or id), so a caller can keep a client between polls.
#[derive(Clone)]
pub struct DownloadClient {
    inner: Arc<Inner>,
    host: String,
    mappings: Vec<RemotePathMapping>,
}

/// One variant per implementation this build has.
enum Inner {
    Blackhole(Blackhole),
    Deluge(Deluge),
    Transmission(Transmission),
    QBittorrent(QBittorrent),
    RTorrent(RTorrent),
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
        Ok(Self {
            inner: Arc::new(Inner::new(
                implementation,
                settings,
                remove_completed_downloads,
            )?),
            host: settings
                .get("host")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned(),
            mappings: Vec::new(),
        })
    }

    /// The client with the remote path mappings: its items' and folders'
    /// paths come back as paths here (upstream's `RemapRemoteToLocal`).
    #[must_use]
    pub fn with_path_mappings(mut self, mappings: Vec<RemotePathMapping>) -> Self {
        self.mappings = mappings;
        self
    }

    fn local(&self, path: &str) -> String {
        remap_remote_to_local(&self.mappings, &self.host, path)
    }

    /// Everything the client holds for Denkeeper (its category or
    /// directory).
    pub async fn items(&self) -> Result<Vec<DownloadClientItem>, DownloadClientError> {
        match self.inner.as_ref() {
            Inner::Blackhole(client) => client.items().await,
            Inner::Deluge(client) => client.items().await,
            Inner::Transmission(client) => client.items().await,
            Inner::QBittorrent(client) => client.items().await,
            Inner::RTorrent(client) => client.items().await,
            Inner::Sabnzbd(client) => client.items().await,
            Inner::Nzbget(client) => client.items().await,
        }
        .map(|items| {
            items
                .into_iter()
                .map(|mut item| {
                    item.output_path = self.local(&item.output_path);
                    item
                })
                .collect()
        })
    }

    /// Where the client keeps downloads (D15's cleanup list).
    pub async fn folders(&self) -> Result<ClientFolders, DownloadClientError> {
        match self.inner.as_ref() {
            Inner::Blackhole(client) => client.folders().await,
            Inner::Deluge(client) => client.folders().await,
            Inner::Transmission(client) => client.folders().await,
            Inner::QBittorrent(client) => client.folders().await,
            Inner::RTorrent(client) => client.folders().await,
            Inner::Sabnzbd(client) => client.folders().await,
            Inner::Nzbget(client) => client.folders().await,
        }
        .map(|mut folders| {
            folders.completed = folders.completed.map(|path| self.local(&path));
            folders.incomplete = folders.incomplete.map(|path| self.local(&path));
            folders
        })
    }

    /// Adds a download; returns its download id.
    pub async fn add(&self, request: &AddRequest) -> Result<String, DownloadClientError> {
        match self.inner.as_ref() {
            Inner::Blackhole(client) => client.add(request).await,
            Inner::Deluge(client) => client.add(request).await,
            Inner::Transmission(client) => client.add(request).await,
            Inner::QBittorrent(client) => client.add(request).await,
            Inner::RTorrent(client) => client.add(request).await,
            Inner::Sabnzbd(client) => client.add(request).await,
            Inner::Nzbget(client) => client.add(request).await,
        }
    }

    pub async fn remove(
        &self,
        download_id: &str,
        data: RemoveData,
    ) -> Result<(), DownloadClientError> {
        match self.inner.as_ref() {
            Inner::Blackhole(client) => {
                client.remove(data == RemoveData::Delete)?;
                self.delete_item_data(download_id).await
            }
            Inner::Deluge(client) => client.remove(download_id, data == RemoveData::Delete).await,
            Inner::Transmission(client) => {
                client.remove(download_id, data == RemoveData::Delete).await
            }
            Inner::QBittorrent(client) => {
                client.remove(download_id, data == RemoveData::Delete).await
            }
            Inner::RTorrent(client) => {
                // rTorrent never deletes data (upstream's `DeleteItemData`).
                if data == RemoveData::Delete {
                    self.delete_item_data(download_id).await?;
                }
                client.remove(download_id).await
            }
            Inner::Sabnzbd(client) => client.remove(download_id, data == RemoveData::Delete).await,
            Inner::Nzbget(client) => client.remove(download_id, data == RemoveData::Delete).await,
        }
    }

    /// Deletes a download's files here (its output path, remapped), for
    /// clients that don't (upstream's `DeleteItemData`).
    async fn delete_item_data(&self, download_id: &str) -> Result<(), DownloadClientError> {
        let Some(item) = self
            .items()
            .await?
            .into_iter()
            .find(|item| item.download_id.eq_ignore_ascii_case(download_id))
        else {
            return Ok(());
        };
        let path = std::path::PathBuf::from(item.output_path);
        let outcome = tokio::task::spawn_blocking(move || {
            if path.is_dir() {
                std::fs::remove_dir_all(&path)
            } else if path.exists() {
                std::fs::remove_file(&path)
            } else {
                Ok(())
            }
        })
        .await;
        if let Ok(Err(error)) = outcome {
            tracing::warn!(%error, "couldn't delete the download's data");
        }
        Ok(())
    }

    /// Moves the download to the post-import category, where the client has one.
    pub async fn mark_imported(&self, download_id: &str) -> Result<(), DownloadClientError> {
        match self.inner.as_ref() {
            Inner::Blackhole(_) => Ok(()),
            Inner::Deluge(client) => client.mark_imported(download_id).await,
            Inner::Transmission(client) => client.mark_imported(download_id).await,
            Inner::QBittorrent(client) => client.mark_imported(download_id).await,
            Inner::RTorrent(client) => client.mark_imported(download_id).await,
            // No post-import category: never asked.
            Inner::Sabnzbd(_) | Inner::Nzbget(_) => Ok(()),
        }
    }

    /// Upstream's `PreferTorrentFile`: the client wants the `.torrent` file
    /// over a magnet (the torrent blackhole).
    #[must_use]
    pub fn prefers_torrent_file(&self) -> bool {
        matches!(self.inner.as_ref(), Inner::Blackhole(client) if client.prefers_torrent_file())
    }

    /// Whether [`Self::items`] keeps to Denkeeper's own category, label or
    /// directory. Without one set, a torrent client lists every torrent it
    /// holds and SABnzbd and NZBGet every job without a category, so an
    /// untracked item may be anyone's. A blackhole's watch folder is always
    /// Denkeeper's.
    #[must_use]
    pub fn has_own_category(&self) -> bool {
        match self.inner.as_ref() {
            Inner::Blackhole(_) => true,
            Inner::Deluge(client) => client.has_own_category(),
            Inner::Transmission(client) => client.has_own_category(),
            Inner::QBittorrent(client) => client.has_own_category(),
            Inner::RTorrent(client) => client.has_own_category(),
            Inner::Sabnzbd(client) => client.has_own_category(),
            Inner::Nzbget(client) => client.has_own_category(),
        }
    }

    /// Upstream's `Test()`: what stops the client from working. Empty when
    /// it works.
    pub async fn test(&self) -> Vec<SettingsFailure> {
        match self.inner.as_ref() {
            Inner::Blackhole(client) => client.test().await,
            Inner::Deluge(client) => client.test().await,
            Inner::Transmission(client) => client.test().await,
            Inner::QBittorrent(client) => client.test().await,
            Inner::RTorrent(client) => client.test().await,
            Inner::Sabnzbd(client) => client.test().await,
            Inner::Nzbget(client) => client.test().await,
        }
    }
}

impl Inner {
    pub fn new(
        implementation: &str,
        settings: &Map<String, Value>,
        remove_completed_downloads: bool,
    ) -> Result<Self, DownloadClientError> {
        if implementation.eq_ignore_ascii_case("TorrentBlackhole") {
            return Ok(Self::Blackhole(Blackhole::new(
                BlackholeKind::Torrent,
                settings,
                remove_completed_downloads,
            )?));
        }
        if implementation.eq_ignore_ascii_case("UsenetBlackhole") {
            return Ok(Self::Blackhole(Blackhole::new(
                BlackholeKind::Usenet,
                settings,
                remove_completed_downloads,
            )?));
        }
        if implementation.eq_ignore_ascii_case("Deluge") {
            return Ok(Self::Deluge(Deluge::new(
                settings,
                remove_completed_downloads,
            )?));
        }
        if implementation.eq_ignore_ascii_case("Transmission") {
            return Ok(Self::Transmission(Transmission::new(
                settings,
                remove_completed_downloads,
            )?));
        }
        if implementation.eq_ignore_ascii_case("Nzbget") {
            return Ok(Self::Nzbget(Nzbget::new(settings)?));
        }
        if implementation.eq_ignore_ascii_case("RTorrent") {
            return Ok(Self::RTorrent(RTorrent::new(
                settings,
                remove_completed_downloads,
            )?));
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
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn client(implementation: &str, settings: &Value) -> DownloadClient {
        let settings = settings.as_object().unwrap();
        DownloadClient::new(implementation, settings, true).unwrap()
    }

    #[test]
    fn a_client_keeps_to_its_own_category_only_when_one_is_set() {
        for implementation in [
            "Deluge",
            "Transmission",
            "QBittorrent",
            "RTorrent",
            "Sabnzbd",
            "Nzbget",
        ] {
            let blank = client(
                implementation,
                &json!({"host": "127.0.0.1", "port": 1, "tvCategory": " "}),
            );
            assert!(
                !blank.has_own_category(),
                "{implementation} with a blank category lists everything"
            );
            let set = client(
                implementation,
                &json!({"host": "127.0.0.1", "port": 1, "tvCategory": "tv-sonarr"}),
            );
            assert!(
                set.has_own_category(),
                "{implementation} keeps to its category"
            );
        }
        let directory = client(
            "Transmission",
            &json!({"host": "127.0.0.1", "port": 1, "tvCategory": "", "tvDirectory": "/tv"}),
        );
        assert!(
            directory.has_own_category(),
            "Transmission keeps to its directory"
        );
        let watch = client(
            "TorrentBlackhole",
            &json!({"torrentFolder": "/drop", "watchFolder": "/watch"}),
        );
        assert!(
            watch.has_own_category(),
            "a blackhole's watch folder is Denkeeper's"
        );
    }
}
