//! Radarr's v3 `ReleaseResource` (`Radarr.Api.V3/Indexers`; D134): one
//! release a movie search found, flat, with its decision.

use chrono::{DateTime, Utc};
use serde::Serialize;
use serde_json::Value;

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MovieReleaseResource {
    pub id: i32,
    pub guid: String,
    /// `QualityModel`: `{quality, revision}`.
    pub quality: Value,
    /// `{id, name}` per format.
    pub custom_formats: Vec<Value>,
    pub custom_format_score: i32,
    /// `{grabbed, failed}` from the movie's history: when this release
    /// was grabbed and that download failed; none when it never was.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub history: Option<Value>,
    /// The profile's index ×100, then `REAL` ×10 and the version.
    pub quality_weight: i32,
    /// Days.
    pub age: i32,
    pub age_hours: f64,
    pub age_minutes: f64,
    /// Bytes.
    pub size: i64,
    pub indexer_id: i32,
    pub indexer: String,
    pub release_group: Option<String>,
    pub sub_group: Option<String>,
    pub release_hash: Option<String>,
    pub title: String,
    pub scene_source: bool,
    pub movie_titles: Vec<String>,
    /// `{id, name}`, Radarr's languages.
    pub languages: Vec<Value>,
    pub mapped_movie_id: Option<i32>,
    pub approved: bool,
    pub temporarily_rejected: bool,
    pub rejected: bool,
    pub tmdb_id: i32,
    /// The digits of the IMDb id; 0 when the indexer gave none.
    pub imdb_id: i32,
    /// The rejection messages.
    pub rejections: Vec<String>,
    pub publish_date: DateTime<Utc>,
    pub comment_url: Option<String>,
    pub download_url: Option<String>,
    pub info_url: Option<String>,
    pub movie_requested: bool,
    pub download_allowed: bool,
    /// The place in the prioritized list.
    pub release_weight: i32,
    pub edition: Option<String>,
    pub magnet_url: Option<String>,
    pub info_hash: Option<String>,
    pub seeders: Option<i32>,
    pub leechers: Option<i32>,
    pub protocol: String,
    /// Radarr's flag names (`G_Freeleech`, ...); torrents only.
    pub indexer_flags: Vec<String>,
}
