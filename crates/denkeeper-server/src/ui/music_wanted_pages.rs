//! `/wanted/music/missing` and `/wanted/music/cutoffunmet`: Lidarr's
//! Wanted pages (`frontend/src/Wanted`) over `/api/v1/wanted/*` (D177),
//! beside the episodes' (`wanted_pages.rs`) and the movies'
//! (`movie_wanted_pages.rs`).

use askama::Template;
use axum::Extension;
use axum::Form;
use axum::body::Bytes;
use axum::extract::{Query, State};
use axum::http::{Method, StatusCode};
use axum::response::{IntoResponse, Redirect, Response};
use chrono::{DateTime, Utc};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::client_info::ClientInfo;
use crate::ui::activity_pages::{Pager, SortHeader, sort_headers};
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
            Self::Missing => "/wanted/music/missing",
            Self::CutoffUnmet => "/wanted/music/cutoffunmet",
        }
    }

    /// The episodes' list of the same kind.
    fn episodes_path(self) -> &'static str {
        match self {
            Self::Missing => "/wanted/missing",
            Self::CutoffUnmet => "/wanted/cutoffunmet",
        }
    }

    /// The movies' list of the same kind.
    fn movies_path(self) -> &'static str {
        match self {
            Self::Missing => "/wanted/movies/missing",
            Self::CutoffUnmet => "/wanted/movies/cutoffunmet",
        }
    }
}

#[derive(Template)]
#[template(path = "music_wanted.html")]
struct MusicWantedPage {
    frame: PageFrame,
    cutoff: bool,
    monitored: bool,
    notice: Option<&'static str>,
    rows: Vec<MusicWantedRow>,
    pager: Pager,
    headers: Vec<SortHeader>,
    select: bool,
    select_href: String,
    back: String,
    monitored_href: String,
    /// This list's path and the other libraries' ones, for the tabs.
    path: &'static str,
    episodes_href: String,
    movies_href: String,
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
    album_id: i64,
    artist_name: String,
    artist_href: String,
    title: String,
    href: String,
    album_type: String,
    release_date: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct PagedAlbums {
    page: i32,
    total_records: i32,
    records: Vec<Value>,
}

#[derive(Debug, Deserialize)]
pub struct MusicWantedQuery {
    page: Option<i32>,
    /// `false` lists the unmonitored ones, as Lidarr's filter.
    monitored: Option<bool>,
    notice: Option<String>,
    /// A sort key of the list's columns; the release date by default.
    sort: Option<String>,
    /// `asc` for ascending; newest first by default.
    dir: Option<String>,
    select: Option<String>,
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

async fn show(ui: &UiState, viewer: &Viewer, wanted: Wanted, query: MusicWantedQuery) -> Response {
    let page = query.page.unwrap_or(1).max(1);
    let monitored = query.monitored.unwrap_or(true);
    let list = match wanted {
        Wanted::Missing => "missing",
        Wanted::CutoffUnmet => "cutoff",
    };
    let sort = query
        .sort
        .as_deref()
        .filter(|key| {
            COLUMNS
                .iter()
                .any(|(_, sort, _)| !sort.is_empty() && sort == key)
        })
        .unwrap_or("releaseDate");
    let descending = query.dir.as_deref() != Some("asc");
    let path = format!(
        "/api/v1/wanted/{list}?page={page}&pageSize={PAGE_SIZE}&monitored={monitored}&includeArtist=true&sortKey={sort}&sortDirection={}",
        if descending {
            "descending"
        } else {
            "ascending"
        }
    );
    let paged: PagedAlbums = match ui.api().get(&path).await {
        Ok(paged) => paged,
        Err(error) => return page_frame::server_error(&error),
    };
    let rows = paged
        .records
        .iter()
        .map(|album| MusicWantedRow {
            album_id: album["id"].as_i64().unwrap_or_default(),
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
    let here = format!("{}{}", ui.url_base, wanted.path());
    let title = match wanted {
        Wanted::Missing => "Missing Albums",
        Wanted::CutoffUnmet => "Albums Cutoff Unmet",
    };
    let notice = match query.notice.as_deref() {
        Some("AlbumSearch") => Some("Album search queued."),
        Some("MissingAlbumSearch") => Some("Search for all missing albums queued."),
        Some("CutoffUnmetAlbumSearch") => Some("Search for all albums below their cutoff queued."),
        Some("searchSelected") => Some("Search for the selected albums queued."),
        Some("monitored") => Some("Selected albums monitored."),
        Some("unmonitored") => Some("Selected albums unmonitored."),
        Some("noneSelected") => Some("Check at least one album first."),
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
    let page = MusicWantedPage {
        frame: PageFrame::new(ui, viewer, title, wanted.episodes_path()),
        pager: Pager::new(
            paged.page,
            paged.total_records,
            format!("{list_here}&page="),
        ),
        headers: sort_headers(&COLUMNS, sort, descending, |key, descending| {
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
        movies_href: format!("{}{}", ui.url_base, wanted.movies_path()),
    };
    page_frame::render(&page, StatusCode::OK)
}

pub async fn missing(
    State(ui): State<UiState>,
    Extension(viewer): Extension<Viewer>,
    Query(query): Query<MusicWantedQuery>,
) -> Response {
    show(&ui, &viewer, Wanted::Missing, query).await
}

pub async fn cutoff_unmet(
    State(ui): State<UiState>,
    Extension(viewer): Extension<Viewer>,
    Query(query): Query<MusicWantedQuery>,
) -> Response {
    show(&ui, &viewer, Wanted::CutoffUnmet, query).await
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
    let back = if form.from == Wanted::CutoffUnmet.path() {
        Wanted::CutoffUnmet
    } else {
        Wanted::Missing
    };
    let monitored = form.monitored.unwrap_or(true);
    let (body, notice) = match (form.album_id, back) {
        (Some(album), _) => (
            json!({"name": "AlbumSearch", "albumIds": [album]}),
            "AlbumSearch",
        ),
        (None, Wanted::Missing) => (json!({"name": "MissingAlbumSearch"}), "MissingAlbumSearch"),
        (None, Wanted::CutoffUnmet) => (
            json!({"name": "CutoffUnmetAlbumSearch"}),
            "CutoffUnmetAlbumSearch",
        ),
    };
    match ui
        .api()
        .send(Method::POST, "/api/v1/command", Some(&body), Some(&client))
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

/// `POST /wanted/music/selected`: Lidarr's Search Selected and
/// (Un)monitor Selected over the checked albums, as an `AlbumSearch`
/// command or `PUT /api/v1/album/monitor`; back to the list it came from.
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
            "/api/v1/command",
            json!({"name": "AlbumSearch", "albumIds": ids}),
            "searchSelected",
        ),
        Some(action @ ("monitor" | "unmonitor")) => (
            Method::PUT,
            "/api/v1/album/monitor",
            json!({"albumIds": ids, "monitored": action == "monitor"}),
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
