//! Interactive search for an episode or a season (upstream's
//! `InteractiveSearch`; D114) at `/series/{slug}/search`, through
//! `GET /api/v5/release` (results in upstream's order: the release
//! weight) and grabbing one through `POST /api/v5/release`.

use askama::Template;
use axum::Extension;
use axum::body::Bytes;
use axum::extract::{Path, Query, State};
use axum::http::{Method, StatusCode};
use axum::response::{IntoResponse, Redirect, Response};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::client_info::ClientInfo;
use crate::ui::delay_profile_pages::{field, number, posted};
use crate::ui::other_pages;
use crate::ui::page_frame::{self, PageFrame};
use crate::ui::series_index_page::format_bytes;
use crate::ui::series_summary;
use crate::ui::ui_access::Viewer;
use crate::ui::ui_state::UiState;

#[derive(Debug, Deserialize)]
pub struct SearchQuery {
    episode: Option<i32>,
    season: Option<i32>,
}

#[derive(Template)]
#[template(path = "interactive_search.html")]
struct SearchPage {
    frame: PageFrame,
    back: String,
    grab: String,
    /// What was searched, as the heading says it.
    subject: String,
    episode: Option<i32>,
    season: Option<i32>,
    rows: Vec<ReleaseRow>,
    error: Option<String>,
}

struct ReleaseRow {
    guid: String,
    indexer_id: i64,
    protocol: String,
    age: String,
    title: String,
    /// The indexer's page for the release, when it gives one.
    info_url: String,
    indexer: String,
    size: String,
    /// `seeders / leechers`; empty for usenet.
    peers: String,
    languages: String,
    quality: String,
    score: i64,
    formats: String,
    approved: bool,
    rejections: Vec<String>,
}

/// Upstream's `formatAge`: days, else hours, else minutes.
fn age(release: &Value) -> String {
    let days = release["age"].as_i64().unwrap_or_default();
    let hours = release["ageHours"].as_f64().unwrap_or_default();
    let minutes = release["ageMinutes"].as_f64().unwrap_or_default();
    if days >= 1 {
        let unit = if days == 1 { "day" } else { "days" };
        format!("{days} {unit}")
    } else if hours >= 1.0 {
        format!("{hours:.1} hours")
    } else {
        format!("{minutes:.0} minutes")
    }
}

fn names(list: &Value) -> String {
    list.as_array()
        .into_iter()
        .flatten()
        .filter_map(|item| item["name"].as_str())
        .collect::<Vec<_>>()
        .join(", ")
}

fn release_row(item: &Value) -> ReleaseRow {
    let release = &item["release"];
    let text = |value: &Value| value.as_str().unwrap_or_default().to_owned();
    let protocol = text(&release["protocol"]);
    ReleaseRow {
        guid: text(&release["guid"]),
        indexer_id: release["indexerId"].as_i64().unwrap_or_default(),
        age: age(release),
        title: text(&release["title"]),
        info_url: release["infoUrl"]
            .as_str()
            .or_else(|| release["commentUrl"].as_str())
            .filter(|url| url.starts_with("http://") || url.starts_with("https://"))
            .unwrap_or_default()
            .to_owned(),
        indexer: text(&release["indexer"]),
        size: format_bytes(release["size"].as_i64().unwrap_or_default()),
        peers: if protocol == "torrent" {
            format!(
                "{} / {}",
                release["seeders"].as_i64().unwrap_or_default(),
                release["leechers"].as_i64().unwrap_or_default()
            )
        } else {
            String::new()
        },
        protocol,
        languages: names(&item["languages"]),
        quality: item["parsedInfo"]["quality"]["quality"]["name"]
            .as_str()
            .unwrap_or("Unknown")
            .to_owned(),
        score: item["customFormatScore"].as_i64().unwrap_or_default(),
        formats: names(&item["customFormats"]),
        approved: item["decision"]["approved"].as_bool().unwrap_or(false),
        rejections: item["decision"]["rejections"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|rejection| rejection["message"].as_str())
            .map(str::to_owned)
            .collect(),
    }
}

/// `GET /series/{slug}/search?episode=` or `?season=`: searches the
/// indexers and lists what they found with the decisions.
pub async fn show(
    State(ui): State<UiState>,
    Extension(viewer): Extension<Viewer>,
    Path(slug): Path<String>,
    Query(query): Query<SearchQuery>,
) -> Response {
    let here = format!("/series/{slug}/search");
    let series = match series_summary::series_by_slug(&ui, &slug).await {
        Ok(Some((series, _))) => series,
        Ok(None) => return other_pages::not_found_page(&ui, &viewer, &here),
        Err(error) => return page_frame::server_error(&error),
    };
    let api = ui.api();
    let (path, subject) = match (query.episode, query.season) {
        (Some(episode), _) => {
            let found: Value = match api.get(&format!("/api/v5/episode/{episode}")).await {
                Ok(found) => found,
                Err(_) => return other_pages::not_found_page(&ui, &viewer, &here),
            };
            if found["seriesId"].as_i64() != Some(i64::from(series.id)) {
                return other_pages::not_found_page(&ui, &viewer, &here);
            }
            let label = format!(
                "{}x{:02} - {}",
                found["seasonNumber"].as_i64().unwrap_or_default(),
                found["episodeNumber"].as_i64().unwrap_or_default(),
                found["title"].as_str().unwrap_or("TBA")
            );
            (format!("/api/v5/release?episodeId={episode}"), label)
        }
        (None, Some(season)) => (
            format!(
                "/api/v5/release?seriesId={}&seasonNumber={season}",
                series.id
            ),
            if season == 0 {
                "Specials".to_owned()
            } else {
                format!("Season {season}")
            },
        ),
        (None, None) => return other_pages::not_found_page(&ui, &viewer, &here),
    };
    let (rows, error) = match api.get::<Vec<Value>>(&path).await {
        Ok(found) => (found.iter().map(release_row).collect(), None),
        Err(error) => (Vec::new(), Some(error.summary())),
    };
    let page = SearchPage {
        frame: PageFrame::new(
            &ui,
            &viewer,
            &format!("Interactive Search: {}", series.title),
            &here,
        ),
        back: format!("{}/series/{slug}", ui.url_base),
        grab: format!("{}{here}/grab", ui.url_base),
        subject,
        episode: query.episode,
        season: query.season,
        rows,
        error,
    };
    page_frame::render(&page, StatusCode::OK)
}

/// `POST /series/{slug}/search/grab`: grabs a release from the last
/// search (`guid`, `indexerId`, and the `episode` or `season` searched),
/// then back to the series.
pub async fn grab(
    State(ui): State<UiState>,
    Extension(client): Extension<ClientInfo>,
    Path(slug): Path<String>,
    body: Bytes,
) -> Response {
    let series = match series_summary::series_by_slug(&ui, &slug).await {
        Ok(Some((series, _))) => series,
        Ok(None) => return StatusCode::NOT_FOUND.into_response(),
        Err(error) => return page_frame::server_error(&error),
    };
    let posted = posted(&body);
    let mut search_info = json!({"seriesId": series.id});
    if field(&posted, "episode").is_some_and(|text| !text.is_empty()) {
        search_info["episodeId"] = json!(number(&posted, "episode"));
    }
    if field(&posted, "season").is_some_and(|text| !text.is_empty()) {
        search_info["seasonNumber"] = json!(number(&posted, "season"));
    }
    let request = json!({
        "guid": field(&posted, "guid").unwrap_or_default(),
        "indexerId": number(&posted, "indexerId"),
        "searchInfo": search_info,
    });
    match ui
        .api()
        .send(
            Method::POST,
            "/api/v5/release",
            Some(&request),
            Some(&client),
        )
        .await
    {
        Ok(_) => {
            Redirect::to(&format!("{}/series/{slug}?notice=grabbed", ui.url_base)).into_response()
        }
        Err(error) => (StatusCode::BAD_REQUEST, error.summary()).into_response(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ages_as_upstream_formats_them() {
        assert_eq!(age(&json!({"age": 3, "ageHours": 80.0})), "3 days");
        assert_eq!(age(&json!({"age": 1})), "1 day");
        assert_eq!(age(&json!({"age": 0, "ageHours": 5.25})), "5.2 hours");
        assert_eq!(
            age(&json!({"age": 0, "ageHours": 0.5, "ageMinutes": 30.4})),
            "30 minutes"
        );
    }
}
