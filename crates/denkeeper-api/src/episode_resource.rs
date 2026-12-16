//! [`EpisodeResource`]: `/api/v5/episode`.

use chrono::{DateTime, TimeDelta, Utc};
use denkeeper_db::library::EpisodeView;
use serde::Serialize;
use serde_json::Value;

use crate::series_resource::SeriesResource;

/// Sonarr's `EpisodeResource` (v5), numbered by the series' display ordering
/// (D14). Ids an episode doesn't have are 0, as upstream's ints.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct EpisodeResource {
    pub id: i32,
    pub series_id: i32,
    pub tvdb_id: i32,
    pub episode_file_id: i32,
    pub season_number: i32,
    pub episode_number: i32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// `yyyy-MM-dd`, as upstream.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub air_date: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub air_date_utc: Option<DateTime<Utc>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_search_time: Option<DateTime<Utc>>,
    /// Minutes.
    pub runtime: i32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub finale_type: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub overview: Option<String>,
    pub has_file: bool,
    pub monitored: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub absolute_episode_number: Option<i32>,
    /// XEM's scene numbers (D77), as upstream absent without a mapping.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub scene_absolute_episode_number: Option<i32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub scene_episode_number: Option<i32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub scene_season_number: Option<i32>,
    pub unverified_scene_numbering: bool,
    /// `airDateUtc` plus the runtime, as upstream.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub end_time: Option<DateTime<Utc>>,
    /// With `includeSubresources=series` (the Wanted lists).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub series: Option<Box<SeriesResource>>,
    /// With `includeSubresources=images`, and always on `GET /episode/{id}`:
    /// TMDB's still as a `screenshot` (D90).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub images: Option<Value>,
}

impl EpisodeResource {
    #[must_use]
    pub fn from_view(view: &EpisodeView) -> Self {
        let runtime = view.runtime.unwrap_or(0);
        Self {
            id: view.id,
            series_id: view.series_id,
            tvdb_id: view
                .tvdb_id
                .as_deref()
                .and_then(|id| id.parse::<i32>().ok())
                .unwrap_or(0),
            episode_file_id: view.episode_file_id.unwrap_or(0),
            season_number: view.season_number,
            episode_number: view.episode_number,
            title: view.title.clone(),
            air_date: view
                .air_date
                .map(|date| date.format("%Y-%m-%d").to_string()),
            air_date_utc: view.air_date_utc,
            last_search_time: view.last_search_time,
            runtime,
            finale_type: view.finale_type.clone(),
            overview: view.overview.clone(),
            has_file: view.episode_file_id.is_some(),
            monitored: view.monitored,
            absolute_episode_number: view.absolute_number,
            scene_absolute_episode_number: view.scene_absolute_number,
            scene_episode_number: view.scene_episode_number,
            scene_season_number: view.scene_season_number,
            unverified_scene_numbering: view.unverified_scene_numbering,
            end_time: view
                .air_date_utc
                .map(|start| start + TimeDelta::minutes(i64::from(runtime))),
            series: None,
            images: None,
        }
    }

    /// [`Self::from_view`] with the episode's images (upstream's
    /// `includeImages`).
    #[must_use]
    pub fn with_images(view: &EpisodeView) -> Self {
        Self {
            images: Some(view.images.clone()),
            ..Self::from_view(view)
        }
    }
}
