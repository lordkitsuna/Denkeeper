//! `/wanted/movies/missing` and `/wanted/movies/cutoffunmet`: Radarr's
//! Wanted pages (`frontend/src/Wanted`) over `/api/v3/wanted/*` (D154,
//! D175), beside the episodes' (`wanted_pages.rs`).

use askama::Template;
use axum::Extension;
use axum::Form;
use axum::body::Bytes;
use axum::extract::{Query, State};
use axum::http::{Method, StatusCode};
use axum::response::{IntoResponse, Redirect, Response};
use chrono::{DateTime, Local, Utc};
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
            Self::Missing => "/wanted/movies/missing",
            Self::CutoffUnmet => "/wanted/movies/cutoffunmet",
        }
    }

    /// The episodes' list of the same kind.
    fn episodes_path(self) -> &'static str {
        match self {
            Self::Missing => "/wanted/missing",
            Self::CutoffUnmet => "/wanted/cutoffunmet",
        }
    }
}

#[derive(Template)]
#[template(path = "movie_wanted.html")]
struct MovieWantedPage {
    frame: PageFrame,
    cutoff: bool,
    monitored: bool,
    notice: Option<&'static str>,
    rows: Vec<MovieWantedRow>,
    pager: Pager,
    headers: Vec<SortHeader>,
    select: bool,
    select_href: String,
    back: String,
    monitored_href: String,
    /// This list's path and the episodes' one, for the tabs.
    path: &'static str,
    episodes_href: String,
    /// The music's list of the same kind.
    music_path: &'static str,
}

/// Radarr's columns: (label, sort key, class); `quality` only on cutoff
/// unmet.
const MISSING_COLUMNS: [(&str, &str, &str); 7] = [
    ("Movie", "movieMetadata.sortTitle", ""),
    ("Year", "movieMetadata.year", "numeric"),
    ("In Cinemas", "movieMetadata.inCinemas", "hide-small"),
    (
        "Digital Release",
        "movieMetadata.digitalRelease",
        "hide-small",
    ),
    (
        "Physical Release",
        "movieMetadata.physicalRelease",
        "hide-small",
    ),
    ("Last Searched", "movies.lastSearchTime", "hide-small"),
    ("", "", "narrow"),
];
const CUTOFF_COLUMNS: [(&str, &str, &str); 8] = [
    ("Movie", "movieMetadata.sortTitle", ""),
    ("Year", "movieMetadata.year", "numeric"),
    ("In Cinemas", "movieMetadata.inCinemas", "hide-small"),
    (
        "Digital Release",
        "movieMetadata.digitalRelease",
        "hide-small",
    ),
    (
        "Physical Release",
        "movieMetadata.physicalRelease",
        "hide-small",
    ),
    ("Last Searched", "movies.lastSearchTime", "hide-small"),
    ("Quality", "", ""),
    ("", "", "narrow"),
];

struct MovieWantedRow {
    movie_id: i64,
    title: String,
    href: String,
    year: String,
    in_cinemas: String,
    digital_release: String,
    physical_release: String,
    last_search: String,
    /// The file's quality (cutoff unmet).
    quality: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct PagedMovies {
    page: i32,
    total_records: i32,
    records: Vec<Value>,
}

#[derive(Debug, Deserialize)]
pub struct MovieWantedQuery {
    page: Option<i32>,
    /// `false` lists the unmonitored ones, as Radarr's filter.
    monitored: Option<bool>,
    notice: Option<String>,
    /// A sort key of the list's columns; the cinema date by default.
    sort: Option<String>,
    /// `asc` for ascending; newest first by default.
    dir: Option<String>,
    select: Option<String>,
}

/// A release date as TMDB gives it (a day, stored at midnight UTC).
fn release_date(value: &Value) -> String {
    value
        .as_str()
        .and_then(|text| text.parse::<DateTime<Utc>>().ok())
        .map(|when| when.format("%b %-d %Y").to_string())
        .unwrap_or_default()
}

fn local_date(value: &Value) -> String {
    value
        .as_str()
        .and_then(|text| text.parse::<DateTime<Utc>>().ok())
        .map(|when| when.with_timezone(&Local).format("%b %-d %Y").to_string())
        .unwrap_or_default()
}

fn text(value: &Value) -> String {
    value.as_str().unwrap_or_default().to_owned()
}

async fn show(ui: &UiState, viewer: &Viewer, wanted: Wanted, query: MovieWantedQuery) -> Response {
    let page = query.page.unwrap_or(1).max(1);
    let monitored = query.monitored.unwrap_or(true);
    let (list, columns): (&str, &[(&'static str, &'static str, &'static str)]) = match wanted {
        Wanted::Missing => ("missing", &MISSING_COLUMNS),
        Wanted::CutoffUnmet => ("cutoff", &CUTOFF_COLUMNS),
    };
    let sort = query
        .sort
        .as_deref()
        .filter(|key| {
            columns
                .iter()
                .any(|(_, sort, _)| !sort.is_empty() && sort == key)
        })
        .unwrap_or("movieMetadata.inCinemas");
    let descending = query.dir.as_deref() != Some("asc");
    let path = format!(
        "/api/v3/wanted/{list}?page={page}&pageSize={PAGE_SIZE}&monitored={monitored}&sortKey={sort}&sortDirection={}",
        if descending {
            "descending"
        } else {
            "ascending"
        }
    );
    let paged: PagedMovies = match ui.api().get(&path).await {
        Ok(paged) => paged,
        Err(error) => return page_frame::server_error(&error),
    };
    let rows = paged
        .records
        .iter()
        .map(|movie| MovieWantedRow {
            movie_id: movie["id"].as_i64().unwrap_or_default(),
            title: text(&movie["title"]),
            href: format!("{}/movies/{}", ui.url_base, text(&movie["titleSlug"])),
            year: match movie["year"].as_i64() {
                Some(year) if year > 0 => year.to_string(),
                _ => String::new(),
            },
            in_cinemas: release_date(&movie["inCinemas"]),
            digital_release: release_date(&movie["digitalRelease"]),
            physical_release: release_date(&movie["physicalRelease"]),
            last_search: local_date(&movie["lastSearchTime"]),
            quality: if movie["movieFile"].is_object() {
                quality_name(&movie["movieFile"]["quality"])
            } else {
                String::new()
            },
        })
        .collect();
    let here = format!("{}{}", ui.url_base, wanted.path());
    let title = match wanted {
        Wanted::Missing => "Missing Movies",
        Wanted::CutoffUnmet => "Movies Cutoff Unmet",
    };
    let notice = match query.notice.as_deref() {
        Some("MoviesSearch") => Some("Movie search queued."),
        Some("MissingMoviesSearch") => Some("Search for all missing movies queued."),
        Some("CutoffUnmetMoviesSearch") => Some("Search for all movies below their cutoff queued."),
        Some("searchSelected") => Some("Search for the selected movies queued."),
        Some("monitored") => Some("Selected movies monitored."),
        Some("unmonitored") => Some("Selected movies unmonitored."),
        Some("noneSelected") => Some("Check at least one movie first."),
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
    let page = MovieWantedPage {
        frame: PageFrame::new(ui, viewer, title, wanted.episodes_path()),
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
        path: wanted.path(),
        episodes_href: format!("{}{}", ui.url_base, wanted.episodes_path()),
        music_path: match wanted {
            Wanted::Missing => "/wanted/music/missing",
            Wanted::CutoffUnmet => "/wanted/music/cutoffunmet",
        },
    };
    page_frame::render(&page, StatusCode::OK)
}

pub async fn missing(
    State(ui): State<UiState>,
    Extension(viewer): Extension<Viewer>,
    Query(query): Query<MovieWantedQuery>,
) -> Response {
    show(&ui, &viewer, Wanted::Missing, query).await
}

pub async fn cutoff_unmet(
    State(ui): State<UiState>,
    Extension(viewer): Extension<Viewer>,
    Query(query): Query<MovieWantedQuery>,
) -> Response {
    show(&ui, &viewer, Wanted::CutoffUnmet, query).await
}

#[derive(Debug, Deserialize)]
pub struct MovieSearchForm {
    /// One movie; without it, every movie of the list
    /// (`MissingMoviesSearch` or `CutoffUnmetMoviesSearch`, Radarr's
    /// "Search All").
    #[serde(rename = "movieId")]
    movie_id: Option<i32>,
    /// Back to the missing or the cutoff unmet list.
    from: String,
    monitored: Option<bool>,
}

/// `POST /wanted/movies/search`: a row's search or a list's "Search All".
pub async fn search(
    State(ui): State<UiState>,
    Extension(client): Extension<ClientInfo>,
    Form(form): Form<MovieSearchForm>,
) -> Response {
    let back = if form.from == Wanted::CutoffUnmet.path() {
        Wanted::CutoffUnmet
    } else {
        Wanted::Missing
    };
    let monitored = form.monitored.unwrap_or(true);
    let (body, notice) = match (form.movie_id, back) {
        (Some(movie), _) => (
            json!({"name": "MoviesSearch", "movieIds": [movie]}),
            "MoviesSearch",
        ),
        (None, Wanted::Missing) => (
            json!({"name": "MissingMoviesSearch", "monitored": monitored}),
            "MissingMoviesSearch",
        ),
        (None, Wanted::CutoffUnmet) => (
            json!({"name": "CutoffUnmetMoviesSearch", "monitored": monitored}),
            "CutoffUnmetMoviesSearch",
        ),
    };
    match ui
        .api()
        .send(Method::POST, "/api/v3/command", Some(&body), Some(&client))
        .await
    {
        Ok(_) => Redirect::to(&format!(
            "{}{}?monitored={monitored}&notice={notice}",
            ui.url_base,
            back.path(),
        ))
        .into_response(),
        Err(error) => (StatusCode::BAD_REQUEST, error.summary()).into_response(),
    }
}

/// `POST /wanted/movies/selected`: Radarr's Search Selected and
/// (Un)monitor Selected over the checked movies, as a `MoviesSearch`
/// command or `PUT /api/v3/movie/editor`; back to the list it came from.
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
            "/api/v3/command",
            json!({"name": "MoviesSearch", "movieIds": ids}),
            "searchSelected",
        ),
        Some(action @ ("monitor" | "unmonitor")) => (
            Method::PUT,
            "/api/v3/movie/editor",
            json!({"movieIds": ids, "monitored": action == "monitor"}),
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
