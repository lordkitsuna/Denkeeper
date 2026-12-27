//! `/wanted/music/missing` and `/wanted/music/cutoffunmet`: Lidarr's
//! Wanted pages (`frontend/src/Wanted`) over `/api/v1/wanted/*` (D177),
//! beside the episodes' (`wanted_pages.rs`) and the movies'
//! (`movie_wanted_pages.rs`); what the libraries' pages share is in
//! `wanted_common.rs`.

use askama::Template;
use axum::Extension;
use axum::Form;
use axum::body::Bytes;
use axum::extract::{Query, State};
use axum::http::StatusCode;
use axum::response::Response;
use chrono::{DateTime, Utc};
use denkeeper_db::commands::command_names;
use serde::Deserialize;
use serde_json::Value;

use crate::client_info::ClientInfo;
use crate::ui::page_frame::{self, PageFrame};
use crate::ui::ui_access::Viewer;
use crate::ui::ui_state::UiState;
use crate::ui::wanted_common::{
    self, SearchAll, WantedKind, WantedList, WantedQuery, WantedRequest, WantedView,
};

/// Lidarr's Wanted pages: their paths and words, and its API calls.
pub(crate) static MUSIC: WantedKind = WantedKind {
    root: "/wanted/music",
    missing_path: "/wanted/music/missing",
    cutoff_path: "/wanted/music/cutoffunmet",
    tab: "Music",
    missing_title: "Missing Albums",
    cutoff_title: "Albums Cutoff Unmet",
    items: "albums",
    import_path: "/music/import",
    unmonitored_note: "Showing albums that are unmonitored.",
    notices: &[
        (command_names::ALBUM_SEARCH, "Album search queued."),
        (
            command_names::MISSING_ALBUM_SEARCH,
            "Search for all missing albums queued.",
        ),
        (
            command_names::CUTOFF_UNMET_ALBUM_SEARCH,
            "Search for all albums below their cutoff queued.",
        ),
        ("searchSelected", "Search for the selected albums queued."),
        ("monitored", "Selected albums monitored."),
        ("unmonitored", "Selected albums unmonitored."),
        ("noneSelected", "Check at least one album first."),
    ],
    wanted_api: "/api/v1/wanted",
    list_include: "&includeArtist=true",
    command_api: "/api/v1/command",
    monitor_api: "/api/v1/album/monitor",
    id_field: "albumId",
    ids_key: "albumIds",
    search_items: command_names::ALBUM_SEARCH,
    search_missing: command_names::MISSING_ALBUM_SEARCH,
    search_cutoff: command_names::CUTOFF_UNMET_ALBUM_SEARCH,
    search_all: SearchAll::MonitoredOnly,
};

#[derive(Template)]
#[template(path = "music_wanted.html")]
struct MusicWantedPage {
    frame: PageFrame,
    view: WantedView,
    rows: Vec<MusicWantedRow>,
}

/// Lidarr's visible columns, both lists: (label, sort key, class).
const COLUMNS: [(&str, &str, &str); 5] = [
    ("Artist Name", "artists.sortName", ""),
    ("Album Title", "albums.title", ""),
    ("Album Type", "albumType", "hide-small"),
    ("Release Date", "releaseDate", "hide-small"),
    ("", "", "narrow"),
];

struct MusicWantedRow {
    /// The album's id, for the checkbox and the search form.
    id: i64,
    artist_name: String,
    artist_href: String,
    title: String,
    href: String,
    album_type: String,
    release_date: String,
}

impl MusicWantedRow {
    /// What the row's checkbox and search button name for screen readers.
    fn label(&self) -> &str {
        &self.title
    }
}

/// A release date as MusicBrainz gives it (a day, stored at midnight
/// UTC).
fn release_date(value: &Value) -> String {
    value
        .as_str()
        .and_then(|text| text.parse::<DateTime<Utc>>().ok())
        .map(|when| when.format("%b %-d %Y").to_string())
        .unwrap_or_default()
}

fn text(value: &Value) -> String {
    value.as_str().unwrap_or_default().to_owned()
}

async fn show(ui: &UiState, viewer: &Viewer, list: WantedList, query: WantedQuery) -> Response {
    let request = WantedRequest::new(&MUSIC, list, &query, &COLUMNS, "releaseDate");
    let paged = match request.fetch(ui).await {
        Ok(paged) => paged,
        Err(response) => return response,
    };
    let rows = paged
        .records
        .iter()
        .map(|album| MusicWantedRow {
            id: album["id"].as_i64().unwrap_or_default(),
            artist_name: text(&album["artist"]["artistName"]),
            artist_href: format!(
                "{}/music/{}",
                ui.url_base,
                text(&album["artist"]["foreignArtistId"])
            ),
            title: text(&album["title"]),
            href: format!(
                "{}/music/album/{}",
                ui.url_base,
                text(&album["foreignAlbumId"])
            ),
            album_type: text(&album["albumType"]),
            release_date: release_date(&album["releaseDate"]),
        })
        .collect();
    let page = MusicWantedPage {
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
pub struct AlbumSearchForm {
    /// One album; without it, every album of the list
    /// (`MissingAlbumSearch` or `CutoffUnmetAlbumSearch`, Lidarr's
    /// "Search All", which searches the monitored ones).
    #[serde(rename = "albumId")]
    album_id: Option<i32>,
    /// Back to the missing or the cutoff unmet list.
    from: String,
    monitored: Option<bool>,
}

/// `POST /wanted/music/search`: a row's search or a list's "Search All".
pub async fn search(
    State(ui): State<UiState>,
    Extension(client): Extension<ClientInfo>,
    Form(form): Form<AlbumSearchForm>,
) -> Response {
    wanted_common::search(
        &ui,
        &client,
        &MUSIC,
        form.album_id,
        &form.from,
        form.monitored,
    )
    .await
}

/// `POST /wanted/music/selected`: Lidarr's Search Selected and
/// (Un)monitor Selected over the checked albums, as an `AlbumSearch`
/// command or `PUT /api/v1/album/monitor`; back to the list it came from.
pub async fn selected(
    State(ui): State<UiState>,
    Extension(client): Extension<ClientInfo>,
    body: Bytes,
) -> Response {
    wanted_common::selected(&ui, &client, &MUSIC, &body).await
}
