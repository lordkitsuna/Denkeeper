//! The web UI against a real PostgreSQL 19: sign-in, sessions, access
//! rules and the pages (D29), one module per area. This root builds the
//! app the tests use and holds the helpers several areas share.
//! Run: DATABASE_URL=postgres://... cargo test -p denkeeper-server --features db-tests --test ui
#![cfg(feature = "db-tests")]
// Test code, which STYLE.md exempts from `expect` over `unwrap`.
#![allow(clippy::unwrap_used)]

mod activity;
mod cleanup;
mod import_lists;
mod library_reset;
mod movies;
mod music;
mod profiles;
mod providers;
mod search;
mod season_packs;
mod series;
mod settings;
mod sidebar_activity;
mod sign_in;
mod system;
mod tags;
mod upstream_import;

use std::sync::Arc;

use axum::Router;
use axum::body::{self, Body};
use axum::http::{Request, StatusCode, header};
use denkeeper_db::Secret;
use denkeeper_db::sqlx::PgPool;
use denkeeper_fakes::tmdb::FakeTmdb;
use denkeeper_metadata::musicbrainz::mb_client::MusicBrainzClient;
use denkeeper_metadata::tmdb::TmdbClient;
use denkeeper_server::credentials::{self, InitialUser};
use denkeeper_server::logs::log_files::LogFiles;
use denkeeper_server::ui::ui_state::UiState;
use denkeeper_test_support::app::TestApp;
use denkeeper_test_support::fixtures::SHOW;
use denkeeper_test_support::html;
use denkeeper_test_support::page::{Call, PASSWORD, Reply, send};
use serde_json::{Value, json};
use tower::ServiceExt;

pub(crate) const LOCAL: &str = "192.168.1.20:50000";

pub(crate) fn app(pool: &PgPool, url_base: &str) -> Router {
    app_with_tmdb(pool, url_base, None)
}

pub(crate) fn app_with_tmdb(
    pool: &PgPool,
    url_base: &str,
    tmdb: Option<Arc<TmdbClient>>,
) -> Router {
    app_with_ui(pool, url_base, tmdb, UiState::new(pool.clone()), None)
}

pub(crate) fn app_with_ui(
    pool: &PgPool,
    url_base: &str,
    tmdb: Option<Arc<TmdbClient>>,
    ui: UiState,
    log_files: Option<LogFiles>,
) -> Router {
    app_with_all(pool, url_base, tmdb, ui, log_files, None)
}

/// The commands the pages queue, with handlers that do nothing.
const STUB_COMMANDS: &[&str] = &[
    "RefreshSeries",
    "RescanSeries",
    "SeriesSearch",
    "SeasonSearch",
    "EpisodeSearch",
    "MissingEpisodeSearch",
    "CutoffUnmetEpisodeSearch",
    "RssSync",
    "ImportSonarr",
    "ImportRadarr",
    "ImportLidarr",
    "ImportLibrary",
    "IdentifyMusicFolders",
    "AddMusicFolders",
    "RenameFiles",
    "RenameSeries",
    "RefreshMonitoredDownloads",
    "ClearLog",
    "ImportListSync",
    "MoveSeries",
    "ManualImport",
    "RefreshMovie",
    "RescanMovie",
    "MoviesSearch",
    "MovieVersionsSearch",
    "SeriesVersionsSearch",
    "RemoveDeletedDownloads",
    "MissingMoviesSearch",
    "CutoffUnmetMoviesSearch",
    "RenameMovie",
    "RefreshCollections",
    "RefreshArtist",
    "RefreshAlbum",
    "AlbumSearch",
    "MissingAlbumSearch",
    "CutoffUnmetAlbumSearch",
    "ArtistSearch",
    "RetagFiles",
    "ConvertHardlinksToReflinks",
];

pub(crate) fn app_with_all(
    pool: &PgPool,
    url_base: &str,
    tmdb: Option<Arc<TmdbClient>>,
    ui: UiState,
    log_files: Option<LogFiles>,
    musicbrainz: Option<Arc<MusicBrainzClient>>,
) -> Router {
    test_app(pool, url_base, tmdb, ui, log_files, musicbrainz).router()
}

/// The app [`app_with_all`] serves, for a test that adds to it (its
/// folders).
pub(crate) fn test_app(
    pool: &PgPool,
    url_base: &str,
    tmdb: Option<Arc<TmdbClient>>,
    ui: UiState,
    log_files: Option<LogFiles>,
    musicbrainz: Option<Arc<MusicBrainzClient>>,
) -> TestApp {
    TestApp::new(pool.clone())
        .with_api_key(&"k".repeat(32))
        .with_stub_commands(STUB_COMMANDS)
        .with_url_base(url_base)
        .with_allowed_hosts("denkeeper.lan")
        .with_tmdb(tmdb)
        .with_musicbrainz(musicbrainz)
        .with_ui(ui)
        .with_log_files(log_files)
}

/// The settings row (made by the API key at start) and the account.
pub(crate) async fn setup(pool: &PgPool) {
    denkeeper_db::host_settings::api_key(pool).await.unwrap();
    let created =
        credentials::ensure_initial_user(pool, None, Some(&Secret::new(PASSWORD.to_owned())))
            .await
            .unwrap();
    assert_eq!(
        created,
        InitialUser::Configured {
            username: "denkeeper".to_owned()
        },
        "a fresh database gets the default account"
    );
}

pub(crate) async fn add_series(pool: &PgPool, title: &str, monitored: bool) {
    use denkeeper_db::library::{MetadataProvider, NewSeries, SeriesType};

    let mut connection = pool.acquire().await.unwrap();
    denkeeper_db::library::insert_series(
        &mut connection,
        &NewSeries {
            title: title.to_owned(),
            sort_title: title.to_lowercase(),
            clean_title: title.to_lowercase().replace(' ', ""),
            title_slug: title.to_lowercase().replace(' ', "-"),
            path: format!("/tv/{title}"),
            metadata_provider: MetadataProvider::Tmdb,
            series_type: SeriesType::Standard,
            quality_profile_id: 1,
            monitored,
            season_folder: true,
        },
    )
    .await
    .unwrap();
}

pub(crate) fn serve_show(fake: &FakeTmdb) {
    fake.serve(
        &format!("/tv/{SHOW}"),
        json!({
            "id": SHOW, "name": "Possible Agents", "original_name": "Possible Agents",
            "overview": "Two agents, one bag of tricks.",
            "status": "Ended", "first_air_date": "2002-06-07", "last_air_date": "2002-07-07",
            "episode_run_time": [22], "genres": [{"id": 16, "name": "Animation"}],
            "networks": [{"id": 1, "name": "Imaginary Channel"}], "origin_country": ["US"],
            "original_language": "en", "poster_path": "/poster.jpg", "vote_average": 7.5, "vote_count": 100,
            "seasons": [{"season_number": 1}],
            "external_ids": {"tvdb_id": 70001, "imdb_id": "tt0000001"},
            "episode_groups": {"results": []}
        }),
    );
    let episode = |id: i64, number: i32| {
        json!({"id": id, "season_number": 1, "episode_number": number,
               "name": format!("Mission {number}"), "air_date": format!("2002-06-1{number}"),
               "runtime": 22, "episode_type": "standard"})
    };
    fake.serve(
        &format!("/tv/{SHOW}/season/1"),
        json!({"season_number": 1, "episodes": [episode(1101, 1), episode(1102, 2)]}),
    );
    fake.serve(
        "/search/tv",
        json!({"page": 1, "total_pages": 1, "results": [
            {"id": SHOW, "name": "Possible Agents", "first_air_date": "2002-06-07", "poster_path": "/poster.jpg"}]}),
    );
}

pub(crate) async fn signed_in(
    app: &Router,
    method: &str,
    uri: &str,
    cookie: &str,
    form: Option<&str>,
) -> Reply {
    let mut call = match form {
        Some(form) => Call::post(uri, form),
        None => Call::get(uri),
    };
    call.method = method;
    call.cookie = Some(cookie);
    send(app, call).await
}

pub(crate) async fn api_json(app: &Router, uri: &str) -> Value {
    let request = Request::get(uri)
        .header("X-Api-Key", "k".repeat(32))
        .body(Body::empty())
        .unwrap();
    let response = app.clone().oneshot(request).await.unwrap();
    let bytes = body::to_bytes(response.into_body(), 1 << 20).await.unwrap();
    serde_json::from_slice(&bytes).unwrap()
}

pub(crate) async fn api_post(app: &Router, uri: &str, body: &Value) -> (StatusCode, Value) {
    let request = Request::post(uri)
        .header("X-Api-Key", "k".repeat(32))
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(body.to_string()))
        .unwrap();
    let response = app.clone().oneshot(request).await.unwrap();
    let status = response.status();
    let bytes = body::to_bytes(response.into_body(), 1 << 20).await.unwrap();
    (
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    )
}

/// How the button labelled `label` (its `aria-label`, else its text) in
/// `markup` acts (D250): its `data-inline` value, `Some("")` in place,
/// `Some("messages")` swapping only the messages, `None` for a button
/// that posts and reloads the page, or that isn't there.
pub(crate) fn inline_of(markup: &str, label: &str) -> Option<String> {
    html::elements(markup, "button")
        .iter()
        .find(|button| {
            button
                .attribute("aria-label")
                .map_or_else(|| button.text() == label, |own| own == label)
        })
        .and_then(|button| button.attribute("data-inline"))
        .map(str::to_owned)
}

/// The markup inside `markup`'s `tag` element with the id `id`, when it
/// is a region an in-place action swaps (D250); `None` when it isn't one,
/// or isn't there.
pub(crate) fn inline_region<'a>(markup: &'a str, tag: &str, id: &str) -> Option<&'a str> {
    html::elements(markup, tag)
        .into_iter()
        .find(|element| element.attribute("id") == Some(id))
        .filter(|element| element.has_attribute("data-inline-region"))
        .map(|element| element.inner_html())
}
