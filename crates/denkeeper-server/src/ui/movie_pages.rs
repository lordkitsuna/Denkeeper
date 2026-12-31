//! The Movies pages (D98, D102): the index, a movie's details with its
//! monitoring, commands, file and extras (D152), edit and delete, Add New
//! from TMDB, and Settings > Movies (movie root folders, the movie quality
//! profiles).
//! Every change goes through Radarr's `/api/v3` in process (D30).

use askama::Template;
use axum::Extension;
use axum::Form;
use axum::extract::{Path, Query, State};
use axum::http::{Extensions, Method, StatusCode};
use axum::response::{IntoResponse, Redirect, Response};
use denkeeper_db::commands::command_names;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::api::movie_routes::MovieTitleChoice;
use crate::client_info::ClientInfo;
use crate::ui::api_client::ApiCallError;
use crate::ui::format::format_bytes;
use crate::ui::page_frame::{self, PageFrame};
use crate::ui::series_custom_filter;
use crate::ui::series_edit_page::{self, Choice};
use crate::ui::series_summary::{self, NamedItem};
use crate::ui::ui_access::{self, Viewer};
use crate::ui::ui_state::UiState;

/// Radarr's minimum availability options, in its order.
pub(crate) const AVAILABILITY: &[(&str, &str)] = &[
    ("announced", "Announced"),
    ("inCinemas", "In Cinemas"),
    ("released", "Released"),
];

/// The fields of `MovieResource` the pages read.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct MovieSummary {
    pub(crate) id: i32,
    pub(crate) title: String,
    #[serde(default)]
    title_slug: String,
    sort_title: String,
    #[serde(default)]
    pub(crate) year: i32,
    #[serde(default)]
    overview: Option<String>,
    status: String,
    #[serde(default)]
    path: Option<String>,
    #[serde(default)]
    studio: Option<String>,
    #[serde(default)]
    certification: Option<String>,
    #[serde(default)]
    runtime: i32,
    #[serde(default)]
    genres: Vec<String>,
    monitored: bool,
    minimum_availability: String,
    quality_profile_id: i32,
    is_available: bool,
    #[serde(default)]
    has_file: bool,
    #[serde(default)]
    added: String,
    #[serde(default)]
    size_on_disk: i64,
    #[serde(default)]
    remote_poster: Option<String>,
    #[serde(default)]
    imdb_id: Option<String>,
    tmdb_id: i32,
    #[serde(default)]
    collection: Option<Value>,
}

/// A movie's file state as the index shows it: downloaded, unmonitored,
/// not available yet (by its release status), or missing.
fn file_state(movie: &MovieSummary) -> (&'static str, &'static str) {
    if movie.has_file {
        ("Downloaded", "downloaded")
    } else if !movie.monitored {
        ("Unmonitored", "unmonitored")
    } else if !movie.is_available && movie.status == "released" {
        // Released, but not yet by the movie's minimum availability.
        ("Not Available", "unaired")
    } else if !movie.is_available {
        (status_label(&movie.status), "unaired")
    } else {
        ("Missing", "missing")
    }
}

/// Radarr's `MovieStatusType` labels.
pub(crate) fn status_label(status: &str) -> &'static str {
    match status {
        "tba" => "TBA",
        "announced" => "Announced",
        "inCinemas" => "In Cinemas",
        "released" => "Released",
        _ => "Deleted from TMDB",
    }
}

pub(crate) fn availability_label(value: &str) -> &'static str {
    AVAILABILITY
        .iter()
        .find(|(key, _)| *key == value)
        .map_or("Released", |(_, label)| label)
}

pub(crate) async fn movie_profiles(ui: &UiState) -> Result<Vec<NamedItem>, ApiCallError> {
    ui.api().get("/api/v3/qualityprofile").await
}

pub(crate) fn profile_name(profiles: &[NamedItem], id: i32) -> String {
    profiles
        .iter()
        .find(|profile| profile.id == id)
        .map(|profile| profile.name.clone())
        .unwrap_or_default()
}

/// The movie with this slug, with its raw resource for a `PUT`.
pub(crate) async fn movie_by_slug(
    ui: &UiState,
    slug: &str,
) -> Result<Option<(MovieSummary, Value)>, ApiCallError> {
    let row = denkeeper_db::movies::movie_by_slug(&ui.pool, slug)
        .await
        .map_err(|error| ApiCallError::Refused {
            status: StatusCode::INTERNAL_SERVER_ERROR,
            message: format!("Database error: {error}"),
        })?;
    let Some(row) = row else {
        return Ok(None);
    };
    let raw: Value = match ui.api().get(&format!("/api/v3/movie/{}", row.id)).await {
        Ok(raw) => raw,
        Err(ApiCallError::NotFound) => return Ok(None),
        Err(error) => return Err(error),
    };
    let summary: MovieSummary = serde_json::from_value(raw.clone())
        .map_err(|error| ApiCallError::Unreadable(error.to_string()))?;
    Ok(Some((summary, raw)))
}

// ---- Index ----

#[derive(Template)]
#[template(path = "movie_index.html")]
struct MovieIndexPage {
    frame: PageFrame,
    total: usize,
    rows: Vec<MovieRowView>,
    headers: Vec<SortHeader>,
    sorts: Vec<MenuLink>,
    filters: Vec<MenuLink>,
    /// Saved custom filters (D189).
    custom_filters: Vec<CustomLink>,
    filter_label: String,
    select: bool,
    select_all: bool,
    select_toggle: String,
    select_all_href: String,
    notice: Option<&'static str>,
    /// `table` or `posters` (D252).
    view: &'static str,
    /// The View menu.
    views: Vec<MenuLink>,
}

/// The index's last chosen view (D252), as the series index keeps its
/// options.
const VIEW_COOKIE: &str = "denkeeper-movie-index-view";

/// The index's views: (key, label).
const MOVIE_VIEWS: [(&str, &str); 2] = [("table", "Table"), ("posters", "Posters")];

/// A column heading; an empty `href` isn't sortable.
struct SortHeader {
    label: &'static str,
    class: &'static str,
    href: String,
    arrow: &'static str,
}

struct MenuLink {
    label: &'static str,
    href: String,
    active: bool,
}

struct CustomLink {
    label: String,
    href: String,
    active: bool,
}

/// The Movies list's sort keys: (key, column label, menu label).
const MOVIE_SORTS: [(&str, &str, &str); 7] = [
    ("title", "Movie Title", "Title"),
    ("year", "Year", "Year"),
    ("studio", "Studio", "Studio"),
    ("profile", "Quality Profile", "Quality Profile"),
    ("size", "Size", "Size on Disk"),
    ("status", "Status", "Status"),
    ("added", "", "Date Added"),
];

/// Radarr's index filters: (key, label).
const MOVIE_FILTERS: [(&str, &str); 6] = [
    ("all", "All"),
    ("monitored", "Monitored Only"),
    ("unmonitored", "Unmonitored"),
    ("missing", "Missing"),
    ("downloaded", "Downloaded"),
    ("unavailable", "Not Available"),
];

struct MovieRowView {
    id: i32,
    title: String,
    slug: String,
    search_text: String,
    year: String,
    studio: String,
    quality_profile: String,
    status: &'static str,
    status_class: &'static str,
    monitored: bool,
    /// The file state shown in the Status column: its label and its
    /// `episode-state` class, as Radarr's index colours a movie.
    file_state: (&'static str, &'static str),
    size: String,
    /// TMDB's small poster, for the Posters view.
    poster: Option<String>,
}

#[derive(Debug, Default, Clone, Deserialize)]
pub struct IndexQuery {
    q: Option<String>,
    sort: Option<String>,
    dir: Option<String>,
    filter: Option<String>,
    select: Option<String>,
    all: Option<String>,
    notice: Option<String>,
    /// `table` or `posters` (D252); without it, the last chosen.
    view: Option<String>,
}

impl IndexQuery {
    /// The asked view's key, when it names one.
    fn asked_view(&self) -> Option<&'static str> {
        let asked = self.view.as_deref()?;
        MOVIE_VIEWS
            .iter()
            .find(|(key, _)| *key == asked)
            .map(|(key, _)| *key)
    }

    fn sort_key(&self) -> &'static str {
        let asked = self.sort.as_deref().unwrap_or("title");
        MOVIE_SORTS
            .iter()
            .find(|(key, _, _)| *key == asked)
            .map_or("title", |(key, _, _)| key)
    }

    fn descending(&self) -> bool {
        self.dir.as_deref() == Some("desc")
    }

    /// A saved custom filter's id, when `filter` is one (D189).
    fn custom_filter(&self) -> Option<i32> {
        self.filter.as_deref()?.parse().ok()
    }

    fn filter_key(&self) -> &'static str {
        let asked = self.filter.as_deref().unwrap_or("all");
        MOVIE_FILTERS
            .iter()
            .find(|(key, _)| *key == asked)
            .map_or("all", |(key, _)| key)
    }

    fn selecting(&self) -> bool {
        self.select.as_deref() == Some("1")
    }

    /// `/movies` with this query's choices and the given changes.
    fn href(&self, base: &str, sort: &str, descending: bool, filter: &str, select: bool) -> String {
        let mut pairs: Vec<(&str, String)> = Vec::new();
        if let Some(q) = self.q.as_deref().filter(|q| !q.trim().is_empty()) {
            pairs.push(("q", q.to_owned()));
        }
        if sort != "title" {
            pairs.push(("sort", sort.to_owned()));
        }
        if descending {
            pairs.push(("dir", "desc".to_owned()));
        }
        if filter != "all" {
            pairs.push(("filter", filter.to_owned()));
        }
        if select {
            pairs.push(("select", "1".to_owned()));
        }
        // The table is the default, so only the Table link names it, to
        // replace a remembered Posters.
        if let Some(view) = self.view.as_deref() {
            pairs.push(("view", view.to_owned()));
        }
        let query: String = url::form_urlencoded::Serializer::new(String::new())
            .extend_pairs(pairs)
            .finish();
        if query.is_empty() {
            format!("{base}/movies")
        } else {
            format!("{base}/movies?{query}")
        }
    }
}

/// Whether a movie passes the list's filter.
fn passes(movie: &MovieSummary, filter: &str) -> bool {
    match filter {
        "monitored" => movie.monitored,
        "unmonitored" => !movie.monitored,
        "missing" => movie.monitored && movie.is_available && !movie.has_file,
        "downloaded" => movie.has_file,
        "unavailable" => !movie.is_available,
        _ => true,
    }
}

/// The order the Status column sorts in: downloaded, missing, not
/// available, unmonitored.
fn status_rank(movie: &MovieSummary) -> u8 {
    match file_state(movie).1 {
        "downloaded" => 0,
        "missing" => 1,
        "unaired" => 2,
        _ => 3,
    }
}

fn index_notice(key: Option<&str>) -> Option<&'static str> {
    match key? {
        "edited" => Some("Movies saved."),
        "tagged" => Some("Tags saved."),
        "deleted" => Some("Movies deleted."),
        "searching" => Some("Search queued."),
        "renaming" => Some("Renaming queued."),
        "noneSelected" => Some("No movies were selected."),
        _ => None,
    }
}

/// `GET /movies`: sorted (`sort`, `dir`), filtered (`filter`, and `q`
/// for titles containing it), with select mode (`select=1`), as a table
/// or posters (`view`; without it, the last chosen, D252).
pub async fn index(
    State(ui): State<UiState>,
    Extension(viewer): Extension<Viewer>,
    Extension(client): Extension<ClientInfo>,
    headers: axum::http::HeaderMap,
    Query(mut query): Query<IndexQuery>,
) -> Response {
    let asked_view = query.asked_view();
    let view = asked_view
        .or_else(|| {
            let remembered = ui_access::cookie(&headers, VIEW_COOKIE)?;
            MOVIE_VIEWS
                .iter()
                .find(|(key, _)| *key == remembered)
                .map(|(key, _)| *key)
        })
        .unwrap_or("table");
    // The page's links keep the posters; the table needs no naming.
    query.view = (view == "posters").then(|| view.to_owned());
    // Without the covers on disk, which the index doesn't show: one file
    // check less per movie (the audit's P1).
    let raw: Vec<Value> = match ui.api().get("/api/v3/movie?excludeLocalCovers=true").await {
        Ok(movies) => movies,
        Err(error) => return page_frame::server_error(&error),
    };
    let profiles = match movie_profiles(&ui).await {
        Ok(profiles) => profiles,
        Err(error) => return page_frame::server_error(&error),
    };
    let saved: Vec<_> = match denkeeper_db::custom_filter::custom_filters(&ui.pool).await {
        Ok(saved) => saved
            .into_iter()
            .filter(|filter| filter.kind == series_custom_filter::MOVIE_TYPE)
            .collect(),
        Err(error) => return page_frame::server_error(&error),
    };
    // A custom filter that was deleted falls back to all.
    let custom = query
        .custom_filter()
        .and_then(|id| saved.iter().find(|filter| filter.id == id));
    let custom_rules = custom
        .and_then(|filter| filter.filters.as_array())
        .map_or(&[][..], Vec::as_slice);
    // Bucketed once for the whole list (D192).
    let custom_groups = series_custom_filter::Groups::new(custom_rules);
    let now = chrono::Utc::now();
    let search = query.q.clone().unwrap_or_default().trim().to_owned();
    let needle = search.to_lowercase();
    let total = raw.len();
    let (sort, descending) = (query.sort_key(), query.descending());
    let filter_id = custom.map(|filter| filter.id.to_string());
    let filter: &str = filter_id.as_deref().unwrap_or_else(|| query.filter_key());
    let mut movies: Vec<MovieSummary> = raw
        .into_iter()
        .filter(|movie| {
            custom.is_none()
                || custom_groups.keeps(series_custom_filter::Subject::Movie, movie, now)
        })
        .filter_map(|movie| serde_json::from_value::<MovieSummary>(movie).ok())
        .filter(|movie| needle.is_empty() || movie.title.to_lowercase().contains(&needle))
        .filter(|movie| passes(movie, filter))
        .collect();
    movies.sort_by(|a, b| {
        let order = match sort {
            "year" => a.year.cmp(&b.year),
            "studio" => a.studio.cmp(&b.studio),
            "profile" => profile_name(&profiles, a.quality_profile_id)
                .cmp(&profile_name(&profiles, b.quality_profile_id)),
            "size" => a.size_on_disk.cmp(&b.size_on_disk),
            "status" => status_rank(a).cmp(&status_rank(b)),
            "added" => a.added.cmp(&b.added),
            _ => std::cmp::Ordering::Equal,
        };
        let order = if descending { order.reverse() } else { order };
        order.then_with(|| a.sort_title.cmp(&b.sort_title))
    });
    let base = ui.url_base.to_string();
    let select = query.selecting();
    let headers = [
        ("title", ""),
        ("year", "numeric"),
        ("studio", "hide-small"),
        ("profile", "hide-small"),
        ("size", "numeric hide-small"),
        ("status", ""),
    ]
    .into_iter()
    .map(|(key, class)| {
        let label = MOVIE_SORTS
            .iter()
            .find(|(sort_key, _, _)| *sort_key == key)
            .map_or("", |(_, label, _)| label);
        let current = key == sort;
        SortHeader {
            label,
            class,
            href: query.href(&base, key, current && !descending, filter, select),
            arrow: match (current, descending) {
                (false, _) => "",
                (true, false) => "\u{25b2}",
                (true, true) => "\u{25bc}",
            },
        }
    })
    .collect();
    let sorts = MOVIE_SORTS
        .iter()
        .map(|(key, _, label)| MenuLink {
            label,
            href: query.href(&base, key, *key == sort && !descending, filter, select),
            active: *key == sort,
        })
        .collect();
    let filters = MOVIE_FILTERS
        .iter()
        .map(|(key, label)| MenuLink {
            label,
            href: query.href(&base, sort, descending, key, select),
            active: *key == filter,
        })
        .collect();
    let custom_filters = saved
        .iter()
        .map(|saved| CustomLink {
            label: saved.label.clone(),
            href: query.href(&base, sort, descending, &saved.id.to_string(), select),
            active: custom.is_some_and(|custom| custom.id == saved.id),
        })
        .collect();
    let filter_label = custom.map_or_else(
        || {
            MOVIE_FILTERS
                .iter()
                .find(|(key, _)| *key == filter)
                .map_or("All", |(_, label)| label)
                .to_owned()
        },
        |custom| custom.label.clone(),
    );
    let rows = movies
        .iter()
        .map(|movie| MovieRowView {
            id: movie.id,
            title: movie.title.clone(),
            slug: movie.title_slug.clone(),
            search_text: movie.title.to_lowercase(),
            year: if movie.year > 0 {
                movie.year.to_string()
            } else {
                String::new()
            },
            studio: movie.studio.clone().unwrap_or_default(),
            quality_profile: profile_name(&profiles, movie.quality_profile_id),
            status: status_label(&movie.status),
            status_class: if movie.status == "released" {
                "ended"
            } else {
                "upcoming"
            },
            monitored: movie.monitored,
            file_state: file_state(movie),
            size: if movie.has_file {
                format_bytes(movie.size_on_disk)
            } else {
                String::new()
            },
            poster: series_summary::small_poster(movie.remote_poster.as_deref()),
        })
        .collect();
    let views = MOVIE_VIEWS
        .iter()
        .map(|(key, label)| {
            let chosen = IndexQuery {
                view: Some((*key).to_owned()),
                ..query.clone()
            };
            MenuLink {
                label,
                href: chosen.href(&base, sort, descending, filter, select),
                active: *key == view,
            }
        })
        .collect();
    let mut frame = PageFrame::new(&ui, &viewer, "Movies", "/movies");
    frame.search = search;
    let page = MovieIndexPage {
        frame,
        total,
        rows,
        headers,
        sorts,
        filters,
        custom_filters,
        filter_label,
        select,
        select_all: select && query.all.as_deref() == Some("1"),
        select_toggle: query.href(&base, sort, descending, filter, !select),
        select_all_href: format!(
            "{}&all=1",
            query.href(&base, sort, descending, filter, true)
        ),
        notice: index_notice(query.notice.as_deref()),
        view,
        views,
    };
    let mut response = page_frame::render(&page, StatusCode::OK);
    if let Some(asked) = asked_view
        && let Ok(value) = axum::http::HeaderValue::from_str(&view_cookie(&ui, &client, asked))
    {
        response
            .headers_mut()
            .append(axum::http::header::SET_COOKIE, value);
    }
    response
}

/// `Set-Cookie` keeping the chosen view for a year, on the URL base's
/// path.
fn view_cookie(ui: &UiState, client: &ClientInfo, view: &str) -> String {
    let path = if ui.url_base.is_empty() {
        "/"
    } else {
        &ui.url_base
    };
    let secure = if client.scheme == "https" {
        "; Secure"
    } else {
        ""
    };
    format!("{VIEW_COOKIE}={view}; Path={path}; Max-Age=31536000; HttpOnly; SameSite=Lax{secure}")
}

// ---- Details ----

#[derive(Template)]
#[template(path = "movie_details.html")]
struct MovieDetailsPage {
    frame: PageFrame,
    title: String,
    year: i32,
    overview: String,
    here: String,
    poster: Option<String>,
    status: &'static str,
    availability: &'static str,
    available: bool,
    monitored: bool,
    path: String,
    studio: String,
    certification: String,
    runtime: i32,
    genres: String,
    collection: String,
    quality_profile: String,
    tmdb_link: String,
    imdb_link: Option<String>,
    notice: Option<&'static str>,
    /// Manual import of the movie's folder.
    import_link: String,
    file: Option<FileRow>,
    extras: Vec<ExtraRow>,
    /// Extra versions (D186), and the profiles their forms offer.
    versions: Vec<crate::ui::movie_version_pages::VersionRow>,
    profile_choices: Vec<(i32, String)>,
}

/// The movie's file as its page shows it.
struct FileRow {
    id: i64,
    relative_path: String,
    quality: String,
    languages: String,
    release_group: String,
    formats: String,
    size: String,
}

/// One of the file's extras.
struct ExtraRow {
    relative_path: String,
    kind: String,
}

fn names(values: &Value) -> String {
    values
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|value| value["name"].as_str())
        .collect::<Vec<_>>()
        .join(", ")
}

fn file_row(file: &Value) -> FileRow {
    FileRow {
        id: file["id"].as_i64().unwrap_or_default(),
        relative_path: file["relativePath"].as_str().unwrap_or_default().to_owned(),
        quality: file["quality"]["quality"]["name"]
            .as_str()
            .unwrap_or_default()
            .to_owned(),
        languages: names(&file["languages"]),
        release_group: file["releaseGroup"].as_str().unwrap_or_default().to_owned(),
        formats: names(&file["customFormats"]),
        size: crate::ui::format::format_bytes(file["size"].as_i64().unwrap_or_default()),
    }
}

fn extra_row(extra: &Value) -> ExtraRow {
    ExtraRow {
        relative_path: extra["relativePath"]
            .as_str()
            .unwrap_or_default()
            .to_owned(),
        kind: match extra["type"].as_str().unwrap_or_default() {
            "subtitle" => "Subtitle",
            "metadata" => "Metadata",
            _ => "Other",
        }
        .to_owned(),
    }
}

#[derive(Debug, Deserialize)]
pub struct DetailsQuery {
    notice: Option<String>,
}

fn notice(key: Option<&str>) -> Option<&'static str> {
    match key? {
        "added" => Some("Movie added."),
        "saved" => Some("Movie saved."),
        command_names::REFRESH_MOVIE => Some("Refresh queued."),
        "monitor" => Some("Monitoring changed."),
        "grabbed" => Some("Release sent to the download client."),
        "blocklisted" => Some("Release blocklisted: it won't be grabbed."),
        command_names::RESCAN_MOVIE => Some("Rescan queued."),
        command_names::MOVIES_SEARCH => Some("Search queued."),
        command_names::RENAME_MOVIE => Some("Rename queued."),
        "fileDeleted" => Some("Movie file deleted."),
        "versionAdded" => Some("Version added."),
        "versionSaved" => Some("Version saved."),
        "versionDeleted" => Some("Version removed."),
        _ => None,
    }
}

/// `GET /movies/{slug}`.
pub async fn details(
    State(ui): State<UiState>,
    Extension(viewer): Extension<Viewer>,
    Path(slug): Path<String>,
    Query(query): Query<DetailsQuery>,
) -> Response {
    let movie = match movie_by_slug(&ui, &slug).await {
        Ok(Some((movie, _))) => movie,
        Ok(None) => {
            return crate::ui::other_pages::not_found_page(
                &ui,
                &viewer,
                &format!("/movies/{slug}"),
            );
        }
        Err(error) => return page_frame::server_error(&error),
    };
    let profiles = match movie_profiles(&ui).await {
        Ok(profiles) => profiles,
        Err(error) => return page_frame::server_error(&error),
    };
    let files: Vec<Value> = match ui
        .api()
        .get(&format!("/api/v3/moviefile?movieId={}", movie.id))
        .await
    {
        Ok(files) => files,
        Err(error) => return page_frame::server_error(&error),
    };
    let extras: Vec<Value> = match ui
        .api()
        .get(&format!("/api/v3/extrafile?movieId={}", movie.id))
        .await
    {
        Ok(extras) => extras,
        Err(error) => return page_frame::server_error(&error),
    };
    let import_link = format!("{}/movies/import?movieId={}", ui.url_base, movie.id);
    let profile_choices: Vec<(i32, String)> = profiles
        .iter()
        .map(|profile| (profile.id, profile.name.clone()))
        .collect();
    let versions =
        match crate::ui::movie_version_pages::versions_of(&ui, movie.id, &profile_choices).await {
            Ok(versions) => versions,
            Err(error) => return page_frame::server_error(&error),
        };
    let page = MovieDetailsPage {
        versions,
        profile_choices,
        import_link,
        file: files.first().map(file_row),
        extras: extras.iter().map(extra_row).collect(),
        frame: PageFrame::new(&ui, &viewer, &movie.title, "/movies"),
        here: format!("{}/movies/{slug}", ui.url_base),
        poster: series_summary::small_poster(movie.remote_poster.as_deref()),
        status: status_label(&movie.status),
        availability: availability_label(&movie.minimum_availability),
        available: movie.is_available,
        monitored: movie.monitored,
        path: movie.path.clone().unwrap_or_default(),
        studio: movie.studio.clone().unwrap_or_default(),
        certification: movie.certification.clone().unwrap_or_default(),
        runtime: movie.runtime,
        genres: movie.genres.join(", "),
        collection: movie
            .collection
            .as_ref()
            .and_then(|collection| collection["title"].as_str())
            .unwrap_or_default()
            .to_owned(),
        quality_profile: profile_name(&profiles, movie.quality_profile_id),
        tmdb_link: format!("https://www.themoviedb.org/movie/{}", movie.tmdb_id),
        imdb_link: movie
            .imdb_id
            .as_ref()
            .map(|id| format!("https://www.imdb.com/title/{id}/")),
        notice: notice(query.notice.as_deref()),
        title: movie.title,
        year: movie.year,
        overview: movie.overview.unwrap_or_default(),
    };
    page_frame::render(&page, StatusCode::OK)
}

fn back(ui: &UiState, slug: &str, sent: Result<Value, ApiCallError>, notice: &str) -> Response {
    match sent {
        Ok(_) => {
            Redirect::to(&format!("{}/movies/{slug}?notice={notice}", ui.url_base)).into_response()
        }
        Err(ApiCallError::NotFound) => StatusCode::NOT_FOUND.into_response(),
        Err(error) => (StatusCode::BAD_REQUEST, error.summary()).into_response(),
    }
}

/// `POST /movies/{slug}/monitor`: flips monitoring.
pub async fn monitor(
    State(ui): State<UiState>,
    Extension(client): Extension<ClientInfo>,
    Path(slug): Path<String>,
) -> Response {
    let (movie, mut raw) = match movie_by_slug(&ui, &slug).await {
        Ok(Some(found)) => found,
        Ok(None) => return StatusCode::NOT_FOUND.into_response(),
        Err(error) => return page_frame::server_error(&error),
    };
    raw["monitored"] = json!(!movie.monitored);
    let sent = ui
        .api()
        .send(
            Method::PUT,
            &format!("/api/v3/movie/{}", movie.id),
            Some(&raw),
            Some(&client),
        )
        .await;
    back(&ui, &slug, sent, "monitor")
}

#[derive(Debug, Deserialize)]
pub struct CommandForm {
    name: String,
}

/// `POST /movies/{slug}/command`: `RefreshMovie`, `RescanMovie`,
/// `MoviesSearch` or `RenameMovie` for this movie.
pub async fn command(
    State(ui): State<UiState>,
    Extension(client): Extension<ClientInfo>,
    Path(slug): Path<String>,
    Form(form): Form<CommandForm>,
) -> Response {
    let movie = match movie_by_slug(&ui, &slug).await {
        Ok(Some((movie, _))) => movie,
        Ok(None) => return StatusCode::NOT_FOUND.into_response(),
        Err(error) => return page_frame::server_error(&error),
    };
    let body = match form.name.as_str() {
        command_names::REFRESH_MOVIE
        | command_names::MOVIES_SEARCH
        | command_names::RENAME_MOVIE => {
            json!({"name": form.name, "movieIds": [movie.id]})
        }
        command_names::RESCAN_MOVIE => {
            json!({"name": command_names::RESCAN_MOVIE, "movieId": movie.id})
        }
        _ => return (StatusCode::BAD_REQUEST, "Unknown command").into_response(),
    };
    let sent = ui
        .api()
        .send(Method::POST, "/api/v3/command", Some(&body), Some(&client))
        .await;
    back(&ui, &slug, sent, &form.name)
}

/// `POST /movies/{slug}/file/{id}/delete`: deletes the movie's file (to
/// the recycle bin when there is one).
pub async fn delete_file(
    State(ui): State<UiState>,
    Extension(client): Extension<ClientInfo>,
    Path((slug, file_id)): Path<(String, i32)>,
) -> Response {
    let movie = match movie_by_slug(&ui, &slug).await {
        Ok(Some((movie, _))) => movie,
        Ok(None) => return StatusCode::NOT_FOUND.into_response(),
        Err(error) => return page_frame::server_error(&error),
    };
    // Only the movie's own file.
    let file: Value = match ui.api().get(&format!("/api/v3/moviefile/{file_id}")).await {
        Ok(file) => file,
        Err(ApiCallError::NotFound) => return StatusCode::NOT_FOUND.into_response(),
        Err(error) => return page_frame::server_error(&error),
    };
    if file["movieId"].as_i64() != Some(i64::from(movie.id)) {
        return StatusCode::NOT_FOUND.into_response();
    }
    let sent = ui
        .api()
        .send(
            Method::DELETE,
            &format!("/api/v3/moviefile/{file_id}"),
            None,
            Some(&client),
        )
        .await;
    back(&ui, &slug, sent, "fileDeleted")
}

// ---- Edit and delete ----

#[derive(Template)]
#[template(path = "movie_edit.html")]
struct MovieEditPage {
    frame: PageFrame,
    title: String,
    action: String,
    cancel: String,
    error: Option<String>,
    monitored: bool,
    path: String,
    profiles: Vec<Choice>,
    availability: Vec<Choice>,
    /// The titles it can go by (D191); empty with only TMDB's. The
    /// empty value is TMDB's.
    titles: Vec<Choice>,
}

/// The Title select's choices: TMDB's (value "") first, then the others.
fn title_options(choices: &denkeeper_db::movies::TitleChoices) -> Vec<Choice> {
    if choices.others.is_empty() {
        return Vec::new();
    }
    let chosen = choices.chosen.as_deref();
    std::iter::once(Choice {
        value: String::new(),
        label: format!("{} (TMDB)", choices.tmdb_title),
        selected: chosen.is_none(),
    })
    .chain(choices.others.iter().map(|title| Choice {
        value: title.clone(),
        label: title.clone(),
        selected: chosen == Some(title.as_str()),
    }))
    .collect()
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EditForm {
    /// The title chosen (D191): "" for TMDB's; absent when not offered.
    title: Option<String>,
    monitored: Option<String>,
    minimum_availability: String,
    quality_profile_id: i32,
    path: String,
}

async fn edit_page(
    ui: &UiState,
    viewer: &Viewer,
    slug: &str,
    movie: &MovieSummary,
    error: Option<String>,
) -> Response {
    let profiles = match movie_profiles(ui).await {
        Ok(profiles) => profiles,
        Err(error) => return page_frame::server_error(&error),
    };
    let titles = match denkeeper_db::movies::title_choices(&ui.pool, movie.id).await {
        Ok(Some(choices)) => title_options(&choices),
        Ok(None) => Vec::new(),
        Err(error) => return page_frame::server_error(&error),
    };
    let status = if error.is_some() {
        StatusCode::BAD_REQUEST
    } else {
        StatusCode::OK
    };
    let page = MovieEditPage {
        frame: PageFrame::new(ui, viewer, &format!("Edit {}", movie.title), "/movies"),
        title: movie.title.clone(),
        action: format!("{}/movies/{slug}/edit", ui.url_base),
        cancel: format!("{}/movies/{slug}", ui.url_base),
        error,
        monitored: movie.monitored,
        path: movie.path.clone().unwrap_or_default(),
        profiles: series_edit_page::profile_choices(profiles, movie.quality_profile_id),
        availability: series_edit_page::choices(AVAILABILITY, &movie.minimum_availability),
        titles,
    };
    page_frame::render(&page, status)
}

pub async fn show_edit(
    State(ui): State<UiState>,
    Extension(viewer): Extension<Viewer>,
    Path(slug): Path<String>,
) -> Response {
    match movie_by_slug(&ui, &slug).await {
        Ok(Some((movie, _))) => edit_page(&ui, &viewer, &slug, &movie, None).await,
        Ok(None) => {
            crate::ui::other_pages::not_found_page(&ui, &viewer, &format!("/movies/{slug}"))
        }
        Err(error) => page_frame::server_error(&error),
    }
}

/// `POST /movies/{slug}/edit`: `PUT /api/v3/movie/{id}`, its validation
/// shown on the form.
pub async fn save_edit(
    State(ui): State<UiState>,
    Extension(viewer): Extension<Viewer>,
    Extension(client): Extension<ClientInfo>,
    Path(slug): Path<String>,
    Form(form): Form<EditForm>,
) -> Response {
    let (movie, mut raw) = match movie_by_slug(&ui, &slug).await {
        Ok(Some(found)) => found,
        Ok(None) => return StatusCode::NOT_FOUND.into_response(),
        Err(error) => return page_frame::server_error(&error),
    };
    raw["monitored"] = json!(form.monitored.is_some());
    raw["minimumAvailability"] = json!(form.minimum_availability);
    raw["qualityProfileId"] = json!(form.quality_profile_id);
    raw["path"] = json!(form.path.trim());
    // The title goes with the settings, so the API saves both in one
    // transaction or refuses both.
    let mut extensions = Extensions::new();
    if let Some(title) = form.title.as_deref() {
        let choice = Some(title.trim())
            .filter(|title| !title.is_empty())
            .map(str::to_owned);
        extensions.insert(MovieTitleChoice(choice));
    }
    let sent = ui
        .api()
        .send_with(
            Method::PUT,
            &format!("/api/v3/movie/{}", movie.id),
            Some(&raw),
            Some(&client),
            extensions,
        )
        .await;
    match sent {
        Ok(_) => {
            Redirect::to(&format!("{}/movies/{slug}?notice=saved", ui.url_base)).into_response()
        }
        Err(error @ (ApiCallError::Validation(_) | ApiCallError::Refused { .. })) => {
            edit_page(&ui, &viewer, &slug, &movie, Some(error.summary())).await
        }
        Err(error) => page_frame::server_error(&error),
    }
}

#[derive(Template)]
#[template(path = "movie_delete.html")]
struct MovieDeletePage {
    frame: PageFrame,
    title: String,
    path: String,
    action: String,
    cancel: String,
}

pub async fn show_delete(
    State(ui): State<UiState>,
    Extension(viewer): Extension<Viewer>,
    Path(slug): Path<String>,
) -> Response {
    let movie = match movie_by_slug(&ui, &slug).await {
        Ok(Some((movie, _))) => movie,
        Ok(None) => {
            return crate::ui::other_pages::not_found_page(
                &ui,
                &viewer,
                &format!("/movies/{slug}"),
            );
        }
        Err(error) => return page_frame::server_error(&error),
    };
    let page = MovieDeletePage {
        frame: PageFrame::new(&ui, &viewer, &format!("Delete {}", movie.title), "/movies"),
        action: format!("{}/movies/{slug}/delete", ui.url_base),
        cancel: format!("{}/movies/{slug}", ui.url_base),
        path: movie.path.clone().unwrap_or_default(),
        title: movie.title,
    };
    page_frame::render(&page, StatusCode::OK)
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DeleteForm {
    delete_files: Option<String>,
    add_import_exclusion: Option<String>,
}

/// `POST /movies/{slug}/delete`: `DELETE /api/v3/movie/{id}`, then the index.
pub async fn delete(
    State(ui): State<UiState>,
    Extension(client): Extension<ClientInfo>,
    Path(slug): Path<String>,
    Form(form): Form<DeleteForm>,
) -> Response {
    let movie = match movie_by_slug(&ui, &slug).await {
        Ok(Some((movie, _))) => movie,
        Ok(None) => return StatusCode::NOT_FOUND.into_response(),
        Err(error) => return page_frame::server_error(&error),
    };
    let path = format!(
        "/api/v3/movie/{}?deleteFiles={}&addImportExclusion={}",
        movie.id,
        form.delete_files.is_some(),
        form.add_import_exclusion.is_some()
    );
    match ui
        .api()
        .send(Method::DELETE, &path, None, Some(&client))
        .await
    {
        Ok(_) | Err(ApiCallError::NotFound) => {
            Redirect::to(&format!("{}/movies", ui.url_base)).into_response()
        }
        Err(error) => (StatusCode::BAD_REQUEST, error.summary()).into_response(),
    }
}

// ---- Add New ----

#[derive(Template)]
#[template(path = "add_movie.html")]
struct AddMoviePage {
    frame: PageFrame,
    action: String,
    settings: String,
    term: String,
    message: Option<String>,
    results: Vec<LookupRow>,
    root_folders: Vec<Choice>,
    profiles: Vec<Choice>,
    availability: Vec<Choice>,
}

struct LookupRow {
    tmdb_id: i32,
    title: String,
    year: i32,
    studio: String,
    overview: String,
    poster: Option<String>,
    existing: Option<String>,
    error: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct AddQuery {
    term: Option<String>,
}

#[derive(Debug, Deserialize)]
struct RootFolderPath {
    path: String,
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
    failed: Option<(i32, String)>,
) -> Response {
    let api = ui.api();
    let mut message = None;
    let mut results = Vec::new();
    if !term.is_empty() {
        let path = format!(
            "/api/v3/movie/lookup?term={}",
            ui_access::percent_encode(term)
        );
        match api.get::<Vec<MovieSummary>>(&path).await {
            Ok(found) if found.is_empty() => {
                message = Some(format!("No results for \u{201c}{term}\u{201d}."));
            }
            Ok(found) => {
                for result in found {
                    let error = failed
                        .as_ref()
                        .filter(|(id, _)| *id == result.tmdb_id)
                        .map(|(_, error)| error.clone());
                    results.push(LookupRow {
                        tmdb_id: result.tmdb_id,
                        existing: (result.id > 0)
                            .then(|| format!("{}/movies/{}", ui.url_base, result.title_slug)),
                        poster: series_summary::small_poster(result.remote_poster.as_deref()),
                        studio: result.studio.unwrap_or_default(),
                        overview: result.overview.unwrap_or_default(),
                        title: result.title,
                        year: result.year,
                        error,
                    });
                }
            }
            Err(error) => message = Some(error.summary()),
        }
    }
    let roots: Vec<RootFolderPath> = match api.get("/api/v3/rootfolder").await {
        Ok(roots) => roots,
        Err(error) => return page_frame::server_error(&error),
    };
    let profiles = match movie_profiles(ui).await {
        Ok(profiles) => profiles,
        Err(error) => return page_frame::server_error(&error),
    };
    // Radarr's add form starts on HD-1080p when it exists.
    let start = profiles
        .iter()
        .find(|profile| profile.name == "HD-1080p")
        .or(profiles.first())
        .map_or(0, |profile| profile.id);
    let page = AddMoviePage {
        frame: PageFrame::new(ui, viewer, "Add New Movie", "/movies/add"),
        action: format!("{}/movies/add", ui.url_base),
        settings: format!("{}/settings/movies", ui.url_base),
        term: term.to_owned(),
        message,
        results,
        root_folders: roots
            .into_iter()
            .enumerate()
            .map(|(index, root)| Choice {
                selected: index == 0,
                label: root.path.clone(),
                value: root.path,
            })
            .collect(),
        profiles: series_edit_page::profile_choices(profiles, start),
        availability: series_edit_page::choices(AVAILABILITY, "released"),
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
    tmdb_id: i32,
    title: String,
    #[serde(default)]
    root_folder_path: String,
    quality_profile_id: i32,
    minimum_availability: String,
    monitored: Option<String>,
    /// Radarr's "Start search for missing movie".
    search: Option<String>,
}

/// `POST /movies/add`: `POST /api/v3/movie`, then the movie's page.
pub async fn add(
    State(ui): State<UiState>,
    Extension(viewer): Extension<Viewer>,
    Extension(client): Extension<ClientInfo>,
    Form(form): Form<AddForm>,
) -> Response {
    let monitored = form.monitored.is_some();
    let body = json!({
        "title": form.title,
        "tmdbId": form.tmdb_id,
        "rootFolderPath": form.root_folder_path,
        "qualityProfileId": form.quality_profile_id,
        "minimumAvailability": form.minimum_availability,
        "monitored": monitored,
        "addOptions": {
            "monitor": if monitored { "movieOnly" } else { "none" },
            "searchForMovie": form.search.is_some(),
        },
    });
    let sent = ui
        .api()
        .send(Method::POST, "/api/v3/movie", Some(&body), Some(&client))
        .await;
    match sent {
        Ok(created) => {
            let slug = created["titleSlug"].as_str().unwrap_or_default();
            Redirect::to(&format!("{}/movies/{slug}?notice=added", ui.url_base)).into_response()
        }
        Err(error @ (ApiCallError::Validation(_) | ApiCallError::Refused { .. })) => {
            add_page(
                &ui,
                &viewer,
                &form.term,
                Some((form.tmdb_id, error.summary())),
            )
            .await
        }
        Err(error) => page_frame::server_error(&error),
    }
}

// ---- Settings > Movies ----

#[derive(Template)]
#[template(path = "settings_movies.html")]
struct MovieSettingsPage {
    frame: PageFrame,
    action: String,
    notice: Option<&'static str>,
    error: Option<String>,
    path: String,
    folders: Vec<FolderRow>,
    profiles: Vec<String>,
    /// Radarr's certification countries, the saved one selected (D155).
    countries: Vec<Choice>,
}

/// Radarr's `TMDbCountryCode` names with the countries' names.
const COUNTRIES: &[(&str, &str)] = &[
    ("au", "Australia"),
    ("br", "Brazil"),
    ("ca", "Canada"),
    ("fr", "France"),
    ("de", "Germany"),
    ("gb", "United Kingdom"),
    ("in", "India"),
    ("ie", "Ireland"),
    ("it", "Italy"),
    ("nz", "New Zealand"),
    ("ro", "Romania"),
    ("es", "Spain"),
    ("us", "United States"),
];

struct FolderRow {
    id: i32,
    path: String,
    accessible: bool,
    free_space: String,
    unmapped: usize,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct MovieRootFolder {
    id: i32,
    path: String,
    accessible: bool,
    #[serde(default)]
    free_space: Option<i64>,
    #[serde(default)]
    unmapped_folders: Vec<Value>,
}

#[derive(Debug, Deserialize)]
pub struct SettingsQuery {
    notice: Option<String>,
}

pub async fn settings(
    State(ui): State<UiState>,
    Extension(viewer): Extension<Viewer>,
    Query(query): Query<SettingsQuery>,
) -> Response {
    let notice = match query.notice.as_deref() {
        Some("added") => Some("Root folder added."),
        Some("deleted") => Some("Root folder removed."),
        Some("metadata") => Some("Certification country saved."),
        _ => None,
    };
    settings_page(&ui, &viewer, notice, None, String::new()).await
}

async fn settings_page(
    ui: &UiState,
    viewer: &Viewer,
    notice: Option<&'static str>,
    error: Option<String>,
    path: String,
) -> Response {
    let folders: Vec<MovieRootFolder> = match ui.api().get("/api/v3/rootfolder").await {
        Ok(folders) => folders,
        Err(error) => return page_frame::server_error(&error),
    };
    let profiles = match movie_profiles(ui).await {
        Ok(profiles) => profiles,
        Err(error) => return page_frame::server_error(&error),
    };
    let metadata: Value = match ui.api().get("/api/v3/config/metadata").await {
        Ok(metadata) => metadata,
        Err(error) => return page_frame::server_error(&error),
    };
    let status = if error.is_some() {
        StatusCode::BAD_REQUEST
    } else {
        StatusCode::OK
    };
    let page = MovieSettingsPage {
        frame: PageFrame::new(ui, viewer, "Movies", "/settings/movies"),
        action: format!("{}/settings/movies/rootfolder", ui.url_base),
        notice,
        error,
        path,
        folders: folders
            .into_iter()
            .map(|folder| FolderRow {
                id: folder.id,
                accessible: folder.accessible,
                free_space: folder
                    .free_space
                    .map(crate::ui::format::format_bytes)
                    .unwrap_or_default(),
                unmapped: folder.unmapped_folders.len(),
                path: folder.path,
            })
            .collect(),
        profiles: profiles.into_iter().map(|profile| profile.name).collect(),
        countries: series_edit_page::choices(
            COUNTRIES,
            metadata["certificationCountry"].as_str().unwrap_or("us"),
        ),
    };
    page_frame::render(&page, status)
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MetadataForm {
    certification_country: String,
}

/// `POST /settings/movies/metadata`: `PUT /api/v3/config/metadata/1`.
pub async fn save_metadata(
    State(ui): State<UiState>,
    Extension(viewer): Extension<Viewer>,
    Extension(client): Extension<ClientInfo>,
    Form(form): Form<MetadataForm>,
) -> Response {
    let body = json!({"id": 1, "certificationCountry": form.certification_country});
    match ui
        .api()
        .send(
            Method::PUT,
            "/api/v3/config/metadata/1",
            Some(&body),
            Some(&client),
        )
        .await
    {
        Ok(_) => Redirect::to(&format!("{}/settings/movies?notice=metadata", ui.url_base))
            .into_response(),
        Err(error) => settings_page(&ui, &viewer, None, Some(error.summary()), String::new()).await,
    }
}

#[derive(Debug, Deserialize)]
pub struct RootFolderForm {
    path: String,
}

/// `POST /settings/movies/rootfolder`: `POST /api/v3/rootfolder`.
pub async fn add_root_folder(
    State(ui): State<UiState>,
    Extension(viewer): Extension<Viewer>,
    Extension(client): Extension<ClientInfo>,
    Form(form): Form<RootFolderForm>,
) -> Response {
    let body = json!({"path": form.path.trim()});
    match ui
        .api()
        .send(
            Method::POST,
            "/api/v3/rootfolder",
            Some(&body),
            Some(&client),
        )
        .await
    {
        Ok(_) => {
            Redirect::to(&format!("{}/settings/movies?notice=added", ui.url_base)).into_response()
        }
        Err(error @ (ApiCallError::Validation(_) | ApiCallError::Refused { .. })) => {
            settings_page(&ui, &viewer, None, Some(error.summary()), form.path).await
        }
        Err(error) => page_frame::server_error(&error),
    }
}

/// `POST /settings/movies/rootfolder/{id}/delete`.
pub async fn delete_root_folder(
    State(ui): State<UiState>,
    Extension(viewer): Extension<Viewer>,
    Extension(client): Extension<ClientInfo>,
    Path(id): Path<i32>,
) -> Response {
    let path = format!("/api/v3/rootfolder/{id}");
    match ui
        .api()
        .send(Method::DELETE, &path, None, Some(&client))
        .await
    {
        Ok(_) => {
            Redirect::to(&format!("{}/settings/movies?notice=deleted", ui.url_base)).into_response()
        }
        Err(error) => settings_page(&ui, &viewer, None, Some(error.summary()), String::new()).await,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn labels() {
        assert_eq!(status_label("inCinemas"), "In Cinemas");
        assert_eq!(status_label("deleted"), "Deleted from TMDB");
        assert_eq!(availability_label("announced"), "Announced");
        assert_eq!(
            availability_label("tba"),
            "Released",
            "not offered: the default"
        );
    }
}
