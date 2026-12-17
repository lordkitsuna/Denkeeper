//! `/wanted/missing` and `/wanted/cutoffunmet`: upstream's Wanted pages
//! (`frontend/src/Wanted`), over `/api/v5/wanted/*` (D30).

use askama::Template;
use axum::Extension;
use axum::Form;
use axum::extract::{Query, State};
use axum::http::{Method, StatusCode};
use axum::response::{IntoResponse, Redirect, Response};
use chrono::{DateTime, Local, NaiveDate, Utc};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::client_info::ClientInfo;
use crate::ui::activity_pages::Pager;
use crate::ui::page_frame::{self, PageFrame};
use crate::ui::ui_access::Viewer;
use crate::ui::ui_state::UiState;

const PAGE_SIZE: i32 = 50;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Wanted {
    Missing,
    CutoffUnmet,
}

impl Wanted {
    fn path(self) -> &'static str {
        match self {
            Self::Missing => "/wanted/missing",
            Self::CutoffUnmet => "/wanted/cutoffunmet",
        }
    }
}

#[derive(Template)]
#[template(path = "wanted.html")]
struct WantedPage {
    frame: PageFrame,
    /// The page's own path with the URL base, for its forms and links.
    here: String,
    cutoff: bool,
    monitored: bool,
    notice: Option<&'static str>,
    rows: Vec<WantedRow>,
    pager: Pager,
}

struct WantedRow {
    episode_id: i64,
    series_title: String,
    series_href: String,
    episode: String,
    title: String,
    air_date: String,
    last_search: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct PagedEpisodes {
    page: i32,
    total_records: i32,
    records: Vec<Value>,
}

#[derive(Debug, Deserialize)]
pub struct WantedQuery {
    page: Option<i32>,
    /// `false` lists the unmonitored ones, as upstream's filter.
    monitored: Option<bool>,
    notice: Option<String>,
}

fn local_date(value: &Value) -> String {
    value
        .as_str()
        .and_then(|text| text.parse::<DateTime<Utc>>().ok())
        .map(|when| when.with_timezone(&Local).format("%b %-d %Y").to_string())
        .unwrap_or_default()
}

/// The air date: the UTC moment in local time when known, else the date
/// itself (TMDB gives dates without air times, D13).
fn air_date(episode: &Value) -> String {
    let local = local_date(&episode["airDateUtc"]);
    if !local.is_empty() {
        return local;
    }
    episode["airDate"]
        .as_str()
        .and_then(|text| text.parse::<NaiveDate>().ok())
        .map(|date| date.format("%b %-d %Y").to_string())
        .unwrap_or_default()
}

async fn show(ui: &UiState, viewer: &Viewer, wanted: Wanted, query: WantedQuery) -> Response {
    let page = query.page.unwrap_or(1).max(1);
    let monitored = query.monitored.unwrap_or(true);
    let list = match wanted {
        Wanted::Missing => "missing",
        Wanted::CutoffUnmet => "cutoff",
    };
    let path = format!(
        "/api/v5/wanted/{list}?page={page}&pageSize={PAGE_SIZE}&monitored={monitored}&includeSubresources=series&sortKey=episodes.airDateUtc&sortDirection=descending"
    );
    let paged: PagedEpisodes = match ui.api().get(&path).await {
        Ok(paged) => paged,
        Err(error) => return page_frame::server_error(&error),
    };
    let rows = paged
        .records
        .iter()
        .map(|episode| {
            let season = episode["seasonNumber"].as_i64().unwrap_or_default();
            let number = episode["episodeNumber"].as_i64().unwrap_or_default();
            WantedRow {
                episode_id: episode["id"].as_i64().unwrap_or_default(),
                series_title: episode["series"]["title"]
                    .as_str()
                    .unwrap_or_default()
                    .to_owned(),
                series_href: format!(
                    "{}/series/{}",
                    ui.url_base,
                    episode["series"]["titleSlug"].as_str().unwrap_or_default()
                ),
                episode: format!("{season}x{number:02}"),
                title: episode["title"].as_str().unwrap_or("TBA").to_owned(),
                air_date: air_date(episode),
                last_search: local_date(&episode["lastSearchTime"]),
            }
        })
        .collect();
    let here = format!("{}{}", ui.url_base, wanted.path());
    let title = match wanted {
        Wanted::Missing => "Missing",
        Wanted::CutoffUnmet => "Cutoff Unmet",
    };
    let notice = match query.notice.as_deref() {
        Some("EpisodeSearch") => Some("Episode search queued."),
        Some("MissingEpisodeSearch") => Some("Search for all missing episodes queued."),
        Some("CutoffUnmetEpisodeSearch") => {
            Some("Search for all episodes below their cutoff queued.")
        }
        _ => None,
    };
    let page = WantedPage {
        frame: PageFrame::new(ui, viewer, title, wanted.path()),
        pager: Pager::new(
            paged.page,
            paged.total_records,
            format!("{here}?monitored={monitored}&page="),
        ),
        here,
        cutoff: wanted == Wanted::CutoffUnmet,
        monitored,
        notice,
        rows,
    };
    page_frame::render(&page, StatusCode::OK)
}

pub async fn missing(
    State(ui): State<UiState>,
    Extension(viewer): Extension<Viewer>,
    Query(query): Query<WantedQuery>,
) -> Response {
    show(&ui, &viewer, Wanted::Missing, query).await
}

pub async fn cutoff_unmet(
    State(ui): State<UiState>,
    Extension(viewer): Extension<Viewer>,
    Query(query): Query<WantedQuery>,
) -> Response {
    show(&ui, &viewer, Wanted::CutoffUnmet, query).await
}

#[derive(Debug, Deserialize)]
pub struct SearchForm {
    /// One episode; without it, every episode of the list
    /// (`MissingEpisodeSearch` or `CutoffUnmetEpisodeSearch`, upstream's
    /// "Search All").
    #[serde(rename = "episodeId")]
    episode_id: Option<i32>,
    /// Back to `/wanted/missing` or `/wanted/cutoffunmet`.
    from: String,
    monitored: Option<bool>,
}

/// `POST /wanted/search`: a row's search or a list's "Search All".
pub async fn search(
    State(ui): State<UiState>,
    Extension(client): Extension<ClientInfo>,
    Form(form): Form<SearchForm>,
) -> Response {
    let back = if form.from == Wanted::CutoffUnmet.path() {
        Wanted::CutoffUnmet
    } else {
        Wanted::Missing
    };
    let (body, notice) = match (form.episode_id, back) {
        (Some(episode), _) => (
            json!({"name": "EpisodeSearch", "episodeIds": [episode]}),
            "EpisodeSearch",
        ),
        (None, Wanted::Missing) => (
            json!({"name": "MissingEpisodeSearch", "monitored": form.monitored.unwrap_or(true)}),
            "MissingEpisodeSearch",
        ),
        (None, Wanted::CutoffUnmet) => (
            json!({"name": "CutoffUnmetEpisodeSearch", "monitored": form.monitored.unwrap_or(true)}),
            "CutoffUnmetEpisodeSearch",
        ),
    };
    match ui
        .api()
        .send(Method::POST, "/api/v5/command", Some(&body), Some(&client))
        .await
    {
        Ok(_) => Redirect::to(&format!(
            "{}{}?monitored={}&notice={notice}",
            ui.url_base,
            back.path(),
            form.monitored.unwrap_or(true)
        ))
        .into_response(),
        Err(error) => (StatusCode::BAD_REQUEST, error.summary()).into_response(),
    }
}
