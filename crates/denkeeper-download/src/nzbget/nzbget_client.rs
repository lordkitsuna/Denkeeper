//! [`Nzbget`]: upstream's `Nzbget` download client.

use std::collections::HashMap;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use denkeeper_provider::SettingsFailure;
use serde_json::Map;
use serde_json::Value;
use serde_json::json;
use sha1::{Digest, Sha1};

use crate::AddRequest;
use crate::ClientFolders;
use crate::DownloadClientError;
use crate::DownloadClientItem;
use crate::DownloadItemStatus;
use crate::DownloadSource;
use crate::nzbget::nzbget_rpc::{NzbgetHistoryItem, NzbgetParameter, NzbgetRpc};
use crate::nzbget::nzbget_settings::NzbgetSettings;
use crate::os_path;

/// Upstream's `DownloadClientHistoryLimit` default.
const HISTORY_LIMIT: usize = 60;
const SUCCESS: [&str; 2] = ["SUCCESS", "NONE"];
const DELETE_FAILED: [&str; 5] = ["HEALTH", "DUPE", "SCAN", "COPY", "BAD"];

pub struct Nzbget {
    settings: NzbgetSettings,
    rpc: NzbgetRpc,
}

/// Upstream's `MakeInt64`: NZBGet sends sizes as two 32-bit halves.
fn join_halves(high: u32, low: u32) -> i64 {
    i64::from(high) << 32 | i64::from(low)
}

/// The `drone` parameter, else NZBGet's own id.
fn download_id(parameters: &[NzbgetParameter], own: i64) -> String {
    parameters
        .iter()
        .find(|parameter| parameter.name == "drone")
        .map_or_else(
            || own.to_string(),
            |parameter| match &parameter.value {
                Value::String(text) => text.clone(),
                other => other.to_string(),
            },
        )
}

/// The major version: `"21.1"` → 21, `"16.0-r1234"` → 16.
fn major_version(version: &str) -> Option<u32> {
    version.split(['.', '-']).next()?.trim().parse().ok()
}

/// A new id for the `drone` parameter: 32 hex characters, as upstream's
/// GUID without dashes.
fn new_drone_id(title: &str) -> String {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let digest = Sha1::digest(format!("{now}:{title}:{:p}", &now).as_bytes());
    digest
        .iter()
        .take(16)
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

/// Upstream's `GetHistory` status rules.
fn history_status(item: &NzbgetHistoryItem) -> Option<DownloadItemStatus> {
    if item.delete_status == "MANUAL" {
        // Deleted by hand: only a bad mark is worth reporting.
        return (item.mark_status == "BAD").then_some(DownloadItemStatus::Failed);
    }
    let ok = |status: &str| SUCCESS.contains(&status);
    let mut status = DownloadItemStatus::Completed;
    if !ok(&item.par_status) {
        status = DownloadItemStatus::Failed;
    }
    if item.unpack_status == "SPACE" {
        status = DownloadItemStatus::Warning;
    } else if !ok(&item.unpack_status) {
        status = DownloadItemStatus::Failed;
    }
    if !ok(&item.move_status) {
        status = DownloadItemStatus::Warning;
    }
    if !ok(&item.script_status) {
        status = DownloadItemStatus::Failed;
    }
    if !ok(&item.delete_status) && !item.delete_status.trim().is_empty() {
        status = if DELETE_FAILED.contains(&item.delete_status.as_str()) {
            DownloadItemStatus::Failed
        } else {
            DownloadItemStatus::Warning
        };
    }
    Some(status)
}

/// Upstream's `GetCategories`: each category's folder.
/// Whether the category `name` has a folder of its own (see [`categories`]).
fn own_category_dir(config: &HashMap<String, String>, name: &str) -> bool {
    (1..100)
        .map_while(|index| {
            config
                .get(&format!("Category{index}.Name"))
                .map(|found| (index, found))
        })
        .find(|(_, found)| *found == name)
        .is_some_and(|(index, _)| {
            config
                .get(&format!("Category{index}.DestDir"))
                .is_some_and(|dest| !dest.trim().is_empty())
                || config
                    .get("AppendCategoryDir")
                    .is_none_or(|append| append == "yes")
        })
}

fn categories(config: &HashMap<String, String>) -> Vec<(String, String)> {
    let mut found = Vec::new();
    for index in 1..100 {
        let Some(name) = config.get(&format!("Category{index}.Name")) else {
            break;
        };
        let mut dest = config
            .get(&format!("Category{index}.DestDir"))
            .cloned()
            .unwrap_or_default();
        if dest.trim().is_empty() {
            let main = config.get("MainDir").cloned().unwrap_or_default();
            dest = config
                .get("DestDir")
                .cloned()
                .unwrap_or_default()
                .replace("${MainDir}", &main);
            if config
                .get("AppendCategoryDir")
                .is_none_or(|append| append == "yes")
            {
                dest = os_path::join(&dest, name);
            }
        }
        found.push((name.clone(), dest));
    }
    found
}

impl Nzbget {
    pub(crate) fn new(stored: &Map<String, Value>) -> Result<Self, DownloadClientError> {
        let settings = NzbgetSettings::from_stored(stored)
            .map_err(|error| DownloadClientError::Settings(error.to_string()))?;
        let rpc = NzbgetRpc::new(&settings)?;
        Ok(Self { settings, rpc })
    }

    async fn queue_items(&self) -> Result<Vec<DownloadClientItem>, DownloadClientError> {
        let status = self.rpc.status().await?;
        let queue = self.rpc.queue().await?;
        let mut remaining_before = 0;
        let mut items = Vec::with_capacity(queue.len());
        for item in queue {
            let remaining = join_halves(item.remaining_size_hi, item.remaining_size_lo);
            let paused = join_halves(item.paused_size_hi, item.paused_size_lo);
            let (status_now, remaining_size, remaining_time) =
                if status.download_paused || (remaining == paused && remaining != 0) {
                    (DownloadItemStatus::Paused, remaining, None)
                } else {
                    let state = if item.active_downloads == 0 && remaining != 0 {
                        DownloadItemStatus::Queued
                    } else {
                        DownloadItemStatus::Downloading
                    };
                    let left = remaining - paused;
                    // Everything ahead of it in the queue goes first.
                    let time = (status.download_rate != 0).then(|| {
                        let seconds = (remaining_before + left) / status.download_rate;
                        remaining_before += left;
                        Duration::from_secs(u64::try_from(seconds).unwrap_or(0))
                    });
                    (state, left, time)
                };
            items.push(DownloadClientItem {
                download_id: download_id(&item.parameters, item.nzb_id),
                title: item.nzb_name.clone(),
                category: Some(item.category.clone()),
                output_path: String::new(),
                total_size: join_halves(item.file_size_hi, item.file_size_lo),
                remaining_size,
                remaining_time,
                seed_ratio: None,
                added: None,
                seeding_time: None,
                status: status_now,
                message: None,
                can_be_removed: true,
                can_move_files: true,
                has_post_import_category: false,
                on_hold: false,
            });
        }
        Ok(items)
    }

    async fn history_items(&self) -> Result<Vec<DownloadClientItem>, DownloadClientError> {
        let history = self.rpc.history().await?;
        Ok(history
            .iter()
            .take(HISTORY_LIMIT)
            .filter_map(|item| {
                let status = history_status(item)?;
                let dir = if item.final_dir.trim().is_empty() {
                    &item.dest_dir
                } else {
                    &item.final_dir
                };
                Some(DownloadClientItem {
                    download_id: download_id(&item.parameters, item.id),
                    title: item.name.clone(),
                    category: Some(item.category.clone()),
                    output_path: dir.clone(),
                    total_size: join_halves(item.file_size_hi, item.file_size_lo),
                    remaining_size: 0,
                    remaining_time: Some(Duration::ZERO),
                    seed_ratio: None,
                    added: None,
                    seeding_time: None,
                    status,
                    message: Some(format!(
                        "PAR Status: {} - Unpack Status: {} - Move Status: {} - Script Status: {} - Delete Status: {} - Mark Status: {}",
                        item.par_status, item.unpack_status, item.move_status,
                        item.script_status, item.delete_status, item.mark_status
                    )),
                    can_be_removed: true,
                    can_move_files: true,
                    has_post_import_category: false,
                    on_hold: false,
                })
            })
            .collect())
    }

    /// Whether [`Self::items`] keeps to Denkeeper's category; with a blank
    /// one it lists every job without a category.
    pub(crate) fn has_own_category(&self) -> bool {
        !self.settings.category().trim().is_empty()
    }

    pub(crate) async fn items(&self) -> Result<Vec<DownloadClientItem>, DownloadClientError> {
        let category = self.settings.category();
        let mut items = self.queue_items().await?;
        items.extend(self.history_items().await?);
        items.retain(|item| item.category.as_deref() == Some(category));
        Ok(items)
    }

    pub(crate) async fn folders(&self) -> Result<ClientFolders, DownloadClientError> {
        let config = self.rpc.config().await?;
        let category = self.settings.category();
        // Only a folder of the category's own: its DestDir, or the shared
        // DestDir with the category's folder appended.
        let completed = categories(&config)
            .into_iter()
            .find(|(name, _)| name == category && !category.is_empty())
            .filter(|_| own_category_dir(&config, category))
            .map(|(_, dir)| dir);
        let incomplete = config
            .get("InterDir")
            .map(|dir| {
                dir.replace(
                    "${MainDir}",
                    config.get("MainDir").map_or("", String::as_str),
                )
            })
            .filter(|dir| !dir.trim().is_empty());
        let queue = self.rpc.queue().await?;
        let history = self.rpc.history().await?;
        let foreign_in_completed = completed
            .as_deref()
            .map(|folder| {
                history
                    .iter()
                    .filter(|item| {
                        item.category != category
                            && os_path::contains(
                                folder,
                                if item.final_dir.is_empty() {
                                    &item.dest_dir
                                } else {
                                    &item.final_dir
                                },
                            )
                    })
                    .map(|item| item.name.clone())
                    .collect()
            })
            .unwrap_or_default();
        Ok(ClientFolders {
            completed,
            incomplete,
            all_names: queue
                .iter()
                .map(|item| item.nzb_name.clone())
                .chain(history.iter().map(|item| item.name.clone()))
                .collect(),
            foreign_in_completed,
        })
    }

    /// Upstream's `AddFromNzbFile` with the NZBGet 16 `append`.
    pub(crate) async fn add(&self, request: &AddRequest) -> Result<String, DownloadClientError> {
        let DownloadSource::Nzb(data) = &request.source else {
            return Err(DownloadClientError::Failed(
                "NZBGet takes NZB files only".to_owned(),
            ));
        };
        let version = self.rpc.version().await?;
        if major_version(&version).is_none_or(|major| major < 16) {
            return Err(DownloadClientError::Failed(format!(
                "NZBGet {version} is too old; Denkeeper needs NZBGet 16.0 or newer"
            )));
        }
        let priority = if request.recent {
            self.settings.recent_tv_priority
        } else {
            self.settings.older_tv_priority
        };
        let drone_id = new_drone_id(&request.file_name);
        let id = self
            .rpc
            .append(
                &request.file_name,
                &crate::transmission::base64(data),
                self.settings.category(),
                priority,
                self.settings.add_paused,
                &drone_id,
            )
            .await?;
        if id <= 0 {
            return Err(DownloadClientError::Failed(
                "NZBGet rejected the NZB for an unknown reason".to_owned(),
            ));
        }
        Ok(drone_id)
    }

    /// Upstream's `RemoveItem`: from the queue, else the history. (Deleting
    /// the files, which upstream does from disk, is left to NZBGet's
    /// `GroupFinalDelete`.)
    pub(crate) async fn remove(
        &self,
        download_id: &str,
        _delete_data: bool,
    ) -> Result<(), DownloadClientError> {
        let queue = self.rpc.queue().await?;
        let history = self.rpc.history().await?;
        let own_id = (download_id.len() < 10)
            .then(|| download_id.parse::<i64>().ok())
            .flatten();
        let matches = |parameters: &[NzbgetParameter], id: i64| match own_id {
            Some(own) => own == id,
            None => parameters.iter().any(|parameter| {
                parameter.name == "drone" && parameter.value == json!(download_id)
            }),
        };
        if let Some(item) = queue
            .iter()
            .find(|item| matches(&item.parameters, item.nzb_id))
        {
            if !self.rpc.edit_queue("GroupFinalDelete", item.nzb_id).await? {
                tracing::warn!(name = %item.nzb_name, "failed to remove the item from NZBGet's queue");
            }
        } else if let Some(item) = history
            .iter()
            .find(|item| matches(&item.parameters, item.id))
        {
            if !self.rpc.edit_queue("HistoryDelete", item.id).await? {
                tracing::warn!(name = %item.name, "failed to remove the item from NZBGet's history");
            }
        } else {
            tracing::warn!(%download_id, "unable to remove the item from NZBGet: unknown id");
        }
        Ok(())
    }

    /// Upstream's `Test`: the connection and version, the category, and
    /// `KeepHistory`.
    pub(crate) async fn test(&self) -> Vec<SettingsFailure> {
        match self.rpc.version().await {
            Ok(version) => {
                let shown = version.split('-').next().unwrap_or_default().to_owned();
                if major_version(&version).is_none_or(|major| major < 16) {
                    return vec![SettingsFailure::new(
                        "",
                        format!(
                            "NZBGet version should be at least 16.0. Version reported is {shown}"
                        ),
                        Value::Null,
                        "PredicateValidator",
                    )];
                }
            }
            Err(DownloadClientError::Authentication(_)) => {
                return vec![SettingsFailure::new(
                    "Username",
                    "Authentication Failure".to_owned(),
                    Value::Null,
                    "PredicateValidator",
                )];
            }
            Err(_) => {
                return vec![SettingsFailure::new(
                    "Host",
                    "Unable to connect to NZBGet".to_owned(),
                    Value::Null,
                    "PredicateValidator",
                )];
            }
        }
        let config = match self.rpc.config().await {
            Ok(config) => config,
            Err(error) => {
                return vec![SettingsFailure::new(
                    "",
                    format!("Unknown exception: {error}"),
                    Value::Null,
                    "PredicateValidator",
                )];
            }
        };
        let category = self.settings.category();
        if !category.trim().is_empty()
            && !categories(&config).iter().any(|(name, _)| name == category)
        {
            return vec![
                SettingsFailure::new("TvCategory", "Category does not exist".to_owned(), json!(category), "PredicateValidator")
                    .with_detail(format!(
                        "The category you entered doesn't exist in NZBGet. Create it in NZBGet first. ({})",
                        self.rpc.base_url()
                    )),
            ];
        }
        let keep = config.get("KeepHistory").map_or("7", String::as_str);
        match keep.parse::<i64>() {
            Ok(days) if days > 25000 => vec![
                SettingsFailure::new("", "NzbGet setting KeepHistory should be less than 25000".to_owned(), Value::Null, "PredicateValidator")
                    .with_detail("NzbGet setting KeepHistory is set too high.".to_owned()),
            ],
            Ok(days) if days > 0 => Vec::new(),
            _ => vec![
                SettingsFailure::new("", "NzbGet setting KeepHistory should be greater than 0".to_owned(), Value::Null, "PredicateValidator")
                    .with_detail("NzbGet setting KeepHistory is set to 0. Which prevents Denkeeper from seeing completed downloads.".to_owned()),
            ],
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes_join_their_halves() {
        assert_eq!(join_halves(1, 0), 4_294_967_296);
        assert_eq!(join_halves(0, 42), 42);
    }

    #[test]
    fn history_statuses_follow_upstream() {
        let item = |par: &str, unpack: &str, delete: &str, mark: &str| NzbgetHistoryItem {
            par_status: par.to_owned(),
            unpack_status: unpack.to_owned(),
            move_status: "SUCCESS".to_owned(),
            script_status: "NONE".to_owned(),
            delete_status: delete.to_owned(),
            mark_status: mark.to_owned(),
            ..NzbgetHistoryItem::default()
        };
        assert_eq!(
            history_status(&item("SUCCESS", "SUCCESS", "NONE", "NONE")),
            Some(DownloadItemStatus::Completed)
        );
        assert_eq!(
            history_status(&item("FAILURE", "SUCCESS", "NONE", "NONE")),
            Some(DownloadItemStatus::Failed)
        );
        assert_eq!(
            history_status(&item("SUCCESS", "SPACE", "NONE", "NONE")),
            Some(DownloadItemStatus::Warning)
        );
        assert_eq!(
            history_status(&item("SUCCESS", "SUCCESS", "HEALTH", "NONE")),
            Some(DownloadItemStatus::Failed)
        );
        assert_eq!(
            history_status(&item("SUCCESS", "SUCCESS", "MANUAL", "NONE")),
            None
        );
        assert_eq!(
            history_status(&item("SUCCESS", "SUCCESS", "MANUAL", "BAD")),
            Some(DownloadItemStatus::Failed)
        );
    }

    #[test]
    fn categories_fall_back_to_the_destination() {
        let config: HashMap<String, String> = [
            ("MainDir", "/data"),
            ("DestDir", "${MainDir}/dst"),
            ("Category1.Name", "tv"),
            ("Category2.Name", "movies"),
            ("Category2.DestDir", "/films"),
        ]
        .into_iter()
        .map(|(key, value)| (key.to_owned(), value.to_owned()))
        .collect();
        assert_eq!(
            categories(&config),
            [
                ("tv".to_owned(), "/data/dst/tv".to_owned()),
                ("movies".to_owned(), "/films".to_owned())
            ]
        );
    }

    #[test]
    fn drone_ids_are_32_hex_characters() {
        let id = new_drone_id("a.nzb");
        assert_eq!(id.len(), 32);
        assert!(
            id.chars().all(|c| c.is_ascii_hexdigit()),
            "a drone id is hexadecimal: {id}"
        );
    }
}
