//! [`QBittorrent`]: upstream's `QBittorrent` download client.

use std::collections::HashMap;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use denkeeper_provider::SettingsFailure;
use reqwest::StatusCode;
use serde_json::Map;
use serde_json::Value;
use serde_json::json;
use tokio::sync::Mutex;

use crate::AddRequest;
use crate::ClientFolders;
use crate::DownloadClientError;
use crate::DownloadClientItem;
use crate::DownloadItemStatus;
use crate::DownloadSource;
use crate::os_path;
use crate::qbittorrent::qbittorrent_api::{
    ApiVersion, Body, QBittorrentApi, QBittorrentPreferences, QBittorrentTorrent,
};
use crate::qbittorrent::qbittorrent_settings::{
    LAYOUT_ORIGINAL, LAYOUT_SUBFOLDER, PRIORITY_FIRST, QBittorrentSettings, SEED_TIME_INACTIVE,
    STATE_FORCE_START, STATE_START, STATE_STOP,
};

/// qBittorrent's `eta` when it doesn't know.
const UNKNOWN_ETA: f64 = 8_640_000.0;
/// Upstream's `RemovesCompletedDownloads` threshold: 14 days, in minutes.
const MINIMUM_RETENTION_MINUTES: i64 = 60 * 24 * 14;

pub struct QBittorrent {
    settings: QBittorrentSettings,
    api: QBittorrentApi,
    remove_completed_downloads: bool,
    /// Upstream's seeding time cache: when a torrent's seeding time was
    /// last fetched, and its value (seconds).
    seeding_times: Mutex<HashMap<String, (Instant, i64)>>,
}

impl QBittorrent {
    pub(crate) fn new(
        stored: &Map<String, Value>,
        remove_completed_downloads: bool,
    ) -> Result<Self, DownloadClientError> {
        let settings = QBittorrentSettings::from_stored(stored)
            .map_err(|error| DownloadClientError::Settings(error.to_string()))?;
        let api = QBittorrentApi::new(&settings)?;
        Ok(Self {
            settings,
            api,
            remove_completed_downloads,
            seeding_times: Mutex::new(HashMap::new()),
        })
    }

    /// Whether [`Self::items`] keeps to Denkeeper's category; without one
    /// it lists every torrent.
    pub(crate) fn has_own_category(&self) -> bool {
        self.settings.category().is_some()
    }

    pub(crate) async fn items(&self) -> Result<Vec<DownloadClientItem>, DownloadClientError> {
        let version = self.api.api_version().await?;
        let config = self.api.preferences().await?;
        let torrents = self.api.torrents(self.settings.category()).await?;
        let mut items = Vec::with_capacity(torrents.len());
        for torrent in &torrents {
            let mut item = self.item(torrent, version, &config);
            let finished_state = matches!(torrent.state.as_str(), "pausedUP" | "stoppedUP");
            // The seed goal alone (D261): Remove Completed is asked by
            // the poll, and a later removal needs the goal whatever it is.
            item.can_be_removed =
                finished_state && self.has_reached_seed_limit(torrent, &config).await?;
            item.can_move_files = self.remove_completed_downloads && item.can_be_removed;
            items.push(item);
        }
        Ok(items)
    }

    /// Upstream's `GetItems` for one torrent, without the seed limit.
    fn item(
        &self,
        torrent: &QBittorrentTorrent,
        version: ApiVersion,
        config: &QBittorrentPreferences,
    ) -> DownloadClientItem {
        let (mut status, mut message) = item_status(&torrent.state, config.dht);
        let mut remaining_time = remaining_time(torrent.eta);
        if status == DownloadItemStatus::Completed {
            remaining_time = Some(Duration::ZERO);
        }
        let mut output_path = String::new();
        if version >= (2, 6, 1) && status == DownloadItemStatus::Completed {
            let root = torrent.root_path.as_deref().filter(|root| {
                version >= (2, 11, 2) && !root.trim().is_empty() && *root != torrent.save_path
            });
            if let Some(root) = root {
                root.clone_into(&mut output_path);
            } else if torrent.content_path != torrent.save_path {
                output_path.clone_from(&torrent.content_path);
            } else {
                status = DownloadItemStatus::Warning;
                message = Some("Unable to Import. Path matches client base download directory, it's possible 'Keep top-level folder' is disabled for this torrent or 'Torrent Content Layout' is NOT set to 'Original' or 'Create Subfolder'?".to_owned());
            }
        } else {
            // Before API 2.6.1 (and while downloading) the save path and
            // name stand in; upstream reads the file list at import time.
            output_path = os_path::join(&torrent.save_path, &torrent.name);
        }
        let category = torrent
            .category
            .clone()
            .filter(|category| !category.trim().is_empty())
            .or_else(|| torrent.label.clone());
        DownloadClientItem {
            download_id: torrent.hash.to_uppercase(),
            title: torrent.name.clone(),
            category,
            output_path,
            total_size: torrent.size,
            #[expect(
                clippy::cast_possible_truncation,
                reason = "upstream's (long)(size * (1 - progress))"
            )]
            remaining_size: (torrent.size as f64 * (1.0 - torrent.progress)) as i64,
            remaining_time,
            seed_ratio: Some(torrent.ratio),
            added: u64::try_from(torrent.added_on)
                .ok()
                .filter(|seconds| *seconds > 0)
                .map(|seconds| UNIX_EPOCH + Duration::from_secs(seconds)),
            seeding_time: torrent
                .seeding_time
                .and_then(|seconds| u64::try_from(seconds).ok())
                .map(Duration::from_secs),
            status,
            message,
            can_be_removed: false,
            can_move_files: false,
            has_post_import_category: self.settings.imported_category().is_some(),
            on_hold: false,
        }
    }

    /// Upstream's `HasReachedSeedLimit`.
    async fn has_reached_seed_limit(
        &self,
        torrent: &QBittorrentTorrent,
        config: &QBittorrentPreferences,
    ) -> Result<bool, DownloadClientError> {
        if torrent.ratio_limit >= 0.0 {
            if torrent.ratio_limit - torrent.ratio <= 0.001 {
                return Ok(true);
            }
        } else if (torrent.ratio_limit + 2.0).abs() < f64::EPSILON
            && config.max_ratio_enabled
            && config.max_ratio - torrent.ratio <= 0.001
        {
            return Ok(true);
        }
        Ok(self.has_reached_seeding_time_limit(torrent, config).await?
            || has_reached_inactive_limit(torrent, config, now_seconds()))
    }

    async fn has_reached_seeding_time_limit(
        &self,
        torrent: &QBittorrentTorrent,
        config: &QBittorrentPreferences,
    ) -> Result<bool, DownloadClientError> {
        let limit = if torrent.seeding_time_limit >= 0 {
            torrent.seeding_time_limit * 60
        } else if torrent.seeding_time_limit == -2 && config.max_seeding_time_enabled {
            config.max_seeding_time * 60
        } else {
            return Ok(false);
        };
        if let Some(seconds) = torrent.seeding_time {
            return Ok(seconds >= limit);
        }
        let mut cache = self.seeding_times.lock().await;
        if let Some((fetched, seconds)) = cache.get(&torrent.hash) {
            let to_go = limit - seconds;
            let elapsed = i64::try_from(fetched.elapsed().as_secs()).unwrap_or(i64::MAX);
            if to_go <= 0 {
                return Ok(true);
            }
            // Can't have got there since the last look.
            if to_go > elapsed && fetched.elapsed() < Duration::from_secs(300) {
                return Ok(false);
            }
        }
        let seconds = self.api.properties(&torrent.hash).await?.seeding_time;
        // Torrents gone from the client aren't looked at again: forget
        // what's a day old rather than keep every hash ever seen (D181).
        cache.retain(|_, (fetched, _)| fetched.elapsed() < Duration::from_secs(86_400));
        cache.insert(torrent.hash.clone(), (Instant::now(), seconds));
        Ok(seconds >= limit)
    }

    /// The category's own folder and the temp folder. A category without
    /// a save path of its own has none: the default save path it falls
    /// back to holds every category and other programs' downloads too, so
    /// it isn't one Denkeeper may treat as its own (Cleanup's leftovers).
    pub(crate) async fn folders(&self) -> Result<ClientFolders, DownloadClientError> {
        let config = self.api.preferences().await?;
        let completed = self.category_save_path(&config).await?;
        let incomplete = config
            .temp_path
            .clone()
            .filter(|path| config.temp_path_enabled && !path.trim().is_empty());
        let all = self.api.torrents(None).await?;
        let category = self.settings.category();
        let foreign_in_completed = completed
            .as_deref()
            .map(|folder| {
                all.iter()
                    .filter(|torrent| {
                        os_path::contains(folder, &torrent.save_path)
                            && torrent.category.as_deref() != category
                    })
                    .map(|torrent| torrent.name.clone())
                    .collect()
            })
            .unwrap_or_default();
        Ok(ClientFolders {
            completed,
            incomplete,
            all_names: all.into_iter().map(|torrent| torrent.name).collect(),
            foreign_in_completed,
        })
    }

    /// The category's own save path (rooted, or under the default), if it
    /// has one: upstream's `GetStatus` output folder without its fallback
    /// to the default save path.
    async fn category_save_path(
        &self,
        config: &QBittorrentPreferences,
    ) -> Result<Option<String>, DownloadClientError> {
        let default = config.save_path.clone();
        let Some(category) = self.settings.category() else {
            return Ok(None);
        };
        let categories = self.api.categories().await?;
        let Some(path) = categories
            .get(category)
            .and_then(|found| found.save_path.clone())
            .filter(|path| !path.trim().is_empty())
        else {
            return Ok(None);
        };
        let path = if path.starts_with("//") {
            path.replace('/', "\\")
        } else {
            path
        };
        if os_path::is_rooted(&path) {
            Ok(Some(path))
        } else {
            Ok(Some(os_path::join(&default, &path)))
        }
    }

    /// Upstream's `AddFromMagnetLink` and `AddFromTorrentFile`.
    pub(crate) async fn add(&self, request: &AddRequest) -> Result<String, DownloadClientError> {
        let version = self.api.api_version().await?;
        let hash = request.hash.to_lowercase();
        let wants_limits = request.seed.ratio.is_some() || request.seed.idle_minutes.is_some();
        let add_sets_limits = wants_limits && version >= (2, 8, 1);
        let priority = if request.recent {
            self.settings.recent_tv_priority
        } else {
            self.settings.older_tv_priority
        };
        let move_to_top = priority == PRIORITY_FIRST;
        let force_start = self.settings.initial_state == STATE_FORCE_START;
        let add_tags = self.settings.add_series_tags && !request.series_tag_labels.is_empty();

        let mut form = self.download_form(version);
        if add_sets_limits {
            self.seeding_form(&mut form, request, version, false);
        }
        let body = match &request.source {
            DownloadSource::Magnet(url) => {
                if !url.contains("&tr=") && !self.api.preferences().await?.dht {
                    return Err(DownloadClientError::Failed(
                        "Magnet Links without trackers not supported if DHT is disabled".to_owned(),
                    ));
                }
                form.insert(0, ("urls", url.clone()));
                Body::Form(form)
            }
            DownloadSource::TorrentFile(data) => Body::Upload {
                form,
                file_name: &request.file_name,
                data,
            },
            DownloadSource::Nzb(_) => {
                return Err(DownloadClientError::Failed(
                    "qBittorrent takes torrents only".to_owned(),
                ));
            }
        };
        if let Err(failure) = self.api.add(body).await {
            if failure.status == Some(StatusCode::CONFLICT) {
                return Err(DownloadClientError::Failed(
                    "QBittorrent rejected the release due to a conflict".to_owned(),
                ));
            }
            return Err(failure.error);
        }
        let set_limits_after = wants_limits && !add_sets_limits;
        if (set_limits_after || move_to_top || force_start || add_tags)
            && self.wait_for_torrent(&hash).await
        {
            if set_limits_after {
                let mut form = Vec::new();
                self.seeding_form(&mut form, request, version, true);
                if let Err(failure) = self
                    .api
                    .post_hashes("/api/v2/torrents/setShareLimits", &hash, form)
                    .await
                    && failure.status != Some(StatusCode::NOT_FOUND)
                {
                    tracing::warn!(%hash, error = %failure.error, "failed to set the torrent seed criteria");
                }
            }
            if move_to_top
                && let Err(failure) = self
                    .api
                    .post_hashes("/api/v2/torrents/topPrio", &hash, Vec::new())
                    .await
                // 409 when queueing is off.
                && failure.status != Some(StatusCode::CONFLICT)
            {
                tracing::warn!(%hash, error = %failure.error, "failed to set the torrent priority");
            }
            if force_start
                && let Err(failure) = self
                    .api
                    .post_hashes(
                        "/api/v2/torrents/setForceStart",
                        &hash,
                        vec![("value", "true".to_owned())],
                    )
                    .await
            {
                tracing::warn!(%hash, error = %failure.error, "failed to force start the torrent");
            }
            if add_tags
                && let Err(failure) = self
                    .api
                    .post_hashes(
                        "/api/v2/torrents/addTags",
                        &hash,
                        vec![("tags", request.series_tag_labels.join(","))],
                    )
                    .await
            {
                tracing::warn!(%hash, error = %failure.error, "failed to add tags");
            }
        }
        Ok(request.hash.to_uppercase())
    }

    /// Upstream's `AddTorrentDownloadFormParameters`.
    fn download_form(&self, version: ApiVersion) -> Vec<(&'static str, String)> {
        let mut form = Vec::new();
        if let Some(category) = self.settings.category() {
            form.push(("category", category.to_owned()));
        }
        let stopped = if version >= (2, 11, 0) {
            "stopped"
        } else {
            "paused"
        };
        match self.settings.initial_state {
            STATE_START => form.push((stopped, "false".to_owned())),
            STATE_STOP => form.push((stopped, "true".to_owned())),
            _ => {}
        }
        if self.settings.sequential_order {
            form.push(("sequentialDownload", "true".to_owned()));
        }
        if self.settings.first_and_last {
            form.push(("firstLastPiecePrio", "true".to_owned()));
        }
        match self.settings.content_layout {
            LAYOUT_ORIGINAL => form.push(("contentLayout", "Original".to_owned())),
            LAYOUT_SUBFOLDER => form.push(("contentLayout", "Subfolder".to_owned())),
            _ => {}
        }
        form
    }

    /// Upstream's `AddTorrentSeedingFormParameters`; `always` sends the
    /// "global" -2 for a goal not set.
    fn seeding_form(
        &self,
        form: &mut Vec<(&'static str, String)>,
        request: &AddRequest,
        version: ApiVersion,
        always: bool,
    ) {
        let ratio = request.seed.ratio.unwrap_or(-2.0);
        let minutes = request.seed.idle_minutes.map_or(-2, i64::from);
        if request.seed.ratio.is_some() || always {
            form.push(("ratioLimit", format_number(ratio)));
        }
        if request.seed.idle_minutes.is_some() || always {
            let name = if self.settings.seed_time_type == SEED_TIME_INACTIVE {
                if version >= (2, 9, 2) {
                    "inactiveSeedingTimeLimit"
                } else {
                    tracing::warn!(
                        "Inactive seed time requires qBittorrent 4.6.0 or later, sending seed time as total seeding time instead"
                    );
                    "seedingTimeLimit"
                }
            } else {
                "seedingTimeLimit"
            };
            form.push((name, minutes.to_string()));
        }
    }

    /// Upstream's `WaitForTorrent`: up to ten looks, 100 ms apart.
    async fn wait_for_torrent(&self, hash: &str) -> bool {
        for _ in 0..10 {
            if self.api.torrent_loaded(hash).await {
                return true;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        tracing::warn!(%hash, "torrent not visible in qBittorrent in time, skipping additional parameters");
        false
    }

    pub(crate) async fn remove(
        &self,
        download_id: &str,
        delete_data: bool,
    ) -> Result<(), DownloadClientError> {
        let mut form = Vec::new();
        if delete_data {
            form.push(("deleteFiles", "true".to_owned()));
        }
        self.api
            .post_hashes("/api/v2/torrents/delete", &download_id.to_lowercase(), form)
            .await?;
        Ok(())
    }

    /// Upstream's `MarkItemAsImported`: the post-import category; a failure
    /// is only logged.
    pub(crate) async fn mark_imported(&self, download_id: &str) -> Result<(), DownloadClientError> {
        let Some(imported) = self.settings.imported_category() else {
            return Ok(());
        };
        if Some(imported) == self.settings.category() {
            return Ok(());
        }
        if let Err(failure) = self
            .api
            .post_hashes(
                "/api/v2/torrents/setCategory",
                &download_id.to_lowercase(),
                vec![("category", imported.to_owned())],
            )
            .await
        {
            tracing::warn!(
                category = imported,
                error = %failure.error,
                "failed to set the post-import category in qBittorrent; does it exist?"
            );
        }
        Ok(())
    }

    /// Upstream's `Test`: the connection, then categories, priorities, the
    /// seed time type and the torrent list.
    pub(crate) async fn test(&self) -> Vec<SettingsFailure> {
        match self.test_connection().await {
            Some(failure) if !failure.is_warning => vec![failure],
            Some(warning) => {
                let mut failures = vec![warning];
                failures.extend(self.test_rest().await);
                failures
            }
            None => self.test_rest().await,
        }
    }

    async fn test_rest(&self) -> Vec<SettingsFailure> {
        let mut failures = Vec::new();
        failures.extend(self.test_category().await);
        failures.extend(self.test_priority().await);
        failures.extend(self.test_seed_time_type().await);
        if let Err(error) = self.api.torrents(self.settings.category()).await {
            failures.push(SettingsFailure::new(
                "",
                format!("Failed to get the list of torrents: {error}"),
                Value::Null,
                "PredicateValidator",
            ));
        }
        failures
    }

    async fn test_connection(&self) -> Option<SettingsFailure> {
        let version = match self.api.api_version().await {
            Ok(version) => version,
            Err(error) => return Some(self.connection_failure(&error)),
        };
        if version < (2, 0, 0) {
            return Some(SettingsFailure::new(
                "Host",
                format!(
                    "qBittorrent version should be at least 4.1.0. Version reported is {}.{}.{}",
                    version.0, version.1, version.2
                ),
                Value::Null,
                "PredicateValidator",
            ));
        }
        let config = match self.api.preferences().await {
            Ok(config) => config,
            Err(error) => return Some(self.connection_failure(&error)),
        };
        if removes_completed_downloads(&config) {
            return Some(
                SettingsFailure::new(
                    "",
                    "qBittorrent is configured to remove torrents when they reach their Share Ratio Limit".to_owned(),
                    Value::Null,
                    "PredicateValidator",
                )
                .with_detail("Denkeeper will be unable to perform Completed Download Handling as configured. You can fix this in qBittorrent ('Tools -> Options...' in the menu) by changing 'Options -> BitTorrent -> Share Ratio Limiting' from 'Remove them' to 'Pause them'".to_owned()),
            );
        }
        if self.settings.category().is_none() {
            return Some(
                SettingsFailure::new(
                    "TvCategory",
                    "Category is recommended".to_owned(),
                    Value::Null,
                    "PredicateValidator",
                )
                .with_detail(
                    "Denkeeper will not attempt to import completed downloads without a category."
                        .to_owned(),
                )
                .warning(),
            );
        }
        None
    }

    fn connection_failure(&self, error: &DownloadClientError) -> SettingsFailure {
        match error {
            DownloadClientError::Authentication(_) => SettingsFailure::new(
                if self.settings.api_key().is_some() { "ApiKey" } else { "Username" },
                "Authentication Failure".to_owned(),
                Value::Null,
                "PredicateValidator",
            )
            .with_detail("Please verify your credentials. Also verify if the host running Denkeeper isn't blocked from accessing qBittorrent by WhiteList limitations in the qBittorrent configuration.".to_owned()),
            DownloadClientError::Unavailable(_) => SettingsFailure::new(
                "Host",
                "Unable to connect to qBittorrent".to_owned(),
                Value::Null,
                "PredicateValidator",
            )
            .with_detail("Please verify the hostname and port.".to_owned()),
            other => SettingsFailure::new(
                "",
                format!("Unknown exception: {other}"),
                Value::Null,
                "PredicateValidator",
            ),
        }
    }

    /// Upstream's `TestCategory`: creates missing categories.
    async fn test_category(&self) -> Option<SettingsFailure> {
        let wanted: Vec<(&str, &str)> = [
            ("TvCategory", self.settings.category()),
            ("TvImportedCategory", self.settings.imported_category()),
        ]
        .into_iter()
        .filter_map(|(property, category)| category.map(|category| (property, category)))
        .collect();
        if wanted.is_empty() {
            return None;
        }
        let failure = |property: &str| {
            SettingsFailure::new(
                property,
                "Configuration of category failed".to_owned(),
                Value::Null,
                "PredicateValidator",
            )
            .with_detail("Denkeeper was unable to add the label to qBittorrent.".to_owned())
        };
        let Ok(mut categories) = self.api.categories().await else {
            return Some(failure(wanted[0].0));
        };
        for (property, category) in wanted {
            if categories.contains_key(category) {
                continue;
            }
            let created = self.api.create_category(category).await.is_ok();
            categories = match self.api.categories().await {
                Ok(categories) => categories,
                Err(_) => return Some(failure(property)),
            };
            if !created || !categories.contains_key(category) {
                return Some(failure(property));
            }
        }
        None
    }

    /// Upstream's `TestPrioritySupport`.
    async fn test_priority(&self) -> Option<SettingsFailure> {
        let recent_first = self.settings.recent_tv_priority == PRIORITY_FIRST;
        let older_first = self.settings.older_tv_priority == PRIORITY_FIRST;
        if !recent_first && !older_first {
            return None;
        }
        match self.api.preferences().await {
            Ok(config) if !config.queueing_enabled => Some(
                SettingsFailure::new(
                    if recent_first { "RecentTvPriority" } else { "OlderTvPriority" },
                    "Queueing Not Enabled".to_owned(),
                    Value::Null,
                    "PredicateValidator",
                )
                .with_detail("Torrent Queueing is not enabled in your qBittorrent settings. Enable it in qBittorrent or select 'Last' as priority.".to_owned()),
            ),
            Ok(_) => None,
            Err(error) => Some(SettingsFailure::new(
                "",
                format!("Unknown exception: {error}"),
                Value::Null,
                "PredicateValidator",
            )),
        }
    }

    /// Upstream's `TestSeedTimeTypeSupport`.
    async fn test_seed_time_type(&self) -> Option<SettingsFailure> {
        if self.settings.seed_time_type != SEED_TIME_INACTIVE {
            return None;
        }
        let version = self.api.api_version().await.ok()?;
        (version < (2, 9, 2)).then(|| {
            SettingsFailure::new(
                "SeedTimeType",
                "Inactive Seed Time is not supported".to_owned(),
                json!(self.settings.seed_time_type),
                "PredicateValidator",
            )
            .with_detail("Inactive seeding time limits are not supported until qBittorrent version 4.6.0. Denkeeper will send the Seed Time as a total seeding time limit instead. Please upgrade qBittorrent or set Seed Time Type to Total.".to_owned())
            .warning()
        })
    }
}

/// Upstream's `RemovesCompletedDownloads`.
fn removes_completed_downloads(config: &QBittorrentPreferences) -> bool {
    (config.max_ratio_enabled
        || (config.max_seeding_time_enabled && config.max_seeding_time < MINIMUM_RETENTION_MINUTES))
        && matches!(config.max_ratio_act, 1 | 3)
}

fn has_reached_inactive_limit(
    torrent: &QBittorrentTorrent,
    config: &QBittorrentPreferences,
    now: i64,
) -> bool {
    let limit = if torrent.inactive_seeding_time_limit >= 0 {
        torrent.inactive_seeding_time_limit * 60
    } else if torrent.inactive_seeding_time_limit == -2 && config.max_inactive_seeding_time_enabled
    {
        config.max_inactive_seeding_time * 60
    } else {
        return false;
    };
    now - torrent.last_activity > limit
}

fn now_seconds() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| {
            i64::try_from(since.as_secs()).unwrap_or(i64::MAX)
        })
}

/// `2.0` as `2`, as .NET prints a double.
fn format_number(value: f64) -> String {
    if value.fract() == 0.0 && value.abs() < 1e15 {
        format!("{value:.0}")
    } else {
        value.to_string()
    }
}

/// Upstream's `GetRemainingTime`.
fn remaining_time(eta: f64) -> Option<Duration> {
    if !(0.0..=365.0 * 24.0 * 3600.0).contains(&eta) || (eta - UNKNOWN_ETA).abs() < f64::EPSILON {
        return None;
    }
    Some(Duration::from_secs_f64(eta.trunc()))
}

/// Upstream's state table.
fn item_status(state: &str, dht: bool) -> (DownloadItemStatus, Option<String>) {
    match state {
        "error" => (
            DownloadItemStatus::Warning,
            Some("qBittorrent is reporting an error".to_owned()),
        ),
        "stoppedDL" | "pausedDL" => (DownloadItemStatus::Paused, None),
        "queuedDL" | "checkingDL" | "checkingUP" | "checkingResumeData" => {
            (DownloadItemStatus::Queued, None)
        }
        "pausedUP" | "stoppedUP" | "uploading" | "stalledUP" | "queuedUP" | "forcedUP" => {
            (DownloadItemStatus::Completed, None)
        }
        "stalledDL" => (
            DownloadItemStatus::Warning,
            Some("The download is stalled with no connections".to_owned()),
        ),
        "missingFiles" => (
            DownloadItemStatus::Warning,
            Some("qBittorrent is reporting missing files".to_owned()),
        ),
        "metaDL" | "forcedMetaDL" if dht => (
            DownloadItemStatus::Queued,
            Some("qBittorrent is downloading metadata".to_owned()),
        ),
        "metaDL" | "forcedMetaDL" => (
            DownloadItemStatus::Warning,
            Some("qBittorrent cannot resolve magnet link with DHT disabled".to_owned()),
        ),
        "forcedDL" | "moving" | "downloading" => (DownloadItemStatus::Downloading, None),
        other => {
            tracing::info!(state = other, "unknown qBittorrent download state");
            (
                DownloadItemStatus::Downloading,
                Some(format!("Unknown download state: {other}")),
            )
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unknown_etas_are_none() {
        assert_eq!(remaining_time(8_640_000.0), None);
        assert_eq!(remaining_time(-1.0), None);
        assert_eq!(remaining_time(90.0), Some(Duration::from_secs(90)));
    }

    #[test]
    fn ratio_numbers_print_as_dotnet() {
        assert_eq!(format_number(2.0), "2");
        assert_eq!(format_number(1.5), "1.5");
        assert_eq!(format_number(-2.0), "-2");
    }

    #[test]
    fn removing_at_the_ratio_limit_is_reported() {
        let mut config = QBittorrentPreferences {
            max_ratio_enabled: true,
            max_ratio_act: 1,
            ..QBittorrentPreferences::default()
        };
        assert!(
            removes_completed_downloads(&config),
            "removing at the ratio limit is reported"
        );
        config.max_ratio_act = 0;
        assert!(
            !removes_completed_downloads(&config),
            "pausing at the ratio limit is not removing"
        );
    }
}
