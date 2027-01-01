//! [`Deluge`]: upstream's `Deluge` download client.
// Ported from Sonarr's Deluge.cs (Copyright (c) Team Sonarr, GPLv3).

use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, UNIX_EPOCH};

use denkeeper_provider::SettingsFailure;
use serde_json::Map;
use serde_json::Value;
use serde_json::json;

use crate::AddRequest;
use crate::ClientFolders;
use crate::DownloadClientError;
use crate::DownloadClientItem;
use crate::DownloadItemStatus;
use crate::DownloadSource;
use crate::deluge::deluge_rpc::{DelugeRpc, DelugeTorrent, torrent_state};
use crate::deluge::deluge_settings::{DelugeSettings, PRIORITY_FIRST};
use crate::os_path;
use crate::transmission::base64;

pub struct Deluge {
    settings: DelugeSettings,
    rpc: DelugeRpc,
    remove_completed_downloads: bool,
    /// Upstream's `_hasAttemptedReconnecting`: torrents without a hash or
    /// name mean the web UI lost its daemon; reconnect once.
    reconnected: AtomicBool,
}

impl Deluge {
    pub(crate) fn new(
        stored: &Map<String, Value>,
        remove_completed_downloads: bool,
    ) -> Result<Self, DownloadClientError> {
        let settings = DelugeSettings::from_stored(stored)
            .map_err(|error| DownloadClientError::Settings(error.to_string()))?;
        let rpc = DelugeRpc::new(&settings)?;
        Ok(Self {
            settings,
            rpc,
            remove_completed_downloads,
            reconnected: AtomicBool::new(false),
        })
    }

    /// Whether [`Self::items`] keeps to Denkeeper's label; without one
    /// it lists every torrent.
    pub(crate) fn has_own_category(&self) -> bool {
        self.settings.category().is_some()
    }

    pub(crate) async fn items(&self) -> Result<Vec<DownloadClientItem>, DownloadClientError> {
        let torrents = self.rpc.torrents(self.settings.category()).await?;
        let ignored = torrents
            .iter()
            .filter(|torrent| blank(torrent.hash.as_deref()) || blank(torrent.name.as_deref()))
            .count();
        if ignored == 0 {
            self.reconnected.store(false, Ordering::Relaxed);
        } else if self.reconnected.swap(true, Ordering::Relaxed) {
            tracing::warn!(
                ignored,
                "torrent(s) were ignored because they did not have a hash or title. Deluge may have disconnected from its daemon"
            );
        } else {
            self.rpc.reconnect().await?;
        }
        Ok(client_items(
            &self.settings,
            self.remove_completed_downloads,
            &torrents,
        ))
    }

    /// Upstream's `GetStatus` output folder: the completed directory, the
    /// download directory, the label's move-completed folder, Deluge's
    /// move-completed folder, else its download location.
    pub(crate) async fn folders(&self) -> Result<ClientFolders, DownloadClientError> {
        let completed = match (
            self.settings.completed_directory(),
            self.settings.download_directory(),
        ) {
            (Some(directory), _) | (None, Some(directory)) => Some(directory.to_owned()),
            (None, None) => self.client_folder().await?,
        };
        let torrents = self.rpc.torrents(None).await?;
        let ours: Vec<String> = client_items(&self.settings, false, &torrents)
            .into_iter()
            .map(|item| item.download_id)
            .collect();
        let foreign_in_completed = completed
            .as_deref()
            .map(|folder| {
                torrents
                    .iter()
                    .filter(|torrent| {
                        os_path::contains(folder, &torrent.save_path)
                            && !ours.contains(
                                &torrent.hash.as_deref().unwrap_or_default().to_uppercase(),
                            )
                    })
                    .filter_map(|torrent| torrent.name.clone())
                    .collect()
            })
            .unwrap_or_default();
        Ok(ClientFolders {
            completed,
            incomplete: None,
            all_names: torrents
                .into_iter()
                .filter_map(|torrent| torrent.name)
                .collect(),
            foreign_in_completed,
        })
    }

    async fn client_folder(&self) -> Result<Option<String>, DownloadClientError> {
        // Upstream asks for the label's options whatever the label; without
        // the Label plugin that fails, so it's only asked with a category,
        // and a failure is no label folder.
        if let Some(category) = self.settings.category()
            && let Ok(label) = self.rpc.label_options(category).await
            && label.apply_move_completed
            && label.move_completed
            && let Some(path) = label.move_completed_path.filter(|path| !path.is_empty())
        {
            return Ok(Some(path));
        }
        let config = self.rpc.config().await?;
        let text = |key: &str| {
            config
                .get(key)
                .and_then(Value::as_str)
                .filter(|path| !path.is_empty())
                .map(str::to_owned)
        };
        if config.get("move_completed").and_then(Value::as_bool) == Some(true) {
            Ok(text("move_completed_path"))
        } else {
            Ok(text("download_location"))
        }
    }

    pub(crate) async fn add(&self, request: &AddRequest) -> Result<String, DownloadClientError> {
        let added = match &request.source {
            DownloadSource::Magnet(url) => self.rpc.add_magnet(url, &self.settings).await?,
            DownloadSource::TorrentFile(data) => {
                self.rpc
                    .add_file(&request.file_name, &base64(data), &self.settings)
                    .await?
            }
            DownloadSource::Nzb(_) => {
                return Err(DownloadClientError::Failed(
                    "Deluge takes torrents only".to_owned(),
                ));
            }
        };
        let Some(hash) = added.filter(|hash| !hash.trim().is_empty()) else {
            return Err(DownloadClientError::Failed(format!(
                "Deluge failed to add torrent {}",
                request.file_name
            )));
        };
        self.rpc.set_seeding(&hash, request.seed).await?;
        if let Some(category) = self.settings.category() {
            self.rpc.set_label(&hash, category).await?;
        }
        let priority = if request.recent {
            self.settings.recent_tv_priority
        } else {
            self.settings.older_tv_priority
        };
        if priority == PRIORITY_FIRST {
            self.rpc.move_to_top(&hash).await?;
        }
        Ok(hash.to_uppercase())
    }

    pub(crate) async fn remove(
        &self,
        download_id: &str,
        delete_data: bool,
    ) -> Result<(), DownloadClientError> {
        self.rpc
            .remove(&download_id.to_lowercase(), delete_data)
            .await
    }

    /// Upstream's `MarkItemAsImported`: the post-import label, when it
    /// differs; a failure is logged, as upstream.
    pub(crate) async fn mark_imported(&self, download_id: &str) -> Result<(), DownloadClientError> {
        let Some(imported) = self.settings.imported_category() else {
            return Ok(());
        };
        if Some(imported) == self.settings.category() {
            return Ok(());
        }
        if let Err(error) = self
            .rpc
            .set_label(&download_id.to_lowercase(), imported)
            .await
        {
            tracing::warn!(
                %error,
                label = imported,
                "failed to set the post-import label in Deluge. Does the label exist?"
            );
        }
        Ok(())
    }

    /// Upstream's `Test`: the connection, then the labels (added when
    /// missing), then listing torrents.
    pub(crate) async fn test(&self) -> Vec<SettingsFailure> {
        if let Err(error) = self.rpc.version().await {
            return vec![connection_failure(&error)];
        }
        let mut failures = Vec::new();
        if let Some(failure) = self.test_labels().await {
            failures.push(failure);
        }
        if let Err(error) = self.rpc.torrents(None).await {
            failures.push(SettingsFailure::new(
                "",
                format!("Failed to get the list of torrents: {error}"),
                Value::Null,
                "PredicateValidator",
            ));
        }
        failures
    }

    async fn test_labels(&self) -> Option<SettingsFailure> {
        let category = self.settings.category();
        let imported = self.settings.imported_category();
        if category.is_none() && imported.is_none() {
            return None;
        }
        let methods = match self.rpc.methods().await {
            Ok(methods) => methods,
            Err(error) => return Some(connection_failure(&error)),
        };
        if !methods.iter().any(|method| method.starts_with("label.")) {
            return Some(
                SettingsFailure::new(
                    "TvCategory",
                    "Label plugin not activated".to_owned(),
                    json!(self.settings.tv_category),
                    "PredicateValidator",
                )
                .with_detail(
                    "You must have the Label plugin enabled in Deluge to use categories."
                        .to_owned(),
                ),
            );
        }
        for (label, property) in [(category, "TvCategory"), (imported, "TvImportedCategory")] {
            let Some(label) = label else { continue };
            let known = self.rpc.labels().await.unwrap_or_default();
            if known.iter().any(|known| known == label) {
                continue;
            }
            let _ = self.rpc.add_label(label).await;
            let known = self.rpc.labels().await.unwrap_or_default();
            if !known.iter().any(|known| known == label) {
                return Some(
                    SettingsFailure::new(
                        property,
                        "Configuration of label failed".to_owned(),
                        json!(label),
                        "PredicateValidator",
                    )
                    .with_detail("Denkeeper was unable to add the label to Deluge.".to_owned()),
                );
            }
        }
        None
    }
}

fn blank(text: Option<&str>) -> bool {
    text.is_none_or(|text| text.trim().is_empty())
}

fn connection_failure(error: &DownloadClientError) -> SettingsFailure {
    match error {
        DownloadClientError::Authentication(_) => SettingsFailure::new(
            "Password",
            "Authentication Failure".to_owned(),
            Value::Null,
            "PredicateValidator",
        ),
        other => SettingsFailure::new(
            "Host",
            "Unable to connect to Deluge".to_owned(),
            Value::Null,
            "PredicateValidator",
        )
        .with_detail(other.to_string()),
    }
}

/// Upstream's `GetItems` over a torrent list.
fn client_items(
    settings: &DelugeSettings,
    remove_completed_downloads: bool,
    torrents: &[DelugeTorrent],
) -> Vec<DownloadClientItem> {
    let mut items = Vec::new();
    for torrent in torrents {
        let (Some(hash), Some(name)) = (
            torrent
                .hash
                .as_deref()
                .filter(|hash| !hash.trim().is_empty()),
            torrent
                .name
                .as_deref()
                .filter(|name| !name.trim().is_empty()),
        ) else {
            continue;
        };
        let status = if torrent.state == torrent_state::ERROR {
            DownloadItemStatus::Warning
        } else if torrent.is_finished && torrent.state != torrent_state::CHECKING {
            DownloadItemStatus::Completed
        } else if torrent.state == torrent_state::QUEUED {
            DownloadItemStatus::Queued
        } else if torrent.state == torrent_state::PAUSED {
            DownloadItemStatus::Paused
        } else {
            DownloadItemStatus::Downloading
        };
        let message = (torrent.state == torrent_state::ERROR)
            .then(|| "Deluge is reporting an error".to_owned());
        // The seed goal alone (D261); moving files also needs Remove
        // Completed, as upstream's.
        let can_be_removed = torrent.is_auto_managed
            && torrent.stop_at_ratio
            && torrent.ratio >= torrent.stop_ratio
            && torrent.state == torrent_state::PAUSED;
        items.push(DownloadClientItem {
            download_id: hash.to_uppercase(),
            title: name.to_owned(),
            category: settings.category().map(str::to_owned),
            output_path: os_path::join(&torrent.save_path, name),
            total_size: torrent.total_size,
            remaining_size: torrent.total_size - torrent.total_done,
            remaining_time: (torrent.eta.is_finite() && torrent.eta >= 0.0)
                .then(|| Duration::try_from_secs_f64(torrent.eta).unwrap_or(Duration::MAX)),
            seed_ratio: Some(torrent.ratio),
            added: (torrent.time_added > 0.0)
                .then(|| Duration::try_from_secs_f64(torrent.time_added).ok())
                .flatten()
                .map(|since| UNIX_EPOCH + since),
            seeding_time: None,
            status,
            message,
            can_be_removed,
            can_move_files: remove_completed_downloads && can_be_removed,
            has_post_import_category: settings.imported_category().is_some(),
            on_hold: false,
        });
    }
    items
}

#[cfg(test)]
mod tests {
    use super::*;

    fn torrent(state: &str, finished: bool) -> DelugeTorrent {
        DelugeTorrent {
            hash: Some("abc".to_owned()),
            name: Some("Show.S01E01".to_owned()),
            state: state.to_owned(),
            is_finished: finished,
            save_path: "/downloads".to_owned(),
            total_size: 100,
            total_done: 40,
            eta: 30.0,
            ratio: 2.0,
            stop_ratio: 1.5,
            is_auto_managed: true,
            stop_at_ratio: true,
            ..DelugeTorrent::default()
        }
    }

    #[test]
    fn items_follow_upstream_states_and_removal() {
        let settings = DelugeSettings::from_stored(&Map::new()).unwrap();
        let torrents = [
            torrent("Downloading", false),
            torrent("Seeding", true),
            torrent("Checking", true),
            torrent("Queued", false),
            torrent("Paused", true),
            torrent("Error", false),
            DelugeTorrent {
                hash: None,
                ..torrent("Downloading", false)
            },
        ];
        let items = client_items(&settings, true, &torrents);
        let states: Vec<DownloadItemStatus> = items.iter().map(|item| item.status).collect();
        assert_eq!(
            states,
            [
                DownloadItemStatus::Downloading,
                DownloadItemStatus::Completed,
                DownloadItemStatus::Downloading,
                DownloadItemStatus::Queued,
                DownloadItemStatus::Completed,
                DownloadItemStatus::Warning,
            ],
            "one without a hash is left out"
        );
        assert_eq!(items[0].download_id, "ABC");
        assert_eq!(items[0].output_path, "/downloads/Show.S01E01");
        assert_eq!(items[0].remaining_size, 60);
        let removable: Vec<bool> = items.iter().map(|item| item.can_be_removed).collect();
        assert_eq!(
            removable,
            [false, false, false, false, true, false],
            "paused past its ratio"
        );
    }
}
