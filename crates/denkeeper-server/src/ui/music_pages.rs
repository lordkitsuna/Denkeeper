//! The Music pages (D177): the index's Artists and Albums views (D198),
//! Add New from MusicBrainz and Settings > Music (music root folders with
//! Lidarr's add defaults, the music profiles). Every change goes through
//! Lidarr's `/api/v1` in process (D30); the Albums view, which has no API
//! shape, reads the database.

use askama::Template;
use axum::Extension;
use axum::Form;
use axum::extract::{Path, Query, State};
use axum::http::{Method, StatusCode};
use axum::response::{IntoResponse, Redirect, Response};
use denkeeper_db::commands::command_names;
use denkeeper_db::music;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::client_info::ClientInfo;
use crate::ui::api_client::ApiCallError;
use crate::ui::page_frame::{self, PageFrame};
use crate::ui::series_edit_page::{self, Choice};
use crate::ui::series_summary::NamedItem;
use crate::ui::ui_access::{self, Viewer};
use crate::ui::ui_state::UiState;

/// Lidarr's `MonitorTypes` as its add form offers them.
pub(crate) const MONITOR: &[(&str, &str)] = &[
    ("all", "All Albums"),
    ("future", "Future Albums"),
    ("missing", "Missing Albums"),
    ("existing", "Existing Albums"),
    ("first", "First Album"),
    ("latest", "Latest Album"),
    ("none", "None"),
];

/// Lidarr's `NewItemMonitorTypes`.
pub(crate) const MONITOR_NEW: &[(&str, &str)] = &[
    ("all", "All Albums"),
    ("none", "No New Albums"),
    ("new", "New Albums"),
];

/// The fields of `ArtistResource` the pages read.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ArtistSummary {
    pub(crate) id: i32,
    pub(crate) artist_name: String,
    pub(crate) foreign_artist_id: String,
    #[serde(default)]
    sort_name: String,
    #[serde(default)]
    disambiguation: String,
    #[serde(default)]
    artist_type: Option<String>,
    #[serde(default)]
    status: String,
    #[serde(default)]
    genres: Vec<String>,
    #[serde(default)]
    monitored: bool,
    #[serde(default)]
    quality_profile_id: i32,
    #[serde(default)]
    metadata_profile_id: i32,
    #[serde(default)]
    next_album: Option<Value>,
    #[serde(default)]
    last_album: Option<Value>,
    #[serde(default)]
    statistics: Option<Value>,
}

pub(crate) async fn quality_profiles(ui: &UiState) -> Result<Vec<NamedItem>, ApiCallError> {
    ui.api().get("/api/v1/qualityprofile").await
}

pub(crate) async fn metadata_profiles(ui: &UiState) -> Result<Vec<NamedItem>, ApiCallError> {
    ui.api().get("/api/v1/metadataprofile").await
}

pub(crate) fn profile_name(profiles: &[NamedItem], id: i32) -> String {
    profiles
        .iter()
        .find(|profile| profile.id == id)
        .map(|profile| profile.name.clone())
        .unwrap_or_default()
}

/// An album's title and date, as the index shows next and last albums;
/// the page keeps the date on one line.
#[derive(Debug, Default, PartialEq)]
struct AlbumLabel {
    title: String,
    date: String,
}

impl std::fmt::Display for AlbumLabel {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if self.date.is_empty() {
            f.write_str(&self.title)
        } else {
            write!(f, "{} ({})", self.title, self.date)
        }
    }
}

fn album_label(album: Option<&Value>) -> AlbumLabel {
    let Some(album) = album else {
        return AlbumLabel::default();
    };
    AlbumLabel {
        title: album["title"].as_str().unwrap_or_default().to_owned(),
        date: album["releaseDate"]
            .as_str()
            .and_then(|date| date.get(..10))
            .unwrap_or_default()
            .to_owned(),
    }
}

// ---- Index ----

#[derive(Template)]
#[template(path = "music_index.html")]
struct MusicIndexPage {
    frame: PageFrame,
    total: usize,
    rows: Vec<ArtistRowView>,
    views: Vec<MenuLink>,
}

/// A link of the index's View or Filter menu.
struct MenuLink {
    label: &'static str,
    href: String,
    active: bool,
}

/// The index's views: `?view=` names one, Artists when it names none.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum IndexView {
    Artists,
    Albums,
}

impl IndexView {
    fn named(name: Option<&str>) -> Self {
        match name {
            Some(name) if name.eq_ignore_ascii_case("albums") => Self::Albums,
            _ => Self::Artists,
        }
    }
}

/// The View menu, `view` active.
fn view_links(base: &str, view: IndexView) -> Vec<MenuLink> {
    vec![
        MenuLink {
            label: "Artists",
            href: format!("{base}/music"),
            active: view == IndexView::Artists,
        },
        MenuLink {
            label: "Albums",
            href: format!("{base}/music?view=albums"),
            active: view == IndexView::Albums,
        },
    ]
}

struct ArtistRowView {
    name: String,
    link: String,
    search_text: String,
    artist_type: String,
    quality_profile: String,
    metadata_profile: String,
    last_album: AlbumLabel,
    next_album: AlbumLabel,
    tracks: String,
    ended: bool,
    monitored: bool,
}

#[derive(Debug, Deserialize)]
pub struct IndexQuery {
    q: Option<String>,
    /// `albums` for the Albums view.
    view: Option<String>,
    /// The Albums view's `musicbrainz` or `local`.
    filter: Option<String>,
    page: Option<i64>,
}

/// `GET /music`: the artists by sort name, `?q=` keeping names
/// containing it; with `?view=albums`, the Albums view.
pub async fn index(
    State(ui): State<UiState>,
    Extension(viewer): Extension<Viewer>,
    Query(query): Query<IndexQuery>,
) -> Response {
    if IndexView::named(query.view.as_deref()) == IndexView::Albums {
        return albums_index(&ui, &viewer, &query).await;
    }
    let artists: Vec<ArtistSummary> = match ui.api().get("/api/v1/artist").await {
        Ok(artists) => artists,
        Err(error) => return page_frame::server_error(&error),
    };
    let (qualities, metadatas) = match (quality_profiles(&ui).await, metadata_profiles(&ui).await) {
        (Ok(qualities), Ok(metadatas)) => (qualities, metadatas),
        (Err(error), _) | (_, Err(error)) => return page_frame::server_error(&error),
    };
    let search = query.q.unwrap_or_default().trim().to_owned();
    let needle = search.to_lowercase();
    let total = artists.len();
    let mut artists: Vec<ArtistSummary> = artists
        .into_iter()
        .filter(|artist| needle.is_empty() || artist.artist_name.to_lowercase().contains(&needle))
        .collect();
    artists.sort_by(|a, b| a.sort_name.cmp(&b.sort_name));
    let rows = artists
        .iter()
        .map(|artist| {
            let statistics = artist.statistics.as_ref();
            let count = |field: &str| {
                statistics
                    .and_then(|statistics| statistics[field].as_i64())
                    .unwrap_or(0)
            };
            ArtistRowView {
                name: artist.artist_name.clone(),
                link: format!("{}/music/{}", ui.url_base, artist.foreign_artist_id),
                search_text: artist.artist_name.to_lowercase(),
                artist_type: artist.artist_type.clone().unwrap_or_default(),
                quality_profile: profile_name(&qualities, artist.quality_profile_id),
                metadata_profile: profile_name(&metadatas, artist.metadata_profile_id),
                last_album: album_label(artist.last_album.as_ref()),
                next_album: album_label(artist.next_album.as_ref()),
                tracks: format!("{} / {}", count("trackFileCount"), count("trackCount")),
                ended: artist.status == "ended",
                monitored: artist.monitored,
            }
        })
        .collect();
    let mut frame = PageFrame::new(&ui, &viewer, "Music", "/music");
    frame.search = search;
    let views = view_links(&ui.url_base, IndexView::Artists);
    page_frame::render(
        &MusicIndexPage {
            frame,
            total,
            rows,
            views,
        },
        StatusCode::OK,
    )
}

// ---- The Albums view (D198, 23f) ----

/// Albums on a page of the Albums view, as `Pager` counts them.
const ALBUMS_PER_PAGE: i64 = 50;

#[derive(Template)]
#[template(path = "music_albums.html")]
struct MusicAlbumsPage {
    frame: PageFrame,
    /// Albums with files, before the filter and search.
    total: i64,
    cards: Vec<AlbumCardView>,
    views: Vec<MenuLink>,
    filters: Vec<MenuLink>,
    filter_label: &'static str,
    /// The filter's `filter=`, empty for All.
    filter: &'static str,
    search: String,
    pager: crate::ui::activity_pages::Pager,
}

struct AlbumCardView {
    title: String,
    link: String,
    artist_name: String,
    artist_link: String,
    /// Empty when undated.
    year: String,
    cover: Option<String>,
    local: bool,
    /// `12 / 12`: track files of the monitored release's tracks.
    tracks: String,
    progress_percent: i64,
    progress_kind: &'static str,
}

/// The Albums view's filters: label, `filter=`, origin.
const ALBUM_FILTERS: [(&str, &str, music::AlbumOrigin); 3] = [
    ("All", "", music::AlbumOrigin::All),
    (
        "MusicBrainz",
        "musicbrainz",
        music::AlbumOrigin::MusicBrainz,
    ),
    ("Local", "local", music::AlbumOrigin::Local),
];

/// The filter `filter=` names; All for none or an unknown one.
fn album_filter(name: Option<&str>) -> (&'static str, &'static str, music::AlbumOrigin) {
    let name = name.unwrap_or_default();
    ALBUM_FILTERS
        .into_iter()
        .find(|(_, key, _)| !key.is_empty() && key.eq_ignore_ascii_case(name))
        .unwrap_or(ALBUM_FILTERS[0])
}

/// The Albums view's link with these choices, ready for a page number
/// when `paged`.
fn albums_link(base: &str, filter: &str, search: &str, paged: bool) -> String {
    let mut link = format!("{base}/music?view=albums");
    if !filter.is_empty() {
        link.push_str(&format!("&filter={filter}"));
    }
    if !search.is_empty() {
        link.push_str(&format!("&q={}", ui_access::percent_encode(search)));
    }
    if paged {
        link.push_str("&page=");
    }
    link
}

/// A card's track count and its bar: full when every track has a file.
fn album_progress(files: i64, tracks: i64) -> (String, i64, &'static str) {
    let percent = if tracks > 0 {
        (files * 100 / tracks).clamp(0, 100)
    } else {
        100
    };
    let kind = if files >= tracks {
        "complete"
    } else {
        "partial"
    };
    (format!("{files} / {tracks}"), percent, kind)
}

/// The kept cover's address of each card's album, `None` where none is
/// on disk under the covers' `covers`. Blocking: each is looked for on
/// disk.
fn card_covers(
    covers: &std::path::Path,
    base: &str,
    cards: &[music::AlbumCard],
) -> Vec<Option<String>> {
    let root = crate::music_covers::album_root(covers);
    let prefix = format!("{base}/MediaCover/Albums");
    cards
        .iter()
        .map(|card| {
            let mut images = card.images.clone();
            crate::music_covers::add_local_urls(&mut images, &prefix, &root, card.id);
            images
                .as_array()
                .into_iter()
                .flatten()
                .find(|image| image["coverType"] == "cover")
                .and_then(|image| image["url"].as_str())
                .map(str::to_owned)
        })
        .collect()
}

/// `GET /music?view=albums`: the albums with track files, as covers,
/// filtered by where they come from, searched by title and artist, 50 a
/// page.
async fn albums_index(ui: &UiState, viewer: &Viewer, query: &IndexQuery) -> Response {
    let (filter_label, filter, origin) = album_filter(query.filter.as_deref());
    let search = query.q.as_deref().unwrap_or_default().trim().to_owned();
    let all = music::AlbumCardQuery {
        page_size: 1,
        ..music::AlbumCardQuery::default()
    };
    let everything = match music::album_cards(&ui.pool, &all).await {
        Ok(everything) => everything,
        Err(error) => return page_frame::server_error(&error),
    };
    let chosen = music::AlbumCardQuery {
        origin,
        search: search.clone(),
        page: query.page.unwrap_or(1),
        page_size: ALBUMS_PER_PAGE,
    };
    let found = match music::album_cards(&ui.pool, &chosen).await {
        Ok(found) => found,
        Err(error) => return page_frame::server_error(&error),
    };
    let base = ui.url_base.to_string();
    let covers = {
        let (base, cards) = (base.clone(), found.cards.clone());
        let root = ui.folders().covers().to_path_buf();
        tokio::task::spawn_blocking(move || card_covers(&root, &base, &cards))
            .await
            .unwrap_or_default()
    };
    let cards: Vec<AlbumCardView> = found
        .cards
        .iter()
        .zip(covers.into_iter().chain(std::iter::repeat(None)))
        .map(|(card, cover)| {
            let (tracks, progress_percent, progress_kind) =
                album_progress(card.track_file_count, card.track_count);
            AlbumCardView {
                title: card.title.clone(),
                link: format!("{base}/music/album/{}", card.foreign_album_id),
                artist_name: card.artist_name.clone(),
                artist_link: format!("{base}/music/{}", card.foreign_artist_id),
                year: card
                    .release_date
                    .map(|date| chrono::Datelike::year(&date).to_string())
                    .unwrap_or_default(),
                cover,
                local: card.local,
                tracks,
                progress_percent,
                progress_kind,
            }
        })
        .collect();
    let filters: Vec<MenuLink> = ALBUM_FILTERS
        .into_iter()
        .map(|(label, key, _)| MenuLink {
            label,
            href: albums_link(&base, key, &search, false),
            active: key == filter,
        })
        .collect();
    let total_records = i32::try_from(found.total).unwrap_or(i32::MAX);
    let page = i32::try_from(found.page).unwrap_or(1);
    let page_view = MusicAlbumsPage {
        frame: PageFrame::new(ui, viewer, "Music", "/music"),
        total: everything.total,
        cards,
        views: view_links(&base, IndexView::Albums),
        filters,
        filter_label,
        filter,
        pager: crate::ui::activity_pages::Pager::new(
            page,
            total_records,
            albums_link(&base, filter, &search, true),
        ),
        search,
    };
    page_frame::render(&page_view, StatusCode::OK)
}

/// The artist with this MusicBrainz id, with its raw resource for a
/// `PUT`.
pub(crate) async fn artist_by_mbid(
    ui: &UiState,
    mbid: &str,
) -> Result<Option<(ArtistSummary, Value)>, ApiCallError> {
    let path = format!("/api/v1/artist?mbId={}", ui_access::percent_encode(mbid));
    let mut found: Vec<Value> = ui.api().get(&path).await?;
    let Some(raw) = found.pop() else {
        return Ok(None);
    };
    let summary: ArtistSummary = serde_json::from_value(raw.clone())
        .map_err(|error| ApiCallError::Unreadable(error.to_string()))?;
    Ok(Some((summary, raw)))
}

// ---- Details ----

/// Lidarr's primary album types, in the order its artist page groups
/// them.
const ALBUM_TYPES: &[&str] = &["Album", "EP", "Single", "Broadcast", "Other"];

#[derive(Template)]
#[template(path = "music_artist.html")]
struct ArtistDetailsPage {
    frame: PageFrame,
    name: String,
    disambiguation: String,
    here: String,
    poster: Option<String>,
    artist_type: String,
    status: &'static str,
    monitored: bool,
    monitor_new: &'static str,
    path: String,
    /// Manual Import, opened on the artist's folder.
    import_link: String,
    genres: String,
    quality_profile: String,
    metadata_profile: String,
    musicbrainz_link: String,
    notice: Option<&'static str>,
    groups: Vec<AlbumGroup>,
    /// A local artist (D198): no MusicBrainz link, nothing to search.
    local: bool,
    /// "All albums" and "Albums with files".
    album_filters: Vec<MenuLink>,
    /// Only albums with files are listed.
    with_files: bool,
}

struct AlbumGroup {
    album_type: String,
    albums: Vec<AlbumRow>,
}

struct AlbumRow {
    id: i64,
    link: String,
    title: String,
    release_date: String,
    secondary_types: String,
    tracks: String,
    monitored: bool,
}

#[derive(Debug, Deserialize)]
pub struct DetailsQuery {
    notice: Option<String>,
    /// The artist page's `withFiles`: only albums with track files.
    albums: Option<String>,
}

/// Whether `?albums=` asks for the albums with files only (else all, as
/// Lidarr's default).
fn only_with_files(albums: Option<&str>) -> bool {
    albums.is_some_and(|albums| albums.eq_ignore_ascii_case("withFiles"))
}

/// Whether an album resource has a track file: its monitored release's
/// tracks, or any file of the album on disk.
fn has_files(album: &Value) -> bool {
    let statistics = &album["statistics"];
    statistics["trackFileCount"].as_i64().unwrap_or(0) > 0
        || statistics["sizeOnDisk"].as_i64().unwrap_or(0) > 0
}

fn notice(key: Option<&str>) -> Option<&'static str> {
    match key? {
        "added" => Some("Artist added; its albums arrive with the refresh."),
        "saved" => Some("Artist saved."),
        command_names::REFRESH_ARTIST => Some("Refresh queued."),
        command_names::ARTIST_SEARCH => Some("Search queued."),
        command_names::RENAME_FILES => Some("Rename queued."),
        command_names::RETAG_FILES => Some("Retag queued."),
        "monitor" => Some("Monitoring changed."),
        _ => None,
    }
}

fn album_row(base: &str, album: &Value) -> AlbumRow {
    let statistics = &album["statistics"];
    AlbumRow {
        id: album["id"].as_i64().unwrap_or(0),
        link: format!(
            "{base}/music/album/{}",
            album["foreignAlbumId"].as_str().unwrap_or_default()
        ),
        title: album["title"].as_str().unwrap_or_default().to_owned(),
        release_date: album["releaseDate"]
            .as_str()
            .and_then(|date| date.get(..10))
            .unwrap_or_default()
            .to_owned(),
        secondary_types: album["secondaryTypes"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .collect::<Vec<_>>()
            .join(", "),
        tracks: format!(
            "{} / {}",
            statistics["trackFileCount"].as_i64().unwrap_or(0),
            statistics["totalTrackCount"].as_i64().unwrap_or(0)
        ),
        monitored: album["monitored"].as_bool().unwrap_or(false),
    }
}

/// The group an album is listed in: its primary type, or Other.
fn type_of(album: &Value) -> &str {
    let kind = album["albumType"].as_str().unwrap_or("Other");
    if ALBUM_TYPES.contains(&kind) {
        kind
    } else {
        "Other"
    }
}

/// Albums by Lidarr's primary types, newest first within each.
fn album_groups(base: &str, albums: &[Value]) -> Vec<AlbumGroup> {
    ALBUM_TYPES
        .iter()
        .filter_map(|kind| {
            let mut rows: Vec<AlbumRow> = albums
                .iter()
                .filter(|album| type_of(album) == *kind)
                .map(|album| album_row(base, album))
                .collect();
            rows.sort_by(|a, b| b.release_date.cmp(&a.release_date));
            (!rows.is_empty()).then(|| AlbumGroup {
                album_type: (*kind).to_owned(),
                albums: rows,
            })
        })
        .collect()
}

/// `GET /music/{mbid}`.
pub async fn details(
    State(ui): State<UiState>,
    Extension(viewer): Extension<Viewer>,
    Path(mbid): Path<String>,
    Query(query): Query<DetailsQuery>,
) -> Response {
    let (artist, raw) = match artist_by_mbid(&ui, &mbid).await {
        Ok(Some(found)) => found,
        Ok(None) => {
            return crate::ui::other_pages::not_found_page(&ui, &viewer, &format!("/music/{mbid}"));
        }
        Err(error) => return page_frame::server_error(&error),
    };
    let (qualities, metadatas) = match (quality_profiles(&ui).await, metadata_profiles(&ui).await) {
        (Ok(qualities), Ok(metadatas)) => (qualities, metadatas),
        (Err(error), _) | (_, Err(error)) => return page_frame::server_error(&error),
    };
    let albums: Vec<Value> = match ui
        .api()
        .get(&format!("/api/v1/album?artistId={}", artist.id))
        .await
    {
        Ok(albums) => albums,
        Err(error) => return page_frame::server_error(&error),
    };
    let with_files = only_with_files(query.albums.as_deref());
    let albums: Vec<Value> = albums
        .into_iter()
        .filter(|album| !with_files || has_files(album))
        .collect();
    let here = format!("{}/music/{mbid}", ui.url_base);
    let album_filters = vec![
        MenuLink {
            label: "All albums",
            href: here.clone(),
            active: !with_files,
        },
        MenuLink {
            label: "Albums with files",
            href: format!("{here}?albums=withFiles"),
            active: with_files,
        },
    ];
    let page = ArtistDetailsPage {
        frame: PageFrame::new(&ui, &viewer, &artist.artist_name, "/music"),
        here,
        poster: raw["images"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|image| image["coverType"] == "poster")
            .and_then(|image| image["url"].as_str())
            .map(str::to_owned),
        artist_type: artist.artist_type.clone().unwrap_or_default(),
        status: if artist.status == "ended" {
            "Ended"
        } else {
            "Continuing"
        },
        monitored: artist.monitored,
        monitor_new: label(
            MONITOR_NEW,
            raw["monitorNewItems"].as_str().unwrap_or("all"),
        ),
        import_link: format!(
            "{}/music/import?folder={}",
            ui.url_base,
            ui_access::percent_encode(raw["path"].as_str().unwrap_or_default())
        ),
        path: raw["path"].as_str().unwrap_or_default().to_owned(),
        genres: artist.genres.join(", "),
        quality_profile: profile_name(&qualities, artist.quality_profile_id),
        metadata_profile: profile_name(&metadatas, artist.metadata_profile_id),
        musicbrainz_link: format!(
            "https://musicbrainz.org/artist/{}",
            artist.foreign_artist_id
        ),
        notice: notice(query.notice.as_deref()),
        groups: album_groups(&ui.url_base, &albums),
        local: music::is_local_id(&artist.foreign_artist_id),
        album_filters,
        with_files,
        disambiguation: artist.disambiguation,
        name: artist.artist_name,
    };
    page_frame::render(&page, StatusCode::OK)
}

fn back(ui: &UiState, mbid: &str, sent: Result<Value, ApiCallError>, notice: &str) -> Response {
    match sent {
        Ok(_) => {
            Redirect::to(&format!("{}/music/{mbid}?notice={notice}", ui.url_base)).into_response()
        }
        Err(ApiCallError::NotFound) => StatusCode::NOT_FOUND.into_response(),
        Err(error) => (StatusCode::BAD_REQUEST, error.summary()).into_response(),
    }
}

/// `POST /music/{mbid}/monitor`: flips the artist's monitoring.
pub async fn monitor(
    State(ui): State<UiState>,
    Extension(client): Extension<ClientInfo>,
    Path(mbid): Path<String>,
) -> Response {
    let (artist, mut raw) = match artist_by_mbid(&ui, &mbid).await {
        Ok(Some(found)) => found,
        Ok(None) => return StatusCode::NOT_FOUND.into_response(),
        Err(error) => return page_frame::server_error(&error),
    };
    raw["monitored"] = json!(!artist.monitored);
    let sent = ui
        .api()
        .send(
            Method::PUT,
            &format!("/api/v1/artist/{}", artist.id),
            Some(&raw),
            Some(&client),
        )
        .await;
    back(&ui, &mbid, sent, "monitor")
}

#[derive(Debug, Deserialize)]
pub struct AlbumMonitorForm {
    monitored: String,
    /// The artist page's album filter, kept on the way back.
    albums: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TypeMonitorForm {
    album_type: String,
    monitored: String,
    /// The artist page's album filter, kept on the way back.
    albums: Option<String>,
}

/// Back to the artist page after an album's monitoring changed, showing
/// the albums it showed (`?albums=withFiles`), so the page answered is
/// the one acted on, swapped in place or not (D250).
fn back_to_albums(
    ui: &UiState,
    mbid: &str,
    sent: Result<Value, ApiCallError>,
    albums: Option<&str>,
) -> Response {
    if sent.is_ok() && only_with_files(albums) {
        return Redirect::to(&format!(
            "{}/music/{mbid}?notice=monitor&albums=withFiles",
            ui.url_base
        ))
        .into_response();
    }
    back(ui, mbid, sent, "monitor")
}

/// `POST /music/{mbid}/albums/monitor`: monitors or unmonitors every one
/// of the artist's albums listed under one type (D191; Lidarr #5409).
pub async fn monitor_album_type(
    State(ui): State<UiState>,
    Extension(client): Extension<ClientInfo>,
    Path(mbid): Path<String>,
    Form(form): Form<TypeMonitorForm>,
) -> Response {
    let artist = match artist_by_mbid(&ui, &mbid).await {
        Ok(Some((artist, _))) => artist,
        Ok(None) => return StatusCode::NOT_FOUND.into_response(),
        Err(error) => return page_frame::server_error(&error),
    };
    let albums: Vec<Value> = match ui
        .api()
        .get(&format!("/api/v1/album?artistId={}", artist.id))
        .await
    {
        Ok(albums) => albums,
        Err(error) => return page_frame::server_error(&error),
    };
    let ids: Vec<i64> = albums
        .iter()
        .filter(|album| type_of(album) == form.album_type)
        .filter_map(|album| album["id"].as_i64())
        .collect();
    if ids.is_empty() {
        return back_to_albums(&ui, &mbid, Ok(Value::Null), form.albums.as_deref());
    }
    let body = json!({"albumIds": ids, "monitored": form.monitored == "true"});
    let sent = ui
        .api()
        .send(
            Method::PUT,
            "/api/v1/album/monitor",
            Some(&body),
            Some(&client),
        )
        .await;
    back_to_albums(&ui, &mbid, sent, form.albums.as_deref())
}

/// `POST /music/{mbid}/album/{id}/monitor`: sets one of the artist's
/// albums' monitoring.
pub async fn monitor_album(
    State(ui): State<UiState>,
    Extension(client): Extension<ClientInfo>,
    Path((mbid, album_id)): Path<(String, i32)>,
    Form(form): Form<AlbumMonitorForm>,
) -> Response {
    let artist = match artist_by_mbid(&ui, &mbid).await {
        Ok(Some((artist, _))) => artist,
        Ok(None) => return StatusCode::NOT_FOUND.into_response(),
        Err(error) => return page_frame::server_error(&error),
    };
    // Only the artist's own album.
    let album: Value = match ui.api().get(&format!("/api/v1/album/{album_id}")).await {
        Ok(album) => album,
        Err(ApiCallError::NotFound) => return StatusCode::NOT_FOUND.into_response(),
        Err(error) => return page_frame::server_error(&error),
    };
    if album["artistId"].as_i64() != Some(i64::from(artist.id)) {
        return StatusCode::NOT_FOUND.into_response();
    }
    let body = json!({"albumIds": [album_id], "monitored": form.monitored == "true"});
    let sent = ui
        .api()
        .send(
            Method::PUT,
            "/api/v1/album/monitor",
            Some(&body),
            Some(&client),
        )
        .await;
    back_to_albums(&ui, &mbid, sent, form.albums.as_deref())
}

/// `POST /music/{mbid}/refresh`: `RefreshArtist` for this artist.
pub async fn refresh(
    State(ui): State<UiState>,
    Extension(client): Extension<ClientInfo>,
    Path(mbid): Path<String>,
) -> Response {
    let artist = match artist_by_mbid(&ui, &mbid).await {
        Ok(Some((artist, _))) => artist,
        Ok(None) => return StatusCode::NOT_FOUND.into_response(),
        Err(error) => return page_frame::server_error(&error),
    };
    let body = json!({"name": command_names::REFRESH_ARTIST, "artistId": artist.id});
    let sent = ui
        .api()
        .send(Method::POST, "/api/v1/command", Some(&body), Some(&client))
        .await;
    back(&ui, &mbid, sent, command_names::REFRESH_ARTIST)
}

/// `POST /music/{mbid}/search`: Lidarr's Search Monitored, an
/// `ArtistSearch` for the artist's monitored albums.
pub async fn search(
    State(ui): State<UiState>,
    Extension(client): Extension<ClientInfo>,
    Path(mbid): Path<String>,
) -> Response {
    let artist = match artist_by_mbid(&ui, &mbid).await {
        Ok(Some((artist, _))) => artist,
        Ok(None) => return StatusCode::NOT_FOUND.into_response(),
        Err(error) => return page_frame::server_error(&error),
    };
    let body = json!({"name": command_names::ARTIST_SEARCH, "artistId": artist.id});
    let sent = ui
        .api()
        .send(Method::POST, "/api/v1/command", Some(&body), Some(&client))
        .await;
    back(&ui, &mbid, sent, command_names::ARTIST_SEARCH)
}

// ---- An album ----

#[derive(Template)]
#[template(path = "music_album.html")]
struct AlbumDetailsPage {
    frame: PageFrame,
    title: String,
    disambiguation: String,
    here: String,
    artist_name: String,
    artist_link: String,
    cover: Option<String>,
    facts: Vec<String>,
    monitored: bool,
    any_release_ok: bool,
    musicbrainz_link: String,
    notice: Option<&'static str>,
    releases: Vec<ReleaseRow>,
    media: Vec<MediumRows>,
    files: Vec<AlbumFileRow>,
    /// Manual Import, opened on the artist's folder.
    import_link: String,
    /// A local album (D198): a badge, no MusicBrainz link, no searches.
    local: bool,
}

struct ReleaseRow {
    id: i64,
    label: String,
    monitored: bool,
}

struct MediumRows {
    heading: String,
    tracks: Vec<TrackRow>,
}

struct TrackRow {
    number: String,
    title: String,
    duration: String,
    /// 0 without a file.
    track_file_id: i64,
    /// The file's quality; empty without one.
    quality: String,
}

/// One of the album's track files, as the page lists them.
struct AlbumFileRow {
    id: i64,
    path: String,
    quality: String,
    size: String,
}

/// `m:ss`, or `h:mm:ss` from an hour.
fn duration(milliseconds: i64) -> String {
    let seconds = milliseconds.max(0) / 1000;
    let (hours, minutes, seconds) = (seconds / 3600, seconds / 60 % 60, seconds % 60);
    if hours > 0 {
        format!("{hours}:{minutes:02}:{seconds:02}")
    } else {
        format!("{minutes}:{seconds:02}")
    }
}

/// A release as the album page offers it: title, format, tracks, where
/// and by whom.
fn release_label(release: &Value) -> String {
    let mut parts = vec![release["title"].as_str().unwrap_or_default().to_owned()];
    let mut details = Vec::new();
    for field in ["format", "disambiguation"] {
        if let Some(text) = release[field].as_str().filter(|text| !text.is_empty()) {
            details.push(text.to_owned());
        }
    }
    details.push(format!(
        "{} tracks",
        release["trackCount"].as_i64().unwrap_or(0)
    ));
    for field in ["country", "label"] {
        let joined = release[field]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .collect::<Vec<_>>()
            .join(", ");
        if !joined.is_empty() {
            details.push(joined);
        }
    }
    parts.push(format!("({})", details.join(", ")));
    parts.join(" ")
}

/// Tracks by medium, headed `Disc 1 (CD)` from the release's media.
fn medium_rows(media: &Value, tracks: &[Value]) -> Vec<MediumRows> {
    let mut numbers: Vec<i64> = tracks
        .iter()
        .filter_map(|track| track["mediumNumber"].as_i64())
        .collect();
    numbers.dedup();
    numbers
        .into_iter()
        .map(|number| {
            let medium = media
                .as_array()
                .into_iter()
                .flatten()
                .find(|medium| medium["mediumNumber"].as_i64() == Some(number));
            let format = medium
                .and_then(|medium| medium["mediumFormat"].as_str())
                .unwrap_or_default();
            let name = medium
                .and_then(|medium| medium["mediumName"].as_str())
                .unwrap_or_default();
            let mut heading = format!("Disc {number}");
            if !format.is_empty() {
                heading.push_str(&format!(" ({format})"));
            }
            if !name.is_empty() {
                heading.push_str(&format!(": {name}"));
            }
            MediumRows {
                heading,
                tracks: tracks
                    .iter()
                    .filter(|track| track["mediumNumber"].as_i64() == Some(number))
                    .map(|track| TrackRow {
                        number: track["trackNumber"].as_str().unwrap_or_default().to_owned(),
                        title: track["title"].as_str().unwrap_or_default().to_owned(),
                        duration: duration(track["duration"].as_i64().unwrap_or(0)),
                        track_file_id: track["trackFileId"].as_i64().unwrap_or(0),
                        quality: String::new(),
                    })
                    .collect(),
            }
        })
        .collect()
}

/// The library album with this MusicBrainz id, with its artist.
pub(crate) async fn album_by_mbid(ui: &UiState, mbid: &str) -> Result<Option<Value>, ApiCallError> {
    let path = format!(
        "/api/v1/album?foreignAlbumId={}",
        ui_access::percent_encode(mbid)
    );
    let found: Vec<Value> = ui.api().get(&path).await?;
    let Some(id) = found.first().and_then(|album| album["id"].as_i64()) else {
        return Ok(None);
    };
    match ui.api().get(&format!("/api/v1/album/{id}")).await {
        Ok(album) => Ok(Some(album)),
        Err(ApiCallError::NotFound) => Ok(None),
        Err(error) => Err(error),
    }
}

fn album_notice(key: Option<&str>) -> Option<&'static str> {
    match key? {
        "monitor" => Some("Monitoring changed."),
        "release" => Some("Release saved."),
        "added" => Some("Album added."),
        command_names::ALBUM_SEARCH => Some("Search queued."),
        "grabbed" => Some("Release grabbed; it shows in the queue."),
        "fileDeleted" => Some("Track file deleted."),
        _ => None,
    }
}

/// `GET /music/album/{mbid}`: the album, its releases and the monitored
/// release's tracks.
pub async fn album(
    State(ui): State<UiState>,
    Extension(viewer): Extension<Viewer>,
    Path(mbid): Path<String>,
    Query(query): Query<DetailsQuery>,
) -> Response {
    let not_found = |ui: &UiState, viewer: &Viewer| {
        crate::ui::other_pages::not_found_page(ui, viewer, &format!("/music/album/{mbid}"))
    };
    let album = match album_by_mbid(&ui, &mbid).await {
        Ok(Some(album)) => album,
        Ok(None) => return not_found(&ui, &viewer),
        Err(error) => return page_frame::server_error(&error),
    };
    let id = album["id"].as_i64().unwrap_or(0);
    let tracks: Vec<Value> = match ui.api().get(&format!("/api/v1/track?albumId={id}")).await {
        Ok(tracks) => tracks,
        Err(error) => return page_frame::server_error(&error),
    };
    let title = album["title"].as_str().unwrap_or_default().to_owned();
    let artist = &album["artist"];
    let mut facts = vec![album["albumType"].as_str().unwrap_or_default().to_owned()];
    facts.extend(
        album["secondaryTypes"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .map(str::to_owned),
    );
    if let Some(date) = album["releaseDate"]
        .as_str()
        .and_then(|date| date.get(..10))
    {
        facts.push(date.to_owned());
    }
    let length = album["duration"].as_i64().unwrap_or(0);
    if length > 0 {
        facts.push(duration(length));
    }
    let empty = Vec::new();
    let releases = album["releases"].as_array().unwrap_or(&empty);
    let files: Vec<Value> = match ui
        .api()
        .get(&format!("/api/v1/trackfile?albumId={id}"))
        .await
    {
        Ok(files) => files,
        Err(error) => return page_frame::server_error(&error),
    };
    let quality_of = |file: &Value| {
        file["quality"]["quality"]["name"]
            .as_str()
            .unwrap_or("Unknown")
            .to_owned()
    };
    let mut media = medium_rows(&album["media"], &tracks);
    for track in media.iter_mut().flat_map(|medium| medium.tracks.iter_mut()) {
        if let Some(file) = files.iter().find(|file| {
            track.track_file_id > 0 && file["id"].as_i64() == Some(track.track_file_id)
        }) {
            track.quality = quality_of(file);
        }
    }
    let artist_path = artist["path"].as_str().unwrap_or_default();
    let page = AlbumDetailsPage {
        frame: PageFrame::new(&ui, &viewer, &title, "/music"),
        disambiguation: album["disambiguation"]
            .as_str()
            .unwrap_or_default()
            .to_owned(),
        here: format!("{}/music/album/{mbid}", ui.url_base),
        artist_name: artist["artistName"].as_str().unwrap_or_default().to_owned(),
        artist_link: format!(
            "{}/music/{}",
            ui.url_base,
            artist["foreignArtistId"].as_str().unwrap_or_default()
        ),
        cover: album["images"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|image| image["coverType"] == "cover")
            .and_then(|image| image["url"].as_str())
            .map(str::to_owned),
        facts,
        monitored: album["monitored"].as_bool().unwrap_or(false),
        any_release_ok: album["anyReleaseOk"].as_bool().unwrap_or(false),
        musicbrainz_link: format!("https://musicbrainz.org/release-group/{mbid}"),
        notice: album_notice(query.notice.as_deref()),
        releases: releases
            .iter()
            .map(|release| ReleaseRow {
                id: release["id"].as_i64().unwrap_or(0),
                label: release_label(release),
                monitored: release["monitored"].as_bool().unwrap_or(false),
            })
            .collect(),
        media,
        files: files
            .iter()
            .map(|file| AlbumFileRow {
                id: file["id"].as_i64().unwrap_or(0),
                path: file["path"].as_str().unwrap_or_default().to_owned(),
                quality: quality_of(file),
                size: crate::ui::format::format_bytes(file["size"].as_i64().unwrap_or(0)),
            })
            .collect(),
        import_link: format!(
            "{}/music/import?folder={}",
            ui.url_base,
            ui_access::percent_encode(artist_path)
        ),
        local: music::is_local_id(album["foreignAlbumId"].as_str().unwrap_or_default()),
        title,
    };
    page_frame::render(&page, StatusCode::OK)
}

fn back_to_album(
    ui: &UiState,
    mbid: &str,
    sent: Result<Value, ApiCallError>,
    notice: &str,
) -> Response {
    match sent {
        Ok(_) => Redirect::to(&format!(
            "{}/music/album/{mbid}?notice={notice}",
            ui.url_base
        ))
        .into_response(),
        Err(ApiCallError::NotFound) => StatusCode::NOT_FOUND.into_response(),
        Err(error) => (StatusCode::BAD_REQUEST, error.summary()).into_response(),
    }
}

/// `POST /music/album/{mbid}/monitor`: flips the album's monitoring.
pub async fn monitor_album_page(
    State(ui): State<UiState>,
    Extension(client): Extension<ClientInfo>,
    Path(mbid): Path<String>,
) -> Response {
    let album = match album_by_mbid(&ui, &mbid).await {
        Ok(Some(album)) => album,
        Ok(None) => return StatusCode::NOT_FOUND.into_response(),
        Err(error) => return page_frame::server_error(&error),
    };
    let body = json!({
        "albumIds": [album["id"]],
        "monitored": !album["monitored"].as_bool().unwrap_or(false),
    });
    let sent = ui
        .api()
        .send(
            Method::PUT,
            "/api/v1/album/monitor",
            Some(&body),
            Some(&client),
        )
        .await;
    back_to_album(&ui, &mbid, sent, "monitor")
}

/// `POST /music/album/{mbid}/search`: an `AlbumSearch` for the album.
pub async fn search_album(
    State(ui): State<UiState>,
    Extension(client): Extension<ClientInfo>,
    Path(mbid): Path<String>,
) -> Response {
    let album = match album_by_mbid(&ui, &mbid).await {
        Ok(Some(album)) => album,
        Ok(None) => return StatusCode::NOT_FOUND.into_response(),
        Err(error) => return page_frame::server_error(&error),
    };
    let body = json!({"name": command_names::ALBUM_SEARCH, "albumIds": [album["id"]]});
    let sent = ui
        .api()
        .send(Method::POST, "/api/v1/command", Some(&body), Some(&client))
        .await;
    back_to_album(&ui, &mbid, sent, command_names::ALBUM_SEARCH)
}

/// `POST /music/album/{mbid}/file/{file_id}/delete`: deletes one of the
/// album's track files (`DELETE /api/v1/trackfile/{id}`); another
/// album's file is a 404.
pub async fn delete_track_file(
    State(ui): State<UiState>,
    Extension(client): Extension<ClientInfo>,
    Path((mbid, file_id)): Path<(String, i64)>,
) -> Response {
    let album = match album_by_mbid(&ui, &mbid).await {
        Ok(Some(album)) => album,
        Ok(None) => return StatusCode::NOT_FOUND.into_response(),
        Err(error) => return page_frame::server_error(&error),
    };
    let file: Value = match ui.api().get(&format!("/api/v1/trackfile/{file_id}")).await {
        Ok(file) => file,
        Err(ApiCallError::NotFound) => return StatusCode::NOT_FOUND.into_response(),
        Err(error) => return page_frame::server_error(&error),
    };
    if file["albumId"] != album["id"] {
        return StatusCode::NOT_FOUND.into_response();
    }
    let sent = ui
        .api()
        .send(
            Method::DELETE,
            &format!("/api/v1/trackfile/{file_id}"),
            None,
            Some(&client),
        )
        .await;
    back_to_album(&ui, &mbid, sent, "fileDeleted")
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReleaseForm {
    release_id: i64,
    any_release_ok: Option<String>,
}

/// `POST /music/album/{mbid}/release`: which release is monitored and
/// whether any release may be grabbed; `PUT /api/v1/album/{id}`.
pub async fn choose_release(
    State(ui): State<UiState>,
    Extension(client): Extension<ClientInfo>,
    Path(mbid): Path<String>,
    Form(form): Form<ReleaseForm>,
) -> Response {
    let mut album = match album_by_mbid(&ui, &mbid).await {
        Ok(Some(album)) => album,
        Ok(None) => return StatusCode::NOT_FOUND.into_response(),
        Err(error) => return page_frame::server_error(&error),
    };
    let id = album["id"].as_i64().unwrap_or(0);
    for release in album["releases"].as_array_mut().into_iter().flatten() {
        let chosen = release["id"].as_i64() == Some(form.release_id);
        release["monitored"] = json!(chosen);
    }
    album["anyReleaseOk"] = json!(form.any_release_ok.is_some());
    let sent = ui
        .api()
        .send(
            Method::PUT,
            &format!("/api/v1/album/{id}"),
            Some(&album),
            Some(&client),
        )
        .await;
    back_to_album(&ui, &mbid, sent, "release")
}

// ---- Edit and delete ----

#[derive(Template)]
#[template(path = "music_artist_edit.html")]
struct ArtistEditPage {
    frame: PageFrame,
    name: String,
    action: String,
    cancel: String,
    error: Option<String>,
    monitored: bool,
    path: String,
    monitor_new: Vec<Choice>,
    qualities: Vec<Choice>,
    metadatas: Vec<Choice>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EditForm {
    monitored: Option<String>,
    monitor_new_items: String,
    quality_profile_id: i32,
    metadata_profile_id: i32,
    path: String,
}

async fn edit_page(
    ui: &UiState,
    viewer: &Viewer,
    mbid: &str,
    raw: &Value,
    error: Option<String>,
) -> Response {
    let (qualities, metadatas) = match (quality_profiles(ui).await, metadata_profiles(ui).await) {
        (Ok(qualities), Ok(metadatas)) => (qualities, metadatas),
        (Err(error), _) | (_, Err(error)) => return page_frame::server_error(&error),
    };
    let status = if error.is_some() {
        StatusCode::BAD_REQUEST
    } else {
        StatusCode::OK
    };
    let name = raw["artistName"].as_str().unwrap_or_default().to_owned();
    let id = |field: &str| {
        raw[field]
            .as_i64()
            .and_then(|id| i32::try_from(id).ok())
            .unwrap_or(0)
    };
    let page = ArtistEditPage {
        frame: PageFrame::new(ui, viewer, &format!("Edit {name}"), "/music"),
        action: format!("{}/music/{mbid}/edit", ui.url_base),
        cancel: format!("{}/music/{mbid}", ui.url_base),
        error,
        monitored: raw["monitored"].as_bool().unwrap_or(false),
        path: raw["path"].as_str().unwrap_or_default().to_owned(),
        monitor_new: series_edit_page::choices(
            MONITOR_NEW,
            raw["monitorNewItems"].as_str().unwrap_or("all"),
        ),
        qualities: series_edit_page::profile_choices(qualities, id("qualityProfileId")),
        metadatas: series_edit_page::profile_choices(metadatas, id("metadataProfileId")),
        name,
    };
    page_frame::render(&page, status)
}

pub async fn show_edit(
    State(ui): State<UiState>,
    Extension(viewer): Extension<Viewer>,
    Path(mbid): Path<String>,
) -> Response {
    match artist_by_mbid(&ui, &mbid).await {
        Ok(Some((_, raw))) => edit_page(&ui, &viewer, &mbid, &raw, None).await,
        Ok(None) => crate::ui::other_pages::not_found_page(&ui, &viewer, &format!("/music/{mbid}")),
        Err(error) => page_frame::server_error(&error),
    }
}

/// `POST /music/{mbid}/edit`: `PUT /api/v1/artist/{id}`, its validation
/// shown on the form.
pub async fn save_edit(
    State(ui): State<UiState>,
    Extension(viewer): Extension<Viewer>,
    Extension(client): Extension<ClientInfo>,
    Path(mbid): Path<String>,
    Form(form): Form<EditForm>,
) -> Response {
    let (artist, mut raw) = match artist_by_mbid(&ui, &mbid).await {
        Ok(Some(found)) => found,
        Ok(None) => return StatusCode::NOT_FOUND.into_response(),
        Err(error) => return page_frame::server_error(&error),
    };
    raw["monitored"] = json!(form.monitored.is_some());
    raw["monitorNewItems"] = json!(form.monitor_new_items);
    raw["qualityProfileId"] = json!(form.quality_profile_id);
    raw["metadataProfileId"] = json!(form.metadata_profile_id);
    raw["path"] = json!(form.path.trim());
    let sent = ui
        .api()
        .send(
            Method::PUT,
            &format!("/api/v1/artist/{}", artist.id),
            Some(&raw),
            Some(&client),
        )
        .await;
    match sent {
        Ok(_) => {
            Redirect::to(&format!("{}/music/{mbid}?notice=saved", ui.url_base)).into_response()
        }
        Err(error @ (ApiCallError::Validation(_) | ApiCallError::Refused { .. })) => {
            edit_page(&ui, &viewer, &mbid, &raw, Some(error.summary())).await
        }
        Err(error) => page_frame::server_error(&error),
    }
}

#[derive(Template)]
#[template(path = "music_artist_delete.html")]
struct ArtistDeletePage {
    frame: PageFrame,
    name: String,
    path: String,
    action: String,
    cancel: String,
}

pub async fn show_delete(
    State(ui): State<UiState>,
    Extension(viewer): Extension<Viewer>,
    Path(mbid): Path<String>,
) -> Response {
    let (artist, raw) = match artist_by_mbid(&ui, &mbid).await {
        Ok(Some(found)) => found,
        Ok(None) => {
            return crate::ui::other_pages::not_found_page(&ui, &viewer, &format!("/music/{mbid}"));
        }
        Err(error) => return page_frame::server_error(&error),
    };
    let page = ArtistDeletePage {
        frame: PageFrame::new(
            &ui,
            &viewer,
            &format!("Delete {}", artist.artist_name),
            "/music",
        ),
        action: format!("{}/music/{mbid}/delete", ui.url_base),
        cancel: format!("{}/music/{mbid}", ui.url_base),
        path: raw["path"].as_str().unwrap_or_default().to_owned(),
        name: artist.artist_name,
    };
    page_frame::render(&page, StatusCode::OK)
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DeleteForm {
    delete_files: Option<String>,
    add_import_list_exclusion: Option<String>,
}

/// `POST /music/{mbid}/delete`: `DELETE /api/v1/artist/{id}`, then the
/// index.
pub async fn delete(
    State(ui): State<UiState>,
    Extension(client): Extension<ClientInfo>,
    Path(mbid): Path<String>,
    Form(form): Form<DeleteForm>,
) -> Response {
    let artist = match artist_by_mbid(&ui, &mbid).await {
        Ok(Some((artist, _))) => artist,
        Ok(None) => return StatusCode::NOT_FOUND.into_response(),
        Err(error) => return page_frame::server_error(&error),
    };
    let path = format!(
        "/api/v1/artist/{}?deleteFiles={}&addImportListExclusion={}",
        artist.id,
        form.delete_files.is_some(),
        form.add_import_list_exclusion.is_some()
    );
    match ui
        .api()
        .send(Method::DELETE, &path, None, Some(&client))
        .await
    {
        Ok(_) | Err(ApiCallError::NotFound) => {
            Redirect::to(&format!("{}/music", ui.url_base)).into_response()
        }
        Err(error) => (StatusCode::BAD_REQUEST, error.summary()).into_response(),
    }
}

// ---- Add New ----

#[derive(Template)]
#[template(path = "add_artist.html")]
struct AddArtistPage {
    frame: PageFrame,
    action: String,
    album_action: String,
    albums: Vec<AlbumLookupRow>,
    settings: String,
    term: String,
    message: Option<String>,
    results: Vec<LookupRow>,
    root_folders: Vec<Choice>,
    monitor: Vec<Choice>,
    monitor_new: Vec<Choice>,
    qualities: Vec<Choice>,
    metadatas: Vec<Choice>,
}

struct LookupRow {
    foreign_artist_id: String,
    name: String,
    disambiguation: String,
    artist_type: String,
    genres: String,
    existing: Option<String>,
    error: Option<String>,
}

/// An album found by Add New's search (Lidarr's add album modal's
/// source): its artist's library choices when the library has the
/// artist, as the add sends them.
struct AlbumLookupRow {
    foreign_album_id: String,
    title: String,
    artist_name: String,
    foreign_artist_id: String,
    album_type: String,
    year: String,
    existing: Option<String>,
    /// The library artist's path and profiles; `None` for a new artist,
    /// whose choices the form asks for.
    library_artist: Option<(String, i64, i64)>,
    error: Option<String>,
}

/// The albums `GET /api/v1/album/lookup` finds for `term`.
fn album_rows(
    base: &str,
    found: &[Value],
    failed: Option<&(String, String)>,
) -> Vec<AlbumLookupRow> {
    found
        .iter()
        .map(|album| {
            let artist = &album["artist"];
            let text = |value: &Value| value.as_str().unwrap_or_default().to_owned();
            let foreign_album_id = text(&album["foreignAlbumId"]);
            AlbumLookupRow {
                existing: (album["id"].as_i64().unwrap_or(0) > 0)
                    .then(|| format!("{base}/music/album/{foreign_album_id}")),
                error: failed
                    .filter(|(id, _)| *id == foreign_album_id)
                    .map(|(_, error)| error.clone()),
                title: text(&album["title"]),
                artist_name: text(&artist["artistName"]),
                foreign_artist_id: text(&artist["foreignArtistId"]),
                album_type: text(&album["albumType"]),
                year: album["releaseDate"]
                    .as_str()
                    .and_then(|date| date.get(..4))
                    .unwrap_or_default()
                    .to_owned(),
                library_artist: (artist["id"].as_i64().unwrap_or(0) > 0).then(|| {
                    (
                        text(&artist["path"]),
                        artist["qualityProfileId"].as_i64().unwrap_or(0),
                        artist["metadataProfileId"].as_i64().unwrap_or(0),
                    )
                }),
                foreign_album_id,
            }
        })
        .collect()
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AddAlbumForm {
    term: String,
    foreign_album_id: String,
    foreign_artist_id: String,
    artist_name: String,
    /// A library artist's path; empty for a new artist.
    #[serde(default)]
    path: String,
    #[serde(default)]
    root_folder_path: String,
    #[serde(default)]
    monitor: String,
    #[serde(default)]
    monitor_new_items: String,
    quality_profile_id: i32,
    metadata_profile_id: i32,
    monitored: Option<String>,
    /// Lidarr's "Start search for new album".
    search: Option<String>,
}

/// `POST /music/add/album`: `POST /api/v1/album` with the album's
/// artist (the library's, or a new one with the form's choices), then
/// the album's page.
pub async fn add_album(
    State(ui): State<UiState>,
    Extension(viewer): Extension<Viewer>,
    Extension(client): Extension<ClientInfo>,
    Form(form): Form<AddAlbumForm>,
) -> Response {
    let artist = if form.path.trim().is_empty() {
        json!({
            "artistName": form.artist_name,
            "foreignArtistId": form.foreign_artist_id,
            "rootFolderPath": form.root_folder_path,
            "qualityProfileId": form.quality_profile_id,
            "metadataProfileId": form.metadata_profile_id,
            "monitored": form.monitor != "none",
            "monitorNewItems": form.monitor_new_items,
            "addOptions": {"monitor": form.monitor, "searchForMissingAlbums": false},
        })
    } else {
        json!({
            "artistName": form.artist_name,
            "foreignArtistId": form.foreign_artist_id,
            "path": form.path,
            "qualityProfileId": form.quality_profile_id,
            "metadataProfileId": form.metadata_profile_id,
        })
    };
    let body = json!({
        "foreignAlbumId": form.foreign_album_id,
        "monitored": form.monitored.is_some(),
        "anyReleaseOk": true,
        "addOptions": {"searchForNewAlbum": form.search.is_some()},
        "artist": artist,
    });
    match ui
        .api()
        .send(Method::POST, "/api/v1/album", Some(&body), Some(&client))
        .await
    {
        Ok(created) => {
            let mbid = created["foreignAlbumId"].as_str().unwrap_or_default();
            Redirect::to(&format!("{}/music/album/{mbid}?notice=added", ui.url_base))
                .into_response()
        }
        Err(error @ (ApiCallError::Validation(_) | ApiCallError::Refused { .. })) => {
            add_page(
                &ui,
                &viewer,
                &form.term,
                Some((form.foreign_album_id, error.summary())),
            )
            .await
        }
        Err(error) => page_frame::server_error(&error),
    }
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct MusicRootFolder {
    id: i32,
    name: String,
    path: String,
    #[serde(default)]
    default_metadata_profile_id: i32,
    #[serde(default)]
    default_quality_profile_id: i32,
    #[serde(default)]
    default_monitor_option: String,
    #[serde(default)]
    default_new_item_monitor_option: String,
    #[serde(default)]
    accessible: bool,
    #[serde(default)]
    free_space: Option<i64>,
}

#[derive(Debug, Deserialize)]
pub struct AddQuery {
    term: Option<String>,
}

pub async fn show_add(
    State(ui): State<UiState>,
    Extension(viewer): Extension<Viewer>,
    Query(query): Query<AddQuery>,
) -> Response {
    let term = query.term.unwrap_or_default().trim().to_owned();
    add_page(&ui, &viewer, &term, None).await
}

async fn add_page(
    ui: &UiState,
    viewer: &Viewer,
    term: &str,
    failed: Option<(String, String)>,
) -> Response {
    let api = ui.api();
    let mut message = None;
    let mut results = Vec::new();
    if !term.is_empty() {
        let path = format!(
            "/api/v1/artist/lookup?term={}",
            ui_access::percent_encode(term)
        );
        match api.get::<Vec<ArtistSummary>>(&path).await {
            Ok(found) => {
                for result in found {
                    let error = failed
                        .as_ref()
                        .filter(|(id, _)| *id == result.foreign_artist_id)
                        .map(|(_, error)| error.clone());
                    results.push(LookupRow {
                        existing: (result.id > 0)
                            .then(|| format!("{}/music/{}", ui.url_base, result.foreign_artist_id)),
                        genres: result
                            .genres
                            .iter()
                            .take(5)
                            .cloned()
                            .collect::<Vec<_>>()
                            .join(", "),
                        artist_type: result.artist_type.unwrap_or_default(),
                        disambiguation: result.disambiguation,
                        foreign_artist_id: result.foreign_artist_id,
                        name: result.artist_name,
                        error,
                    });
                }
            }
            Err(error) => message = Some(error.summary()),
        }
    }
    // Albums too (Lidarr's search finds both).
    let mut albums = Vec::new();
    if !term.is_empty() {
        let path = format!(
            "/api/v1/album/lookup?term={}",
            ui_access::percent_encode(term)
        );
        match api.get::<Vec<Value>>(&path).await {
            Ok(found) => albums = album_rows(&ui.url_base, &found, failed.as_ref()),
            Err(error) => message = message.or_else(|| Some(error.summary())),
        }
        if message.is_none() && results.is_empty() && albums.is_empty() {
            message = Some(format!("No results for \u{201c}{term}\u{201d}."));
        }
    }
    // An error for an artist or album shown as already added (it was,
    // meanwhile) goes above the results.
    if let Some((_, error)) = &failed
        && !results
            .iter()
            .any(|row| row.error.is_some() && row.existing.is_none())
        && !albums
            .iter()
            .any(|row| row.error.is_some() && row.existing.is_none())
    {
        message = Some(error.clone());
    }
    let roots: Vec<MusicRootFolder> = match api.get("/api/v1/rootfolder").await {
        Ok(roots) => roots,
        Err(error) => return page_frame::server_error(&error),
    };
    let (qualities, metadatas) = match (quality_profiles(ui).await, metadata_profiles(ui).await) {
        (Ok(qualities), Ok(metadatas)) => (qualities, metadatas),
        (Err(error), _) | (_, Err(error)) => return page_frame::server_error(&error),
    };
    // The form starts on the first root folder's add defaults, as
    // Lidarr's add form does.
    let first = roots.first();
    let page = AddArtistPage {
        frame: PageFrame::new(ui, viewer, "Add New Artist", "/music/add"),
        action: format!("{}/music/add", ui.url_base),
        album_action: format!("{}/music/add/album", ui.url_base),
        albums,
        settings: format!("{}/settings/music", ui.url_base),
        term: term.to_owned(),
        message,
        results,
        monitor: series_edit_page::choices(
            MONITOR,
            first.map_or("all", |root| root.default_monitor_option.as_str()),
        ),
        monitor_new: series_edit_page::choices(
            MONITOR_NEW,
            first.map_or("all", |root| root.default_new_item_monitor_option.as_str()),
        ),
        qualities: series_edit_page::profile_choices(
            qualities,
            first.map_or(0, |root| root.default_quality_profile_id),
        ),
        metadatas: series_edit_page::profile_choices(
            metadatas,
            first.map_or(0, |root| root.default_metadata_profile_id),
        ),
        root_folders: roots
            .into_iter()
            .enumerate()
            .map(|(index, root)| Choice {
                selected: index == 0,
                label: format!("{} ({})", root.name, root.path),
                value: root.path,
            })
            .collect(),
    };
    let status = if failed.is_some() {
        StatusCode::BAD_REQUEST
    } else {
        StatusCode::OK
    };
    page_frame::render(&page, status)
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AddForm {
    term: String,
    foreign_artist_id: String,
    artist_name: String,
    #[serde(default)]
    root_folder_path: String,
    monitor: String,
    monitor_new_items: String,
    quality_profile_id: i32,
    metadata_profile_id: i32,
    /// Lidarr's "Start search for missing albums".
    search: Option<String>,
}

/// `POST /music/add`: `POST /api/v1/artist`, then the artist's page.
pub async fn add(
    State(ui): State<UiState>,
    Extension(viewer): Extension<Viewer>,
    Extension(client): Extension<ClientInfo>,
    Form(form): Form<AddForm>,
) -> Response {
    let body = json!({
        "artistName": form.artist_name,
        "foreignArtistId": form.foreign_artist_id,
        "rootFolderPath": form.root_folder_path,
        "qualityProfileId": form.quality_profile_id,
        "metadataProfileId": form.metadata_profile_id,
        "monitored": form.monitor != "none",
        "monitorNewItems": form.monitor_new_items,
        "addOptions": {
            "monitor": form.monitor,
            "searchForMissingAlbums": form.search.is_some(),
        },
    });
    let sent = ui
        .api()
        .send(Method::POST, "/api/v1/artist", Some(&body), Some(&client))
        .await;
    match sent {
        Ok(created) => {
            let mbid = created["foreignArtistId"].as_str().unwrap_or_default();
            Redirect::to(&format!("{}/music/{mbid}?notice=added", ui.url_base)).into_response()
        }
        Err(error @ (ApiCallError::Validation(_) | ApiCallError::Refused { .. })) => {
            add_page(
                &ui,
                &viewer,
                &form.term,
                Some((form.foreign_artist_id, error.summary())),
            )
            .await
        }
        Err(error) => page_frame::server_error(&error),
    }
}

// ---- Settings > Music ----

#[derive(Template)]
#[template(path = "settings_music.html")]
struct MusicSettingsPage {
    frame: PageFrame,
    action: String,
    notice: Option<&'static str>,
    error: Option<String>,
    form: FolderForm,
    folders: Vec<FolderRow>,
    monitor: Vec<Choice>,
    monitor_new: Vec<Choice>,
    qualities: Vec<Choice>,
    metadatas: Vec<Choice>,
    quality_names: Vec<String>,
    metadata_names: Vec<String>,
    /// Lidarr's metadata provider settings: whether and how tags are
    /// written into audio files (D181).
    write_tags: Vec<Choice>,
    embed_cover_art: bool,
    scrub_audio_tags: bool,
}

/// Lidarr's `writeAudioTagOptions`, in its order.
const WRITE_AUDIO_TAGS: &[(&str, &str)] = &[
    ("sync", "All files; keep in sync with MusicBrainz"),
    ("allFiles", "All files; initial import only"),
    ("newFiles", "For new downloads only"),
    ("no", "Never"),
];

struct FolderRow {
    id: i32,
    name: String,
    path: String,
    accessible: bool,
    free_space: String,
    quality_profile: String,
    metadata_profile: String,
    monitor: &'static str,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FolderForm {
    #[serde(default)]
    name: String,
    #[serde(default)]
    path: String,
    #[serde(default)]
    default_quality_profile_id: i32,
    #[serde(default)]
    default_metadata_profile_id: i32,
    #[serde(default)]
    default_monitor_option: String,
    #[serde(default)]
    default_new_item_monitor_option: String,
}

#[derive(Debug, Deserialize)]
pub struct SettingsQuery {
    notice: Option<String>,
}

fn label(options: &[(&str, &'static str)], value: &str) -> &'static str {
    options
        .iter()
        .find(|(key, _)| *key == value)
        .map_or("", |(_, label)| label)
}

pub async fn settings(
    State(ui): State<UiState>,
    Extension(viewer): Extension<Viewer>,
    Query(query): Query<SettingsQuery>,
) -> Response {
    let notice = match query.notice.as_deref() {
        Some("added") => Some("Root folder added."),
        Some("deleted") => Some("Root folder removed."),
        Some("tags") => Some("Audio tag settings saved."),
        _ => None,
    };
    settings_page(&ui, &viewer, notice, None, FolderForm::default()).await
}

async fn settings_page(
    ui: &UiState,
    viewer: &Viewer,
    notice: Option<&'static str>,
    error: Option<String>,
    form: FolderForm,
) -> Response {
    let folders: Vec<MusicRootFolder> = match ui.api().get("/api/v1/rootfolder").await {
        Ok(folders) => folders,
        Err(error) => return page_frame::server_error(&error),
    };
    let (qualities, metadatas) = match (quality_profiles(ui).await, metadata_profiles(ui).await) {
        (Ok(qualities), Ok(metadatas)) => (qualities, metadatas),
        (Err(error), _) | (_, Err(error)) => return page_frame::server_error(&error),
    };
    let tags: Value = match ui.api().get("/api/v1/config/metadataprovider").await {
        Ok(tags) => tags,
        Err(error) => return page_frame::server_error(&error),
    };
    let status = if error.is_some() {
        StatusCode::BAD_REQUEST
    } else {
        StatusCode::OK
    };
    let rows = folders
        .into_iter()
        .map(|folder| FolderRow {
            id: folder.id,
            accessible: folder.accessible,
            free_space: folder
                .free_space
                .map(crate::ui::format::format_bytes)
                .unwrap_or_default(),
            quality_profile: profile_name(&qualities, folder.default_quality_profile_id),
            metadata_profile: profile_name(&metadatas, folder.default_metadata_profile_id),
            monitor: label(MONITOR, &folder.default_monitor_option),
            name: folder.name,
            path: folder.path,
        })
        .collect();
    let page = MusicSettingsPage {
        frame: PageFrame::new(ui, viewer, "Music", "/settings/music"),
        action: format!("{}/settings/music/rootfolder", ui.url_base),
        notice,
        error,
        folders: rows,
        monitor: series_edit_page::choices(
            MONITOR,
            if form.default_monitor_option.is_empty() {
                "all"
            } else {
                &form.default_monitor_option
            },
        ),
        monitor_new: series_edit_page::choices(
            MONITOR_NEW,
            if form.default_new_item_monitor_option.is_empty() {
                "all"
            } else {
                &form.default_new_item_monitor_option
            },
        ),
        quality_names: qualities
            .iter()
            .map(|profile| profile.name.clone())
            .collect(),
        metadata_names: metadatas
            .iter()
            .map(|profile| profile.name.clone())
            .collect(),
        qualities: series_edit_page::profile_choices(qualities, form.default_quality_profile_id),
        metadatas: series_edit_page::profile_choices(metadatas, form.default_metadata_profile_id),
        form,
        write_tags: series_edit_page::choices(
            WRITE_AUDIO_TAGS,
            tags["writeAudioTags"].as_str().unwrap_or("no"),
        ),
        embed_cover_art: tags["embedCoverArt"] == true,
        scrub_audio_tags: tags["scrubAudioTags"] == true,
    };
    page_frame::render(&page, status)
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TagsForm {
    write_audio_tags: String,
    /// Present only when ticked.
    #[serde(default)]
    embed_cover_art: Option<String>,
    #[serde(default)]
    scrub_audio_tags: Option<String>,
}

/// `POST /settings/music/tags`: the metadata provider settings' tag
/// choices through `PUT /api/v1/config/metadataprovider/{id}`, the rest
/// as they are (D181).
pub async fn save_tags(
    State(ui): State<UiState>,
    Extension(viewer): Extension<Viewer>,
    Extension(client): Extension<ClientInfo>,
    Form(form): Form<TagsForm>,
) -> Response {
    let mut body: Value = match ui.api().get("/api/v1/config/metadataprovider").await {
        Ok(body) => body,
        Err(error) => return page_frame::server_error(&error),
    };
    body["writeAudioTags"] = Value::from(form.write_audio_tags);
    body["embedCoverArt"] = Value::from(form.embed_cover_art.is_some());
    body["scrubAudioTags"] = Value::from(form.scrub_audio_tags.is_some());
    let path = format!(
        "/api/v1/config/metadataprovider/{}",
        body["id"].as_i64().unwrap_or(1)
    );
    match ui
        .api()
        .send(Method::PUT, &path, Some(&body), Some(&client))
        .await
    {
        Ok(_) => {
            Redirect::to(&format!("{}/settings/music?notice=tags", ui.url_base)).into_response()
        }
        Err(error @ (ApiCallError::Validation(_) | ApiCallError::Refused { .. })) => {
            settings_page(
                &ui,
                &viewer,
                None,
                Some(error.summary()),
                FolderForm::default(),
            )
            .await
        }
        Err(error) => page_frame::server_error(&error),
    }
}

/// `POST /settings/music/rootfolder`: `POST /api/v1/rootfolder`.
pub async fn add_root_folder(
    State(ui): State<UiState>,
    Extension(viewer): Extension<Viewer>,
    Extension(client): Extension<ClientInfo>,
    Form(form): Form<FolderForm>,
) -> Response {
    let body = json!({
        "name": form.name.trim(),
        "path": form.path.trim(),
        "defaultQualityProfileId": form.default_quality_profile_id,
        "defaultMetadataProfileId": form.default_metadata_profile_id,
        "defaultMonitorOption": form.default_monitor_option,
        "defaultNewItemMonitorOption": form.default_new_item_monitor_option,
        "defaultTags": [],
    });
    match ui
        .api()
        .send(
            Method::POST,
            "/api/v1/rootfolder",
            Some(&body),
            Some(&client),
        )
        .await
    {
        Ok(_) => {
            Redirect::to(&format!("{}/settings/music?notice=added", ui.url_base)).into_response()
        }
        Err(error @ (ApiCallError::Validation(_) | ApiCallError::Refused { .. })) => {
            settings_page(&ui, &viewer, None, Some(error.summary()), form).await
        }
        Err(error) => page_frame::server_error(&error),
    }
}

/// `POST /settings/music/rootfolder/{id}/delete`.
pub async fn delete_root_folder(
    State(ui): State<UiState>,
    Extension(viewer): Extension<Viewer>,
    Extension(client): Extension<ClientInfo>,
    Path(id): Path<i32>,
) -> Response {
    let path = format!("/api/v1/rootfolder/{id}");
    match ui
        .api()
        .send(Method::DELETE, &path, None, Some(&client))
        .await
    {
        Ok(_) => {
            Redirect::to(&format!("{}/settings/music?notice=deleted", ui.url_base)).into_response()
        }
        Err(error) => {
            settings_page(
                &ui,
                &viewer,
                None,
                Some(error.summary()),
                FolderForm::default(),
            )
            .await
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn albums_show_their_date() {
        assert_eq!(
            album_label(Some(
                &json!({"title": "Second", "releaseDate": "2005-06-01T00:00:00Z"})
            ))
            .to_string(),
            "Second (2005-06-01)"
        );
        assert_eq!(
            album_label(Some(&json!({"title": "Undated"}))).to_string(),
            "Undated"
        );
        assert_eq!(album_label(None).to_string(), "");
        assert_eq!(label(MONITOR, "latest"), "Latest Album");
    }

    #[test]
    fn durations_releases_and_media_read_as_lidarrs() {
        assert_eq!(duration(61_000), "1:01");
        assert_eq!(duration(3_725_000), "1:02:05");
        assert_eq!(
            release_label(
                &json!({"title": "Release", "format": "2xCD", "trackCount": 20,
                                  "country": ["GB"], "label": ["Made Up"]})
            ),
            "Release (2xCD, 20 tracks, GB, Made Up)"
        );
        let media = json!([{"mediumNumber": 1, "mediumFormat": "CD", "mediumName": ""},
                           {"mediumNumber": 2, "mediumFormat": "CD", "mediumName": "Bonus"}]);
        let tracks = [
            json!({"mediumNumber": 1, "trackNumber": "1", "title": "One", "duration": 1000}),
            json!({"mediumNumber": 2, "trackNumber": "1", "title": "Extra", "duration": 0}),
        ];
        let rows = medium_rows(&media, &tracks);
        assert_eq!(rows[0].heading, "Disc 1 (CD)");
        assert_eq!(rows[1].heading, "Disc 2 (CD): Bonus");
        assert_eq!(rows[1].tracks[0].title, "Extra");
    }

    #[test]
    fn albums_group_by_lidarrs_types_newest_first() {
        let albums = [
            json!({"id": 1, "title": "First", "albumType": "Album", "releaseDate": "2001-01-01T00:00:00Z"}),
            json!({"id": 2, "title": "Live", "albumType": "Album", "secondaryTypes": ["Live"],
                   "releaseDate": "2009-01-01T00:00:00Z", "statistics": {"totalTrackCount": 12}}),
            json!({"id": 3, "title": "Odd", "albumType": "Mixtape"}),
            json!({"id": 4, "title": "Lead", "albumType": "Single", "monitored": true}),
        ];
        let groups = album_groups("", &albums);
        let kinds: Vec<&str> = groups
            .iter()
            .map(|group| group.album_type.as_str())
            .collect();
        assert_eq!(kinds, ["Album", "Single", "Other"]);
        let titles: Vec<&str> = groups[0]
            .albums
            .iter()
            .map(|album| album.title.as_str())
            .collect();
        assert_eq!(titles, ["Live", "First"]);
        assert_eq!(groups[0].albums[0].secondary_types, "Live");
        assert_eq!(groups[0].albums[0].tracks, "0 / 12");
        assert_eq!(groups[0].albums[0].link, "/music/album/");
        assert!(
            groups[1].albums[0].monitored,
            "the monitored album shows so"
        );
    }

    #[test]
    fn the_albums_view_reads_its_choices() {
        assert_eq!(
            IndexView::named(Some("Albums")),
            IndexView::Albums,
            "any letter case"
        );
        assert_eq!(IndexView::named(None), IndexView::Artists, "the default");
        assert_eq!(
            IndexView::named(Some("posters")),
            IndexView::Artists,
            "an unknown view"
        );
        assert_eq!(
            album_filter(Some("LOCAL")).2,
            music::AlbumOrigin::Local,
            "any letter case"
        );
        assert_eq!(
            album_filter(Some("musicbrainz")).0,
            "MusicBrainz",
            "the label"
        );
        assert_eq!(album_filter(Some("other")).0, "All", "an unknown filter");
        assert_eq!(album_filter(None).1, "", "All has no key");
        assert_eq!(
            albums_link("/base", "local", "a b&c", true),
            "/base/music?view=albums&filter=local&q=a%20b%26c&page=",
            "the search is encoded"
        );
        assert_eq!(
            albums_link("", "", "", false),
            "/music?view=albums",
            "nothing chosen"
        );
        assert_eq!(
            album_progress(3, 12),
            ("3 / 12".to_owned(), 25, "partial"),
            "some tracks have files"
        );
        assert_eq!(
            album_progress(12, 12),
            ("12 / 12".to_owned(), 100, "complete"),
            "every track has a file"
        );
        assert_eq!(
            album_progress(1, 0).1,
            100,
            "a file without a counted track"
        );
    }

    #[test]
    fn the_artist_page_can_keep_albums_with_files() {
        assert!(!only_with_files(None), "all albums by default");
        assert!(only_with_files(Some("withfiles")), "any letter case");
        assert!(!only_with_files(Some("all")), "all albums");
        assert!(
            has_files(&json!({"statistics": {"trackFileCount": 2, "sizeOnDisk": 10}})),
            "tracks with files"
        );
        assert!(
            has_files(&json!({"statistics": {"trackFileCount": 0, "sizeOnDisk": 10}})),
            "a file of another release"
        );
        assert!(
            !has_files(&json!({"statistics": {"trackFileCount": 0, "sizeOnDisk": 0}})),
            "none"
        );
        assert!(!has_files(&json!({})), "no statistics");
    }
}
