//! Queue resources (`Sonarr.Api.V5/Queue`).

use std::time::Duration;

use chrono::DateTime;
use chrono::Utc;
use denkeeper_parser::language::Language;
use denkeeper_parser::quality::QualityModel;
use serde::Serialize;
use serde_json::Value;

use crate::EpisodeResource;
use crate::SeriesResource;

/// Upstream's `QueueResource`. Custom formats don't exist yet: always empty,
/// score 0.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct QueueResource {
    pub id: i32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub series_id: Option<i32>,
    pub episode_ids: Vec<i32>,
    pub seasons: Vec<QueueSeasonResource>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub series: Option<SeriesResource>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub episodes: Option<Vec<EpisodeResource>>,
    pub languages: Vec<Language>,
    pub quality: QualityModel,
    pub custom_formats: Vec<Value>,
    pub custom_format_score: i32,
    /// Bytes, as a double (upstream's `decimal`).
    pub size: f64,
    pub title: String,
    pub size_left: f64,
    /// .NET's `TimeSpan` text ([`time_span`]).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub time_left: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub estimated_completion_time: Option<DateTime<Utc>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub added: Option<DateTime<Utc>>,
    pub status: String,
    /// `None` for a pending release (D38), as the next three.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tracked_download_status: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tracked_download_state: Option<String>,
    pub status_messages: Vec<StatusMessageResource>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error_message: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub download_id: Option<String>,
    pub protocol: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub download_client: Option<String>,
    pub download_client_has_post_import_category: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub indexer: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub output_path: Option<String>,
    pub episodes_with_files_count: i32,
    pub is_full_season: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct QueueSeasonResource {
    pub season_number: i32,
    pub episode_count: i32,
    pub episodes_with_files_count: i32,
}

/// Upstream's `TrackedDownloadStatusMessage`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StatusMessageResource {
    pub title: String,
    pub messages: Vec<String>,
}

/// Upstream's `QueueStatusResource`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct QueueStatusResource {
    pub id: i32,
    pub total_count: i32,
    pub count: i32,
    pub unknown_count: i32,
    pub errors: bool,
    pub warnings: bool,
    pub unknown_errors: bool,
    pub unknown_warnings: bool,
}

/// A duration as .NET's `TimeSpan.ToString()` writes it:
/// `[d.]hh:mm:ss[.fffffff]`.
#[must_use]
pub fn time_span(duration: Duration) -> String {
    let total = duration.as_secs();
    let days = total / 86_400;
    let hours = total / 3600 % 24;
    let minutes = total / 60 % 60;
    let seconds = total % 60;
    let ticks = duration.subsec_nanos() / 100;
    let mut text = String::new();
    if days > 0 {
        text.push_str(&format!("{days}."));
    }
    text.push_str(&format!("{hours:02}:{minutes:02}:{seconds:02}"));
    if ticks > 0 {
        text.push_str(&format!(".{ticks:07}"));
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn time_span_matches_dotnet() {
        assert_eq!(time_span(Duration::from_secs(0)), "00:00:00", "zero");
        assert_eq!(
            time_span(Duration::from_secs(3_725)),
            "01:02:05",
            "under a day"
        );
        assert_eq!(time_span(Duration::from_secs(90_061)), "1.01:01:01", "days");
        assert_eq!(
            time_span(Duration::from_millis(1_500)),
            "00:00:01.5000000",
            "fraction"
        );
    }
}
