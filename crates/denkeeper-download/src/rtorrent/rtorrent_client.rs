//! [`RTorrent`]: upstream's `RTorrent` download client.
// Ported from Sonarr's RTorrent.cs (Copyright (c) Team Sonarr, GPLv3).

use std::time::{Duration, SystemTime, UNIX_EPOCH};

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
use crate::SeedGoal;
use crate::rtorrent::rtorrent_rpc::{RTorrentRpc, RTorrentTorrent};
use crate::rtorrent::rtorrent_settings::RTorrentSettings;
use crate::transmission::base64;

/// Upstream's post-import view (`{appname}_imported`), kept as Sonarr's
/// so rTorrent scripts written for it keep working.
const IMPORTED_VIEW: &str = "sonarr_imported";
/// Upstream's wait for a torrent to show up: 10 tries, half a second apart.
const WAIT_TRIES: u32 = 10;
const WAIT_DELAY: Duration = Duration::from_millis(500);

pub struct RTorrent {
    settings: RTorrentSettings,
    rpc: RTorrentRpc,
    remove_completed_downloads: bool,
}

/// The seed goal as kept with the torrent: `ratio|minutes`, either empty.
fn seed_goal_text(goal: SeedGoal) -> Option<String> {
    if goal.ratio.is_none() && goal.idle_minutes.is_none() {
        return None;
    }
    let ratio = goal
        .ratio
        .map(|ratio| ratio.to_string())
        .unwrap_or_default();
    let minutes = goal
        .idle_minutes
        .map(|minutes| minutes.to_string())
        .unwrap_or_default();
    Some(format!("{ratio}|{minutes}"))
}

fn parse_seed_goal(text: &str) -> Option<SeedGoal> {
    let (ratio, minutes) = text.split_once('|')?;
    Some(SeedGoal {
        ratio: ratio.parse().ok(),
        idle_minutes: minutes.parse().ok(),
    })
}

impl RTorrent {
    pub(crate) fn new(
        stored: &Map<String, Value>,
        remove_completed_downloads: bool,
    ) -> Result<Self, DownloadClientError> {
        let settings = RTorrentSettings::from_stored(stored)
            .map_err(|error| DownloadClientError::Settings(error.to_string()))?;
        let rpc = RTorrentRpc::new(&settings)?;
        Ok(Self {
            settings,
            rpc,
            remove_completed_downloads,
        })
    }

    /// Whether [`Self::items`] keeps to Denkeeper's label; without one it
    /// lists every torrent (the directory doesn't filter).
    pub(crate) fn has_own_category(&self) -> bool {
        self.settings.category().is_some()
    }

    pub(crate) async fn items(&self) -> Result<Vec<DownloadClientItem>, DownloadClientError> {
        let torrents = self.rpc.torrents().await?;
        Ok(client_items(
            &self.settings,
            self.remove_completed_downloads,
            &torrents,
            SystemTime::now(),
        ))
    }

    /// Upstream's `GetStatus` names no output folder.
    pub(crate) async fn folders(&self) -> Result<ClientFolders, DownloadClientError> {
        let torrents = self.rpc.torrents().await?;
        Ok(ClientFolders {
            all_names: torrents.into_iter().map(|torrent| torrent.name).collect(),
            ..ClientFolders::default()
        })
    }

    pub(crate) async fn add(&self, request: &AddRequest) -> Result<String, DownloadClientError> {
        let priority = if request.recent {
            self.settings.recent_tv_priority
        } else {
            self.settings.older_tv_priority
        };
        let goal = seed_goal_text(request.seed);
        let hash = request.hash.to_uppercase();
        match &request.source {
            DownloadSource::Magnet(url) => {
                self.rpc
                    .add_url(url, &self.settings, priority, goal.as_deref())
                    .await?;
                if !self.wait_for(&hash).await {
                    tracing::warn!(
                        %url,
                        "rTorrent could not resolve magnet within 5 seconds, download may remain stuck"
                    );
                }
            }
            DownloadSource::TorrentFile(data) => {
                self.rpc
                    .add_file(
                        &request.file_name,
                        &base64(data),
                        &self.settings,
                        priority,
                        goal.as_deref(),
                    )
                    .await?;
                if !self.wait_for(&hash).await {
                    return Err(DownloadClientError::Failed(
                        "Downloading torrent failed".to_owned(),
                    ));
                }
            }
            DownloadSource::Nzb(_) => {
                return Err(DownloadClientError::Failed(
                    "rTorrent takes torrents only".to_owned(),
                ));
            }
        }
        Ok(hash)
    }

    /// Upstream's `WaitForTorrent`.
    async fn wait_for(&self, hash: &str) -> bool {
        for attempt in 0..WAIT_TRIES {
            if self.rpc.has_torrent(hash).await {
                return true;
            }
            if attempt + 1 < WAIT_TRIES {
                tokio::time::sleep(WAIT_DELAY).await;
            }
        }
        false
    }

    /// `d.erase`; rTorrent never deletes data, so the caller does
    /// (upstream's `DeleteItemData`).
    pub(crate) async fn remove(&self, download_id: &str) -> Result<(), DownloadClientError> {
        self.rpc.remove(download_id).await
    }

    /// Upstream's `MarkItemAsImported`: the post-import label when it
    /// differs, and the imported view; failures are logged.
    pub(crate) async fn mark_imported(&self, download_id: &str) -> Result<(), DownloadClientError> {
        let hash = download_id.to_lowercase();
        if let Some(imported) = self.settings.imported_category()
            && Some(imported) != self.settings.category()
            && let Err(error) = self.rpc.set_label(&hash, imported).await
        {
            tracing::warn!(%error, label = imported, "failed to set the post-import label in rTorrent. Does the label exist?");
        }
        if let Err(error) = self.rpc.push_unique_view(&hash, IMPORTED_VIEW).await {
            tracing::warn!(%error, view = IMPORTED_VIEW, "failed to set the post-import view in rTorrent");
        }
        Ok(())
    }

    /// Upstream's `Test`: the connection and version (0.9.0 or newer),
    /// listing torrents, and on this machine the directory.
    pub(crate) async fn test(&self) -> Vec<SettingsFailure> {
        match self.rpc.version().await {
            Ok(version) => {
                let numbers: Vec<u32> = version
                    .split('.')
                    .map(|part| part.trim().parse().unwrap_or(0))
                    .collect();
                let at_least = (
                    numbers.first().copied().unwrap_or(0),
                    numbers.get(1).copied().unwrap_or(0),
                );
                if at_least < (0, 9) {
                    return vec![SettingsFailure::new(
                        "",
                        format!(
                            "rTorrent version should be at least 0.9.0. Version reported is {version}"
                        ),
                        Value::Null,
                        "PredicateValidator",
                    )];
                }
            }
            Err(error) => {
                return vec![
                    SettingsFailure::new(
                        "Host",
                        "Unable to connect to rTorrent".to_owned(),
                        Value::Null,
                        "PredicateValidator",
                    )
                    .with_detail(error.to_string()),
                ];
            }
        }
        let mut failures = Vec::new();
        if let Err(error) = self.rpc.torrents().await {
            failures.push(SettingsFailure::new(
                "",
                format!("Failed to get the list of torrents: {error}"),
                Value::Null,
                "PredicateValidator",
            ));
        }
        // Upstream's `RTorrentDirectoryValidator`: only for a client on this
        // machine, where the folder can be checked.
        if let Some(directory) = self.settings.directory()
            && matches!(self.settings.host.as_str(), "localhost" | "127.0.0.1")
            && !std::path::Path::new(directory).is_dir()
        {
            failures.push(SettingsFailure::new(
                "TvDirectory",
                format!("Path '{directory}' does not exist"),
                json!(directory),
                "PathExistsValidator",
            ));
        }
        failures
    }
}

/// Upstream's `GetItems` over a torrent list.
fn client_items(
    settings: &RTorrentSettings,
    remove_completed_downloads: bool,
    torrents: &[RTorrentTorrent],
    now: SystemTime,
) -> Vec<DownloadClientItem> {
    let mut items = Vec::new();
    for torrent in torrents {
        if let Some(category) = settings.category()
            && torrent.category != category
        {
            continue;
        }
        if torrent.path.trim().is_empty() || torrent.path.starts_with('.') {
            tracing::warn!(
                name = %torrent.name,
                "torrent has an empty or relative download path and will not be processed. Adjust this to an absolute path in rTorrent"
            );
            continue;
        }
        let status = if torrent.is_finished {
            DownloadItemStatus::Completed
        } else if torrent.is_active {
            DownloadItemStatus::Downloading
        } else {
            DownloadItemStatus::Paused
        };
        let remaining_time = if torrent.down_rate > 0 {
            Duration::from_secs(
                u64::try_from(torrent.remaining_size / torrent.down_rate).unwrap_or(0),
            )
        } else {
            Duration::ZERO
        };
        // The seed goal alone (D261); moving files also needs Remove
        // Completed, as upstream's.
        let can_be_removed = torrent.is_finished
            && parse_seed_goal(&torrent.seed_goal).is_some_and(|goal| {
                let ratio_met = goal
                    .ratio
                    .is_some_and(|ratio| torrent.ratio as f64 / 1000.0 >= ratio);
                let finished = UNIX_EPOCH
                    + Duration::from_secs(u64::try_from(torrent.finished_time).unwrap_or(0));
                // No finish time recorded (a torrent added complete) is
                // no seed time (D261).
                let time_met = torrent.finished_time > 0
                    && goal.idle_minutes.is_some_and(|minutes| {
                        now.duration_since(finished).unwrap_or_default()
                            >= Duration::from_secs(u64::try_from(minutes).unwrap_or(0) * 60)
                    });
                ratio_met || time_met
            });
        items.push(DownloadClientItem {
            download_id: torrent.hash.to_uppercase(),
            title: torrent.name.clone(),
            category: Some(torrent.category.clone()).filter(|category| !category.is_empty()),
            output_path: torrent.path.clone(),
            total_size: torrent.total_size,
            remaining_size: torrent.remaining_size,
            remaining_time: Some(remaining_time),
            // Upstream passes the thousandths through; a ratio is meant.
            seed_ratio: Some(torrent.ratio as f64 / 1000.0),
            added: None,
            seeding_time: None,
            status,
            message: None,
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

    fn torrent(finished: bool, active: bool) -> RTorrentTorrent {
        RTorrentTorrent {
            name: "Show.S01E01".to_owned(),
            hash: "ABC".to_owned(),
            path: "/downloads/Show.S01E01".to_owned(),
            category: "tv-sonarr".to_owned(),
            total_size: 100,
            remaining_size: 50,
            down_rate: 10,
            ratio: 1500,
            is_active: active,
            is_finished: finished,
            finished_time: 1_000,
            seed_goal: "2|60".to_owned(),
        }
    }

    #[test]
    fn items_follow_upstream_and_the_kept_seed_goal() {
        let settings = RTorrentSettings::from_stored(&Map::new()).unwrap();
        let now = UNIX_EPOCH + Duration::from_secs(1_000 + 30 * 60);
        let other = RTorrentTorrent {
            category: "movies".to_owned(),
            ..torrent(false, true)
        };
        let relative = RTorrentTorrent {
            path: "./x".to_owned(),
            ..torrent(false, true)
        };
        let torrents = [
            torrent(false, true),
            torrent(false, false),
            torrent(true, false),
            other,
            relative,
        ];
        let items = client_items(&settings, true, &torrents, now);
        let states: Vec<DownloadItemStatus> = items.iter().map(|item| item.status).collect();
        assert_eq!(
            states,
            [
                DownloadItemStatus::Downloading,
                DownloadItemStatus::Paused,
                DownloadItemStatus::Completed
            ]
        );
        assert_eq!(items[0].remaining_time, Some(Duration::from_secs(5)));
        assert!(!items[2].can_be_removed, "ratio 1.5 < 2, 30 of 60 minutes");
        let later = UNIX_EPOCH + Duration::from_secs(1_000 + 61 * 60);
        assert!(
            client_items(&settings, true, &torrents, later)[2].can_be_removed,
            "a torrent seeded past its seed time goal can be removed"
        );
        // D261: no finish time recorded is no seed time.
        let unfinished = [RTorrentTorrent {
            finished_time: 0,
            ..torrent(true, false)
        }];
        assert!(
            !client_items(&settings, true, &unfinished, later)[0].can_be_removed,
            "a finish time of 0 isn't decades of seeding"
        );
        assert!(
            client_items(&settings, false, &torrents, later)[2].can_be_removed
                && !client_items(&settings, false, &torrents, later)[2].can_move_files,
            "the goal shows without Remove Completed; files stay"
        );
        assert_eq!(
            seed_goal_text(SeedGoal {
                ratio: Some(1.5),
                idle_minutes: None
            })
            .as_deref(),
            Some("1.5|")
        );
        assert_eq!(
            parse_seed_goal("1.5|"),
            Some(SeedGoal {
                ratio: Some(1.5),
                idle_minutes: None
            })
        );
    }
}
