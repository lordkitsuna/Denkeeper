//! An episode's details (upstream's `EpisodeDetailsModal`: summary, file,
//! history) at `/series/{slug}/episode/{id}`, deleting its file, and the
//! series' history (upstream's `SeriesHistoryModal`) at
//! `/series/{slug}/history`.

use askama::Template;
use axum::Extension;
use axum::extract::{Path, State};
use axum::http::{Method, StatusCode};
use axum::response::{IntoResponse, Redirect, Response};
use chrono::{DateTime, Local, NaiveDate, Utc};
use serde_json::Value;

use crate::client_info::ClientInfo;
use crate::ui::activity_pages::{HistoryRow, history_row};
use crate::ui::api_client::ApiCallError;
use crate::ui::other_pages;
use crate::ui::page_frame::{self, PageFrame};
use crate::ui::series_index_page::format_bytes;
use crate::ui::series_summary::{self, SeriesSummary};
use crate::ui::ui_access::Viewer;
use crate::ui::ui_state::UiState;

#[derive(Template)]
#[template(path = "series_history.html")]
struct SeriesHistoryPage {
    frame: PageFrame,
    back: String,
    rows: Vec<HistoryRow>,
}

/// `GET /series/{slug}/history`: every record of the series, newest first.
pub async fn series_history(
    State(ui): State<UiState>,
    Extension(viewer): Extension<Viewer>,
    Path(slug): Path<String>,
) -> Response {
    let here = format!("/series/{slug}/history");
    let series = match series_by_slug(&ui, &viewer, &slug, &here).await {
        Ok(series) => series,
        Err(response) => return response,
    };
    let records: Vec<Value> = match ui
        .api()
        .get(&format!(
            "/api/v5/history/series?seriesId={}&includeSubresources=episode",
            series.id
        ))
        .await
    {
        Ok(records) => records,
        Err(error) => return page_frame::server_error(&error),
    };
    let page = SeriesHistoryPage {
        frame: PageFrame::new(&ui, &viewer, &format!("History: {}", series.title), &here),
        back: format!("{}/series/{slug}", ui.url_base),
        rows: newest_first(&ui, records),
    };
    page_frame::render(&page, StatusCode::OK)
}

/// History rows, newest first (the series and episode routes return them
/// oldest first, as upstream's).
fn newest_first(ui: &UiState, mut records: Vec<Value>) -> Vec<HistoryRow> {
    records.sort_by(|a, b| b["date"].as_str().cmp(&a["date"].as_str()));
    records.iter().map(|item| history_row(ui, item)).collect()
}

/// The series, or the response to give instead (404 or an error page).
async fn series_by_slug(
    ui: &UiState,
    viewer: &Viewer,
    slug: &str,
    here: &str,
) -> Result<SeriesSummary, Response> {
    match series_summary::series_by_slug(ui, slug).await {
        Ok(Some((series, _))) => Ok(series),
        Ok(None) => Err(other_pages::not_found_page(ui, viewer, here)),
        Err(error) => Err(page_frame::server_error(&error)),
    }
}

#[derive(Template)]
#[template(path = "episode_details.html")]
struct EpisodeDetailsPage {
    frame: PageFrame,
    back: String,
    here: String,
    series_title: String,
    /// `1x02`, with the absolute number when there is one.
    number: String,
    title: String,
    air_date: String,
    overview: String,
    monitored: bool,
    file: Option<FileDetails>,
    history: Vec<HistoryRow>,
}

/// Upstream's `EpisodeFileRow` facts.
struct FileDetails {
    path: String,
    size: String,
    quality: String,
    cutoff_not_met: bool,
    languages: String,
    release_group: String,
    formats: String,
    score: i64,
    scene_name: String,
    added: String,
}

fn names(list: &Value) -> String {
    list.as_array()
        .into_iter()
        .flatten()
        .filter_map(|item| item["name"].as_str())
        .collect::<Vec<_>>()
        .join(", ")
}

fn text(value: &Value) -> String {
    value.as_str().unwrap_or_default().to_owned()
}

fn file_details(file: &Value) -> FileDetails {
    FileDetails {
        path: file["path"]
            .as_str()
            .or_else(|| file["relativePath"].as_str())
            .unwrap_or_default()
            .to_owned(),
        size: format_bytes(file["size"].as_i64().unwrap_or_default()),
        quality: file["quality"]["quality"]["name"]
            .as_str()
            .unwrap_or("Unknown")
            .to_owned(),
        cutoff_not_met: file["qualityCutoffNotMet"].as_bool().unwrap_or(false),
        languages: names(&file["languages"]),
        release_group: text(&file["releaseGroup"]),
        formats: names(&file["customFormats"]),
        score: file["customFormatScore"].as_i64().unwrap_or_default(),
        scene_name: text(&file["sceneName"]),
        added: file["dateAdded"]
            .as_str()
            .and_then(|date| date.parse::<DateTime<Utc>>().ok())
            .map(|date| {
                date.with_timezone(&Local)
                    .format("%b %-d %Y %H:%M")
                    .to_string()
            })
            .unwrap_or_default(),
    }
}

fn air_date(episode: &Value) -> String {
    if let Some(aired) = episode["airDateUtc"]
        .as_str()
        .and_then(|date| date.parse::<DateTime<Utc>>().ok())
    {
        return aired
            .with_timezone(&Local)
            .format("%b %-d %Y %H:%M")
            .to_string();
    }
    episode["airDate"]
        .as_str()
        .and_then(|date| NaiveDate::parse_from_str(date, "%Y-%m-%d").ok())
        .map_or_else(
            || "TBA".to_owned(),
            |date| date.format("%b %-d %Y").to_string(),
        )
}

/// `GET /series/{slug}/episode/{id}`: the summary, the file and the
/// history; 404 for an episode of another series.
pub async fn show(
    State(ui): State<UiState>,
    Extension(viewer): Extension<Viewer>,
    Path((slug, id)): Path<(String, i32)>,
) -> Response {
    let here = format!("/series/{slug}/episode/{id}");
    let series = match series_by_slug(&ui, &viewer, &slug, &here).await {
        Ok(series) => series,
        Err(response) => return response,
    };
    let api = ui.api();
    let episode: Value = match api.get(&format!("/api/v5/episode/{id}")).await {
        Ok(episode) => episode,
        Err(ApiCallError::NotFound) => return other_pages::not_found_page(&ui, &viewer, &here),
        Err(error) => return page_frame::server_error(&error),
    };
    if episode["seriesId"].as_i64() != Some(i64::from(series.id)) {
        return other_pages::not_found_page(&ui, &viewer, &here);
    }
    let file_id = episode["episodeFileId"].as_i64().unwrap_or_default();
    let file = if file_id > 0 {
        match api
            .get::<Value>(&format!("/api/v5/episodefile/{file_id}"))
            .await
        {
            Ok(file) => Some(file_details(&file)),
            Err(ApiCallError::NotFound) => None,
            Err(error) => return page_frame::server_error(&error),
        }
    } else {
        None
    };
    let records: Vec<Value> = match api
        .get(&format!("/api/v5/history/episode?episodeId={id}"))
        .await
    {
        Ok(records) => records,
        Err(error) => return page_frame::server_error(&error),
    };
    let season = episode["seasonNumber"].as_i64().unwrap_or_default();
    let number = episode["episodeNumber"].as_i64().unwrap_or_default();
    let page = EpisodeDetailsPage {
        frame: PageFrame::new(&ui, &viewer, &series.title, &here),
        back: format!("{}/series/{slug}#season-{season}", ui.url_base),
        here: format!("{}{here}", ui.url_base),
        series_title: series.title.clone(),
        number: match episode["absoluteEpisodeNumber"].as_i64() {
            Some(absolute) => format!("{season}x{number:02} ({absolute})"),
            None => format!("{season}x{number:02}"),
        },
        title: episode["title"].as_str().unwrap_or("TBA").to_owned(),
        air_date: air_date(&episode),
        overview: text(&episode["overview"]),
        monitored: episode["monitored"].as_bool().unwrap_or(false),
        file,
        history: newest_first(&ui, records),
    };
    page_frame::render(&page, StatusCode::OK)
}

/// `POST /series/{slug}/episode/{id}/delete-file`: deletes the episode's
/// file through the API (upstream's Delete in the file row), then back to
/// the episode.
pub async fn delete_file(
    State(ui): State<UiState>,
    Extension(client): Extension<ClientInfo>,
    Path((slug, id)): Path<(String, i32)>,
) -> Response {
    let series = match series_summary::series_by_slug(&ui, &slug).await {
        Ok(Some((series, _))) => series,
        Ok(None) => return StatusCode::NOT_FOUND.into_response(),
        Err(error) => return page_frame::server_error(&error),
    };
    let api = ui.api();
    let episode: Value = match api.get::<Value>(&format!("/api/v5/episode/{id}")).await {
        Ok(episode) if episode["seriesId"].as_i64() == Some(i64::from(series.id)) => episode,
        Ok(_) | Err(ApiCallError::NotFound) => return StatusCode::NOT_FOUND.into_response(),
        Err(error) => return page_frame::server_error(&error),
    };
    let file_id = episode["episodeFileId"].as_i64().unwrap_or_default();
    if file_id > 0
        && let Err(error) = api
            .send(
                Method::DELETE,
                &format!("/api/v5/episodefile/{file_id}"),
                None,
                Some(&client),
            )
            .await
    {
        return (StatusCode::BAD_REQUEST, error.summary()).into_response();
    }
    Redirect::to(&format!("{}/series/{slug}/episode/{id}", ui.url_base)).into_response()
}
