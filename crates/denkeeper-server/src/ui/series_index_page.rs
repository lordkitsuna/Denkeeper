//! `/series`: the series index as upstream's table view (`Series/Index`).

use std::collections::HashMap;

use askama::Template;
use axum::Extension;
use axum::extract::{Query, State};
use axum::http::StatusCode;
use axum::response::Response;
use chrono::{DateTime, Local, Utc};
use denkeeper_api::SeriesResource;
use serde::Deserialize;

use crate::api::series_resources;
use crate::ui::page_frame::{self, PageFrame};
use crate::ui::ui_access::Viewer;
use crate::ui::ui_state::UiState;

#[derive(Template)]
#[template(path = "series_index.html")]
struct SeriesIndexPage {
    frame: PageFrame,
    /// Series in the library, before the search.
    total: usize,
    rows: Vec<SeriesRow>,
}

struct SeriesRow {
    title: String,
    slug: String,
    /// Lowercase title for the script's filter.
    search_text: String,
    status: &'static str,
    status_title: &'static str,
    monitored: bool,
    network: String,
    quality_profile: String,
    next_airing: String,
    seasons: i32,
    episode_files: i32,
    episodes: i32,
    progress_percent: i64,
    progress_kind: &'static str,
    size: String,
}

#[derive(Debug, Deserialize)]
pub struct IndexQuery {
    q: Option<String>,
}

/// `GET /series`, sorted by sort title; `?q=` keeps titles containing it.
pub async fn show(
    State(ui): State<UiState>,
    Extension(viewer): Extension<Viewer>,
    Query(query): Query<IndexQuery>,
) -> Response {
    let series = match series_resources(&ui.pool, None).await {
        Ok(series) => series,
        Err(error) => return page_frame::server_error(&format!("{error:?}")),
    };
    let profiles = match denkeeper_db::profiles::quality_profiles(&ui.pool).await {
        Ok(profiles) => profiles,
        Err(error) => return page_frame::server_error(&error),
    };
    let profile_names: HashMap<i32, String> = profiles
        .into_iter()
        .map(|profile| (profile.id, profile.name))
        .collect();
    let search = query.q.unwrap_or_default().trim().to_owned();
    let needle = search.to_lowercase();
    let total = series.len();
    let mut series: Vec<SeriesResource> = series
        .into_iter()
        .filter(|series| needle.is_empty() || series.title.to_lowercase().contains(&needle))
        .collect();
    series.sort_by(|a, b| a.sort_title.cmp(&b.sort_title));
    let now = Utc::now();
    let rows = series
        .iter()
        .map(|series| row(series, &profile_names, now))
        .collect();
    let mut frame = PageFrame::new(&ui, &viewer, "Series", "/series");
    frame.search = search;
    page_frame::render(&SeriesIndexPage { frame, total, rows }, StatusCode::OK)
}

fn row(series: &SeriesResource, profiles: &HashMap<i32, String>, now: DateTime<Utc>) -> SeriesRow {
    let statistics = &series.statistics;
    let progress = if statistics.episode_count == 0 {
        0
    } else {
        i64::from(statistics.episode_file_count) * 100 / i64::from(statistics.episode_count)
    };
    let (status, status_title) = match series.status {
        "continuing" => ("continuing", "Continuing"),
        "upcoming" => ("upcoming", "Upcoming"),
        "deleted" => ("deleted", "Deleted from TMDB"),
        _ => ("ended", "Ended"),
    };
    SeriesRow {
        title: series.title.clone(),
        slug: series.title_slug.clone(),
        search_text: series.title.to_lowercase(),
        status,
        status_title,
        monitored: series.monitored,
        network: series.network.clone().unwrap_or_default(),
        quality_profile: profiles
            .get(&series.quality_profile_id)
            .cloned()
            .unwrap_or_default(),
        next_airing: series
            .next_airing
            .map(|airing| relative_day(airing, now))
            .unwrap_or_default(),
        seasons: statistics.season_count,
        episode_files: statistics.episode_file_count,
        episodes: statistics.episode_count,
        progress_percent: progress.clamp(0, 100),
        progress_kind: progress_kind(status, series.monitored, progress),
        size: format_bytes(statistics.size_on_disk),
    }
}

/// Upstream's `getProgressBarKind` (without the downloading case, which the
/// queue page brings).
fn progress_kind(status: &str, monitored: bool, progress: i64) -> &'static str {
    if progress >= 100 {
        if status == "ended" {
            "complete"
        } else {
            "primary"
        }
    } else if monitored {
        "partial"
    } else {
        "unmonitored-bar"
    }
}

/// "Today", "Tomorrow" or the date, in the server's time zone.
fn relative_day(when: DateTime<Utc>, now: DateTime<Utc>) -> String {
    let day = when.with_timezone(&Local).date_naive();
    let today = now.with_timezone(&Local).date_naive();
    match (day - today).num_days() {
        0 => "Today".to_owned(),
        1 => "Tomorrow".to_owned(),
        -1 => "Yesterday".to_owned(),
        _ => day.format("%b %-d %Y").to_string(),
    }
}

/// Upstream's `formatBytes` (filesize, base 2, one decimal): `0 B`, `512 B`,
/// `1.5 KiB`, `2 GiB`.
pub fn format_bytes(bytes: i64) -> String {
    const UNITS: [&str; 7] = ["B", "KiB", "MiB", "GiB", "TiB", "PiB", "EiB"];
    // Display only: precision loss above 2^53 bytes doesn't show.
    #[expect(clippy::cast_precision_loss, reason = "a rounded display value")]
    let mut value = bytes.max(0) as f64;
    let mut unit = 0;
    while value >= 1024.0 && unit < UNITS.len() - 1 {
        value /= 1024.0;
        unit += 1;
    }
    let rounded = (value * 10.0).round() / 10.0;
    if rounded.fract() == 0.0 {
        format!("{rounded:.0} {}", UNITS[unit])
    } else {
        format!("{rounded:.1} {}", UNITS[unit])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bytes_read_as_upstreams() {
        assert_eq!(format_bytes(0), "0 B");
        assert_eq!(format_bytes(512), "512 B");
        assert_eq!(format_bytes(1536), "1.5 KiB");
        assert_eq!(format_bytes(2 * 1024 * 1024 * 1024), "2 GiB");
        assert_eq!(format_bytes(1_288_490_189), "1.2 GiB");
    }

    #[test]
    fn bars_follow_upstreams_kinds() {
        assert_eq!(progress_kind("ended", true, 100), "complete");
        assert_eq!(progress_kind("continuing", true, 100), "primary");
        assert_eq!(progress_kind("continuing", true, 50), "partial");
        assert_eq!(progress_kind("continuing", false, 50), "unmonitored-bar");
    }
}
