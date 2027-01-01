//! [`Blackhole`]: upstream's `TorrentBlackhole` and `UsenetBlackhole`.
// Ported from Sonarr's TorrentBlackhole.cs and UsenetBlackhole.cs
// (Copyright (c) Team Sonarr, GPLv3).

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use denkeeper_provider::SettingsFailure;
use serde_json::Map;
use serde_json::Value;
use tokio::sync::Mutex;

use crate::AddRequest;
use crate::ClientFolders;
use crate::DownloadClientError;
use crate::DownloadClientItem;
use crate::DownloadSource;
use crate::blackhole::blackhole_settings::BlackholeSettings;
use crate::blackhole::watch_folder::{WatchItem, scan};

/// Upstream's `ScanGracePeriod`.
const GRACE_PERIOD: Duration = Duration::from_secs(30);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BlackholeKind {
    Torrent,
    Usenet,
}

pub struct Blackhole {
    kind: BlackholeKind,
    settings: BlackholeSettings,
    /// The last scan (upstream caches it for five minutes; the client
    /// object lives as long as its settings).
    last: Mutex<HashMap<String, WatchItem>>,
}

fn failed(error: &std::io::Error, what: &str) -> DownloadClientError {
    DownloadClientError::Failed(format!("{what}: {error}"))
}

impl Blackhole {
    pub(crate) fn new(
        kind: BlackholeKind,
        stored: &Map<String, Value>,
    ) -> Result<Self, DownloadClientError> {
        let settings = BlackholeSettings::from_stored(stored)
            .map_err(|error| DownloadClientError::Settings(error.to_string()))?;
        Ok(Self {
            kind,
            settings,
            last: Mutex::new(HashMap::new()),
        })
    }

    /// Upstream's `PreferTorrentFile`: the torrent blackhole wants files.
    #[must_use]
    pub fn prefers_torrent_file(&self) -> bool {
        self.kind == BlackholeKind::Torrent
    }

    fn drop_folder(&self) -> Option<&str> {
        match self.kind {
            BlackholeKind::Torrent => self.settings.torrent_folder.as_deref(),
            BlackholeKind::Usenet => self.settings.nzb_folder.as_deref(),
        }
        .filter(|folder| !folder.trim().is_empty())
    }

    fn watch_folder(&self) -> Option<&str> {
        self.settings
            .watch_folder
            .as_deref()
            .filter(|folder| !folder.trim().is_empty())
    }

    pub(crate) async fn items(&self) -> Result<Vec<DownloadClientItem>, DownloadClientError> {
        let Some(watch) = self.watch_folder().map(PathBuf::from) else {
            return Ok(Vec::new());
        };
        let mut last = self.last.lock().await;
        let previous = last.clone();
        let scanned = tokio::task::spawn_blocking(move || {
            scan(&watch, &previous, GRACE_PERIOD, SystemTime::now())
        })
        .await
        .map_err(|error| DownloadClientError::Failed(error.to_string()))?;
        *last = scanned
            .iter()
            .map(|item| (item.download_id.clone(), item.clone()))
            .collect();
        let can_move_files = match self.kind {
            BlackholeKind::Torrent => !self.settings.read_only,
            BlackholeKind::Usenet => true,
        };
        let can_be_removed = can_move_files;
        Ok(scanned
            .into_iter()
            .map(|item| DownloadClientItem {
                download_id: item.download_id,
                title: item.title,
                // Upstream's fixed category: these count as Denkeeper's.
                category: Some("sonarr".to_owned()),
                output_path: item.output_path.to_string_lossy().into_owned(),
                total_size: item.total_size,
                remaining_size: 0,
                remaining_time: item.remaining_time,
                seed_ratio: None,
                added: None,
                seeding_time: None,
                status: item.status,
                message: None,
                // A read-only torrent watch folder is another client's to
                // seed from: never removed (D261; upstream removes it,
                // data and all, under Remove Completed).
                can_be_removed,
                can_move_files,
                has_post_import_category: false,
                on_hold: false,
            })
            .collect())
    }

    /// Upstream's `GetStatus`: the watch folder.
    pub(crate) async fn folders(&self) -> Result<ClientFolders, DownloadClientError> {
        let names = self
            .items()
            .await?
            .into_iter()
            .map(|item| item.title)
            .collect();
        Ok(ClientFolders {
            completed: self.watch_folder().map(str::to_owned),
            all_names: names,
            ..ClientFolders::default()
        })
    }

    /// Writes the torrent, magnet or NZB file into the drop folder. There
    /// is no download id until the watch folder shows the result.
    pub(crate) async fn add(&self, request: &AddRequest) -> Result<String, DownloadClientError> {
        let folder = self
            .drop_folder()
            .ok_or_else(|| DownloadClientError::Settings("no drop folder".to_owned()))?;
        let stem = Path::new(&request.file_name)
            .file_stem()
            .map(|stem| stem.to_string_lossy().into_owned())
            .unwrap_or_default();
        let (name, contents) = match (&request.source, self.kind) {
            (DownloadSource::TorrentFile(data), BlackholeKind::Torrent) => {
                (format!("{stem}.torrent"), data.clone())
            }
            (DownloadSource::Magnet(url), BlackholeKind::Torrent) => {
                if !self.settings.save_magnet_files {
                    return Err(DownloadClientError::Failed(
                        "Blackhole does not support magnet links.".to_owned(),
                    ));
                }
                let extension = self.settings.magnet_file_extension.trim_matches('.');
                (format!("{stem}.{extension}"), url.clone().into_bytes())
            }
            (DownloadSource::Nzb(data), BlackholeKind::Usenet) => {
                (format!("{stem}.nzb"), data.clone())
            }
            _ => {
                return Err(DownloadClientError::Failed(
                    "the blackhole takes the other protocol".to_owned(),
                ));
            }
        };
        let path = Path::new(folder).join(name);
        let written = path.clone();
        tokio::task::spawn_blocking(move || std::fs::write(&written, contents))
            .await
            .map_err(|error| DownloadClientError::Failed(error.to_string()))?
            .map_err(|error| failed(&error, "Couldn't write to the blackhole folder"))?;
        tracing::debug!(path = %path.display(), "saved to the blackhole folder");
        Ok(String::new())
    }

    /// Upstream: a blackhole item goes only with its data, which the
    /// caller deletes.
    pub(crate) fn remove(&self, delete_data: bool) -> Result<(), DownloadClientError> {
        if delete_data {
            Ok(())
        } else {
            Err(DownloadClientError::Failed(
                "Blackhole cannot remove DownloadItem without deleting the data as well, ignoring."
                    .to_owned(),
            ))
        }
    }

    /// Upstream's `TestFolder` for the drop and watch folders.
    pub(crate) async fn test(&self) -> Vec<SettingsFailure> {
        let drop_property = match self.kind {
            BlackholeKind::Torrent => "TorrentFolder",
            BlackholeKind::Usenet => "NzbFolder",
        };
        let folders = [
            (self.drop_folder().map(str::to_owned), drop_property),
            (self.watch_folder().map(str::to_owned), "WatchFolder"),
        ];
        let mut failures = Vec::new();
        for (folder, property) in folders {
            let Some(folder) = folder else { continue };
            let checked = folder.clone();
            let outcome = tokio::task::spawn_blocking(move || test_folder(Path::new(&checked)))
                .await
                .unwrap_or(Some("Folder does not exist"));
            if let Some(message) = outcome {
                failures.push(
                    SettingsFailure::new(property, message.to_owned(), Value::String(folder), "PredicateValidator")
                        .with_detail(format!(
                            "The folder you specified {}. Please verify the folder permissions for the user account running Denkeeper.",
                            if message == "Folder does not exist" {
                                "does not exist or is inaccessible"
                            } else {
                                "is not writable"
                            }
                        )),
                );
            }
        }
        failures
    }
}

/// `None` when the folder exists and takes a file.
fn test_folder(folder: &Path) -> Option<&'static str> {
    if !folder.is_dir() {
        return Some("Folder does not exist");
    }
    let probe = folder.join(format!(".denkeeper-write-test-{}", std::process::id()));
    match std::fs::write(&probe, b"") {
        Ok(()) => {
            let _ = std::fs::remove_file(&probe);
            None
        }
        Err(_) => Some("Unable to write to folder"),
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    #[tokio::test]
    async fn a_read_only_torrent_watch_folder_is_never_removable() {
        let watch =
            std::env::temp_dir().join(format!("denkeeper-blackhole-{}", std::process::id()));
        std::fs::create_dir_all(&watch).unwrap();
        std::fs::write(watch.join("Possible.Agents.S01E01.mkv"), b"1").unwrap();
        let client = |kind, read_only: bool| {
            let stored = serde_json::json!({
                "watchFolder": watch.to_string_lossy(),
                "torrentFolder": watch.to_string_lossy(),
                "nzbFolder": watch.to_string_lossy(),
                "readOnly": read_only,
            });
            Blackhole::new(kind, stored.as_object().unwrap()).unwrap()
        };
        let removable = |client: Blackhole| async move {
            let items = client.items().await.unwrap();
            assert_eq!(items.len(), 1, "{items:?}");
            (items[0].can_be_removed, items[0].can_move_files)
        };
        assert_eq!(
            removable(client(BlackholeKind::Torrent, true)).await,
            (false, false),
            "another client seeds from it (D261)"
        );
        assert_eq!(
            removable(client(BlackholeKind::Torrent, false)).await,
            (true, true)
        );
        assert_eq!(
            removable(client(BlackholeKind::Usenet, true)).await,
            (true, true)
        );
        std::fs::remove_dir_all(&watch).unwrap();
    }
}
