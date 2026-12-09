//! [`Notice`]: everything a connection needs to tell about one event,
//! captured when the event happens (D37). It is stored in the outbox as
//! JSON, so a message sent later, or after a restart, says what was true
//! at the time, even if the series has since been deleted.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::events::Event;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Notice {
    pub event: Event,
    pub occurred_at: DateTime<Utc>,
    #[serde(default)]
    pub series: Option<NoticeSeries>,
    #[serde(default)]
    pub episodes: Vec<NoticeEpisode>,
    /// Grab: the release grabbed. Import: the release it came from, if known.
    #[serde(default)]
    pub release: Option<NoticeRelease>,
    /// Import: the new file.
    #[serde(default)]
    pub file: Option<NoticeFile>,
    /// Import: the files it replaced (an upgrade when not empty).
    #[serde(default)]
    pub replaced_files: Vec<NoticeFile>,
    #[serde(default)]
    pub download: Option<NoticeDownload>,
    /// Series delete: whether its files were deleted too.
    #[serde(default)]
    pub deleted_files: bool,
    #[serde(default)]
    pub health: Option<NoticeHealth>,
    /// Import complete: every file the download gave.
    #[serde(default)]
    pub files: Vec<NoticeFile>,
    /// Import complete: where the download was, and the series folder.
    #[serde(default)]
    pub source_path: Option<String>,
    #[serde(default)]
    pub destination_path: Option<String>,
    /// Episode file delete: upstream's `DeleteMediaFileReason` name
    /// (`Upgrade`, `MissingFromDisk`, `Manual`).
    #[serde(default)]
    pub delete_reason: Option<String>,
    /// Manual interaction: the download as the client shows it, and why it
    /// is blocked (`[{title, messages}]`).
    #[serde(default)]
    pub download_title: Option<String>,
    #[serde(default)]
    pub download_size: Option<i64>,
    #[serde(default)]
    pub download_status: Option<String>,
    #[serde(default)]
    pub status_messages: Vec<Value>,
}

impl Notice {
    /// A notice of `event` now, with nothing else filled in.
    #[must_use]
    pub fn new(event: Event) -> Self {
        Self {
            event,
            occurred_at: Utc::now(),
            series: None,
            episodes: Vec::new(),
            release: None,
            file: None,
            replaced_files: Vec::new(),
            download: None,
            deleted_files: false,
            health: None,
            files: Vec::new(),
            source_path: None,
            destination_path: None,
            delete_reason: None,
            download_title: None,
            download_size: None,
            download_status: None,
            status_messages: Vec::new(),
        }
    }

    /// An import that replaced files.
    #[must_use]
    pub fn is_upgrade(&self) -> bool {
        !self.replaced_files.is_empty()
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct NoticeSeries {
    pub id: i32,
    pub title: String,
    pub title_slug: String,
    pub path: String,
    pub year: i32,
    pub tvdb_id: i64,
    pub tmdb_id: i64,
    pub tv_maze_id: i64,
    pub imdb_id: Option<String>,
    /// `standard`, `daily` or `anime`.
    pub series_type: String,
    pub genres: Vec<String>,
    pub rating: f64,
    /// `{coverType, remoteUrl}`, as stored.
    pub images: Vec<Value>,
    /// Tag labels.
    pub tags: Vec<String>,
    pub original_language: Option<Value>,
    pub original_country: Option<String>,
}

impl NoticeSeries {
    /// The remote URL of the first image of `cover_type` (`poster`, `fanart`).
    #[must_use]
    pub fn image(&self, cover_type: &str) -> Option<&str> {
        self.images
            .iter()
            .find(|image| image["coverType"].as_str() == Some(cover_type))
            .and_then(|image| image["remoteUrl"].as_str())
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct NoticeEpisode {
    pub id: i32,
    pub series_id: i32,
    pub season_number: i32,
    pub episode_number: i32,
    pub title: Option<String>,
    pub overview: Option<String>,
    /// `yyyy-MM-dd`.
    pub air_date: Option<String>,
    pub air_date_utc: Option<DateTime<Utc>>,
    pub tvdb_id: i64,
    pub finale_type: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct NoticeRelease {
    pub title: String,
    pub indexer: Option<String>,
    /// Bytes.
    pub size: i64,
    /// The quality's name (`WEBDL-1080p`) and revision version.
    pub quality: String,
    pub quality_version: i32,
    pub release_group: Option<String>,
    pub custom_formats: Vec<String>,
    pub custom_format_score: i32,
    /// `{id, name}` as upstream's `Language`.
    pub languages: Vec<Value>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct NoticeFile {
    pub id: i32,
    pub relative_path: String,
    /// Series folder and relative path.
    pub path: String,
    pub quality: String,
    pub quality_version: i32,
    pub release_group: Option<String>,
    pub scene_name: Option<String>,
    /// Bytes.
    pub size: i64,
    pub date_added: Option<DateTime<Utc>>,
    pub languages: Vec<Value>,
    /// Where it was imported from.
    pub source_path: Option<String>,
    pub custom_formats: Vec<String>,
    pub custom_format_score: i32,
    /// A renamed file's earlier relative path and path (`Rename`).
    pub previous_relative_path: Option<String>,
    pub previous_path: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct NoticeDownload {
    /// The client's name and implementation (`Transmission`).
    pub client: Option<String>,
    pub client_type: Option<String>,
    pub download_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct NoticeHealth {
    /// The check (`RootFolderCheck`).
    pub source: String,
    /// `warning` or `error`.
    pub kind: String,
    pub message: String,
    pub wiki_url: Option<String>,
}
