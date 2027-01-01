//! [`Transmission`]: upstream's `TransmissionBase` and `Transmission`.

use std::time::{Duration, UNIX_EPOCH};

use denkeeper_provider::SettingsFailure;
use serde_json::Map;
use serde_json::Value;
use serde_json::json;
use tokio::sync::OnceCell;

use crate::AddRequest;
use crate::ClientFolders;
use crate::DownloadClientError;
use crate::DownloadClientItem;
use crate::DownloadItemStatus;
use crate::DownloadSource;
use crate::os_path;
use crate::transmission::transmission_rpc::TransmissionConfig;
use crate::transmission::transmission_rpc::TransmissionRpc;
use crate::transmission::transmission_rpc::TransmissionTorrent;
use crate::transmission::transmission_rpc::torrent_status;
use crate::transmission::transmission_settings::PRIORITY_FIRST;
use crate::transmission::transmission_settings::TransmissionSettings;

/// The largest `eta` that is seconds; .NET's `TimeSpan.FromSeconds`
/// overflows above it and upstream then reads milliseconds.
const MAX_ETA_SECONDS: i64 = i64::MAX / 10_000_000;

pub struct Transmission {
    settings: TransmissionSettings,
    rpc: TransmissionRpc,
    remove_completed_downloads: bool,
    /// The client's version string, asked once per client object (upstream
    /// caches it for six hours; objects are rebuilt when settings change).
    version: OnceCell<String>,
}

impl Transmission {
    pub(crate) fn new(
        stored: &Map<String, Value>,
        remove_completed_downloads: bool,
    ) -> Result<Self, DownloadClientError> {
        let settings = TransmissionSettings::from_stored(stored)
            .map_err(|error| DownloadClientError::Settings(error.to_string()))?;
        let rpc = TransmissionRpc::new(&settings)?;
        Ok(Self {
            settings,
            rpc,
            remove_completed_downloads,
            version: OnceCell::new(),
        })
    }

    async fn version(&self) -> Result<&str, DownloadClientError> {
        self.version
            .get_or_try_init(|| async { Ok(self.rpc.config().await?.version) })
            .await
            .map(String::as_str)
    }

    /// Transmission 4.0 and newer have labels.
    async fn supports_labels(&self) -> Result<bool, DownloadClientError> {
        Ok(parse_version(self.version().await?) >= (4, 0))
    }

    /// Whether [`Self::items`] keeps to Denkeeper's label or directory;
    /// without either it lists every torrent.
    pub(crate) fn has_own_category(&self) -> bool {
        self.settings.category().is_some() || self.settings.directory().is_some()
    }

    pub(crate) async fn items(&self) -> Result<Vec<DownloadClientItem>, DownloadClientError> {
        let supports_labels = self.supports_labels().await?;
        let torrents = self.rpc.torrents().await?;
        let directory = self.download_directory(supports_labels).await?;
        let needs_config = torrents
            .iter()
            .any(|torrent| torrent.seed_ratio_mode == 0 || torrent.seed_idle_mode == 0);
        let config = if needs_config {
            Some(self.rpc.config().await?)
        } else {
            None
        };
        Ok(client_items(&ItemsContext {
            settings: &self.settings,
            supports_labels,
            download_directory: directory.as_deref(),
            remove_completed_downloads: self.remove_completed_downloads,
            config: config.as_ref(),
            torrents: &torrents,
        }))
    }

    /// The category or directory folder, when one is set, and the
    /// incomplete folder, when it's on.
    pub(crate) async fn folders(&self) -> Result<ClientFolders, DownloadClientError> {
        let supports_labels = self.supports_labels().await?;
        let completed = self.download_directory(supports_labels).await?;
        let config = self.rpc.config().await?;
        let incomplete = config
            .incomplete_dir
            .filter(|dir| config.incomplete_dir_enabled && !dir.trim().is_empty());
        let torrents = self.rpc.torrents().await?;
        let ours: Vec<String> = client_items(&ItemsContext {
            settings: &self.settings,
            supports_labels,
            download_directory: completed.as_deref(),
            remove_completed_downloads: false,
            config: None,
            torrents: &torrents,
        })
        .into_iter()
        .map(|item| item.download_id)
        .collect();
        let foreign_in_completed = completed
            .as_deref()
            .map(|folder| {
                torrents
                    .iter()
                    .filter(|torrent| {
                        os_path::contains(folder, &torrent.download_dir)
                            && !ours.contains(&torrent.hash_string.to_uppercase())
                    })
                    .map(|torrent| torrent.name.clone())
                    .collect()
            })
            .unwrap_or_default();
        Ok(ClientFolders {
            completed,
            incomplete,
            all_names: torrents.into_iter().map(|torrent| torrent.name).collect(),
            foreign_in_completed,
        })
    }

    pub(crate) async fn add(&self, request: &AddRequest) -> Result<String, DownloadClientError> {
        let supports_labels = self.supports_labels().await?;
        let directory = self.download_directory(supports_labels).await?;
        let mut source = Map::new();
        match &request.source {
            DownloadSource::Magnet(url) => {
                source.insert("filename".to_owned(), json!(url));
            }
            DownloadSource::TorrentFile(data) => {
                source.insert("metainfo".to_owned(), json!(base64(data)));
            }
            DownloadSource::Nzb(_) => {
                return Err(DownloadClientError::Failed(
                    "Transmission takes torrents only".to_owned(),
                ));
            }
        }
        self.rpc
            .add(source, directory.as_deref(), &self.settings)
            .await?;
        self.rpc
            .set_seeding(&request.hash.to_lowercase(), request.seed)
            .await?;
        let priority = if request.recent {
            self.settings.recent_tv_priority
        } else {
            self.settings.older_tv_priority
        };
        if priority == PRIORITY_FIRST {
            self.rpc.move_to_top(&request.hash.to_lowercase()).await?;
        }
        // The id the client's items report: the hash in upper case.
        Ok(request.hash.to_uppercase())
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

    /// Moves the torrent from the category label to the post-import one
    /// (upstream's `MarkItemAsImported`).
    pub(crate) async fn mark_imported(&self, download_id: &str) -> Result<(), DownloadClientError> {
        if !self.supports_labels().await? {
            return Err(DownloadClientError::Failed(
                "Transmission does not support marking items as imported".to_owned(),
            ));
        }
        let Some(imported) = self.settings.imported_category() else {
            return Ok(());
        };
        if Some(imported) == self.settings.category() {
            return Ok(());
        }
        let hash = download_id.to_lowercase();
        let Some(torrent) = self.rpc.torrent(&hash).await? else {
            tracing::warn!(%hash, "torrent to mark as imported is gone from Transmission");
            return Ok(());
        };
        let mut labels: Vec<String> = Vec::new();
        for label in torrent.labels {
            let is_category = self
                .settings
                .category()
                .is_some_and(|category| category.eq_ignore_ascii_case(&label));
            if !is_category && !labels.iter().any(|kept| kept.eq_ignore_ascii_case(&label)) {
                labels.push(label);
            }
        }
        if !labels
            .iter()
            .any(|label| label.eq_ignore_ascii_case(imported))
        {
            labels.push(imported.to_owned());
        }
        self.rpc.set_labels(&hash, &labels).await
    }

    /// Upstream's `Test`: the connection and version, then category and
    /// directory together on Transmission 3, then listing torrents.
    pub(crate) async fn test(&self) -> Vec<SettingsFailure> {
        let version = match self.rpc.config().await {
            Ok(config) => config.version,
            Err(error) => return vec![connection_failure(&error)],
        };
        let parsed = parse_version(&version);
        if parsed < (2, 40) {
            return vec![SettingsFailure::new(
                "",
                format!(
                    "Transmission version should be at least 2.40. Version reported is {}.{}",
                    parsed.0, parsed.1
                ),
                Value::Null,
                "PredicateValidator",
            )];
        }
        let mut failures = Vec::new();
        let supports_labels = parsed >= (4, 0);
        if !supports_labels
            && self.settings.category().is_some()
            && self.settings.directory().is_some()
        {
            failures.push(SettingsFailure::new(
                "TvCategory",
                "Cannot use Category and Directory".to_owned(),
                json!(self.settings.tv_category),
                "PredicateValidator",
            ));
        }
        if let Err(error) = self.rpc.torrents().await {
            failures.push(SettingsFailure::new(
                "",
                format!("Failed to get the list of torrents: {error}"),
                Value::Null,
                "PredicateValidator",
            ));
        }
        failures
    }

    /// Upstream's `GetDownloadDirectory`: the directory setting, else on
    /// Transmission 3 the category subfolder of the default directory.
    async fn download_directory(
        &self,
        supports_labels: bool,
    ) -> Result<Option<String>, DownloadClientError> {
        if let Some(directory) = self.settings.directory() {
            return Ok(Some(directory.to_owned()));
        }
        let Some(category) = self.settings.category().filter(|_| !supports_labels) else {
            return Ok(None);
        };
        let default = self.rpc.config().await?.download_dir;
        Ok(Some(format!(
            "{}/{category}",
            default.trim_end_matches('/')
        )))
    }
}

fn connection_failure(error: &DownloadClientError) -> SettingsFailure {
    match error {
        DownloadClientError::Authentication(_) => SettingsFailure::new(
            "Username",
            "Authentication Failure".to_owned(),
            Value::Null,
            "PredicateValidator",
        )
        .with_detail(
            "Please verify your credentials. Also verify if the host running Denkeeper isn't blocked from accessing Transmission by WhiteList limitations in the Transmission configuration.".to_owned(),
        ),
        DownloadClientError::Unavailable(message) => SettingsFailure::new(
            "Host",
            "Unable to connect to Transmission".to_owned(),
            Value::Null,
            "PredicateValidator",
        )
        .with_detail(message.clone()),
        other => SettingsFailure::new(
            "",
            format!("Unknown exception: {other}"),
            Value::Null,
            "PredicateValidator",
        ),
    }
}

/// Upstream's version pattern `(?<!\(|(\d|\.)+)(\d|\.)+(?!\)|(\d|\.)+)`: the
/// first run of digits and dots not inside parentheses, as major and minor.
pub(crate) fn parse_version(version: &str) -> (u32, u32) {
    let bytes = version.as_bytes();
    let mut start = 0;
    while start < bytes.len() {
        if !is_version_byte(bytes[start]) {
            start += 1;
            continue;
        }
        let mut end = start;
        while end < bytes.len() && is_version_byte(bytes[end]) {
            end += 1;
        }
        let after_paren = start > 0 && bytes[start - 1] == b'(';
        let before_paren = bytes.get(end) == Some(&b')');
        if !after_paren && !before_paren {
            let mut parts = version[start..end].split('.');
            let major = parts.next().and_then(|part| part.parse().ok()).unwrap_or(0);
            let minor = parts.next().and_then(|part| part.parse().ok()).unwrap_or(0);
            return (major, minor);
        }
        start = end;
    }
    (0, 0)
}

fn is_version_byte(byte: u8) -> bool {
    byte.is_ascii_digit() || byte == b'.'
}

struct ItemsContext<'a> {
    settings: &'a TransmissionSettings,
    supports_labels: bool,
    download_directory: Option<&'a str>,
    remove_completed_downloads: bool,
    config: Option<&'a TransmissionConfig>,
    torrents: &'a [TransmissionTorrent],
}

/// Upstream's `GetItems` over a torrent list.
fn client_items(context: &ItemsContext<'_>) -> Vec<DownloadClientItem> {
    let settings = context.settings;
    let mut items = Vec::new();
    for torrent in context.torrents {
        if let Some(category) = settings.category().filter(|_| context.supports_labels) {
            // Torrents from before labels (Transmission 3 → 4) still match by
            // their category subfolder.
            if torrent.labels.is_empty() {
                if !os_path::components(&torrent.download_dir).contains(&category) {
                    continue;
                }
            } else if !torrent
                .labels
                .iter()
                .any(|label| label.eq_ignore_ascii_case(category))
            {
                continue;
            }
        }
        if let Some(directory) = context.download_directory
            && !os_path::contains(directory, &torrent.download_dir)
        {
            continue;
        }
        let seed_ratio = if torrent.downloaded_ever <= 0 {
            0.0
        } else {
            torrent.uploaded_ever as f64 / torrent.downloaded_ever as f64
        };
        let (status, message) = item_status(torrent);
        // The seed goal alone (D261); moving files also needs Remove
        // Completed, as upstream's.
        let can_be_removed = has_reached_seed_limit(torrent, seed_ratio, context.config);
        items.push(DownloadClientItem {
            download_id: torrent.hash_string.to_uppercase(),
            title: torrent.name.clone(),
            category: settings.category().map(str::to_owned),
            output_path: os_path::join(&torrent.download_dir, &torrent.name.replace(':', "_")),
            total_size: torrent.total_size,
            remaining_size: torrent.left_until_done,
            remaining_time: remaining_time(torrent.eta),
            seed_ratio: Some(seed_ratio),
            added: u64::try_from(torrent.added_date)
                .ok()
                .filter(|seconds| *seconds > 0)
                .map(|seconds| UNIX_EPOCH + Duration::from_secs(seconds)),
            seeding_time: u64::try_from(torrent.seconds_seeding)
                .ok()
                .map(Duration::from_secs),
            status,
            message,
            can_be_removed,
            can_move_files: context.remove_completed_downloads
                && can_be_removed
                && torrent.status == torrent_status::STOPPED,
            has_post_import_category: settings.imported_category().is_some()
                && context.supports_labels,
            on_hold: on_hold(torrent),
        });
    }
    items
}

fn item_status(torrent: &TransmissionTorrent) -> (DownloadItemStatus, Option<String>) {
    if let Some(error) = torrent
        .error_string
        .as_deref()
        .filter(|error| !error.trim().is_empty())
    {
        return (
            DownloadItemStatus::Warning,
            Some(format!("Transmission is reporting an error: {error}")),
        );
    }
    let finished_status = matches!(
        torrent.status,
        torrent_status::STOPPED | torrent_status::SEEDING | torrent_status::SEEDING_WAIT
    );
    let checking = matches!(
        torrent.status,
        torrent_status::CHECK | torrent_status::CHECK_WAIT
    );
    let status = if torrent.total_size == 0 {
        DownloadItemStatus::Queued
    } else if (torrent.left_until_done == 0 && finished_status)
        || (torrent.is_finished && !checking)
    {
        DownloadItemStatus::Completed
    } else if torrent.status == torrent_status::QUEUED {
        DownloadItemStatus::Queued
    } else {
        DownloadItemStatus::Downloading
    };
    (status, None)
}

/// Stopped, or checking its data, with data left: downloading as
/// upstream reports it, but not moving because Transmission holds it
/// (`addPaused`, a pause, a verify), so never stalled (D192).
fn on_hold(torrent: &TransmissionTorrent) -> bool {
    torrent.left_until_done > 0
        && matches!(
            torrent.status,
            torrent_status::STOPPED | torrent_status::CHECK | torrent_status::CHECK_WAIT
        )
}

fn remaining_time(eta: i64) -> Option<Duration> {
    let eta = u64::try_from(eta).ok()?;
    if eta > MAX_ETA_SECONDS.unsigned_abs() {
        Some(Duration::from_millis(eta))
    } else {
        Some(Duration::from_secs(eta))
    }
}

/// Upstream's `HasReachedSeedLimit`.
fn has_reached_seed_limit(
    torrent: &TransmissionTorrent,
    ratio: f64,
    config: Option<&TransmissionConfig>,
) -> bool {
    let is_stopped = torrent.status == torrent_status::STOPPED;
    let is_seeding = torrent.status == torrent_status::SEEDING;
    match torrent.seed_ratio_mode {
        1 if is_stopped && ratio >= torrent.seed_ratio_limit => return true,
        0 if is_stopped
            && config.is_some_and(|config| {
                config.seed_ratio_limited && ratio >= config.seed_ratio_limit
            }) =>
        {
            return true;
        }
        _ => {}
    }
    match torrent.seed_idle_mode {
        // Transmission has no seed time limit; a per-torrent idle limit
        // stands in for it.
        1 => (is_stopped || is_seeding) && torrent.seconds_seeding > torrent.seed_idle_limit * 60,
        // The global idle limit is a real idle limit: stopped is enough.
        0 => is_stopped && config.is_some_and(|config| config.idle_seeding_limit_enabled),
        _ => false,
    }
}

pub(crate) fn base64(data: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
    for chunk in data.chunks(3) {
        let bytes = [
            chunk[0],
            *chunk.get(1).unwrap_or(&0),
            *chunk.get(2).unwrap_or(&0),
        ];
        let joined = (u32::from(bytes[0]) << 16) | (u32::from(bytes[1]) << 8) | u32::from(bytes[2]);
        for index in 0..4 {
            if index <= chunk.len() {
                let sextet = (joined >> (18 - 6 * index)) & 0x3f;
                out.push(char::from(ALPHABET[sextet as usize]));
            } else {
                out.push('=');
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn version_takes_the_number_outside_parentheses() {
        for version in ["2.84 ()", "2.84+ ()", "2.84 (other info)", "2.84 (2.84)"] {
            assert_eq!(parse_version(version), (2, 84), "{version}");
        }
        assert_eq!(
            parse_version("4.0.6 (38c164933e)"),
            (4, 0),
            "release with commit"
        );
        assert_eq!(
            parse_version("(1.2 beta) 4.0"),
            (4, 0),
            "a number after an opening parenthesis is skipped"
        );
    }

    #[test]
    fn base64_pads_like_convert_to_base64() {
        assert_eq!(base64(b""), "", "empty");
        assert_eq!(base64(b"f"), "Zg==", "one byte");
        assert_eq!(base64(b"fo"), "Zm8=", "two bytes");
        assert_eq!(base64(b"foobar"), "Zm9vYmFy", "six bytes");
    }
}
