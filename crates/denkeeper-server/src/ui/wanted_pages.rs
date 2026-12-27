//! `/wanted/missing` and `/wanted/cutoffunmet`: upstream's Wanted pages
//! (`frontend/src/Wanted`), over `/api/v5/wanted/*` (D30); what the
//! libraries' pages share is in `wanted_common.rs`.

use askama::Template;
use axum::Extension;
use axum::Form;
use axum::body::Bytes;
use axum::extract::{Query, State};
use axum::http::StatusCode;
use axum::response::Response;
use chrono::{DateTime, Local, NaiveDate, Utc};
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

/// Sonarr's Wanted pages: their paths and words, and its API calls. Their
/// lists are also the nav's Wanted entries.
pub(crate) static EPISODES: WantedKind = WantedKind {
    root: "/wanted",
    missing_path: "/wanted/missing",
    cutoff_path: "/wanted/cutoffunmet",
    tab: "Episodes",
    missing_title: "Missing",
    cutoff_title: "Cutoff Unmet",
    items: "episodes",
    import_path: "/wanted/import",
    unmonitored_note: "Showing episodes that are unmonitored, or whose series is.",
    notices: &[
        (command_names::EPISODE_SEARCH, "Episode search queued."),
        (
            command_names::MISSING_EPISODE_SEARCH,
            "Search for all missing episodes queued.",
        ),
        (
            command_names::CUTOFF_UNMET_EPISODE_SEARCH,
            "Search for all episodes below their cutoff queued.",
        ),
        ("searchSelected", "Search for the selected episodes queued."),
        ("monitored", "Selected episodes monitored."),
        ("unmonitored", "Selected episodes unmonitored."),
        ("noneSelected", "Check at least one episode first."),
    ],
    wanted_api: "/api/v5/wanted",
    list_include: "&includeSubresources=series",
    command_api: "/api/v5/command",
    monitor_api: "/api/v5/episode/monitor",
    id_field: "episodeId",
    ids_key: "episodeIds",
    search_items: command_names::EPISODE_SEARCH,
    search_missing: command_names::MISSING_EPISODE_SEARCH,
    search_cutoff: command_names::CUTOFF_UNMET_EPISODE_SEARCH,
    search_all: SearchAll::WithMonitoredFilter,
};

#[derive(Template)]
#[template(path = "wanted.html")]
struct WantedPage {
    frame: PageFrame,
    view: WantedView,
    rows: Vec<WantedRow>,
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
    /// The episode's id, for the checkbox and the search form.
    id: i64,
    /// The file's quality (cutoff unmet).
    quality: String,
    series_title: String,
    series_href: String,
    episode: String,
    title: String,
    air_date: String,
    last_search: String,
}

impl WantedRow {
    /// What the row's checkbox and search button name for screen readers:
    /// the series and the episode's number.
    fn label(&self) -> String {
        format!("{} {}", self.series_title, self.episode)
    }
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

async fn show(ui: &UiState, viewer: &Viewer, list: WantedList, query: WantedQuery) -> Response {
    let columns: &[(&'static str, &'static str, &'static str)] = match list {
        WantedList::Missing => &MISSING_COLUMNS,
        WantedList::CutoffUnmet => &CUTOFF_COLUMNS,
    };
    let request = WantedRequest::new(&EPISODES, list, &query, columns, "episodes.airDateUtc");
    let paged = match request.fetch(ui).await {
        Ok(paged) => paged,
        Err(response) => return response,
    };
    // Cutoff unmet shows the files' qualities: one read for the page.
    let file_ids: Vec<String> = paged
        .records
        .iter()
        .filter_map(|episode| episode["episodeFileId"].as_i64())
        .filter(|id| *id > 0)
        .map(|id| format!("episodeFileIds={id}"))
        .collect();
    let files: Vec<Value> = if list == WantedList::CutoffUnmet && !file_ids.is_empty() {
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
                id: episode["id"].as_i64().unwrap_or_default(),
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
    let page = WantedPage {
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
    wanted_common::search(
        &ui,
        &client,
        &EPISODES,
        form.episode_id,
        &form.from,
        form.monitored,
    )
    .await
}

/// `POST /wanted/selected`: upstream's Search Selected and (Un)monitor
/// Selected over the checked episodes, as an `EpisodeSearch` command or
/// `PUT /api/v5/episode/monitor`; back to the list it came from.
pub async fn selected(
    State(ui): State<UiState>,
    Extension(client): Extension<ClientInfo>,
    body: Bytes,
) -> Response {
    wanted_common::selected(&ui, &client, &EPISODES, &body).await
}
