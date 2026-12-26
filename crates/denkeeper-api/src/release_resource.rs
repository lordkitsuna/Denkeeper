//! Release resources (`Sonarr.Api.V5/Release`): interactive search results
//! and grab requests.

use chrono::DateTime;
use chrono::Utc;
use denkeeper_parser::language::Language;
use denkeeper_parser::parsed_episode_info::ParsedEpisodeInfo;
use denkeeper_parser::quality::QualityModel;
use serde::Deserialize;
use serde::Serialize;
use serde_json::Value;

/// Upstream's v5 `ReleaseResource`. Custom formats and scene mappings don't
/// exist yet.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ReleaseResource {
    pub id: i32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub parsed_info: Option<ReleaseParsedInfoResource>,
    pub release: ReleaseInfoResource,
    pub decision: ReleaseDecisionResource,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub history: Option<ReleaseHistoryResource>,
    pub quality_weight: i32,
    pub languages: Vec<Language>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mapped_season_number: Option<i32>,
    pub mapped_episode_numbers: Vec<i32>,
    pub mapped_absolute_episode_numbers: Vec<i32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mapped_series_id: Option<i32>,
    pub mapped_episode_info: Vec<ReleaseEpisodeResource>,
    pub episode_requested: bool,
    pub download_allowed: bool,
    pub release_weight: i32,
    pub custom_formats: Vec<Value>,
    pub custom_format_score: i32,
}

/// The v5 `ParsedEpisodeInfoResource` (a subset of the parse route's).
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ReleaseParsedInfoResource {
    pub quality: QualityModel,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub release_group: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub release_hash: Option<String>,
    pub full_season: bool,
    pub season_numbers: Vec<i32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub air_date: Option<String>,
    pub series_title: String,
    pub episode_numbers: Vec<i32>,
    pub absolute_episode_numbers: Vec<i32>,
    pub is_daily: bool,
    pub is_absolute_numbering: bool,
    pub is_possible_special_episode: bool,
    pub special: bool,
}

impl ReleaseParsedInfoResource {
    #[must_use]
    pub fn from_parsed(parsed: &ParsedEpisodeInfo) -> Self {
        Self {
            quality: parsed.quality,
            release_group: parsed.release_group.clone(),
            release_hash: parsed.release_hash.clone(),
            full_season: parsed.full_season,
            season_numbers: parsed.season_numbers.clone(),
            air_date: parsed.air_date.clone(),
            series_title: parsed.series_title.clone(),
            episode_numbers: parsed.episode_numbers.clone(),
            absolute_episode_numbers: parsed.absolute_episode_numbers.clone(),
            is_daily: parsed.is_daily(),
            is_absolute_numbering: parsed.is_absolute_numbering(),
            is_possible_special_episode: parsed.is_possible_special_episode(),
            special: parsed.special,
        }
    }
}

/// Upstream's `ReleaseInfoResource`.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ReleaseInfoResource {
    pub guid: String,
    /// Whole days since publishing.
    pub age: i32,
    pub age_hours: f64,
    pub age_minutes: f64,
    /// Bytes.
    pub size: i64,
    pub indexer_id: i32,
    pub indexer: String,
    pub title: String,
    pub tvdb_id: i32,
    pub tv_rage_id: i32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub imdb_id: Option<String>,
    pub publish_date: DateTime<Utc>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub comment_url: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub download_url: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub info_url: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub magnet_url: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub info_hash: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub seeders: Option<i32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub leechers: Option<i32>,
    pub protocol: String,
    pub indexer_flags: i32,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ReleaseDecisionResource {
    pub approved: bool,
    pub temporarily_rejected: bool,
    pub rejected: bool,
    pub rejections: Vec<DownloadRejectionResource>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DownloadRejectionResource {
    pub message: String,
    /// API v5's `DownloadRejectionReason`.
    pub reason: String,
    /// `permanent` or `temporary`.
    #[serde(rename = "type")]
    pub kind: String,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ReleaseHistoryResource {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub grabbed: Option<DateTime<Utc>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub failed: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ReleaseEpisodeResource {
    pub id: i32,
    pub season_number: i32,
    pub episode_number: i32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub absolute_episode_number: Option<i32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
}

/// Upstream's `ReleaseGrabResource`, read case-insensitively and echoed back.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ReleaseGrabResource {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub guid: Option<String>,
    pub indexer_id: i32,
    #[serde(rename = "override", skip_serializing_if = "Option::is_none")]
    pub override_release: Option<OverrideReleaseResource>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub search_info: Option<SearchInfoResource>,
}

/// What the user says the release holds (D14's declared contents).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct OverrideReleaseResource {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub series_id: Option<i32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub episode_ids: Option<Vec<i32>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub download_client_id: Option<i32>,
    /// Upstream's `QualityModel`, in place of the parsed quality; the
    /// languages (`[{id}]`) in place of the release's.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub quality: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub languages: Option<Value>,
}

/// Where a grab came from in the UI.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct SearchInfoResource {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub series_id: Option<i32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub season_number: Option<i32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub episode_id: Option<i32>,
}

/// Upstream's `ReleasePushResource`: a release found elsewhere (an
/// autobrr or a Prowlarr), read case-insensitively. `protocol` and
/// `publishDate` stay raw for the route to read leniently (D76).
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ReleasePushResource {
    pub guid: Option<String>,
    pub size: i64,
    pub indexer_id: i32,
    pub indexer: Option<String>,
    pub title: Option<String>,
    pub tvdb_id: i32,
    pub tv_rage_id: i32,
    pub imdb_id: Option<String>,
    pub publish_date: Option<Value>,
    pub comment_url: Option<String>,
    pub download_url: Option<String>,
    pub info_url: Option<String>,
    pub magnet_url: Option<String>,
    pub info_hash: Option<String>,
    pub seeders: Option<i32>,
    pub leechers: Option<i32>,
    pub protocol: Option<Value>,
    pub indexer_flags: i32,
    pub download_client_id: Option<i32>,
    pub download_client_name: Option<String>,
}
