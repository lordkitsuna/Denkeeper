//! Interactive search for an episode or a season (upstream's
//! `InteractiveSearch`; D114) at `/series/{slug}/search`, through
//! `GET /api/v5/release` (results in upstream's order: the release
//! weight) and grabbing one through `POST /api/v5/release`; a movie's at
//! `/movies/{slug}/search` through Radarr's `GET /api/v3/release` (D134)
//! and `POST /api/v3/release` (D135).
//!
//! A search page's GET answers at once with its frame and a "Searching
//! the indexers" area; the page's script fetches the results from the
//! same address with `?results=1`, and `?run=1` renders the whole page
//! with them for a browser without script (D220). Both run the search,
//! so both stay behind `ui_access::same_origin_navigation` (D192).

use askama::Template;
use axum::Extension;
use axum::body::Bytes;
use axum::extract::{Path, Query, RawQuery, State};
use axum::http::{Method, StatusCode};
use axum::response::{IntoResponse, Redirect, Response};
use chrono::Utc;
use denkeeper_db::movies;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::api::movie_release_routes;
use crate::api::release_routes;
use crate::client_info::ClientInfo;
use crate::movie_search::movie_decision::prioritize_movies;
use crate::movie_search::movie_grab::{self, MovieGrabRequest, is_recent_movie};
use crate::movie_search::movie_release_search::{load_movie_version, search_movie};
use crate::search::grab::{GrabError, GrabRequest, RECENT_EPISODE_WINDOW, ReleaseSource};
use crate::search::release_search::{
    ReleaseDecision, SearchTarget, interactive_search_for, interactive_search_text,
};
use crate::search::release_specs::Mode;
use crate::ui::api_client::ApiCallError;
use crate::ui::form::{field, number, posted};
use crate::ui::format::format_bytes;
use crate::ui::other_pages;
use crate::ui::page_frame::{self, PageFrame};
use crate::ui::series_summary;
use crate::ui::ui_access::Viewer;
use crate::ui::ui_state::UiState;

/// Which answer a search page's GET gives (D220): a flag is on only as
/// `1`, as Cleanup's (D223).
#[derive(Debug, Deserialize)]
pub struct Stage {
    /// `?results=1`: only the results area, run now, for the page's
    /// script.
    results: Option<String>,
    /// `?run=1`: the whole page with its results, run now, for a browser
    /// without script.
    run: Option<String>,
}

/// What a search page's GET renders.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Answer {
    /// The page with a waiting results area; nothing searched.
    Waiting,
    /// The results area alone.
    Results,
    /// The page with its results.
    Full,
}

impl Stage {
    fn answer(&self) -> Answer {
        let on = |flag: &Option<String>| flag.as_deref() == Some("1");
        if on(&self.results) {
            Answer::Results
        } else if on(&self.run) {
            Answer::Full
        } else {
            Answer::Waiting
        }
    }
}

/// The page's query with `flag=1` added, as the address of a variant of
/// the page at `path` (with the URL base).
fn with_flag(path: &str, raw: Option<&str>, flag: &str) -> String {
    match raw.filter(|raw| !raw.is_empty()) {
        Some(raw) => format!("{path}?{raw}&{flag}=1"),
        None => format!("{path}?{flag}=1"),
    }
}

#[derive(Debug, Deserialize)]
pub struct SearchQuery {
    episode: Option<i32>,
    season: Option<i32>,
    /// The user's own words (D191): searched instead of the series' ids
    /// and titles.
    q: Option<String>,
}

/// The most characters of the user's own words a search sends (D192;
/// the form's `maxlength`): a pasted page of text makes indexers answer
/// 414 or 400, which rests them.
const MAX_QUERY_CHARS: usize = 200;

/// The user's own words, trimmed and cut to [`MAX_QUERY_CHARS`]; `None`
/// without any.
fn search_words(q: Option<&str>) -> Option<String> {
    let words = q.map(str::trim).filter(|words| !words.is_empty())?;
    let cut: String = words.chars().take(MAX_QUERY_CHARS).collect();
    Some(cut.trim_end().to_owned())
}

#[derive(Template)]
#[template(path = "interactive_search.html")]
struct SearchPage {
    frame: PageFrame,
    back: String,
    back_label: &'static str,
    /// What was searched, as the heading says it.
    subject: String,
    episode: Option<i32>,
    season: Option<i32>,
    /// The search's results when this answer ran it (`?run=1`); `None`
    /// leaves the area waiting for the page's script (D220).
    results: Option<SearchResults>,
    /// Where the script fetches the results from (`?results=1`).
    results_url: String,
    /// The page with its results, for a browser without script
    /// (`?run=1`).
    run_url: String,
    /// The query box's action (D191): the main series' searches only.
    query_action: Option<String>,
    /// The words searched, when they were the user's.
    query: String,
    /// An episode search's neighbours (D191): (link, label).
    previous: Option<(String, String)>,
    next: Option<(String, String)>,
}

/// A search's results: the page's results area, and on its own the
/// fragment the page's script swaps in (D220).
struct SearchResults {
    /// The URL base, for the link to the indexer settings.
    base: String,
    /// Where grabs post.
    grab: Option<String>,
    /// Where blocklisting a release posts (D191); the main series' and
    /// movies' searches only.
    blocklist: Option<String>,
    episode: Option<i32>,
    season: Option<i32>,
    rows: Vec<ReleaseRow>,
    error: Option<String>,
    /// No indexer of the library has Interactive Search on, so an empty
    /// list says where to add one rather than that nothing was found.
    no_indexers: bool,
}

/// The results area alone (`?results=1`).
#[derive(Template)]
#[template(
    source = r#"{% include "interactive_search_results.html" %}"#,
    ext = "html"
)]
struct ResultsFragment {
    results: SearchResults,
}

/// The results area alone, for the page's script.
fn render_results(results: SearchResults) -> Response {
    page_frame::render(&ResultsFragment { results }, StatusCode::OK)
}

/// The answer `answer` asks for, from `page` and the search `results`,
/// which runs only when the answer shows its results.
async fn respond(
    answer: Answer,
    mut page: SearchPage,
    results: impl Future<Output = SearchResults>,
) -> Response {
    match answer {
        Answer::Waiting => page_frame::render(&page, StatusCode::OK),
        Answer::Results => render_results(results.await),
        Answer::Full => {
            page.results = Some(results.await);
            page_frame::render(&page, StatusCode::OK)
        }
    }
}

/// The episodes before and after `episode` in the series (`episodes`,
/// API v5's episode resources), by season and number; specials step
/// among specials only, the other seasons among themselves (D191).
fn neighbours(episodes: &[Value], episode: i64) -> (Option<&Value>, Option<&Value>) {
    let key = |item: &Value| {
        (
            item["seasonNumber"].as_i64().unwrap_or_default(),
            item["episodeNumber"].as_i64().unwrap_or_default(),
        )
    };
    let Some(current) = episodes
        .iter()
        .find(|item| item["id"].as_i64() == Some(episode))
    else {
        return (None, None);
    };
    let special = key(current).0 == 0;
    let mut alike: Vec<&Value> = episodes
        .iter()
        .filter(|item| (key(item).0 == 0) == special)
        .collect();
    alike.sort_by_key(|item| key(item));
    let at = alike
        .iter()
        .position(|item| item["id"].as_i64() == Some(episode))
        .unwrap_or_default();
    let previous = at
        .checked_sub(1)
        .and_then(|before| alike.get(before))
        .copied();
    (previous, alike.get(at + 1).copied())
}

/// An episode's label as the search page's heading gives it.
fn episode_label(episode: &Value) -> String {
    format!(
        "{}x{:02} - {}",
        episode["seasonNumber"].as_i64().unwrap_or_default(),
        episode["episodeNumber"].as_i64().unwrap_or_default(),
        episode["title"].as_str().unwrap_or("TBA")
    )
}

/// A series search's decisions as the page's rows, each from the API's
/// release resource (episodes read once for all of them); the decisions
/// go to the release cache first, for Grab and Blocklist.
async fn series_rows(ui: &UiState, decisions: &[ReleaseDecision]) -> Vec<ReleaseRow> {
    ui.api().releases().store(decisions).await;
    let mut ids: Vec<i32> = decisions
        .iter()
        .flat_map(|decision| decision.episode_ids.clone())
        .collect();
    ids.sort_unstable();
    ids.dedup();
    let views = if ids.is_empty() {
        Vec::new()
    } else {
        denkeeper_db::library::episode_views(
            &ui.pool,
            &denkeeper_db::library::EpisodeFilter {
                episode_ids: Some(ids),
                ..denkeeper_db::library::EpisodeFilter::default()
            },
        )
        .await
        .unwrap_or_default()
    };
    decisions
        .iter()
        .enumerate()
        .filter_map(|(weight, decision)| {
            let weight = i32::try_from(weight).unwrap_or(i32::MAX);
            serde_json::to_value(release_routes::resource(decision, &views, weight)).ok()
        })
        .map(|item| release_row(&item))
        .collect()
}

/// Whether any of the library's indexers (`api`, its indexer list) has
/// Interactive Search on; true when the list can't be read, so the page
/// falls back to its plain empty message.
async fn has_search_indexer(ui: &UiState, api: &str) -> bool {
    match ui.api().get::<Vec<Value>>(api).await {
        Ok(indexers) => indexers
            .iter()
            .any(|indexer| indexer["enableInteractiveSearch"].as_bool() == Some(true)),
        Err(_) => true,
    }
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

/// A row of Radarr's flat `ReleaseResource`.
fn movie_release_row(item: &Value) -> ReleaseRow {
    let text = |value: &Value| value.as_str().unwrap_or_default().to_owned();
    let protocol = text(&item["protocol"]);
    let approved = item["approved"].as_bool().unwrap_or(false);
    ReleaseRow {
        guid: text(&item["guid"]),
        indexer_id: item["indexerId"].as_i64().unwrap_or_default(),
        age: age(item),
        title: text(&item["title"]),
        info_url: item["infoUrl"]
            .as_str()
            .or_else(|| item["commentUrl"].as_str())
            .filter(|url| url.starts_with("http://") || url.starts_with("https://"))
            .unwrap_or_default()
            .to_owned(),
        indexer: text(&item["indexer"]),
        size: format_bytes(item["size"].as_i64().unwrap_or_default()),
        peers: if protocol == "torrent" {
            format!(
                "{} / {}",
                item["seeders"].as_i64().unwrap_or_default(),
                item["leechers"].as_i64().unwrap_or_default()
            )
        } else {
            String::new()
        },
        protocol,
        languages: names(&item["languages"]),
        quality: item["quality"]["quality"]["name"]
            .as_str()
            .unwrap_or("Unknown")
            .to_owned(),
        score: item["customFormatScore"].as_i64().unwrap_or_default(),
        formats: names(&item["customFormats"]),
        approved,
        rejections: item["rejections"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .map(str::to_owned)
            .collect(),
    }
}

/// `GET /music/album/{mbid}/search`: searches the album's indexers
/// (`GET /api/v1/release?albumId=`) and lists what they found with
/// Lidarr's decisions, whose resource has Radarr's flat shape.
pub async fn show_album(
    State(ui): State<UiState>,
    Extension(viewer): Extension<Viewer>,
    Path(mbid): Path<String>,
    Query(stage): Query<Stage>,
    RawQuery(raw): RawQuery,
) -> Response {
    let here = format!("/music/album/{mbid}/search");
    let album = match crate::ui::music_pages::album_by_mbid(&ui, &mbid).await {
        Ok(Some(album)) => album,
        Ok(None) => return other_pages::not_found_page(&ui, &viewer, &here),
        Err(error) => return page_frame::server_error(&error),
    };
    let id = album["id"].as_i64().unwrap_or_default();
    let title = album["title"].as_str().unwrap_or_default();
    let artist = album["artist"]["artistName"].as_str().unwrap_or_default();
    let address = format!("{}{here}", ui.url_base);
    let page = SearchPage {
        frame: PageFrame::new(
            &ui,
            &viewer,
            &format!("Interactive Search: {title}"),
            "/music",
        ),
        back: format!("{}/music/album/{mbid}", ui.url_base),
        back_label: "Back to Album",
        subject: if artist.is_empty() {
            title.to_owned()
        } else {
            format!("{artist} \u{2013} {title}")
        },
        episode: None,
        season: None,
        results: None,
        results_url: with_flag(&address, raw.as_deref(), "results"),
        run_url: with_flag(&address, raw.as_deref(), "run"),
        query_action: None,
        query: String::new(),
        previous: None,
        next: None,
    };
    let results = async {
        let (rows, error) = match ui
            .api()
            .get::<Vec<Value>>(&format!("/api/v1/release?albumId={id}"))
            .await
        {
            Ok(found) => (found.iter().map(movie_release_row).collect(), None),
            Err(error) => (Vec::new(), Some(error.summary())),
        };
        let no_indexers = rows.is_empty() && !has_search_indexer(&ui, "/api/v1/indexer").await;
        SearchResults {
            base: ui.url_base.to_string(),
            grab: Some(format!("{address}/grab")),
            blocklist: None,
            episode: None,
            season: None,
            rows,
            error,
            no_indexers,
        }
    };
    respond(stage.answer(), page, results).await
}

/// `POST /music/album/{mbid}/search/grab`: grabs a release of the last
/// album search (`guid`, `indexerId`) for the album, then back to it.
pub async fn grab_album(
    State(ui): State<UiState>,
    Extension(client): Extension<ClientInfo>,
    Path(mbid): Path<String>,
    body: Bytes,
) -> Response {
    let album = match crate::ui::music_pages::album_by_mbid(&ui, &mbid).await {
        Ok(Some(album)) => album,
        Ok(None) => return StatusCode::NOT_FOUND.into_response(),
        Err(error) => return page_frame::server_error(&error),
    };
    let posted = posted(&body);
    let request = json!({
        "guid": field(&posted, "guid").unwrap_or_default(),
        "indexerId": number(&posted, "indexerId"),
        "albumId": album["id"],
    });
    match ui
        .api()
        .send(
            Method::POST,
            "/api/v1/release",
            Some(&request),
            Some(&client),
        )
        .await
    {
        Ok(_) => Redirect::to(&format!(
            "{}/music/album/{mbid}?notice=grabbed",
            ui.url_base
        ))
        .into_response(),
        Err(ApiCallError::NotFound) => (
            StatusCode::BAD_REQUEST,
            "Couldn't find requested release in cache, try searching again",
        )
            .into_response(),
        Err(error) => (StatusCode::BAD_REQUEST, error.summary()).into_response(),
    }
}

/// `GET /movies/{slug}/search`: searches the movie's indexers and lists
/// what they found with Radarr's decisions.
pub async fn show_movie(
    State(ui): State<UiState>,
    Extension(viewer): Extension<Viewer>,
    Path(slug): Path<String>,
    Query(stage): Query<Stage>,
    RawQuery(raw): RawQuery,
) -> Response {
    let here = format!("/movies/{slug}/search");
    let movie = match crate::ui::movie_pages::movie_by_slug(&ui, &slug).await {
        Ok(Some((movie, _))) => movie,
        Ok(None) => return other_pages::not_found_page(&ui, &viewer, &here),
        Err(error) => return page_frame::server_error(&error),
    };
    let address = format!("{}{here}", ui.url_base);
    let page = SearchPage {
        frame: PageFrame::new(
            &ui,
            &viewer,
            &format!("Interactive Search: {}", movie.title),
            "/movies",
        ),
        back: format!("{}/movies/{slug}", ui.url_base),
        back_label: "Back to Movie",
        subject: if movie.year > 0 {
            format!("{} ({})", movie.title, movie.year)
        } else {
            movie.title.clone()
        },
        episode: None,
        season: None,
        results: None,
        results_url: with_flag(&address, raw.as_deref(), "results"),
        run_url: with_flag(&address, raw.as_deref(), "run"),
        query_action: None,
        query: String::new(),
        previous: None,
        next: None,
    };
    let results = async {
        let path = format!("/api/v3/release?movieId={}", movie.id);
        let (rows, error) = match ui.api().get::<Vec<Value>>(&path).await {
            Ok(found) => (found.iter().map(movie_release_row).collect(), None),
            Err(error) => (Vec::new(), Some(error.summary())),
        };
        let no_indexers = rows.is_empty() && !has_search_indexer(&ui, "/api/v3/indexer").await;
        SearchResults {
            base: ui.url_base.to_string(),
            grab: Some(format!("{address}/grab")),
            blocklist: Some(format!("{address}/blocklist")),
            episode: None,
            season: None,
            rows,
            error,
            no_indexers,
        }
    };
    respond(stage.answer(), page, results).await
}

/// `GET /movies/{slug}/versions/{id}/search`: searches for an extra
/// version of the movie (D186), judged by the version's profile against
/// its file and downloads. The Radarr API doesn't show versions, so the
/// search runs here and keeps its results in the API's release cache
/// for the grab.
pub async fn show_movie_version(
    State(ui): State<UiState>,
    Extension(viewer): Extension<Viewer>,
    Path((slug, version_id)): Path<(String, i32)>,
    Query(stage): Query<Stage>,
    RawQuery(raw): RawQuery,
) -> Response {
    let here = format!("/movies/{slug}/versions/{version_id}/search");
    let movie = match crate::ui::movie_pages::movie_by_slug(&ui, &slug).await {
        Ok(Some((movie, _))) => movie,
        Ok(None) => return other_pages::not_found_page(&ui, &viewer, &here),
        Err(error) => return page_frame::server_error(&error),
    };
    let loaded = match load_movie_version(&ui.pool, movie.id, version_id).await {
        Ok(Some(loaded)) => loaded,
        Ok(None) => return other_pages::not_found_page(&ui, &viewer, &here),
        Err(error) => return page_frame::server_error(&error),
    };
    let version = loaded
        .version
        .as_ref()
        .map(|version| version.name.clone())
        .unwrap_or_default();
    let address = format!("{}{here}", ui.url_base);
    let page = SearchPage {
        frame: PageFrame::new(
            &ui,
            &viewer,
            &format!("Interactive Search: {} \u{2013} {version}", movie.title),
            "/movies",
        ),
        back: format!("{}/movies/{slug}", ui.url_base),
        back_label: "Back to Movie",
        subject: if movie.year > 0 {
            format!(
                "{} ({}) \u{2013} version {version}",
                movie.title, movie.year
            )
        } else {
            format!("{} \u{2013} version {version}", movie.title)
        },
        episode: None,
        season: None,
        results: None,
        results_url: with_flag(&address, raw.as_deref(), "results"),
        run_url: with_flag(&address, raw.as_deref(), "run"),
        query_action: None,
        query: String::new(),
        previous: None,
        next: None,
    };
    let results = async {
        let (rows, error) = match search_movie(&ui.pool, loaded, Mode::Interactive).await {
            Ok((mut decisions, _)) => {
                prioritize_movies(&mut decisions, Utc::now());
                ui.api().releases().store_movies(&decisions).await;
                let rows = decisions
                    .iter()
                    .enumerate()
                    .filter_map(|(weight, decision)| {
                        let weight = i32::try_from(weight).unwrap_or(i32::MAX);
                        serde_json::to_value(movie_release_routes::resource(
                            decision,
                            Some(movie.id),
                            weight,
                        ))
                        .ok()
                    })
                    .map(|item| movie_release_row(&item))
                    .collect();
                (rows, None)
            }
            Err(error) => (Vec::new(), Some(error.to_string())),
        };
        let no_indexers = rows.is_empty() && !has_search_indexer(&ui, "/api/v3/indexer").await;
        SearchResults {
            base: ui.url_base.to_string(),
            grab: Some(format!("{address}/grab")),
            blocklist: None,
            episode: None,
            season: None,
            rows,
            error,
            no_indexers,
        }
    };
    respond(stage.answer(), page, results).await
}

/// `POST /movies/{slug}/versions/{id}/search/grab`: grabs a release of
/// the version's last search for the version (`guid`, `indexerId`).
pub async fn grab_movie_version(
    State(ui): State<UiState>,
    Path((slug, version_id)): Path<(String, i32)>,
    body: Bytes,
) -> Response {
    let movie = match crate::ui::movie_pages::movie_by_slug(&ui, &slug).await {
        Ok(Some((movie, _))) => movie,
        Ok(None) => return StatusCode::NOT_FOUND.into_response(),
        Err(error) => return page_frame::server_error(&error),
    };
    let row = match movies::movie(&ui.pool, movie.id).await {
        Ok(Some(row)) => row,
        Ok(None) => return StatusCode::NOT_FOUND.into_response(),
        Err(error) => return page_frame::server_error(&error),
    };
    match movies::movie_version(&ui.pool, movie.id, version_id).await {
        Ok(Some(_)) => {}
        Ok(None) => return StatusCode::NOT_FOUND.into_response(),
        Err(error) => return page_frame::server_error(&error),
    }
    let posted = posted(&body);
    let guid = field(&posted, "guid").unwrap_or_default();
    let indexer_id = field(&posted, "indexerId")
        .and_then(|id| id.parse().ok())
        .unwrap_or_default();
    let Some(mut decision) = ui.api().releases().find_movie(indexer_id, guid).await else {
        return (
            StatusCode::BAD_REQUEST,
            "Couldn't find requested release in cache, try searching again",
        )
            .into_response();
    };
    decision.movie_id = Some(movie.id);
    let request = MovieGrabRequest {
        decision,
        movie_id: movie.id,
        version_id: Some(version_id),
        download_client_id: None,
        movie_tags: row.tags,
        recent: is_recent_movie(
            row.in_cinemas,
            row.physical_release,
            row.digital_release,
            Utc::now(),
        ),
        source: ReleaseSource::InteractiveSearch,
    };
    match movie_grab::grab_movie(&ui.pool, &request).await {
        Ok(_) => {
            Redirect::to(&format!("{}/movies/{slug}?notice=grabbed", ui.url_base)).into_response()
        }
        Err(GrabError::Database(error)) => page_frame::server_error(&error),
        Err(error) => (StatusCode::BAD_REQUEST, error.to_string()).into_response(),
    }
}

/// `GET /series/{slug}/search?episode=` or `?season=`: searches the
/// indexers and lists what they found with the decisions.
pub async fn show(
    State(ui): State<UiState>,
    Extension(viewer): Extension<Viewer>,
    Path(slug): Path<String>,
    Query(query): Query<SearchQuery>,
    Query(stage): Query<Stage>,
    RawQuery(raw): RawQuery,
) -> Response {
    let here = format!("/series/{slug}/search");
    let series = match series_summary::series_by_slug(&ui, &slug).await {
        Ok(Some((series, _))) => series,
        Ok(None) => return other_pages::not_found_page(&ui, &viewer, &here),
        Err(error) => return page_frame::server_error(&error),
    };
    let api = ui.api();
    let words = search_words(query.q.as_deref());
    let (path, subject) = match (query.episode, query.season) {
        (Some(episode), _) => {
            let found: Value = match api.get(&format!("/api/v5/episode/{episode}")).await {
                Ok(found) => found,
                Err(_) => return other_pages::not_found_page(&ui, &viewer, &here),
            };
            if found["seriesId"].as_i64() != Some(i64::from(series.id)) {
                return other_pages::not_found_page(&ui, &viewer, &here);
            }
            (
                format!("/api/v5/release?episodeId={episode}"),
                episode_label(&found),
            )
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
    let address = format!("{}{here}", ui.url_base);
    let results = async {
        let (rows, error) = match &words {
            // The user's own words (D191): API v5 has no such search, so
            // it runs here, its results kept in the API's release cache.
            Some(words) => {
                let target = match (query.episode, query.season) {
                    (Some(episode), _) => SearchTarget::Episode(episode),
                    (None, season) => SearchTarget::Season {
                        series_id: series.id,
                        season_number: season.unwrap_or_default(),
                    },
                };
                match interactive_search_text(&ui.pool, target, words).await {
                    Ok(decisions) => (series_rows(&ui, &decisions).await, None),
                    Err(error) => (Vec::new(), Some(error.to_string())),
                }
            }
            None => match api.get::<Vec<Value>>(&path).await {
                Ok(found) => (found.iter().map(release_row).collect(), None),
                Err(error) => (Vec::new(), Some(error.summary())),
            },
        };
        let no_indexers = rows.is_empty() && !has_search_indexer(&ui, "/api/v5/indexer").await;
        SearchResults {
            base: ui.url_base.to_string(),
            grab: Some(format!("{address}/grab")),
            blocklist: Some(format!("{address}/blocklist")),
            episode: query.episode,
            season: query.season,
            rows,
            error,
            no_indexers,
        }
    };
    let answer = stage.answer();
    if answer == Answer::Results {
        // The results alone need no page around them.
        return render_results(results.await);
    }
    let (previous, next) = match query.episode {
        Some(episode) => {
            let episodes: Vec<Value> = api
                .get(&format!("/api/v5/episode?seriesId={}", series.id))
                .await
                .unwrap_or_default();
            let link = |item: &Value| {
                (
                    format!(
                        "{}{here}?episode={}",
                        ui.url_base,
                        item["id"].as_i64().unwrap_or_default()
                    ),
                    episode_label(item),
                )
            };
            let (before, after) = neighbours(&episodes, i64::from(episode));
            (before.map(link), after.map(link))
        }
        None => (None, None),
    };
    let page = SearchPage {
        frame: PageFrame::new(
            &ui,
            &viewer,
            &format!("Interactive Search: {}", series.title),
            &here,
        ),
        back: format!("{}/series/{slug}", ui.url_base),
        back_label: "Back to Series",
        subject,
        episode: query.episode,
        season: query.season,
        results: None,
        results_url: with_flag(&address, raw.as_deref(), "results"),
        run_url: with_flag(&address, raw.as_deref(), "run"),
        query_action: Some(address.clone()),
        query: words.clone().unwrap_or_default(),
        previous,
        next,
    };
    respond(answer, page, results).await
}

/// The series and version of `/series/{slug}/versions/{id}/...`.
async fn series_version(
    ui: &UiState,
    slug: &str,
    version_id: i32,
) -> Result<Option<(i32, denkeeper_db::library::SeriesVersionRow)>, Response> {
    let Some(series_id) = denkeeper_db::library::series_id_by_slug(&ui.pool, slug)
        .await
        .map_err(|error| page_frame::server_error(&error))?
    else {
        return Ok(None);
    };
    Ok(
        denkeeper_db::library::series_version(&ui.pool, series_id, version_id)
            .await
            .map_err(|error| page_frame::server_error(&error))?
            .map(|version| (series_id, version)),
    )
}

/// `GET /series/{slug}/versions/{id}/search?episode=` or `?season=`:
/// searches for an extra version of the series (D186), judged by the
/// version's profile against its files and downloads. API v5 doesn't
/// show versions, so the search runs here and keeps its results in the
/// API's release cache for the grab.
pub async fn show_series_version(
    State(ui): State<UiState>,
    Extension(viewer): Extension<Viewer>,
    Path((slug, version_id)): Path<(String, i32)>,
    Query(query): Query<SearchQuery>,
    Query(stage): Query<Stage>,
    RawQuery(raw): RawQuery,
) -> Response {
    let here = format!("/series/{slug}/versions/{version_id}/search");
    let (series_id, version) = match series_version(&ui, &slug, version_id).await {
        Ok(Some(found)) => found,
        Ok(None) => return other_pages::not_found_page(&ui, &viewer, &here),
        Err(response) => return response,
    };
    let title = match denkeeper_db::library::series_search_info(&ui.pool, series_id).await {
        Ok(Some(info)) => info.title,
        Ok(None) => return other_pages::not_found_page(&ui, &viewer, &here),
        Err(error) => return page_frame::server_error(&error),
    };
    let (target, subject) = match (query.episode, query.season) {
        (Some(episode), _) => {
            let filter = denkeeper_db::library::EpisodeFilter {
                series_ids: Some(vec![series_id]),
                episode_ids: Some(vec![episode]),
                ..denkeeper_db::library::EpisodeFilter::default()
            };
            let Some(view) = denkeeper_db::library::episode_views(&ui.pool, &filter)
                .await
                .ok()
                .and_then(|views| views.into_iter().next())
            else {
                return other_pages::not_found_page(&ui, &viewer, &here);
            };
            (
                SearchTarget::Episode(episode),
                format!(
                    "{}x{:02} - {}",
                    view.season_number,
                    view.episode_number,
                    view.title.as_deref().unwrap_or("TBA")
                ),
            )
        }
        (None, Some(season)) => (
            SearchTarget::Season {
                series_id,
                season_number: season,
            },
            if season == 0 {
                "Specials".to_owned()
            } else {
                format!("Season {season}")
            },
        ),
        (None, None) => return other_pages::not_found_page(&ui, &viewer, &here),
    };
    let name = version.name.clone();
    let address = format!("{}{here}", ui.url_base);
    let page = SearchPage {
        frame: PageFrame::new(
            &ui,
            &viewer,
            &format!("Interactive Search: {title} \u{2013} {name}"),
            "/series",
        ),
        back: format!("{}/series/{slug}", ui.url_base),
        back_label: "Back to Series",
        subject: format!("{subject} \u{2013} version {name}"),
        episode: query.episode,
        season: query.season,
        results: None,
        results_url: with_flag(&address, raw.as_deref(), "results"),
        run_url: with_flag(&address, raw.as_deref(), "run"),
        query_action: None,
        query: String::new(),
        previous: None,
        next: None,
    };
    let results = async {
        let (rows, error) = match interactive_search_for(&ui.pool, target, Some(version)).await {
            Ok(decisions) => (series_rows(&ui, &decisions).await, None),
            Err(error) => (Vec::new(), Some(error.to_string())),
        };
        let no_indexers = rows.is_empty() && !has_search_indexer(&ui, "/api/v5/indexer").await;
        SearchResults {
            base: ui.url_base.to_string(),
            grab: Some(format!("{address}/grab")),
            blocklist: None,
            episode: query.episode,
            season: query.season,
            rows,
            error,
            no_indexers,
        }
    };
    respond(stage.answer(), page, results).await
}

/// `POST /series/{slug}/versions/{id}/search/grab`: grabs a release of
/// the version's last search for the version (`guid`, `indexerId`, and
/// the `episode` searched, for a release whose episodes weren't parsed).
pub async fn grab_series_version(
    State(ui): State<UiState>,
    Path((slug, version_id)): Path<(String, i32)>,
    body: Bytes,
) -> Response {
    let (series_id, _) = match series_version(&ui, &slug, version_id).await {
        Ok(Some(found)) => found,
        Ok(None) => return StatusCode::NOT_FOUND.into_response(),
        Err(response) => return response,
    };
    let posted = posted(&body);
    let guid = field(&posted, "guid").unwrap_or_default();
    let indexer_id = field(&posted, "indexerId")
        .and_then(|id| id.parse().ok())
        .unwrap_or_default();
    let Some(decision) = ui.api().releases().find(indexer_id, guid).await else {
        return (
            StatusCode::BAD_REQUEST,
            "Couldn't find requested release in cache, try searching again",
        )
            .into_response();
    };
    let searched: Option<i32> = field(&posted, "episode").and_then(|id| id.parse().ok());
    let episode_ids = if decision.series_id == Some(series_id) && !decision.episode_ids.is_empty() {
        decision.episode_ids.clone()
    } else if let Some(episode) = searched {
        vec![episode]
    } else {
        return (
            StatusCode::BAD_REQUEST,
            "Unable to parse episodes in the release",
        )
            .into_response();
    };
    let filter = denkeeper_db::library::EpisodeFilter {
        series_ids: Some(vec![series_id]),
        episode_ids: Some(episode_ids.clone()),
        ..denkeeper_db::library::EpisodeFilter::default()
    };
    let views = match denkeeper_db::library::episode_views(&ui.pool, &filter).await {
        Ok(views) => views,
        Err(error) => return page_frame::server_error(&error),
    };
    if views.len() != episode_ids.len() {
        return (
            StatusCode::BAD_REQUEST,
            "Episodes must belong to the series",
        )
            .into_response();
    }
    let recent_since = Utc::now() - RECENT_EPISODE_WINDOW;
    let series_tags = match denkeeper_db::library::series_search_info(&ui.pool, series_id).await {
        Ok(info) => info.map(|info| info.tags).unwrap_or_default(),
        Err(error) => return page_frame::server_error(&error),
    };
    let request = GrabRequest {
        decision,
        series_id,
        episode_ids,
        declared: false,
        download_client_id: None,
        series_tags,
        recent: views
            .iter()
            .any(|view| view.air_date_utc.is_some_and(|aired| aired >= recent_since)),
        source: ReleaseSource::InteractiveSearch,
        version_id: Some(version_id),
    };
    match crate::search::grab::grab(&ui.pool, &request).await {
        Ok(_) => Redirect::to(&format!(
            "{}/series/{slug}?notice=grabbedVersion#versions",
            ui.url_base
        ))
        .into_response(),
        Err(GrabError::Database(error)) => page_frame::server_error(&error),
        Err(error) => (StatusCode::BAD_REQUEST, error.to_string()).into_response(),
    }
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

/// `POST /movies/{slug}/search/grab`: grabs a release from the movie's
/// last search (`guid`, `indexerId`) for it, then back to the movie.
pub async fn grab_movie(
    State(ui): State<UiState>,
    Extension(client): Extension<ClientInfo>,
    Path(slug): Path<String>,
    body: Bytes,
) -> Response {
    let movie = match crate::ui::movie_pages::movie_by_slug(&ui, &slug).await {
        Ok(Some((movie, _))) => movie,
        Ok(None) => return StatusCode::NOT_FOUND.into_response(),
        Err(error) => return page_frame::server_error(&error),
    };
    let posted = posted(&body);
    let request = json!({
        "guid": field(&posted, "guid").unwrap_or_default(),
        "indexerId": number(&posted, "indexerId"),
        "movieId": movie.id,
    });
    match ui
        .api()
        .send(
            Method::POST,
            "/api/v3/release",
            Some(&request),
            Some(&client),
        )
        .await
    {
        Ok(_) => {
            Redirect::to(&format!("{}/movies/{slug}?notice=grabbed", ui.url_base)).into_response()
        }
        // The movie is named, so a 404 is the release gone from the cache.
        Err(ApiCallError::NotFound) => (
            StatusCode::BAD_REQUEST,
            "Couldn't find requested release in cache, try searching again",
        )
            .into_response(),
        Err(error) => (StatusCode::BAD_REQUEST, error.summary()).into_response(),
    }
}

/// The message a release blocklisted from search results keeps (D191).
const BLOCKLISTED_FROM_SEARCH: &str = "Blocklisted from search results";

/// `POST /series/{slug}/search/blocklist` (D191; Radarr #5911 for both
/// libraries): the release from the last search (`guid`, `indexerId`)
/// goes on the series' blocklist for the episodes it holds, so no search
/// or RSS sync grabs it again; then back to the series.
pub async fn blocklist(
    State(ui): State<UiState>,
    Path(slug): Path<String>,
    body: Bytes,
) -> Response {
    let series = match series_summary::series_by_slug(&ui, &slug).await {
        Ok(Some((series, _))) => series,
        Ok(None) => return StatusCode::NOT_FOUND.into_response(),
        Err(error) => return page_frame::server_error(&error),
    };
    let posted = posted(&body);
    let guid = field(&posted, "guid").unwrap_or_default();
    let indexer_id = field(&posted, "indexerId")
        .and_then(|id| id.parse().ok())
        .unwrap_or_default();
    let Some(decision) = ui.api().releases().find(indexer_id, guid).await else {
        return (
            StatusCode::BAD_REQUEST,
            "Couldn't find requested release in cache, try searching again",
        )
            .into_response();
    };
    // A words search (D191) can find another series' releases: their
    // episodes aren't this series', so then only the searched episode,
    // when it is this series' (D192), as `grab_series_version` does.
    let episode_ids = if decision.series_id == Some(series.id) {
        decision.episode_ids.clone()
    } else {
        let searched: Option<i32> = field(&posted, "episode").and_then(|id| id.parse().ok());
        match searched {
            Some(episode) => {
                let filter = denkeeper_db::library::EpisodeFilter {
                    series_ids: Some(vec![series.id]),
                    episode_ids: Some(vec![episode]),
                    ..denkeeper_db::library::EpisodeFilter::default()
                };
                match denkeeper_db::library::episode_views(&ui.pool, &filter).await {
                    Ok(views) if views.len() == 1 => vec![episode],
                    Ok(_) => Vec::new(),
                    Err(error) => return page_frame::server_error(&error),
                }
            }
            None => Vec::new(),
        }
    };
    let release = &decision.release;
    let row = crate::search::release_blocklist::from_decision(
        &decision,
        series.id,
        episode_ids,
        BLOCKLISTED_FROM_SEARCH.to_owned(),
        "InteractiveSearch",
    );
    let inserted = match ui.pool.acquire().await {
        Ok(mut connection) => row.insert(&mut connection).await,
        Err(error) => Err(error),
    };
    match inserted {
        Ok(_) => {
            tracing::info!(title = %release.title, "release blocklisted from search results");
            Redirect::to(&format!("{}/series/{slug}?notice=blocklisted", ui.url_base))
                .into_response()
        }
        Err(error) => page_frame::server_error(&error),
    }
}

/// `POST /movies/{slug}/search/blocklist` (D191; Radarr #5911): the
/// release from the movie's last search goes on its blocklist, then back
/// to the movie.
pub async fn blocklist_movie(
    State(ui): State<UiState>,
    Path(slug): Path<String>,
    body: Bytes,
) -> Response {
    let movie = match crate::ui::movie_pages::movie_by_slug(&ui, &slug).await {
        Ok(Some((movie, _))) => movie,
        Ok(None) => return StatusCode::NOT_FOUND.into_response(),
        Err(error) => return page_frame::server_error(&error),
    };
    let posted = posted(&body);
    let guid = field(&posted, "guid").unwrap_or_default();
    let indexer_id = field(&posted, "indexerId")
        .and_then(|id| id.parse().ok())
        .unwrap_or_default();
    let Some(decision) = ui.api().releases().find_movie(indexer_id, guid).await else {
        return (
            StatusCode::BAD_REQUEST,
            "Couldn't find requested release in cache, try searching again",
        )
            .into_response();
    };
    let release = &decision.release;
    let quality = decision
        .parsed
        .as_ref()
        .map_or_else(Default::default, |parsed| parsed.quality);
    let row = movies::NewMovieBlocklist {
        movie_id: movie.id,
        source_title: release.title.clone(),
        quality_id: quality.quality.id,
        revision_version: i16::try_from(quality.revision.version).unwrap_or(1),
        revision_real: i16::try_from(quality.revision.real).unwrap_or(0),
        revision_is_repack: quality.revision.is_repack,
        languages: decision.languages.clone(),
        published_date: Some(release.publish_date),
        size: Some(release.size),
        protocol: release.protocol.as_str().to_owned(),
        indexer: Some(decision.source.name.clone()).filter(|name| !name.is_empty()),
        indexer_flags: release.indexer_flags.radarr_bits(),
        message: Some(BLOCKLISTED_FROM_SEARCH.to_owned()),
        torrent_info_hash: release.info_hash.clone(),
    };
    let inserted = match ui.pool.acquire().await {
        Ok(mut connection) => row.insert(&mut connection).await,
        Err(error) => Err(error),
    };
    match inserted {
        Ok(_) => {
            tracing::info!(title = %release.title, "release blocklisted from search results");
            Redirect::to(&format!("{}/movies/{slug}?notice=blocklisted", ui.url_base))
                .into_response()
        }
        Err(error) => page_frame::server_error(&error),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The variants keep the page's own query (D220).
    #[test]
    fn variants_keep_the_query() {
        assert_eq!(
            with_flag("/series/a/search", Some("episode=4&q=x+y"), "results"),
            "/series/a/search?episode=4&q=x+y&results=1",
            "after the page's query"
        );
        assert_eq!(
            with_flag("/movies/b/search", None, "run"),
            "/movies/b/search?run=1",
            "without a query"
        );
        assert_eq!(
            with_flag("/movies/b/search", Some(""), "run"),
            "/movies/b/search?run=1",
            "with an empty query"
        );
        let stage = |results: Option<&str>, run: Option<&str>| Stage {
            results: results.map(str::to_owned),
            run: run.map(str::to_owned),
        };
        assert_eq!(stage(None, None).answer(), Answer::Waiting, "no flag");
        assert_eq!(stage(Some("1"), None).answer(), Answer::Results, "results");
        assert_eq!(stage(None, Some("1")).answer(), Answer::Full, "run");
        assert_eq!(
            stage(Some("1"), Some("1")).answer(),
            Answer::Results,
            "the fragment wins"
        );
        assert_eq!(
            stage(Some("0"), None).answer(),
            Answer::Waiting,
            "results=0 is off"
        );
        assert_eq!(
            stage(None, Some("")).answer(),
            Answer::Waiting,
            "an empty run is off"
        );
        assert_eq!(
            stage(Some("yes"), Some("1")).answer(),
            Answer::Full,
            "only 1 turns results on"
        );
    }

    #[test]
    fn search_words_are_trimmed_and_capped() {
        assert_eq!(search_words(None), None);
        assert_eq!(search_words(Some("   ")), None);
        assert_eq!(
            search_words(Some("  Possible Agents ")).as_deref(),
            Some("Possible Agents")
        );
        let long = "é".repeat(MAX_QUERY_CHARS + 50);
        let cut = search_words(Some(&long)).unwrap();
        assert_eq!(cut.chars().count(), MAX_QUERY_CHARS, "by characters");
        let spaced = format!("{} tail", "a".repeat(MAX_QUERY_CHARS - 1));
        assert_eq!(
            search_words(Some(&spaced)).unwrap(),
            "a".repeat(MAX_QUERY_CHARS - 1),
            "no trailing space after the cut"
        );
    }

    /// Seasons step into each other; specials only among themselves.
    #[test]
    fn neighbours_by_season_and_number() {
        let episode = |id: i64, season: i64, number: i64| json!({"id": id, "seasonNumber": season, "episodeNumber": number});
        let episodes = [
            episode(4, 2, 1),
            episode(1, 1, 1),
            episode(9, 0, 1),
            episode(2, 1, 2),
            episode(8, 0, 2),
        ];
        let ids = |(before, after): (Option<&Value>, Option<&Value>)| {
            (
                before.and_then(|e| e["id"].as_i64()),
                after.and_then(|e| e["id"].as_i64()),
            )
        };
        assert_eq!(ids(neighbours(&episodes, 1)), (None, Some(2)));
        assert_eq!(ids(neighbours(&episodes, 2)), (Some(1), Some(4)));
        assert_eq!(ids(neighbours(&episodes, 4)), (Some(2), None));
        assert_eq!(ids(neighbours(&episodes, 9)), (None, Some(8)));
        assert_eq!(ids(neighbours(&episodes, 77)), (None, None));
    }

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
