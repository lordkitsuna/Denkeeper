//! [`Sabnzbd`]: upstream's `Sabnzbd` download client.

use std::time::Duration;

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
use crate::os_path;
use crate::sabnzbd::sabnzbd_api::{
    SabnzbdApi, SabnzbdCategory, SabnzbdConfig, SabnzbdHistoryItem, SabnzbdQueueItem,
};
use crate::sabnzbd::sabnzbd_settings::SabnzbdSettings;

/// Upstream's `DownloadClientHistoryLimit` default.
const HISTORY_LIMIT: i64 = 60;

pub struct Sabnzbd {
    settings: SabnzbdSettings,
    api: SabnzbdApi,
}

/// `major.minor.patch`; `None` when it doesn't read.
type Version = (u32, u32, u32);

/// Upstream's `ParseVersion`: `\\d+\\.\\d+\\.(\\d+|x)` anywhere, or `develop` as 3.0.0.
fn parse_version(raw: &str) -> Option<Version> {
    let bytes = raw.as_bytes();
    for start in 0..bytes.len() {
        if !bytes[start].is_ascii_digit() || (start > 0 && bytes[start - 1].is_ascii_digit()) {
            continue;
        }
        let rest = &raw[start..];
        let mut parts = rest.splitn(3, '.');
        let (Some(major), Some(minor), Some(tail)) = (parts.next(), parts.next(), parts.next())
        else {
            continue;
        };
        let patch_text: String = tail
            .chars()
            .take_while(|c| c.is_ascii_digit() || *c == 'x')
            .collect();
        let patch = if patch_text.starts_with('x') {
            Some(0)
        } else {
            patch_text.parse().ok()
        };
        if let (Ok(major), Ok(minor), Some(patch)) = (major.parse(), minor.parse(), patch) {
            return Some((major, minor, patch));
        }
    }
    raw.eq_ignore_ascii_case("develop").then_some((3, 0, 0))
}

/// `h:mm:ss` or `d:h:mm:ss`.
fn parse_time_left(text: &str) -> Option<Duration> {
    let parts: Vec<u64> = text
        .split(':')
        .map(|part| part.trim().parse().ok())
        .collect::<Option<_>>()?;
    let seconds = match parts.as_slice() {
        [days, hours, minutes, seconds] => ((days * 24 + hours) * 60 + minutes) * 60 + seconds,
        [hours, minutes, seconds] => (hours * 60 + minutes) * 60 + seconds,
        _ => return None,
    };
    Some(Duration::from_secs(seconds))
}

/// Upstream's `ContainsCategory`: an empty list means every category.
fn contains_category(categories: &[String], category: Option<&str>) -> bool {
    categories.is_empty()
        || categories
            .iter()
            .any(|known| known == category.unwrap_or("Default"))
}

#[expect(
    clippy::cast_possible_truncation,
    reason = "upstream's (long)(mb * 1024 * 1024)"
)]
fn megabytes(mb: f64) -> i64 {
    (mb * 1024.0 * 1024.0) as i64
}

impl Sabnzbd {
    pub(crate) fn new(stored: &Map<String, Value>) -> Result<Self, DownloadClientError> {
        let settings = SabnzbdSettings::from_stored(stored)
            .map_err(|error| DownloadClientError::Settings(error.to_string()))?;
        let api = SabnzbdApi::new(&settings)?;
        Ok(Self { settings, api })
    }

    fn queue_item(&self, item: &SabnzbdQueueItem, paused: bool) -> DownloadClientItem {
        let mut title = item.filename.clone();
        let encrypted = title.starts_with("ENCRYPTED /");
        if encrypted {
            title = title["ENCRYPTED /".len()..].to_owned();
        }
        let mut remaining_time = parse_time_left(&item.timeleft);
        let status = if (paused && !item.priority.eq_ignore_ascii_case("Force"))
            || item.status == "Paused"
        {
            remaining_time = None;
            DownloadItemStatus::Paused
        } else if matches!(item.status.as_str(), "Queued" | "Grabbing" | "Propagating") {
            DownloadItemStatus::Queued
        } else {
            DownloadItemStatus::Downloading
        };
        // Upstream's `IsEncrypted` fails the download once it is grabbed.
        let (status, message) = if encrypted {
            (
                DownloadItemStatus::Failed,
                Some("Encrypted download detected".to_owned()),
            )
        } else {
            (status, None)
        };
        DownloadClientItem {
            download_id: item.nzo_id.clone(),
            title,
            category: Some(item.cat.clone()),
            output_path: String::new(),
            total_size: megabytes(item.mb),
            remaining_size: megabytes(item.mbleft),
            remaining_time,
            seed_ratio: None,
            added: None,
            seeding_time: None,
            status,
            message,
            can_be_removed: true,
            can_move_files: true,
            has_post_import_category: false,
            on_hold: false,
        }
    }

    fn history_item(item: &SabnzbdHistoryItem) -> DownloadClientItem {
        let fail_message = item
            .fail_message
            .clone()
            .filter(|message| !message.trim().is_empty());
        let status = match item.status.as_str() {
            "Failed"
                if fail_message.as_deref().is_some_and(|message| {
                    message.eq_ignore_ascii_case("Unpacking failed, write error or disk is full?")
                }) =>
            {
                DownloadItemStatus::Warning
            }
            "Failed" => DownloadItemStatus::Failed,
            "Completed" => DownloadItemStatus::Completed,
            // Verifying, moving and the like.
            _ => DownloadItemStatus::Downloading,
        };
        // The storage, or its outermost parent named as the download.
        let mut output_path = item.storage.clone().unwrap_or_default();
        let components = os_path::components(&output_path);
        if let Some(at) = components.iter().position(|part| *part == item.name)
            && at + 1 < components.len()
        {
            let separator = if output_path.contains('\\') && !output_path.contains('/') {
                "\\"
            } else {
                "/"
            };
            let prefix = if output_path.starts_with('/') {
                "/"
            } else {
                ""
            };
            output_path = format!("{prefix}{}", components[..=at].join(separator));
        }
        DownloadClientItem {
            download_id: item.nzo_id.clone(),
            title: item.name.clone(),
            category: Some(item.category.clone()),
            output_path,
            total_size: item.bytes,
            remaining_size: 0,
            remaining_time: Some(Duration::ZERO),
            seed_ratio: None,
            added: None,
            seeding_time: None,
            status,
            message: fail_message,
            can_be_removed: true,
            can_move_files: true,
            has_post_import_category: false,
            on_hold: false,
        }
    }

    fn is_ours(&self, item: &DownloadClientItem) -> bool {
        match self.settings.category() {
            Some(category) => item.category.as_deref() == Some(category),
            None => item
                .category
                .as_deref()
                .is_none_or(|category| category.is_empty() || category == "*"),
        }
    }

    /// Whether [`Self::items`] keeps to Denkeeper's category; without one
    /// it lists every job without a category.
    pub(crate) fn has_own_category(&self) -> bool {
        self.settings.category().is_some()
    }

    pub(crate) async fn items(&self) -> Result<Vec<DownloadClientItem>, DownloadClientError> {
        let category = self.settings.category();
        let queue = self.api.queue(0, category).await?;
        let history = self.api.history(HISTORY_LIMIT, category).await?;
        Ok(queue
            .slots
            .iter()
            .filter(|item| item.status != "Deleted")
            .map(|item| self.queue_item(item, queue.paused))
            .chain(
                history
                    .slots
                    .iter()
                    .filter(|item| item.status != "Deleted")
                    .map(Self::history_item),
            )
            .filter(|item| self.is_ours(item))
            .collect())
    }

    /// Upstream's `GetCategories`: each category's full path under the
    /// complete folder.
    async fn categories(
        &self,
        config: &SabnzbdConfig,
    ) -> Result<Vec<(SabnzbdCategory, String)>, DownloadClientError> {
        let mut complete = config.misc.complete_dir.clone();
        if !os_path::is_rooted(&complete) {
            let version = self.api.version().await?.as_deref().and_then(parse_version);
            complete = if version >= Some((2, 0, 0)) {
                self.api.complete_dir().await?
            } else {
                let home = self.api.queue(1, None).await?.my_home.unwrap_or_default();
                os_path::join(&home, &complete)
            };
        }
        Ok(config
            .categories
            .iter()
            .map(|category| {
                let relative = category.dir.trim_end_matches('*');
                let full = if relative.is_empty() {
                    complete.clone()
                } else if os_path::is_rooted(relative) {
                    relative.to_owned()
                } else {
                    os_path::join(&complete, relative)
                };
                (category.clone(), full)
            })
            .collect())
    }

    pub(crate) async fn folders(&self) -> Result<ClientFolders, DownloadClientError> {
        let config = self.api.config().await?;
        let categories = self.categories(&config).await?;
        // Only a category with a folder of its own: one without (or the
        // `*` default) puts its jobs in the complete folder, beside every
        // other category's.
        let completed = self.settings.category().and_then(|wanted| {
            categories
                .iter()
                .find(|(category, _)| {
                    category.name == wanted && !category.dir.trim_end_matches('*').is_empty()
                })
                .map(|(_, path)| path.clone())
        });
        let incomplete =
            Some(config.misc.download_dir.clone()).filter(|dir| !dir.trim().is_empty());
        let queue = self.api.queue(0, None).await?;
        let history = self.api.history(HISTORY_LIMIT, None).await?;
        let foreign_in_completed = completed
            .as_deref()
            .map(|folder| {
                history
                    .slots
                    .iter()
                    .filter(|item| {
                        Some(item.category.as_str()) != self.settings.category()
                            && item
                                .storage
                                .as_deref()
                                .is_some_and(|storage| os_path::contains(folder, storage))
                    })
                    .map(|item| item.name.clone())
                    .collect()
            })
            .unwrap_or_default();
        Ok(ClientFolders {
            completed,
            incomplete,
            all_names: queue
                .slots
                .iter()
                .map(|item| item.filename.clone())
                .chain(history.slots.iter().map(|item| item.name.clone()))
                .collect(),
            foreign_in_completed,
        })
    }

    /// Upstream's `AddFromNzbFile`.
    pub(crate) async fn add(&self, request: &AddRequest) -> Result<String, DownloadClientError> {
        let DownloadSource::Nzb(data) = &request.source else {
            return Err(DownloadClientError::Failed(
                "SABnzbd takes NZB files only".to_owned(),
            ));
        };
        let priority = if request.recent {
            self.settings.recent_tv_priority
        } else {
            self.settings.older_tv_priority
        };
        let ids = self
            .api
            .add_file(data, &request.file_name, self.settings.category(), priority)
            .await?;
        ids.into_iter().next().ok_or_else(|| {
            DownloadClientError::Failed("SABnzbd rejected the NZB for an unknown reason".to_owned())
        })
    }

    /// Upstream's `RemoveItem`: from the queue while it's there, else from
    /// the history (a failed one for good).
    pub(crate) async fn remove(
        &self,
        download_id: &str,
        delete_data: bool,
    ) -> Result<(), DownloadClientError> {
        let queue = self.api.queue(0, self.settings.category()).await?;
        if queue.slots.iter().any(|item| item.nzo_id == download_id) {
            return self.api.remove_from_queue(download_id, delete_data).await;
        }
        let history = self
            .api
            .history(HISTORY_LIMIT, self.settings.category())
            .await?;
        let failed = history
            .slots
            .iter()
            .any(|item| item.nzo_id == download_id && item.status == "Failed");
        self.api
            .remove_from_history(download_id, delete_data, failed)
            .await
    }

    /// Upstream's `Test`: connection and version, the API key, global
    /// settings, the category.
    pub(crate) async fn test(&self) -> Vec<SettingsFailure> {
        let mut failures = Vec::new();
        match self.api.version().await {
            Ok(raw) => {
                let raw = raw.unwrap_or_default();
                match parse_version(&raw) {
                    None => failures.push(SettingsFailure::new(
                        "Version",
                        format!("Unknown Version: {raw}"),
                        Value::Null,
                        "PredicateValidator",
                    )),
                    Some(_) if raw.eq_ignore_ascii_case("develop") => failures.push(
                        SettingsFailure::new(
                            "Version",
                            "Sabnzbd develop version, assuming version 3.0.0 or higher.".to_owned(),
                            Value::Null,
                            "PredicateValidator",
                        )
                        .with_detail("Denkeeper may not be able to support new features added to SABnzbd when running develop versions.".to_owned())
                        .warning(),
                    ),
                    Some((major, minor, patch)) if major < 1 && minor < 7 => {
                        failures.push(SettingsFailure::new(
                            "Version",
                            format!("SABnzbd version should be at least 0.7.0. Version reported is {major}.{minor}.{patch}"),
                            Value::Null,
                            "PredicateValidator",
                        ));
                    }
                    Some(_) => {}
                }
            }
            Err(error) => {
                return vec![
                    SettingsFailure::new(
                        "Host",
                        "Unable to connect to SABnzbd".to_owned(),
                        Value::Null,
                        "PredicateValidator",
                    )
                    .with_detail(error.to_string()),
                ];
            }
        }
        let config = match self.api.config().await {
            Ok(config) => config,
            Err(error) => {
                let message = error.to_string().to_ascii_lowercase();
                let text = if message.contains("api key incorrect") {
                    "API Key Incorrect".to_owned()
                } else if message.contains("api key required") {
                    "API Key Required".to_owned()
                } else {
                    format!("Unknown exception: {error}")
                };
                failures.push(SettingsFailure::new(
                    if text.starts_with("API") {
                        "APIKey"
                    } else {
                        ""
                    },
                    text,
                    Value::Null,
                    "PredicateValidator",
                ));
                return failures;
            }
        };
        if config.misc.pre_check {
            let version = self
                .api
                .version()
                .await
                .ok()
                .flatten()
                .as_deref()
                .and_then(parse_version);
            if version.is_none_or(|version| version < (1, 1, 0)) {
                failures.push(
                    SettingsFailure::new(
                        "",
                        "Disable 'Check before download' option in Sabnbzd".to_owned(),
                        Value::Null,
                        "PredicateValidator",
                    )
                    .with_detail("Using 'Check before download' affects Denkeeper ability to track new downloads. Also Sabnzbd recommends 'Abort jobs that cannot be completed' instead since it's more effective.".to_owned()),
                );
            }
        }
        if let Some(failure) = self.test_category(&config).await {
            failures.push(failure);
        }
        failures
    }

    async fn test_category(&self, config: &SabnzbdConfig) -> Option<SettingsFailure> {
        let category = self.settings.category();
        let link = |path: &str, failure: SettingsFailure| {
            let detail = failure.detailed_description.clone().unwrap_or_default();
            failure.with_detail(format!("{detail} ({})", self.api.url(path)))
        };
        let categories = self.categories(config).await.ok()?;
        match categories
            .iter()
            .find(|(known, _)| Some(known.name.as_str()) == category)
        {
            Some((found, _)) if found.dir.ends_with('*') => {
                return Some(link(
                    "config/categories/",
                    SettingsFailure::new("TvCategory", "Enable Job folders".to_owned(), json!(category), "PredicateValidator")
                        .with_detail("Denkeeper prefers each download to have a separate folder. With * appended to the Folder/Path Sabnzbd will not create these job folders. Go to Sabnzbd to fix it.".to_owned()),
                ));
            }
            Some(_) => {}
            None if category.is_some() => {
                return Some(link(
                    "config/categories/",
                    SettingsFailure::new("TvCategory", "Category does not exist".to_owned(), json!(category), "PredicateValidator")
                        .with_detail("The category you entered doesn't exist in SABnzbd. Create it in SABnzbd first.".to_owned()),
                ));
            }
            None => {}
        }
        let sorting = |kind: &str| {
            link(
                "config/sorting/",
                SettingsFailure::new("TvCategory", format!("Disable {kind} Sorting"), json!(category), "PredicateValidator")
                    .with_detail(format!("You must disable {kind} sorting for the category Denkeeper uses to prevent import issues. Go to Sabnzbd to fix it.")),
            )
        };
        let misc = &config.misc;
        if config
            .sorters
            .iter()
            .any(|sorter| sorter.is_active && contains_category(&sorter.sort_cats, category))
            || (misc.enable_tv_sorting && contains_category(&misc.tv_categories, category))
        {
            return Some(sorting("TV"));
        }
        if misc.enable_movie_sorting && contains_category(&misc.movie_categories, category) {
            return Some(sorting("Movie"));
        }
        if misc.enable_date_sorting && contains_category(&misc.date_categories, category) {
            return Some(sorting("Date"));
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions_read_as_upstream() {
        assert_eq!(parse_version("4.3.2"), Some((4, 3, 2)));
        assert_eq!(parse_version("3.0.x"), Some((3, 0, 0)));
        assert_eq!(parse_version("develop"), Some((3, 0, 0)));
        assert_eq!(parse_version("beta"), None);
    }

    #[test]
    fn time_left_reads_both_forms() {
        assert_eq!(parse_time_left("0:01:30"), Some(Duration::from_secs(90)));
        assert_eq!(
            parse_time_left("1:2:00:00"),
            Some(Duration::from_secs(26 * 3600))
        );
        assert_eq!(parse_time_left("x"), None);
    }

    #[test]
    fn history_output_is_the_folder_named_after_the_download() {
        let item = SabnzbdHistoryItem {
            name: "Show.S01E01".to_owned(),
            storage: Some("/done/tv/Show.S01E01/Show.S01E01.mkv".to_owned()),
            status: "Completed".to_owned(),
            ..SabnzbdHistoryItem::default()
        };
        assert_eq!(
            Sabnzbd::history_item(&item).output_path,
            "/done/tv/Show.S01E01"
        );
        let failed = SabnzbdHistoryItem {
            status: "Failed".to_owned(),
            fail_message: Some("Unpacking failed, write error or disk is full?".to_owned()),
            ..SabnzbdHistoryItem::default()
        };
        assert_eq!(
            Sabnzbd::history_item(&failed).status,
            DownloadItemStatus::Warning
        );
    }
}
