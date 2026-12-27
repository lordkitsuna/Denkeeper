//! `/wanted/movies/missing` and `/wanted/movies/cutoffunmet`: Radarr's
//! Wanted pages (`frontend/src/Wanted`) over `/api/v3/wanted/*` (D154,
//! D175), beside the episodes' (`wanted_pages.rs`); what the libraries'
//! pages share is in `wanted_common.rs`.

use askama::Template;
use axum::Extension;
use axum::Form;
use axum::body::Bytes;
use axum::extract::{Query, State};
use axum::http::StatusCode;
use axum::response::Response;
use chrono::{DateTime, Local, Utc};
use denkeeper_db::commands::command_names;
use serde::Deserialize;
use serde_json::Value;

use crate::client_info::ClientInfo;
use crate::ui::activity_pages::quality_name;
use crate::ui::page_frame::{self, PageFrame};
use crate::ui::ui_access::Viewer;
use crate::ui::ui_state::UiState;
use crate::ui::wanted_common::{
    self, SearchAll, WantedKind, WantedList, WantedQuery, WantedRequest, WantedView,
};

/// Radarr's Wanted pages: their paths and words, and its API calls.
pub(crate) static MOVIES: WantedKind = WantedKind {
    root: "/wanted/movies",
    missing_path: "/wanted/movies/missing",
    cutoff_path: "/wanted/movies/cutoffunmet",
    tab: "Movies",
    missing_title: "Missing Movies",
    cutoff_title: "Movies Cutoff Unmet",
    items: "movies",
    import_path: "/movies/import",
    unmonitored_note: "Showing movies that are unmonitored.",
    notices: &[
        (command_names::MOVIES_SEARCH, "Movie search queued."),
        (
            command_names::MISSING_MOVIES_SEARCH,
            "Search for all missing movies queued.",
        ),
        (
            command_names::CUTOFF_UNMET_MOVIES_SEARCH,
            "Search for all movies below their cutoff queued.",
        ),
        ("searchSelected", "Search for the selected movies queued."),
        ("monitored", "Selected movies monitored."),
        ("unmonitored", "Selected movies unmonitored."),
        ("noneSelected", "Check at least one movie first."),
    ],
    wanted_api: "/api/v3/wanted",
    list_include: "",
    command_api: "/api/v3/command",
    monitor_api: "/api/v3/movie/editor",
    id_field: "movieId",
    ids_key: "movieIds",
    search_items: command_names::MOVIES_SEARCH,
    search_missing: command_names::MISSING_MOVIES_SEARCH,
    search_cutoff: command_names::CUTOFF_UNMET_MOVIES_SEARCH,
    search_all: SearchAll::WithMonitoredFilter,
};

#[derive(Template)]
#[template(path = "movie_wanted.html")]
struct MovieWantedPage {
    frame: PageFrame,
    view: WantedView,
    rows: Vec<MovieWantedRow>,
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
    /// The movie's id, for the checkbox and the search form.
    id: i64,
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

impl MovieWantedRow {
    /// What the row's checkbox and search button name for screen readers.
    fn label(&self) -> &str {
        &self.title
    }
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

async fn show(ui: &UiState, viewer: &Viewer, list: WantedList, query: WantedQuery) -> Response {
    let columns: &[(&'static str, &'static str, &'static str)] = match list {
        WantedList::Missing => &MISSING_COLUMNS,
        WantedList::CutoffUnmet => &CUTOFF_COLUMNS,
    };
    let request = WantedRequest::new(&MOVIES, list, &query, columns, "movieMetadata.inCinemas");
    let paged = match request.fetch(ui).await {
        Ok(paged) => paged,
        Err(response) => return response,
    };
    let rows = paged
        .records
        .iter()
        .map(|movie| MovieWantedRow {
            id: movie["id"].as_i64().unwrap_or_default(),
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
    let page = MovieWantedPage {
        frame: request.frame(ui, viewer),
        view: request.view(ui, &paged),
        rows,
    };
    page_frame::render(&page, StatusCode::OK)
}

pub async fn missing(
    State(ui): State<UiState>,
    Extension(viewer): Extension<Viewer>,
    Query(query): Query<WantedQuery>,
) -> Response {
    show(&ui, &viewer, WantedList::Missing, query).await
}

pub async fn cutoff_unmet(
    State(ui): State<UiState>,
    Extension(viewer): Extension<Viewer>,
    Query(query): Query<WantedQuery>,
) -> Response {
    show(&ui, &viewer, WantedList::CutoffUnmet, query).await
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
    wanted_common::search(
        &ui,
        &client,
        &MOVIES,
        form.movie_id,
        &form.from,
        form.monitored,
    )
    .await
}

/// `POST /wanted/movies/selected`: Radarr's Search Selected and
/// (Un)monitor Selected over the checked movies, as a `MoviesSearch`
/// command or `PUT /api/v3/movie/editor`; back to the list it came from.
pub async fn selected(
    State(ui): State<UiState>,
    Extension(client): Extension<ClientInfo>,
    body: Bytes,
) -> Response {
    wanted_common::selected(&ui, &client, &MOVIES, &body).await
}
