//! `/wanted/missing` and `/wanted/cutoffunmet`: upstream's Wanted pages
//! (`frontend/src/Wanted`), over `/api/v5/wanted/*` (D30).

use askama::Template;
use axum::Extension;
use axum::Form;
use axum::body::Bytes;
use axum::extract::{Query, State};
use axum::http::{Method, StatusCode};
use axum::response::{IntoResponse, Redirect, Response};
use chrono::{DateTime, Local, NaiveDate, Utc};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::client_info::ClientInfo;
use crate::ui::activity_pages::{Pager, SortHeader, quality_name, sort_headers};
use crate::ui::delay_profile_pages::{field, posted};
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
    cutoff: bool,
    monitored: bool,
    notice: Option<&'static str>,
    rows: Vec<WantedRow>,
    pager: Pager,
    /// Sortable column headers (D120).
    headers: Vec<SortHeader>,
    select: bool,
    select_href: String,
    /// The list with its options, for forms that come back to it.
    back: String,
    monitored_href: String,
}

/// Upstream's columns: (label, sort key, class); `quality` only on cutoff
/// unmet.
const MISSING_COLUMNS: [(&str, &str, &str); 6] = [
    ("Series", "series.sortTitle", ""),
    ("Episode", "", "numeric"),
    ("Title", "", ""),
    ("Air Date", "episodes.airDateUtc", ""),
    ("Last Searched", "episodes.lastSearchTime", "hide-small"),
    ("", "", "narrow"),
];
const CUTOFF_COLUMNS: [(&str, &str, &str); 7] = [
    ("Series", "series.sortTitle", ""),
    ("Episode", "", "numeric"),
    ("Title", "", ""),
    ("Air Date", "episodes.airDateUtc", ""),
    ("Last Searched", "episodes.lastSearchTime", "hide-small"),
    ("Quality", "quality", ""),
    ("", "", "narrow"),
];

struct WantedRow {
    episode_id: i64,
    /// The file's quality (cutoff unmet).
    quality: String,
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
    /// A sort key of the list's columns; the air date by default.
    sort: Option<String>,
    /// `asc` for ascending; newest first by default.
    dir: Option<String>,
    select: Option<String>,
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
    let columns: &[(&'static str, &'static str, &'static str)] = match wanted {
        Wanted::Missing => &MISSING_COLUMNS,
        Wanted::CutoffUnmet => &CUTOFF_COLUMNS,
    };
    let sort = query
        .sort
        .as_deref()
        .filter(|key| {
            columns
                .iter()
                .any(|(_, sort, _)| !sort.is_empty() && sort == key)
        })
        .unwrap_or("episodes.airDateUtc");
    let descending = query.dir.as_deref() != Some("asc");
    let path = format!(
        "/api/v5/wanted/{list}?page={page}&pageSize={PAGE_SIZE}&monitored={monitored}&includeSubresources=series&sortKey={sort}&sortDirection={}",
        if descending {
            "descending"
        } else {
            "ascending"
        }
    );
    let paged: PagedEpisodes = match ui.api().get(&path).await {
        Ok(paged) => paged,
        Err(error) => return page_frame::server_error(&error),
    };
    // Cutoff unmet shows the files' qualities: one read for the page.
    let file_ids: Vec<String> = paged
        .records
        .iter()
        .filter_map(|episode| episode["episodeFileId"].as_i64())
        .filter(|id| *id > 0)
        .map(|id| format!("episodeFileIds={id}"))
        .collect();
    let files: Vec<Value> = if wanted == Wanted::CutoffUnmet && !file_ids.is_empty() {
        match ui
            .api()
            .get(&format!("/api/v5/episodefile?{}", file_ids.join("&")))
            .await
        {
            Ok(files) => files,
            Err(error) => return page_frame::server_error(&error),
        }
    } else {
        Vec::new()
    };
    let rows = paged
        .records
        .iter()
        .map(|episode| {
            let season = episode["seasonNumber"].as_i64().unwrap_or_default();
            let number = episode["episodeNumber"].as_i64().unwrap_or_default();
            WantedRow {
                episode_id: episode["id"].as_i64().unwrap_or_default(),
                quality: files
                    .iter()
                    .find(|file| file["id"] == episode["episodeFileId"])
                    .map(|file| quality_name(&file["quality"]))
                    .unwrap_or_default(),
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
        Some("searchSelected") => Some("Search for the selected episodes queued."),
        Some("monitored") => Some("Selected episodes monitored."),
        Some("unmonitored") => Some("Selected episodes unmonitored."),
        Some("noneSelected") => Some("Check at least one episode first."),
        _ => None,
    };
    let link = |key: &str, descending: bool, monitored: bool| {
        format!(
            "{here}?monitored={monitored}&sort={key}&dir={}",
            if descending { "desc" } else { "asc" }
        )
    };
    let list_here = link(sort, descending, monitored);
    let select = query.select.is_some();
    let page = WantedPage {
        frame: PageFrame::new(ui, viewer, title, wanted.path()),
        pager: Pager::new(
            paged.page,
            paged.total_records,
            format!("{list_here}&page="),
        ),
        headers: sort_headers(columns, sort, descending, |key, descending| {
            link(key, descending, monitored)
        }),
        select,
        select_href: if select {
            list_here.clone()
        } else {
            format!("{list_here}&select=1")
        },
        monitored_href: link(sort, descending, !monitored),
        back: list_here,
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

/// `POST /wanted/selected`: upstream's Search Selected and (Un)monitor
/// Selected over the checked episodes, as an `EpisodeSearch` command or
/// `PUT /api/v5/episode/monitor`; back to the list it came from.
pub async fn selected(
    State(ui): State<UiState>,
    Extension(client): Extension<ClientInfo>,
    body: Bytes,
) -> Response {
    let posted = posted(&body);
    let lists = [Wanted::Missing.path(), Wanted::CutoffUnmet.path()]
        .map(|path| format!("{}{path}", ui.url_base));
    let back = field(&posted, "back")
        .filter(|back| {
            lists.iter().any(|list| {
                back.strip_prefix(list.as_str())
                    .is_some_and(|rest| rest.is_empty() || rest.starts_with('?'))
            })
        })
        .unwrap_or(&lists[0]);
    let joiner = if back.contains('?') { '&' } else { '?' };
    let ids: Vec<i32> = posted
        .iter()
        .filter(|(key, _)| key == "ids")
        .filter_map(|(_, value)| value.parse().ok())
        .collect();
    if ids.is_empty() {
        return Redirect::to(&format!("{back}{joiner}notice=noneSelected")).into_response();
    }
    let (method, path, body, notice) = match field(&posted, "action") {
        Some("search") => (
            Method::POST,
            "/api/v5/command",
            json!({"name": "EpisodeSearch", "episodeIds": ids}),
            "searchSelected",
        ),
        Some(action @ ("monitor" | "unmonitor")) => (
            Method::PUT,
            "/api/v5/episode/monitor",
            json!({"episodeIds": ids, "monitored": action == "monitor"}),
            if action == "monitor" {
                "monitored"
            } else {
                "unmonitored"
            },
        ),
        _ => return (StatusCode::BAD_REQUEST, "Unknown action").into_response(),
    };
    match ui
        .api()
        .send(method, path, Some(&body), Some(&client))
        .await
    {
        Ok(_) => Redirect::to(&format!("{back}{joiner}notice={notice}")).into_response(),
        Err(error) => (StatusCode::BAD_REQUEST, error.summary()).into_response(),
    }
}
