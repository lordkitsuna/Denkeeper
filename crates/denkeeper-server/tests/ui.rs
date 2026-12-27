//! The web UI against a real PostgreSQL 19: sign-in, sessions, access
//! rules and the pages (D29).
//! Run: DATABASE_URL=postgres://... cargo test -p denkeeper-server --features db-tests --test ui
#![cfg(feature = "db-tests")]
// Test code, which STYLE.md exempts from `expect` over `unwrap`.
#![allow(clippy::unwrap_used)]

// The fake TMDB lives with the metadata crate's tests.
#[path = "../../denkeeper-metadata/tests/support/mod.rs"]
mod support;

// The fake MusicBrainz too.
#[path = "../../denkeeper-metadata/tests/support/music_brainz.rs"]
mod music_brainz;

// The fake Transmission lives with the download crate's tests.
#[path = "../../denkeeper-download/tests/support/mod.rs"]
#[allow(
    dead_code,
    reason = "shared with denkeeper-download's tests, which use more of it"
)]
mod transmission_support;

// The fake Newznab/Torznab server lives with the indexer crate's tests.
#[path = "../../denkeeper-indexers/tests/support/mod.rs"]
#[allow(
    dead_code,
    reason = "shared with denkeeper-indexers' tests, which use more of it"
)]
mod indexer_support;

// The fake webhook receiver lives with the notification crate's tests.
#[path = "../../denkeeper-notifications/tests/support/mod.rs"]
#[allow(
    dead_code,
    reason = "shared with denkeeper-notifications' tests, which use more of it"
)]
mod receiver_support;

use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use axum::Router;
use axum::body::{self, Body};
use axum::extract::ConnectInfo;
use axum::http::{Request, StatusCode, header};
use denkeeper_db::Secret;
use denkeeper_db::commands::{CommandFlags, Registry};
use denkeeper_db::history::HistoryEventType;
use denkeeper_db::sqlx::PgPool;
use denkeeper_metadata::musicbrainz::mb_client::MusicBrainzClient;
use denkeeper_metadata::tmdb::TmdbClient;
use denkeeper_server::api::ApiState;
use denkeeper_server::app_state::AppState;
use denkeeper_server::client_info::Peer;
use denkeeper_server::config::Config;
use denkeeper_server::credentials::{self, InitialUser};
use denkeeper_server::logs::log_files::LogFiles;
use denkeeper_server::ping::FixedHealth;
use denkeeper_server::ui::ui_state::UiState;
use serde_json::{Value, json};
use support::FakeTmdb;
use tower::ServiceExt;

const PASSWORD: &str = "correct horse battery";
const REMOTE: &str = "203.0.113.7:50000";
const LOCAL: &str = "192.168.1.20:50000";

fn app(pool: &PgPool, url_base: &str) -> Router {
    app_with_tmdb(pool, url_base, None)
}

fn app_with_tmdb(pool: &PgPool, url_base: &str, tmdb: Option<Arc<TmdbClient>>) -> Router {
    app_with_ui(pool, url_base, tmdb, UiState::new(pool.clone()), None)
}

fn app_with_ui(
    pool: &PgPool,
    url_base: &str,
    tmdb: Option<Arc<TmdbClient>>,
    ui: UiState,
    log_files: Option<LogFiles>,
) -> Router {
    app_with_all(pool, url_base, tmdb, ui, log_files, None)
}

fn app_with_musicbrainz(pool: &PgPool, musicbrainz: Arc<MusicBrainzClient>) -> Router {
    app_with_all(
        pool,
        "",
        None,
        UiState::new(pool.clone()),
        None,
        Some(musicbrainz),
    )
}

fn app_with_all(
    pool: &PgPool,
    url_base: &str,
    tmdb: Option<Arc<TmdbClient>>,
    ui: UiState,
    log_files: Option<LogFiles>,
    musicbrainz: Option<Arc<MusicBrainzClient>>,
) -> Router {
    let mut registry = Registry::new();
    for name in [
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
    ] {
        registry.register(name, CommandFlags::default(), |_| async { Ok(None) });
    }
    let env = [
        ("DENKEEPER_URL_BASE", url_base.to_owned()),
        ("DENKEEPER_ALLOWED_HOSTS", "denkeeper.lan".to_owned()),
    ];
    let config = Config::from_sources(None, |name| {
        env.iter()
            .find(|(key, _)| *key == name)
            .map(|(_, value)| value.clone())
    })
    .unwrap();
    denkeeper_server::app::router(
        &config.server,
        AppState {
            health: Arc::new(FixedHealth::Healthy),
            ui,
            api: ApiState {
                api_key: Arc::new(Secret::new("k".repeat(32))),
                limited_key: Default::default(),
                pool: pool.clone(),
                registry: Arc::new(registry),
                url_base: url_base.into(),
                tmdb,
                musicbrainz,
                releases: Arc::default(),
                log_files,
                lifecycle: Default::default(),
            },
        },
    )
}

/// The settings row (made by the API key at start) and the account.
async fn setup(pool: &PgPool) {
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

struct Reply {
    status: StatusCode,
    location: Option<String>,
    set_cookie: Vec<String>,
    body: String,
}

struct Call<'a> {
    method: &'a str,
    uri: &'a str,
    peer: &'a str,
    /// The `Host` header.
    host: &'a str,
    cookie: Option<&'a str>,
    origin: Option<&'a str>,
    form: Option<&'a str>,
    /// Other headers (`Sec-Fetch-Site`, `Referer`).
    headers: &'a [(&'static str, &'a str)],
}

impl<'a> Call<'a> {
    fn get(uri: &'a str) -> Self {
        Self {
            method: "GET",
            uri,
            peer: REMOTE,
            host: "sonarr.test",
            cookie: None,
            origin: None,
            form: None,
            headers: &[],
        }
    }

    fn post(uri: &'a str, form: &'a str) -> Self {
        Self {
            method: "POST",
            uri,
            peer: REMOTE,
            host: "sonarr.test",
            cookie: None,
            origin: Some("http://sonarr.test"),
            form: Some(form),
            headers: &[],
        }
    }
}

async fn send(app: &Router, call: Call<'_>) -> Reply {
    let mut request = Request::builder()
        .method(call.method)
        .uri(call.uri)
        .header(header::HOST, call.host);
    if let Some(cookie) = call.cookie {
        request = request.header(header::COOKIE, cookie);
    }
    if let Some(origin) = call.origin {
        request = request.header(header::ORIGIN, origin);
    }
    for (name, value) in call.headers {
        request = request.header(*name, *value);
    }
    let body = match call.form {
        Some(form) => {
            request = request.header(header::CONTENT_TYPE, "application/x-www-form-urlencoded");
            Body::from(form.to_owned())
        }
        None => Body::empty(),
    };
    let mut request = request.body(body).unwrap();
    let peer: SocketAddr = call.peer.parse().unwrap();
    request
        .extensions_mut()
        .insert(ConnectInfo(Peer::Tcp(peer)));
    let response = app.clone().oneshot(request).await.unwrap();
    let status = response.status();
    let location = response
        .headers()
        .get(header::LOCATION)
        .map(|value| value.to_str().unwrap().to_owned());
    let set_cookie = response
        .headers()
        .get_all(header::SET_COOKIE)
        .iter()
        .map(|value| value.to_str().unwrap().to_owned())
        .collect();
    let bytes = body::to_bytes(response.into_body(), 1 << 20).await.unwrap();
    Reply {
        status,
        location,
        set_cookie,
        body: String::from_utf8(bytes.to_vec()).unwrap(),
    }
}

/// Signs in and returns the `name=value` cookie.
async fn sign_in(app: &Router, remember: bool) -> String {
    let form = format!(
        "username=Denkeeper&password={}&returnUrl=%2Fseries{}",
        PASSWORD.replace(' ', "+"),
        if remember { "&rememberMe=on" } else { "" }
    );
    let reply = send(app, Call::post("/login", &form)).await;
    assert_eq!(reply.status, StatusCode::SEE_OTHER, "{}", reply.body);
    assert_eq!(
        reply.location.as_deref(),
        Some("/series"),
        "back where it was going"
    );
    let cookie = &reply.set_cookie[0];
    assert!(
        cookie.contains("HttpOnly") && cookie.contains("SameSite=Lax"),
        "{cookie}"
    );
    assert_eq!(cookie.contains("Max-Age=604800"), remember, "{cookie}");
    cookie.split(';').next().unwrap().to_owned()
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn pages_need_a_session_and_signing_in_returns_to_them(pool: PgPool) {
    setup(&pool).await;
    let app = app(&pool, "");
    let reply = send(&app, Call::get("/series?q=a")).await;
    assert_eq!(reply.status, StatusCode::SEE_OTHER);
    assert_eq!(
        reply.location.as_deref(),
        Some("/login?returnUrl=/series%3Fq%3Da")
    );
    let login = send(&app, Call::get("/login?returnUrl=/series")).await;
    assert_eq!(login.status, StatusCode::OK);
    assert!(
        login.body.contains(r#"name="returnUrl" value="/series""#),
        "{}",
        login.body
    );

    let cookie = sign_in(&app, true).await;
    let mut call = Call::get("/series");
    call.cookie = Some(&cookie);
    let page = send(&app, call).await;
    assert_eq!(page.status, StatusCode::OK);
    assert!(page.body.contains("No series yet"), "{}", page.body);
    assert!(
        page.body.contains(">denkeeper</span>"),
        "the account is shown"
    );
    assert!(
        page.set_cookie[0].contains("Max-Age=604800"),
        "a remembered session slides"
    );

    // Signed in, the login page moves on.
    let mut call = Call::get("/login?returnUrl=//evil.example");
    call.cookie = Some(&cookie);
    let reply = send(&app, call).await;
    assert_eq!(reply.location.as_deref(), Some("/"), "never off-site");

    // Signing out ends the session for good.
    let mut call = Call::post("/logout", "");
    call.cookie = Some(&cookie);
    let reply = send(&app, call).await;
    assert_eq!(reply.location.as_deref(), Some("/login"));
    assert!(reply.set_cookie[0].contains("Max-Age=0"));
    let mut call = Call::get("/series");
    call.cookie = Some(&cookie);
    assert_eq!(send(&app, call).await.status, StatusCode::SEE_OTHER);
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn wrong_passwords_lock_the_address_out(pool: PgPool) {
    setup(&pool).await;
    let app = app(&pool, "");
    for _ in 0..5 {
        let reply = send(
            &app,
            Call::post("/login", "username=denkeeper&password=nope"),
        )
        .await;
        assert_eq!(reply.status, StatusCode::UNAUTHORIZED);
        assert!(reply.body.contains("Incorrect username or password."));
        assert!(
            reply.body.contains(r#"value="denkeeper""#),
            "the name is kept"
        );
    }
    let form = format!("username=denkeeper&password={}", PASSWORD.replace(' ', "+"));
    let reply = send(&app, Call::post("/login", &form)).await;
    assert_eq!(
        reply.status,
        StatusCode::TOO_MANY_REQUESTS,
        "even the right password"
    );
    assert!(
        reply.body.contains("Try again in 5 minute(s)"),
        "{}",
        reply.body
    );
    let mut call = Call::post("/login", &form);
    call.peer = "198.51.100.1:4000";
    assert_eq!(
        send(&app, call).await.status,
        StatusCode::SEE_OTHER,
        "other addresses can"
    );
    let reply = send(&app, Call::post("/login", "username=nobody&password=nope")).await;
    assert_eq!(reply.status, StatusCode::TOO_MANY_REQUESTS);
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn posts_from_other_sites_are_refused(pool: PgPool) {
    setup(&pool).await;
    let app = app(&pool, "");
    let form = format!("username=denkeeper&password={}", PASSWORD.replace(' ', "+"));
    for origin in [Some("https://evil.example"), None] {
        let mut call = Call::post("/login", &form);
        call.origin = origin;
        let reply = send(&app, call).await;
        assert_eq!(reply.status, StatusCode::FORBIDDEN, "{origin:?}");
    }
    let mut call = Call::post("/login", &form);
    call.origin = Some("https://sonarr.test:8443");
    assert_eq!(
        send(&app, call).await.status,
        StatusCode::SEE_OTHER,
        "the port may differ behind nginx"
    );
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn local_addresses_and_external_sign_in_skip_the_form(pool: PgPool) {
    setup(&pool).await;
    let app = app(&pool, "/tv");
    let mut call = Call::get("/tv/series");
    call.peer = LOCAL;
    assert_eq!(
        send(&app, call).await.status,
        StatusCode::SEE_OTHER,
        "enabled by default"
    );

    let mut settings = denkeeper_db::auth::auth_settings(&pool).await.unwrap();
    settings.required = "disabledForLocalAddresses".to_owned();
    denkeeper_db::auth::set_auth_settings(&pool, &settings)
        .await
        .unwrap();
    let mut call = Call::get("/tv/series");
    call.peer = LOCAL;
    assert_eq!(
        send(&app, call).await.status,
        StatusCode::SEE_OTHER,
        "a name not allowed (DNS rebinding) signs in"
    );
    for host in ["192.168.1.5:8989", "[fd00::5]:8989", "localhost:8989"] {
        let mut call = Call::get("/tv/series");
        call.peer = LOCAL;
        call.host = host;
        assert_eq!(send(&app, call).await.status, StatusCode::OK, "{host}");
    }
    let mut call = Call::get("/tv/series");
    call.peer = LOCAL;
    call.host = "Denkeeper.LAN:8989";
    let page = send(&app, call).await;
    assert_eq!(page.status, StatusCode::OK, "an allowed name");
    assert!(!page.body.contains("Sign out"), "no account to sign out of");
    assert!(
        page.body.contains(r#"href="/tv/activity/queue""#),
        "links carry the URL base"
    );
    let reply = send(&app, Call::get("/tv/series")).await;
    assert_eq!(
        reply.location.as_deref(),
        Some("/tv/login?returnUrl=/series")
    );

    settings.method = "external".to_owned();
    denkeeper_db::auth::set_auth_settings(&pool, &settings)
        .await
        .unwrap();
    let mut call = Call::get("/tv/series");
    call.peer = "127.0.0.1:50000";
    call.host = "denkeeper.lan";
    assert_eq!(
        send(&app, call).await.status,
        StatusCode::OK,
        "the proxy (loopback here) signed in"
    );
    let mut call = Call::get("/tv/series");
    call.peer = "127.0.0.1:50000";
    assert_eq!(
        send(&app, call).await.status,
        StatusCode::SEE_OTHER,
        "a page rebound to loopback under a name not allowed: the form"
    );
    let reply = send(&app, Call::get("/tv/series")).await;
    assert_eq!(
        reply.location.as_deref(),
        Some("/tv/login?returnUrl=/series"),
        "straight to the port, not through the proxy: the form"
    );
    let login = send(&app, Call::get("/tv/login")).await;
    assert_eq!(login.status, StatusCode::OK, "no redirect loop");
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn sessions_extend_only_once_behind_and_expired_ones_are_swept(pool: PgPool) {
    use denkeeper_db::auth;
    setup(&pool).await;
    let user_id: i32 = denkeeper_db::sqlx::query_scalar("SELECT id FROM users")
        .fetch_one(&pool)
        .await
        .unwrap();
    // Stored to the microsecond, as PostgreSQL keeps them.
    let now = chrono::SubsecRound::trunc_subsecs(chrono::Utc::now(), 6);
    const FRESH: [u8; 32] = [1; 32];
    const BEHIND: [u8; 32] = [2; 32];
    const EXPIRED: [u8; 32] = [3; 32];
    let lifetime = chrono::TimeDelta::days(7);
    let expiry = |hash: &'static [u8; 32]| {
        denkeeper_db::sqlx::query_scalar::<_, chrono::DateTime<chrono::Utc>>(
            "SELECT expires_at FROM sessions WHERE token_hash = $1",
        )
        .bind(&hash[..])
        .fetch_one(&pool)
    };
    let fresh = now + lifetime - chrono::TimeDelta::minutes(10);
    auth::create_session(&pool, &FRESH, user_id, false, fresh)
        .await
        .unwrap();
    let session = auth::session(&pool, &FRESH, now, now + lifetime)
        .await
        .unwrap();
    assert_eq!(session.map(|session| session.user_id), Some(user_id));
    assert_eq!(
        expiry(&FRESH).await.unwrap(),
        fresh,
        "minutes behind: no write"
    );

    let behind = now + lifetime - chrono::TimeDelta::hours(2);
    auth::create_session(&pool, &BEHIND, user_id, true, behind)
        .await
        .unwrap();
    assert!(
        auth::session(&pool, &BEHIND, now, now + lifetime)
            .await
            .unwrap()
            .is_some()
    );
    assert_eq!(expiry(&BEHIND).await.unwrap(), now + lifetime, "extended");

    auth::create_session(
        &pool,
        &EXPIRED,
        user_id,
        false,
        now - chrono::TimeDelta::seconds(1),
    )
    .await
    .unwrap();
    assert!(
        auth::session(&pool, &EXPIRED, now, now + lifetime)
            .await
            .unwrap()
            .is_none()
    );
    assert_eq!(auth::delete_expired_sessions(&pool, now).await.unwrap(), 1);
    assert!(expiry(&FRESH).await.is_ok(), "live sessions stay");
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn the_first_account_is_made_once_and_can_be_reset(pool: PgPool) {
    denkeeper_db::host_settings::api_key(&pool).await.unwrap();
    let InitialUser::Generated { username, password } =
        credentials::ensure_initial_user(&pool, Some("owner"), None)
            .await
            .unwrap()
    else {
        panic!("no password configured: one is generated");
    };
    assert_eq!(username, "owner");
    assert_eq!(password.expose().len(), 20);
    assert_eq!(
        credentials::ensure_initial_user(&pool, None, None)
            .await
            .unwrap(),
        InitialUser::Existing
    );

    let app = app(&pool, "");
    let form = format!("username=owner&password={}", password.expose());
    let reply = send(&app, Call::post("/login", &form)).await;
    let cookie = reply.set_cookie[0].split(';').next().unwrap().to_owned();
    let (_, new_password) = credentials::reset_password(&pool).await.unwrap().unwrap();
    assert_ne!(new_password, password);
    let mut call = Call::get("/series");
    call.cookie = Some(&cookie);
    assert_eq!(
        send(&app, call).await.status,
        StatusCode::SEE_OTHER,
        "a reset signs everyone out"
    );
    assert_eq!(
        send(&app, Call::post("/login", &form)).await.status,
        StatusCode::UNAUTHORIZED
    );
}

async fn add_series(pool: &PgPool, title: &str, monitored: bool) {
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

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn import_lists_are_added_with_their_series_options(pool: PgPool) {
    setup(&pool).await;
    let folder = tempfile::tempdir().unwrap();
    let root = folder.path().to_str().unwrap().to_owned();
    sqlx::query("INSERT INTO root_folders (path) VALUES ($1)")
        .bind(&root)
        .execute(&pool)
        .await
        .unwrap();
    let app = app(&pool, "");
    let cookie = sign_in(&app, false).await;
    let page = signed_in(&app, "GET", "/settings/importlists", &cookie, None).await;
    assert!(page.body.contains("Plex Watchlist RSS"), "{}", page.body);
    let form = signed_in(
        &app,
        "GET",
        "/settings/importlists/new?implementation=CustomImport",
        &cookie,
        None,
    )
    .await;
    assert!(
        form.body.contains(r#"name="rootFolderPath""#) && form.body.contains(&root),
        "{}",
        form.body
    );
    let saved = signed_in(
        &app,
        "POST",
        "/settings/importlists/save",
        &cookie,
        Some(&format!(
            "id=0&implementation=CustomImport&name=Mine&seasonFolder=on&rootFolderPath={}&qualityProfileId=1&shouldMonitor=pilot&monitorNewItems=none&seriesType=daily&tagExisting=add&field.baseUrl=https%3A%2F%2Flist.invalid%2Fshows&intent=save",
            root.replace('/', "%2F")
        )),
    )
    .await;
    assert_eq!(
        saved.location.as_deref(),
        Some("/settings/importlists?notice=saved"),
        "{}",
        saved.body
    );
    let (monitor, kind): (String, String) =
        sqlx::query_as("SELECT should_monitor, series_type FROM import_lists")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!((monitor.as_str(), kind.as_str()), ("pilot", "daily"));
}

/// D47: the clean library options and Sync Now.
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn import_list_sync_options_are_saved_and_sync_now_queues(pool: PgPool) {
    setup(&pool).await;
    let tag: i32 = sqlx::query_scalar("INSERT INTO tags (label) VALUES ('gone') RETURNING id")
        .fetch_one(&pool)
        .await
        .unwrap();
    let app = app(&pool, "");
    let cookie = sign_in(&app, false).await;
    let page = signed_in(&app, "GET", "/settings/importlists", &cookie, None).await;
    assert!(
        page.body.contains("Clean Library Level")
            && page
                .body
                .contains(r#"<option value="disabled" selected>Disabled</option>"#)
            && page
                .body
                .contains(&format!(r#"<option value="{tag}">gone</option>"#)),
        "{}",
        page.body
    );
    let refused = signed_in(
        &app,
        "POST",
        "/settings/importlists/sync/save",
        &cookie,
        Some("listSyncLevel=keepAndTag&listSyncTag=0"),
    )
    .await;
    assert_eq!(
        refused.location.as_deref(),
        Some("/settings/importlists?notice=synctag")
    );
    let saved = signed_in(
        &app,
        "POST",
        "/settings/importlists/sync/save",
        &cookie,
        Some(&format!("listSyncLevel=keepAndTag&listSyncTag={tag}")),
    )
    .await;
    assert_eq!(
        saved.location.as_deref(),
        Some("/settings/importlists?notice=saved")
    );
    let stored: (String, Option<i32>) =
        sqlx::query_as("SELECT list_sync_level, list_sync_tag FROM import_list_config")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(stored, ("keepAndTag".to_owned(), Some(tag)));
    let page = signed_in(&app, "GET", "/settings/importlists", &cookie, None).await;
    assert!(
        page.body
            .contains(r#"<option value="keepAndTag" selected>Keep and Tag</option>"#)
            && page
                .body
                .contains(&format!(r#"<option value="{tag}" selected>gone</option>"#)),
        "{}",
        page.body
    );
    let synced = signed_in(
        &app,
        "POST",
        "/settings/importlists/sync/run",
        &cookie,
        Some(""),
    )
    .await;
    assert_eq!(
        synced.location.as_deref(),
        Some("/settings/importlists?notice=syncing")
    );
    let queued: i64 =
        sqlx::query_scalar("SELECT count(*) FROM commands WHERE name = 'ImportListSync'")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(queued, 1);
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn import_list_exclusions_are_listed_added_and_removed(pool: PgPool) {
    setup(&pool).await;
    let app = app(&pool, "");
    let cookie = sign_in(&app, false).await;
    let page = signed_in(&app, "GET", "/settings/importlists", &cookie, None).await;
    assert!(page.body.contains("No exclusions."), "{}", page.body);
    let invalid = signed_in(
        &app,
        "POST",
        "/settings/importlists/exclusion/save",
        &cookie,
        Some("id=0&title=Nothing&tvdbId=&tmdbId="),
    )
    .await;
    assert_eq!(invalid.status, StatusCode::BAD_REQUEST);
    assert!(
        invalid.body.contains("must not be empty"),
        "{}",
        invalid.body
    );
    let saved = signed_in(
        &app,
        "POST",
        "/settings/importlists/exclusion/save",
        &cookie,
        Some("id=0&title=Breaking+Bad&tvdbId=&tmdbId=1396"),
    )
    .await;
    assert_eq!(
        saved.location.as_deref(),
        Some("/settings/importlists?notice=saved"),
        "{}",
        saved.body
    );
    let id: i32 = sqlx::query_scalar("SELECT id FROM import_list_exclusions")
        .fetch_one(&pool)
        .await
        .unwrap();
    let page = signed_in(&app, "GET", "/settings/importlists", &cookie, None).await;
    assert!(
        page.body.contains("Breaking Bad") && page.body.contains("1396"),
        "{}",
        page.body
    );
    let form = signed_in(
        &app,
        "GET",
        &format!("/settings/importlists/exclusion/{id}"),
        &cookie,
        None,
    )
    .await;
    assert!(form.body.contains(r#"value="1396""#), "{}", form.body);
    // A delete the API refuses says so, not "Removed.".
    for statement in [
        "CREATE FUNCTION refuse() RETURNS trigger LANGUAGE plpgsql AS \
         $$ BEGIN RAISE EXCEPTION 'refused for the test'; END $$",
        "CREATE TRIGGER refuse BEFORE DELETE ON import_list_exclusions \
         FOR EACH ROW EXECUTE FUNCTION refuse()",
    ] {
        sqlx::query(statement).execute(&pool).await.unwrap();
    }
    let refused = signed_in(
        &app,
        "POST",
        &format!("/settings/importlists/exclusion/{id}/delete"),
        &cookie,
        Some(""),
    )
    .await;
    assert_eq!(refused.status, StatusCode::BAD_REQUEST, "{}", refused.body);
    assert_eq!(refused.location, None, "not sent on to the notice");
    assert!(
        refused.body.contains("Database error"),
        "the API's message: {}",
        refused.body
    );
    sqlx::query("DROP TRIGGER refuse ON import_list_exclusions")
        .execute(&pool)
        .await
        .unwrap();
    let removed = signed_in(
        &app,
        "POST",
        &format!("/settings/importlists/exclusion/{id}/delete"),
        &cookie,
        Some(""),
    )
    .await;
    assert_eq!(
        removed.location.as_deref(),
        Some("/settings/importlists?notice=deleted")
    );
    let left: i64 = sqlx::query_scalar("SELECT count(*) FROM import_list_exclusions")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(left, 0);
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn organize_shows_the_renames_and_queues_them(pool: PgPool) {
    setup(&pool).await;
    add_series(&pool, "Kim Possible", true).await;
    let app = app(&pool, "");
    let cookie = sign_in(&app, false).await;
    let details = signed_in(&app, "GET", "/series/kim-possible", &cookie, None).await;
    assert!(
        details
            .body
            .contains(r#"href="/series/kim-possible/organize""#),
        "{}",
        details.body
    );
    let page = signed_in(&app, "GET", "/series/kim-possible/organize", &cookie, None).await;
    assert_eq!(page.status, StatusCode::OK);
    assert!(
        page.body.contains("Renaming is off") && page.body.contains("already named"),
        "{}",
        page.body
    );
    let queued = signed_in(
        &app,
        "POST",
        "/series/kim-possible/organize",
        &cookie,
        Some("files=4&files=5"),
    )
    .await;
    assert_eq!(
        queued.location.as_deref(),
        Some("/series/kim-possible?notice=RenameFiles"),
        "{}",
        queued.body
    );
    let body: serde_json::Value =
        sqlx::query_scalar("SELECT body FROM commands WHERE name = 'RenameFiles'")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(body["files"], serde_json::json!([4, 5]), "{body}");
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn the_series_index_lists_and_searches(pool: PgPool) {
    setup(&pool).await;
    add_series(&pool, "Zebra <Show>", true).await;
    add_series(&pool, "Alpha & Omega", false).await;
    let app = app(&pool, "");
    let cookie = sign_in(&app, false).await;
    let mut call = Call::get("/series");
    call.cookie = Some(&cookie);
    let page = send(&app, call).await;
    let alpha = page.body.find("Alpha &#38; Omega").expect("escaped title");
    let zebra = page
        .body
        .find("Zebra &#60;Show&#62;")
        .expect("escaped title");
    assert!(alpha < zebra, "by sort title");
    assert!(page.body.contains(r#"class="unmonitored""#));
    assert!(
        page.body.contains("<td class=\"hide-small\">Any</td>"),
        "profile name: {}",
        page.body
    );

    let mut call = Call::get("/series?q=ZEBRA");
    call.cookie = Some(&cookie);
    let page = send(&app, call).await;
    assert!(page.body.contains("Zebra"));
    assert!(!page.body.contains("Alpha &#38; Omega"));
    assert!(
        page.body.contains(r#"value="ZEBRA""#),
        "the search box keeps the term"
    );
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn the_series_index_views_filters_and_sorts(pool: PgPool) {
    setup(&pool).await;
    add_series(&pool, "Zebra Show", true).await;
    add_series(&pool, "Alpha Show", false).await;
    let app = app(&pool, "");
    let cookie = sign_in(&app, false).await;
    let get = |uri: &'static str, cookie: String| {
        let app = app.clone();
        async move { signed_in(&app, "GET", uri, &cookie, None).await }
    };

    let page = get("/series?filter=unmonitored", cookie.clone()).await;
    assert!(page.body.contains("Alpha Show") && !page.body.contains("Zebra Show"));
    assert!(page.body.contains("Filter: Unmonitored Only"));
    let page = get("/series?filter=monitored", cookie.clone()).await;
    assert!(page.body.contains("Zebra Show") && !page.body.contains("Alpha Show"));
    assert!(
        page.body.contains("<dt>Series</dt><dd>1</dd>"),
        "the footer counts what is shown: {}",
        page.body
    );

    let page = get("/series?sort=sortTitle&dir=desc", cookie.clone()).await;
    assert!(
        page.body.find("Zebra Show").unwrap() < page.body.find("Alpha Show").unwrap(),
        "descending"
    );
    assert!(
        page.body.contains("▼"),
        "the sorted column shows its direction"
    );

    // Choosing a view keeps it (all four options) for the next visit.
    let page = get("/series?view=posters", cookie.clone()).await;
    assert!(page.body.contains("poster-card"), "{}", page.body);
    let kept = page
        .set_cookie
        .iter()
        .find(|value| value.starts_with("denkeeper-series-index="))
        .expect("the choice is kept")
        .split(';')
        .next()
        .unwrap()
        .to_owned();
    assert_eq!(
        kept,
        "denkeeper-series-index=view=posters&filter=all&sort=sortTitle&dir=asc"
    );
    let page = get("/series", format!("{cookie}; {kept}")).await;
    assert!(page.body.contains("poster-card"), "the kept view");
    assert!(page.set_cookie.is_empty(), "nothing new to keep");
    let page = get("/series?view=overview", cookie.clone()).await;
    assert!(page.body.contains("overview-item"));
    let page = get("/series?view=nonsense", cookie.clone()).await;
    assert!(
        page.body.contains(r#"id="series-table""#),
        "unknown views fall back"
    );

    for (name, notice) in [
        ("RssSync", "RSS sync queued."),
        ("RefreshSeries", "Update of every series queued."),
    ] {
        let reply = signed_in(
            &app,
            "POST",
            "/series/command",
            &cookie,
            Some(&format!("name={name}")),
        )
        .await;
        assert_eq!(reply.status, StatusCode::SEE_OTHER, "{}", reply.body);
        let back = reply.location.unwrap();
        assert_eq!(back, format!("/series?notice={name}"));
        let page = signed_in(&app, "GET", &back, &cookie, None).await;
        assert!(page.body.contains(notice), "{name}");
    }
    let commands = api_json(&app, "/api/v5/command").await;
    for name in ["RssSync", "RefreshSeries"] {
        assert!(
            commands
                .as_array()
                .unwrap()
                .iter()
                .any(|c| c["name"] == name),
            "{name} queued: {commands}"
        );
    }
    let reply = signed_in(&app, "POST", "/series/command", &cookie, Some("name=Nope")).await;
    assert_eq!(reply.status, StatusCode::BAD_REQUEST);
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn the_series_table_columns_can_be_chosen(pool: PgPool) {
    setup(&pool).await;
    add_series(&pool, "Zebra Show", true).await;
    let app = app(&pool, "");
    let cookie = sign_in(&app, false).await;

    let head = |body: &str| {
        let start = body.find("<thead>").expect("a table");
        body[start..body[start..].find("</thead>").unwrap() + start].to_owned()
    };
    let page = signed_in(&app, "GET", "/series", &cookie, None).await;
    let columns = head(&page.body);
    assert!(columns.contains("Size on Disk") && !columns.contains("Path"));
    assert!(
        page.body.contains(r#"name="col" value="path">"#),
        "offered, off"
    );

    let form =
        "options=view%3Dtable%26filter%3Dmonitored%26sort%3Dyear%26dir%3Ddesc&col=path&col=network";
    let reply = signed_in(&app, "POST", "/series/columns", &cookie, Some(form)).await;
    assert_eq!(reply.status, StatusCode::SEE_OTHER);
    let back = reply.location.unwrap();
    assert_eq!(
        back, "/series?view=table&filter=monitored&sort=year&dir=desc&cols=network,path",
        "the other options kept"
    );
    let page = signed_in(&app, "GET", &back, &cookie, None).await;
    let columns = head(&page.body);
    assert!(
        columns.contains(">Path</a>"),
        "a sortable header: {columns}"
    );
    assert!(
        page.body.contains("<td>/tv/Zebra Show</td>"),
        "{}",
        page.body
    );
    assert!(!columns.contains("Size on Disk"), "turned off");
    assert!(
        page.set_cookie
            .iter()
            .any(|value| value.contains("cols=network,path")),
        "kept for next time"
    );

    // None at all leaves the title.
    let reply = signed_in(
        &app,
        "POST",
        "/series/columns",
        &cookie,
        Some("options=view%3Dtable"),
    )
    .await;
    let back = reply.location.unwrap();
    assert!(back.ends_with("&cols="), "{back}");
    let page = signed_in(&app, "GET", &back, &cookie, None).await;
    assert!(page.body.contains("Zebra Show") && !head(&page.body).contains("Network"));
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn the_queue_sorts_filters_refreshes_and_removes_in_bulk(pool: PgPool) {
    setup(&pool).await;
    add_series(&pool, "Zebra Show", true).await;
    let app = app(&pool, "");
    let cookie = sign_in(&app, false).await;
    let fake = transmission_support::FakeTransmission::start().await;
    let client = denkeeper_db::downloads::insert_download_client(
        &pool,
        denkeeper_profiles::Library::Series,
        &denkeeper_db::downloads::DownloadClientDefinition {
            name: "Transmission".to_owned(),
            implementation: "Transmission".to_owned(),
            config_contract: "TransmissionSettings".to_owned(),
            settings: fake.settings(),
            enable: true,
            protocol: "torrent".to_owned(),
            priority: 1,
            remove_completed_downloads: true,
            remove_failed_downloads: true,
            tags: Vec::new(),
        },
        None,
    )
    .await
    .unwrap();
    let series = api_json(&app, "/api/v5/series").await[0]["id"]
        .as_i64()
        .unwrap();
    for (hash, title, series_id) in [
        ("A".repeat(40), "Zebra.Show.S01E01.720p-GRP", Some(series)),
        ("B".repeat(40), "Mystery.Show.S01E01.720p-GRP", None),
    ] {
        sqlx::query(
            "INSERT INTO tracked_downloads (download_client_id, download_id, protocol, title,
                 output_path, total_size, remaining_size, client_status, series_id)
             VALUES ($1, $2, 'torrent', $3, '/downloads/x', 2048, 1024, 'downloading', $4)",
        )
        .bind(client)
        .bind(&hash)
        .bind(title)
        .bind(series_id.map(|id| i32::try_from(id).unwrap()))
        .execute(&pool)
        .await
        .unwrap();
    }

    let page = signed_in(
        &app,
        "GET",
        "/activity/queue?sort=title&dir=asc",
        &cookie,
        None,
    )
    .await;
    assert_eq!(page.status, StatusCode::OK, "{}", page.body);
    let mystery = page.body.find("Mystery.Show").expect("unknown item shown");
    let zebra = page.body.find("Zebra.Show").expect("known item shown");
    assert!(mystery < zebra, "sorted by release title");
    assert!(
        page.body.contains("sort=title&#38;dir=desc"),
        "the active column flips: {}",
        page.body
    );
    let page = signed_in(
        &app,
        "GET",
        "/activity/queue?sort=title&dir=desc",
        &cookie,
        None,
    )
    .await;
    assert!(page.body.find("Zebra.Show").unwrap() < page.body.find("Mystery.Show").unwrap());
    let page = signed_in(&app, "GET", "/activity/queue?unknown=false", &cookie, None).await;
    assert!(page.body.contains("Zebra.Show") && !page.body.contains("Mystery.Show"));
    assert!(page.body.contains("Show Unknown Series"));

    let reply = signed_in(
        &app,
        "POST",
        "/activity/queue/refresh",
        &cookie,
        Some("back=https%3A%2F%2Fexample.com%2F"),
    )
    .await;
    assert_eq!(
        reply.location.as_deref(),
        Some("/activity/queue?notice=refreshing"),
        "only the queue list is a place to go back to"
    );
    let commands = api_json(&app, "/api/v5/command").await;
    assert!(
        commands
            .as_array()
            .unwrap()
            .iter()
            .any(|c| c["name"] == "RefreshMonitoredDownloads")
    );

    let page = signed_in(&app, "GET", "/activity/queue?select=1", &cookie, None).await;
    assert!(page.body.contains(r#"id="queue-select""#));
    let queue = api_json(&app, "/api/v5/queue?includeUnknownSeriesItems=true").await;
    let unknown_id = queue["records"]
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["title"] == "Mystery.Show.S01E01.720p-GRP")
        .unwrap()["id"]
        .as_i64()
        .unwrap();
    let back = "%2Factivity%2Fqueue%3Fsort%3Dtitle%26dir%3Dasc%26unknown%3Dtrue";
    let reply = signed_in(
        &app,
        "POST",
        "/activity/queue/bulk",
        &cookie,
        Some(&format!("back={back}&action=remove")),
    )
    .await;
    assert_eq!(
        reply.location.as_deref(),
        Some("/activity/queue?sort=title&dir=asc&unknown=true&notice=noneSelected")
    );
    let reply = signed_in(
        &app,
        "POST",
        "/activity/queue/bulk",
        &cookie,
        Some(&format!(
            "back={back}&ids={unknown_id}&removalMethod=ignore&blocklistMethod=doNotBlocklist&action=remove"
        )),
    )
    .await;
    assert_eq!(
        reply.location.as_deref(),
        Some("/activity/queue?sort=title&dir=asc&unknown=true&notice=removed"),
        "{}",
        reply.body
    );
    let page = signed_in(&app, "GET", "/activity/queue?notice=removed", &cookie, None).await;
    assert!(page.body.contains("Zebra.Show") && !page.body.contains("Mystery.Show"));
    assert!(page.body.contains("Selected items removed."));
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn select_mode_edits_tags_monitors_renames_and_deletes(pool: PgPool) {
    setup(&pool).await;
    add_series(&pool, "Zebra Show", true).await;
    add_series(&pool, "Alpha Show", true).await;
    let app = app(&pool, "");
    let cookie = sign_in(&app, false).await;
    let all = api_json(&app, "/api/v5/series").await;
    let id_of = |title: &str| {
        all.as_array()
            .unwrap()
            .iter()
            .find(|s| s["title"] == title)
            .unwrap()["id"]
            .as_i64()
            .unwrap()
    };
    let (zebra, alpha) = (id_of("Zebra Show"), id_of("Alpha Show"));
    let post = |uri: &'static str, form: String| {
        let app = app.clone();
        let cookie = cookie.clone();
        async move { signed_in(&app, "POST", uri, &cookie, Some(&form)).await }
    };

    let page = signed_in(&app, "GET", "/series?select=1", &cookie, None).await;
    assert!(
        page.body
            .contains(&format!(r#"name="ids" value="{zebra}""#)),
        "{}",
        page.body
    );
    assert!(
        page.body.contains(r#"id="series-select""#)
            && !page.body.contains(r#"Select Zebra Show" checked>"#)
    );
    let page = signed_in(
        &app,
        "GET",
        "/series?select=1&all=1&view=posters",
        &cookie,
        None,
    )
    .await;
    assert!(
        page.body.contains(r#"<label class="poster-card"#)
            && page.body.contains(r#"Select Zebra Show" checked>"#)
    );
    assert!(
        !page.set_cookie.iter().any(|c| c.contains("select")),
        "select mode isn't remembered"
    );

    let reloaded = signed_in(&app, "GET", "/series/select", &cookie, None).await;
    assert_eq!(reloaded.location.as_deref(), Some("/series?select=1"));
    let reply = post("/series/select", "action=edit".to_owned()).await;
    assert_eq!(
        reply.location.as_deref(),
        Some("/series?select=1&notice=noneSelected")
    );
    let page = post(
        "/series/select",
        format!("action=edit&ids={zebra}&ids={alpha}"),
    )
    .await;
    assert_eq!(page.status, StatusCode::OK);
    assert!(page.body.contains("Edit Selected Series") && page.body.contains("Alpha Show"));

    let reply = post(
        "/series/select/apply",
        format!(
            "action=edit&ids={zebra}&ids={alpha}&monitored=false&qualityProfileId=&seriesType=anime"
        ),
    )
    .await;
    assert_eq!(reply.status, StatusCode::SEE_OTHER, "{}", reply.body);
    assert_eq!(
        reply.location.as_deref(),
        Some("/series?select=1&notice=edited")
    );
    let series = api_json(&app, &format!("/api/v5/series/{zebra}")).await;
    assert_eq!(series["monitored"], false);
    assert_eq!(series["seriesType"], "anime");

    let reply = post(
        "/series/select/apply",
        format!("action=tags&ids={alpha}&tags=anime%2C+4k&applyTags=add"),
    )
    .await;
    assert_eq!(
        reply.location.as_deref(),
        Some("/series?select=1&notice=tagged")
    );
    let series = api_json(&app, &format!("/api/v5/series/{alpha}")).await;
    assert_eq!(series["tags"].as_array().unwrap().len(), 2, "{series}");
    let reply = post(
        "/series/select/apply",
        format!("action=tags&ids={alpha}&tags=4k%2C+nope&applyTags=remove"),
    )
    .await;
    assert_eq!(
        reply.location.as_deref(),
        Some("/series?select=1&notice=tagged")
    );
    let series = api_json(&app, &format!("/api/v5/series/{alpha}")).await;
    assert_eq!(
        series["tags"].as_array().unwrap().len(),
        1,
        "4k removed: {series}"
    );
    let tags = api_json(&app, "/api/v5/tag").await;
    assert_eq!(
        tags.as_array().unwrap().len(),
        2,
        "removing made no tag: {tags}"
    );

    let reply = post(
        "/series/select/apply",
        format!("action=monitoring&ids={alpha}&monitor=none"),
    )
    .await;
    assert_eq!(
        reply.location.as_deref(),
        Some("/series?select=1&notice=monitoring")
    );
    assert_eq!(
        api_json(&app, &format!("/api/v5/series/{alpha}")).await["monitored"],
        false
    );

    let preview = post(
        "/series/select",
        format!("action=rename&ids={zebra}&ids={alpha}"),
    )
    .await;
    assert!(
        preview.body.contains("nothing to rename"),
        "no files yet (D191): {}",
        preview.body
    );
    let reply = post(
        "/series/select/apply",
        format!("action=rename&ids={zebra}&ids={alpha}"),
    )
    .await;
    assert_eq!(
        reply.location.as_deref(),
        Some("/series?select=1&notice=renaming"),
        "{}",
        reply.body
    );
    let commands = api_json(&app, "/api/v5/command").await;
    let rename = commands
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["name"] == "RenameSeries")
        .expect("queued");
    assert_eq!(rename["body"]["seriesIds"], json!([zebra, alpha]));

    let reply = post("/series/select/apply", format!("action=delete&ids={zebra}")).await;
    assert_eq!(
        reply.location.as_deref(),
        Some("/series?select=1&notice=deleted")
    );
    let left = api_json(&app, "/api/v5/series").await;
    assert_eq!(left.as_array().unwrap().len(), 1);
    assert_eq!(left[0]["title"], "Alpha Show");
    let page = signed_in(
        &app,
        "GET",
        "/series?select=1&notice=deleted",
        &cookie,
        None,
    )
    .await;
    assert!(page.body.contains("Selected series deleted."));
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn the_tags_page_shows_what_uses_each_tag_and_deletes_unused_ones(pool: PgPool) {
    setup(&pool).await;
    let app = app(&pool, "");
    let cookie = sign_in(&app, false).await;

    let page = signed_in(&app, "GET", "/settings/tags", &cookie, None).await;
    assert_eq!(page.status, StatusCode::OK);
    assert!(
        page.body.contains("No tags have been added yet."),
        "{}",
        page.body
    );

    let saved = signed_in(&app, "POST", "/settings/profiles/delay/save", &cookie,
        Some("id=0&enableUsenet=on&enableTorrent=on&preferredProtocol=torrent&usenetDelay=120&torrentDelay=0&minimumCustomFormatScore=0&tags=kids")).await;
    assert_eq!(saved.status, StatusCode::SEE_OTHER, "{}", saved.body);
    let saved = signed_in(
        &app,
        "POST",
        "/settings/profiles/release/save",
        &cookie,
        Some(
            "id=0&name=HD&enabled=on&required=1080p&airDateGracePeriod=0&tags=hd&excludedTags=kids",
        ),
    )
    .await;
    assert_eq!(saved.status, StatusCode::SEE_OTHER, "{}", saved.body);
    let (status, spare) = api_post(&app, "/api/v5/tag", &json!({"label": "spare"})).await;
    assert_eq!(status, StatusCode::CREATED);
    let tags = api_json(&app, "/api/v5/tag").await;
    let kids = tags
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["label"] == "kids")
        .unwrap()["id"]
        .as_i64()
        .unwrap();

    let page = signed_in(&app, "GET", "/settings/tags", &cookie, None).await;
    let body = &page.body;
    // Cards by label, with upstream's counts and the details.
    let (hd, rest) = body.split_once(">kids<").unwrap();
    assert!(
        hd.contains(">hd<") && hd.contains("1 release profile"),
        "{body}"
    );
    let (kids_card, spare_card) = rest.split_once(">spare<").unwrap();
    assert!(
        kids_card.contains("1 delay profile")
            && kids_card.contains("1 release profile")
            && kids_card.contains("Prefer Torrent · Usenet: 2 hours · Torrent: No Delay")
            && kids_card.contains(r#"href="/settings/profiles/release/1">HD</a>"#)
            && kids_card.contains("can't be deleted"),
        "{kids_card}"
    );
    assert!(!kids_card.contains("/delete"), "{kids_card}");
    assert!(
        spare_card.contains("No links")
            && spare_card.contains(&format!("/settings/tags/{}/delete", spare["id"])),
        "{spare_card}"
    );
    assert!(
        body.contains(r#"href="/settings/tags""#),
        "the sidebar links the page"
    );

    // A tag in use stays; an unused one goes.
    let reply = signed_in(
        &app,
        "POST",
        &format!("/settings/tags/{kids}/delete"),
        &cookie,
        Some(""),
    )
    .await;
    assert_eq!(
        reply.location.as_deref(),
        Some("/settings/tags?notice=inuse")
    );
    let reply = signed_in(
        &app,
        "POST",
        &format!("/settings/tags/{}/delete", spare["id"]),
        &cookie,
        Some(""),
    )
    .await;
    assert_eq!(
        reply.location.as_deref(),
        Some("/settings/tags?notice=deleted")
    );
    let labels: Vec<Value> = api_json(&app, "/api/v5/tag")
        .await
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["label"].clone())
        .collect();
    assert_eq!(labels, vec![json!("hd"), json!("kids")]);
    let page = signed_in(&app, "GET", "/settings/tags?notice=deleted", &cookie, None).await;
    assert!(page.body.contains("Tag deleted."));
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn auto_tags_are_built_and_listed_on_the_tags_page(pool: PgPool) {
    setup(&pool).await;
    let app = app(&pool, "");
    let cookie = sign_in(&app, false).await;

    let page = signed_in(&app, "GET", "/settings/tags", &cookie, None).await;
    assert!(page.body.contains("No auto tags yet."), "{}", page.body);
    let page = signed_in(&app, "GET", "/settings/tags/autotagging/new", &cookie, None).await;
    assert_eq!(page.status, StatusCode::OK);
    assert!(
        page.body
            .contains(r#"<option value="QualityProfileSpecification">Quality Profile</option>"#),
        "{}",
        page.body
    );

    // Adding a condition shows it with its fields, keeping what was typed.
    let form = "id=0&name=Dramas&tags=drama&conditionCount=0&addImplementation=GenreSpecification&intent=add";
    let page = signed_in(
        &app,
        "POST",
        "/settings/tags/autotagging/save",
        &cookie,
        Some(form),
    )
    .await;
    assert!(
        page.body.contains(r#"name="spec.0.field.value""#)
            && page.body.contains(r#"value="drama""#),
        "{}",
        page.body
    );
    // The API's refusals show on the form.
    let form = "id=0&name=Dramas&tags=&conditionCount=1&spec.0.implementation=GenreSpecification&spec.0.name=Genre&spec.0.field.value=&intent=save";
    let page = signed_in(
        &app,
        "POST",
        "/settings/tags/autotagging/save",
        &cookie,
        Some(form),
    )
    .await;
    assert_eq!(page.status, StatusCode::BAD_REQUEST);
    assert!(
        page.body.contains("&#39;Tags&#39; must not be empty."),
        "{}",
        page.body
    );

    let form = "id=0&name=Dramas&tags=drama&removeTagsAutomatically=on&conditionCount=2&spec.0.implementation=GenreSpecification&spec.0.name=Genre&spec.0.field.value=Drama%2C+Crime&spec.1.implementation=QualityProfileSpecification&spec.1.name=Profile&spec.1.required=on&spec.1.field.value=1&intent=save";
    let saved = signed_in(
        &app,
        "POST",
        "/settings/tags/autotagging/save",
        &cookie,
        Some(form),
    )
    .await;
    assert_eq!(
        saved.location.as_deref(),
        Some("/settings/tags?notice=ruleSaved"),
        "{}",
        saved.body
    );
    let rules = api_json(&app, "/api/v5/autotagging").await;
    let rule = &rules[0];
    let id = rule["id"].as_i64().unwrap();
    assert_eq!(rule["removeTagsAutomatically"], true);
    assert_eq!(
        rule["specifications"][0]["fields"][0]["value"],
        json!(["Drama", "Crime"])
    );
    assert_eq!(rule["specifications"][1]["fields"][0]["value"], 1);
    assert_eq!(rule["specifications"][1]["required"], true);

    // The page lists the rule; its tag's card counts and links it.
    let page = signed_in(
        &app,
        "GET",
        "/settings/tags?notice=ruleSaved",
        &cookie,
        None,
    )
    .await;
    let body = &page.body;
    assert!(body.contains("Auto tag saved."), "{body}");
    assert!(
        body.contains(&format!(r#"href="/settings/tags/autotagging/{id}""#))
            && body.contains("2 conditions")
            && body.contains(r#"<span class="badge info">drama</span>"#)
            && body.contains(r#"<span class="badge success">Profile</span>"#)
            && body.contains("1 auto tagging")
            && body.contains(&format!(
                r#"<a href="/settings/tags/autotagging/{id}">Dramas</a>"#
            )),
        "{body}"
    );

    // Editing shows the stored values; the profile is a select.
    let page = signed_in(
        &app,
        "GET",
        &format!("/settings/tags/autotagging/{id}"),
        &cookie,
        None,
    )
    .await;
    assert!(
        page.body.contains(r#"value="Drama, Crime""#)
            && page.body.contains(r#"<select name="spec.1.field.value">"#)
            && page.body.contains(r#"<option value="1" selected>"#)
            && page.body.contains(r#"name="tags" value="drama""#),
        "{}",
        page.body
    );

    // The movies' rules have their own forms with Radarr's conditions
    // (D174) and share the tags.
    let page = signed_in(
        &app,
        "GET",
        "/settings/tags/movieautotagging/new",
        &cookie,
        None,
    )
    .await;
    assert_eq!(page.status, StatusCode::OK);
    assert!(
        page.body
            .contains(r#"<option value="KeywordSpecification">Keyword</option>"#)
            && !page.body.contains("NetworkSpecification")
            && page.body.contains("A movie matches when"),
        "{}",
        page.body
    );
    let form = "id=0&name=Long&tags=drama&conditionCount=1&spec.0.implementation=RuntimeSpecification&spec.0.name=Runtime&spec.0.field.min=150&spec.0.field.max=400&intent=save";
    let saved = signed_in(
        &app,
        "POST",
        "/settings/tags/movieautotagging/save",
        &cookie,
        Some(form),
    )
    .await;
    assert_eq!(
        saved.location.as_deref(),
        Some("/settings/tags?notice=ruleSaved"),
        "{}",
        saved.body
    );
    let movie_rules = api_json(&app, "/api/v3/autotagging").await;
    let movie_rule = movie_rules[0]["id"].as_i64().unwrap();
    assert_eq!(
        movie_rules[0]["specifications"][0]["fields"][1]["value"],
        400
    );
    assert_eq!(
        api_json(&app, "/api/v5/autotagging")
            .await
            .as_array()
            .unwrap()
            .len(),
        1
    );
    let page = signed_in(&app, "GET", "/settings/tags", &cookie, None).await;
    assert!(
        page.body.contains("Movie Auto Tagging")
            && page.body.contains(&format!(
                r#"href="/settings/tags/movieautotagging/{movie_rule}""#
            ))
            && page.body.contains("2 auto tagging")
            && page.body.contains(&format!(
                r#"<a href="/settings/tags/movieautotagging/{movie_rule}">Long</a>"#
            )),
        "{}",
        page.body
    );
    let page = signed_in(
        &app,
        "GET",
        &format!("/settings/tags/movieautotagging/{movie_rule}"),
        &cookie,
        None,
    )
    .await;
    assert!(
        page.body.contains(r#"name="spec.0.field.max""#)
            && page.body.contains(&format!(
                r#"action="/settings/tags/movieautotagging/{movie_rule}/delete""#
            )),
        "{}",
        page.body
    );
    // The music's rules too, with Lidarr's conditions (D177).
    let page = signed_in(
        &app,
        "GET",
        "/settings/tags/musicautotagging/new",
        &cookie,
        None,
    )
    .await;
    assert_eq!(page.status, StatusCode::OK);
    assert!(
        page.body
            .contains(r#"<option value="MetadataProfileSpecification">Metadata Profile</option>"#)
            && !page.body.contains("NetworkSpecification")
            && page.body.contains("An artist matches when"),
        "{}",
        page.body
    );
    let metadata = api_json(&app, "/api/v1/metadataprofile").await[0]["id"].clone();
    let form = format!(
        "id=0&name=Profiled&tags=drama&conditionCount=1&spec.0.implementation=MetadataProfileSpecification&spec.0.name=Profile&spec.0.field.value={metadata}&intent=save"
    );
    let saved = signed_in(
        &app,
        "POST",
        "/settings/tags/musicautotagging/save",
        &cookie,
        Some(&form),
    )
    .await;
    assert_eq!(
        saved.location.as_deref(),
        Some("/settings/tags?notice=ruleSaved"),
        "{}",
        saved.body
    );
    let music_rules = api_json(&app, "/api/v1/autotagging").await;
    let music_rule = music_rules[0]["id"].as_i64().unwrap();
    assert_eq!(
        music_rules[0]["specifications"][0]["fields"][0]["value"],
        metadata
    );
    let page = signed_in(&app, "GET", "/settings/tags", &cookie, None).await;
    assert!(
        page.body.contains("Music Auto Tagging")
            && page.body.contains(&format!(
                r#"href="/settings/tags/musicautotagging/{music_rule}""#
            )),
        "{}",
        page.body
    );
    let page = signed_in(
        &app,
        "GET",
        &format!("/settings/tags/musicautotagging/{music_rule}"),
        &cookie,
        None,
    )
    .await;
    assert!(
        page.body.contains(r#"<select name="spec.0.field.value">"#),
        "{}",
        page.body
    );
    let deleted = signed_in(
        &app,
        "POST",
        &format!("/settings/tags/musicautotagging/{music_rule}/delete"),
        &cookie,
        Some(""),
    )
    .await;
    assert_eq!(deleted.status, StatusCode::SEE_OTHER);
    assert_eq!(api_json(&app, "/api/v1/autotagging").await, json!([]));
    let missing = signed_in(
        &app,
        "GET",
        &format!("/settings/tags/movieautotagging/{id}"),
        &cookie,
        None,
    )
    .await;
    assert_eq!(missing.status, StatusCode::NOT_FOUND, "a shows' rule");
    let deleted = signed_in(
        &app,
        "POST",
        &format!("/settings/tags/movieautotagging/{movie_rule}/delete"),
        &cookie,
        Some(""),
    )
    .await;
    assert_eq!(
        deleted.location.as_deref(),
        Some("/settings/tags?notice=ruleDeleted")
    );
    assert_eq!(api_json(&app, "/api/v3/autotagging").await, json!([]));

    let deleted = signed_in(
        &app,
        "POST",
        &format!("/settings/tags/autotagging/{id}/delete"),
        &cookie,
        Some(""),
    )
    .await;
    assert_eq!(
        deleted.location.as_deref(),
        Some("/settings/tags?notice=ruleDeleted")
    );
    assert_eq!(api_json(&app, "/api/v5/autotagging").await, json!([]));
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn system_events_list_filter_and_clear(pool: PgPool) {
    use denkeeper_db::log_events::{self, NewLogEvent};
    setup(&pool).await;
    let app = app(&pool, "");
    let cookie = sign_in(&app, false).await;
    let page = signed_in(&app, "GET", "/system/events", &cookie, None).await;
    assert_eq!(page.status, StatusCode::OK);
    assert!(page.body.contains("No events found."), "{}", page.body);

    let now = chrono::Utc::now();
    let mut events: Vec<NewLogEvent> = (0..55)
        .map(|n| NewLogEvent {
            time: now,
            level: "info",
            logger: "server::scheduler".to_owned(),
            message: format!("tick {n}"),
        })
        .collect();
    events.push(NewLogEvent {
        time: now,
        level: "error",
        logger: "server::import".to_owned(),
        message: "import failed <b>".to_owned(),
    });
    log_events::insert_log_events(&pool, &events).await.unwrap();

    let page = signed_in(&app, "GET", "/system/events", &cookie, None).await;
    let body = &page.body;
    assert!(
        body.contains(r#"<span class="badge danger" title="error">error</span>"#)
            && body.contains("import failed &#60;b&#62;")
            && body.contains("Page 1 of 2")
            && body.contains(r#"href="/system/events?page=2""#)
            && body.contains("Filter: All"),
        "{body}"
    );
    assert!(!body.contains("tick 0<"), "the oldest is on page 2");
    let page = signed_in(&app, "GET", "/system/events?level=error", &cookie, None).await;
    assert!(
        page.body.contains("Filter: Error")
            && page.body.contains("import failed")
            && !page.body.contains("tick "),
        "{}",
        page.body
    );

    let reply = signed_in(&app, "POST", "/system/events/clear", &cookie, Some("")).await;
    assert_eq!(
        reply.location.as_deref(),
        Some("/system/events?notice=cleared")
    );
    let queued: i64 = sqlx::query_scalar("SELECT count(*) FROM commands WHERE name = 'ClearLog'")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(queued, 1);
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn dry_run_mode_is_chosen_with_a_restart_and_its_plans_listed(pool: PgPool) {
    use denkeeper_db::planned_action::{NewPlannedAction, record_planned_action};

    setup(&pool).await;
    let app = app(&pool, "");
    let cookie = sign_in(&app, false).await;
    let page = signed_in(&app, "GET", "/settings/general", &cookie, None).await;
    assert!(
        page.body.contains(r#"name="dryRun" value="on">"#),
        "off at first: {}",
        page.body
    );
    let reply = signed_in(
        &app,
        "POST",
        "/settings/general/dryrun",
        &cookie,
        Some("dryRun=on"),
    )
    .await;
    assert_eq!(reply.status, StatusCode::OK, "{}", reply.body);
    assert!(
        reply
            .body
            .contains("Dry run mode is turned on. Denkeeper is restarting."),
        "{}",
        reply.body
    );
    assert!(denkeeper_db::host_settings::dry_run(&pool).await.unwrap());
    let page = signed_in(&app, "GET", "/settings/general", &cookie, None).await;
    assert!(
        page.body.contains(r#"name="dryRun" value="on" checked>"#)
            && page.body.contains("starts with the next restart")
            && !page.body.contains("<strong>Dry run mode:</strong>"),
        "chosen, not yet in effect: {}",
        page.body
    );

    for _ in 0..2 {
        record_planned_action(
            &pool,
            &NewPlannedAction {
                library: Some(denkeeper_profiles::Library::Series),
                action: "Rename",
                subject: "Made Up Show",
                source: "/tv/Made Up Show/e1.mkv",
                target: "/tv/Made Up Show/Season 1/e1.mkv",
            },
        )
        .await
        .unwrap();
    }
    let page = signed_in(&app, "GET", "/system/dryrun", &cookie, None).await;
    assert_eq!(page.status, StatusCode::OK);
    assert!(
        page.body.contains("Dry run mode is off")
            && page.body.contains("/tv/Made Up Show/Season 1/e1.mkv")
            && page.body.contains(r#"<td class="hide-small">2</td>"#),
        "{}",
        page.body
    );
    let reply = signed_in(&app, "POST", "/system/dryrun/clear", &cookie, Some("")).await;
    assert_eq!(reply.location.as_deref(), Some("/system/dryrun?cleared=1"));
    let page = signed_in(&app, "GET", "/system/dryrun?cleared=1", &cookie, None).await;
    assert!(
        page.body.contains("1 planned action(s) cleared.")
            && page.body.contains("Nothing planned."),
        "{}",
        page.body
    );

    // Off again: chosen for the next start.
    let reply = signed_in(&app, "POST", "/settings/general/dryrun", &cookie, Some("")).await;
    assert!(
        reply.body.contains("Dry run mode is turned off."),
        "{}",
        reply.body
    );
    assert!(!denkeeper_db::host_settings::dry_run(&pool).await.unwrap());
    // Nothing to change: no restart.
    let reply = signed_in(&app, "POST", "/settings/general/dryrun", &cookie, Some("")).await;
    assert_eq!(reply.location.as_deref(), Some("/settings/general"));
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn series_custom_filters_are_built_and_applied(pool: PgPool) {
    setup(&pool).await;
    add_series(&pool, "Zebra Show", true).await;
    add_series(&pool, "Alpha Show", false).await;
    let app = app(&pool, "");
    let cookie = sign_in(&app, false).await;

    let page = signed_in(&app, "GET", "/series/filters", &cookie, None).await;
    assert_eq!(page.status, StatusCode::OK);
    assert!(page.body.contains("No custom filters yet"));
    let page = signed_in(&app, "GET", "/series/filters/new", &cookie, None).await;
    assert!(page.body.contains(r#"name="key_0""#), "{}", page.body);

    // Add Row keeps what was typed and adds a row.
    let form = "id=0&label=Zebras&key_0=title&type_0=contains&value_0=zebra&key_1=&type_1=equal&value_1=&action=add";
    let page = signed_in(&app, "POST", "/series/filters/save", &cookie, Some(form)).await;
    assert!(page.body.contains(r#"name="key_1""#) && page.body.contains(r#"value="zebra""#));

    // A type the field can't use is refused.
    let form = "id=0&label=Bad&key_0=title&type_0=greaterThan&value_0=x&action=save";
    let page = signed_in(&app, "POST", "/series/filters/save", &cookie, Some(form)).await;
    assert_eq!(page.status, StatusCode::BAD_REQUEST);
    assert!(page.body.contains("Title can&#39;t use"), "{}", page.body);

    let form = "id=0&label=Zebras&key_0=title&type_0=contains&value_0=zebra&key_1=monitored&type_1=equal&value_1=true&key_2=&type_2=equal&value_2=&action=save";
    let reply = signed_in(&app, "POST", "/series/filters/save", &cookie, Some(form)).await;
    assert_eq!(reply.status, StatusCode::SEE_OTHER, "{}", reply.body);
    let shown = reply.location.unwrap();
    let saved = api_json(&app, "/api/v5/customfilter").await;
    let id = saved[0]["id"].as_i64().unwrap();
    assert_eq!(shown, format!("/series?filter={id}"));
    assert_eq!(
        saved[0]["filters"],
        json!([
            {"key": "title", "value": ["zebra"], "type": "contains"},
            {"key": "monitored", "value": [true], "type": "equal"}
        ])
    );
    let page = signed_in(&app, "GET", &shown, &cookie, None).await;
    assert!(page.body.contains("Zebra Show") && !page.body.contains("Alpha Show"));
    assert!(page.body.contains("Filter: Zebras"), "its label");

    let page = signed_in(&app, "GET", "/series/filters", &cookie, None).await;
    assert!(page.body.contains("Title contains zebra"), "{}", page.body);
    let page = signed_in(&app, "GET", &format!("/series/filters/{id}"), &cookie, None).await;
    assert!(page.body.contains(r#"value="true""#), "the rows read back");

    let reply = signed_in(
        &app,
        "POST",
        &format!("/series/filters/{id}/delete"),
        &cookie,
        Some(""),
    )
    .await;
    assert_eq!(reply.status, StatusCode::SEE_OTHER);
    assert_eq!(api_json(&app, "/api/v5/customfilter").await, json!([]));
    let page = signed_in(&app, "GET", &shown, &cookie, None).await;
    assert!(
        page.body.contains("Alpha Show") && page.body.contains("Filter: All"),
        "a deleted filter falls back to all"
    );

    // OR (D189): (title contains zebra and monitored) or title contains
    // alpha keeps both; rows after an "or" carry its group.
    let form = "id=0&label=Either&key_0=title&type_0=contains&value_0=zebra\
                &join_1=and&key_1=monitored&type_1=equal&value_1=true\
                &join_2=or&key_2=title&type_2=contains&value_2=alpha\
                &join_3=and&key_3=&type_3=equal&value_3=&action=save";
    let reply = signed_in(&app, "POST", "/series/filters/save", &cookie, Some(form)).await;
    assert_eq!(reply.status, StatusCode::SEE_OTHER, "{}", reply.body);
    let saved = api_json(&app, "/api/v5/customfilter").await;
    assert_eq!(
        saved[0]["filters"],
        json!([
            {"key": "title", "value": ["zebra"], "type": "contains"},
            {"key": "monitored", "value": [true], "type": "equal"},
            {"key": "title", "value": ["alpha"], "type": "contains", "group": 1}
        ])
    );
    let shown = reply.location.unwrap();
    let page = signed_in(&app, "GET", &shown, &cookie, None).await;
    assert!(
        page.body.contains("Zebra Show") && page.body.contains("Alpha Show"),
        "either group"
    );
    let page = signed_in(&app, "GET", "/series/filters", &cookie, None).await;
    assert!(
        page.body.contains("or Title contains alpha"),
        "{}",
        page.body
    );
    let id = saved[0]["id"].as_i64().unwrap();
    let page = signed_in(&app, "GET", &format!("/series/filters/{id}"), &cookie, None).await;
    assert!(
        page.body
            .contains(r#"<option value="or" selected>or (starts a new group)</option>"#),
        "{}",
        page.body
    );

    // D192: the Movies list's forms can't delete or retype a series
    // filter.
    let reply = signed_in(
        &app,
        "POST",
        &format!("/movies/filters/{id}/delete"),
        &cookie,
        Some(""),
    )
    .await;
    assert_eq!(reply.status, StatusCode::NOT_FOUND);
    let form = format!("id={id}&label=Taken&key_0=title&type_0=contains&value_0=x&action=save");
    let reply = signed_in(&app, "POST", "/movies/filters/save", &cookie, Some(&form)).await;
    assert_eq!(reply.status, StatusCode::NOT_FOUND);
    let saved = api_json(&app, "/api/v5/customfilter").await;
    assert_eq!(saved[0]["type"], "series", "untouched: {saved}");
    assert_eq!(saved[0]["label"], "Either");

    // At most 100 rows, in the form and through the API.
    let mut form = "id=0&label=Long&action=save".to_owned();
    for at in 0..=100 {
        form.push_str(&format!("&key_{at}=title&type_{at}=contains&value_{at}=x"));
    }
    let page = signed_in(&app, "POST", "/series/filters/save", &cookie, Some(&form)).await;
    assert_eq!(page.status, StatusCode::BAD_REQUEST);
    assert!(page.body.contains("at most 100 rows"), "{}", page.body);
    let rows = vec![json!({"key": "title", "value": ["x"], "type": "contains"}); 101];
    let (status, _) = api_post(
        &app,
        "/api/v5/customfilter",
        &json!({"type": "series", "label": "Long", "filters": rows}),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(
        api_json(&app, "/api/v5/customfilter")
            .await
            .as_array()
            .unwrap()
            .len(),
        1,
        "neither was saved"
    );
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn the_pages_render(pool: PgPool) {
    setup(&pool).await;
    let app = app(&pool, "");
    let cookie = sign_in(&app, false).await;
    for (path, status, text) in [
        ("/series", StatusCode::OK, "<h1>Series</h1>"),
        ("/system/events", StatusCode::OK, "<h1>Events</h1>"),
        (
            "/settings/general",
            StatusCode::OK,
            "<title>General - Denkeeper</title>",
        ),
        ("/no/such/page", StatusCode::NOT_FOUND, "Page not found"),
    ] {
        let mut call = Call::get(path);
        call.cookie = Some(&cookie);
        let page = send(&app, call).await;
        assert_eq!(page.status, status, "{path}");
        assert!(page.body.contains(text), "{path}: {}", page.body);
    }
    let reply = send(&app, Call::get("/")).await;
    assert_eq!(reply.location.as_deref(), Some("/series"));

    // The stylesheet the pages link to, cached for good at that URL.
    let mut call = Call::get("/series");
    call.cookie = Some(&cookie);
    let page = send(&app, call).await;
    let css = page
        .body
        .split('"')
        .find(|part| part.starts_with("/static/denkeeper.css?v="))
        .unwrap()
        .to_owned();
    let request = Request::get(&css).body(Body::empty()).unwrap();
    let response = app.clone().oneshot(request).await.unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(
        response.headers()[header::CACHE_CONTROL],
        "public, max-age=31536000, immutable"
    );
    // The script, with the unsaved-form warning (D191).
    let script = page
        .body
        .split('"')
        .find(|part| part.starts_with("/static/denkeeper.js?v="))
        .unwrap()
        .to_owned();
    let request = Request::get(&script).body(Body::empty()).unwrap();
    let response = app.clone().oneshot(request).await.unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let body = axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .unwrap();
    let text = String::from_utf8(body.to_vec()).unwrap();
    assert!(text.contains("beforeunload") && text.contains(".form-actions"));
}

/// A fictional show; nothing here is real TMDB data.
const SHOW: i64 = 900_001;

fn serve_show(fake: &FakeTmdb) {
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

fn tmdb_client(fake: &FakeTmdb) -> Arc<TmdbClient> {
    Arc::new(
        TmdbClient::with_base_url(
            Secret::new("test-key".to_owned()),
            fake.base_url.clone(),
            Duration::ZERO,
        )
        .unwrap()
        // Covers come from the fake too: no test calls TMDB.
        .with_image_base(format!("{}/t/p", fake.base_url)),
    )
}

async fn signed_in(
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

async fn api_json(app: &Router, uri: &str) -> Value {
    let request = Request::get(uri)
        .header("X-Api-Key", "k".repeat(32))
        .body(Body::empty())
        .unwrap();
    let response = app.clone().oneshot(request).await.unwrap();
    let bytes = body::to_bytes(response.into_body(), 1 << 20).await.unwrap();
    serde_json::from_slice(&bytes).unwrap()
}

async fn api_post(app: &Router, uri: &str, body: &Value) -> (StatusCode, Value) {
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

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn history_filters_details_mark_failed_and_blocklist_bulk(pool: PgPool) {
    setup(&pool).await;
    let fake = FakeTmdb::start().await;
    serve_show(&fake);
    let tmdb = tmdb_client(&fake);
    let app = app_with_tmdb(&pool, "", Some(tmdb.clone()));
    let disk = tempfile::tempdir().unwrap();
    let root = disk.path().to_str().unwrap().to_owned();
    denkeeper_db::library::insert_root_folder(&pool, &root)
        .await
        .unwrap();
    let cookie = sign_in(&app, false).await;
    let form = format!(
        "term=possible&tmdbId={SHOW}&title=Possible+Agents&rootFolderPath={}&monitor=all&qualityProfileId=1&seriesType=standard&seasonFolder=on",
        root.replace('/', "%2F")
    );
    signed_in(&app, "POST", "/add/new", &cookie, Some(&form)).await;
    let series = i32::try_from(
        api_json(&app, "/api/v5/series").await[0]["id"]
            .as_i64()
            .unwrap(),
    )
    .unwrap();
    denkeeper_metadata::refresh_series(&pool, &tmdb, series)
        .await
        .unwrap();
    let episodes = api_json(&app, &format!("/api/v5/episode?seriesId={series}")).await;
    let episode = i32::try_from(episodes[0]["id"].as_i64().unwrap()).unwrap();
    let quality = json!({"quality": {"id": 4, "name": "HDTV-720p", "source": "television",
                                     "resolution": 720}, "revision": {"version": 1, "real": 0, "isRepack": false}});
    let mut connection = pool.acquire().await.unwrap();
    for (event, title, data) in [
        (
            HistoryEventType::Grabbed,
            "Possible.Agents.S01E01.720p-GRP",
            json!({"indexer": "Fake Indexer", "releaseGroup": "GRP", "customFormatScore": "15",
                   "downloadClientName": "Transmission", "age": "3", "size": "1048576",
                   "releaseSource": "InteractiveSearch"}),
        ),
        (
            HistoryEventType::DownloadFolderImported,
            "Possible.Agents.S01E01.720p-OTHER",
            json!({"droppedPath": "/downloads/a.mkv", "importedPath": "/tv/a.mkv"}),
        ),
    ] {
        denkeeper_db::history::NewHistory {
            series_id: series,
            episode_ids: vec![episode],
            source_title: title.to_owned(),
            quality: quality.clone(),
            languages: json!([]),
            event_type: event,
            download_id: None,
            data,
        }
        .insert(&mut connection)
        .await
        .unwrap();
    }
    drop(connection);

    let page = signed_in(&app, "GET", "/activity/history", &cookie, None).await;
    assert_eq!(page.status, StatusCode::OK, "{}", page.body);
    for text in [
        "Filter: All",
        "<dt>Indexer</dt><dd>Fake Indexer</dd>",
        "<dt>Custom Format Score</dt><dd>+15</dd>",
        "<dt>Age When Grabbed</dt><dd>3 days</dd>",
        "<dt>Release Source</dt><dd>Interactive Search</dd>",
        "<dt>Imported To</dt><dd>/tv/a.mkv</dd>",
    ] {
        assert!(page.body.contains(text), "{text}: {}", page.body);
    }
    assert_eq!(page.body.matches("Mark as Failed").count(), 1, "grabs only");
    let page = signed_in(
        &app,
        "GET",
        "/activity/history?filter=imported",
        &cookie,
        None,
    )
    .await;
    assert!(page.body.contains("Filter: Imported"));
    assert!(page.body.contains("720p-OTHER") && !page.body.contains("720p-GRP"));
    let page = signed_in(
        &app,
        "GET",
        "/series/possible-agents/history",
        &cookie,
        None,
    )
    .await;
    assert!(
        page.body.contains("Mark as Failed"),
        "the series' history has details too"
    );

    let history = api_json(&app, "/api/v5/history?eventType=1").await;
    let grab = history["records"][0]["id"].as_i64().unwrap();
    let reply = signed_in(
        &app,
        "POST",
        &format!("/activity/history/{grab}/failed"),
        &cookie,
        Some(""),
    )
    .await;
    assert_eq!(
        reply.location.as_deref(),
        Some("/activity/history?notice=markedFailed"),
        "{}",
        reply.body
    );
    let failed = api_json(&app, "/api/v5/history?eventType=4").await;
    assert_eq!(failed["totalRecords"], 1, "{failed}");

    let page = signed_in(&app, "GET", "/activity/blocklist", &cookie, None).await;
    assert!(
        page.body.contains("Possible.Agents.S01E01.720p-GRP"),
        "{}",
        page.body
    );
    assert!(
        page.body.contains("sort=sourceTitle&#38;dir=asc"),
        "sortable: {}",
        page.body
    );
    assert!(page.body.contains("<dt>Indexer</dt><dd>Fake Indexer</dd>"));
    let page = signed_in(&app, "GET", "/activity/blocklist?select=1", &cookie, None).await;
    assert!(page.body.contains(r#"id="blocklist-select""#));
    let blocked = api_json(&app, "/api/v5/blocklist").await["records"][0]["id"]
        .as_i64()
        .unwrap();
    let reply = signed_in(
        &app,
        "POST",
        "/activity/blocklist/bulk",
        &cookie,
        Some(&format!(
            "back=%2Factivity%2Fblocklist%3Fsort%3Ddate%26dir%3Ddesc&ids={blocked}"
        )),
    )
    .await;
    assert_eq!(
        reply.location.as_deref(),
        Some("/activity/blocklist?sort=date&dir=desc&notice=removed")
    );
    assert_eq!(api_json(&app, "/api/v5/blocklist").await["totalRecords"], 0);
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn interactive_search_lists_judges_and_grabs(pool: PgPool) {
    const TORRENT: &[u8] = b"d8:announce5:dummy4:infod6:lengthi1e4:name5:a.mkv12:piece lengthi16384e6:pieces20:aaaaaaaaaaaaaaaaaaaaee";
    setup(&pool).await;
    let fake = FakeTmdb::start().await;
    serve_show(&fake);
    let tmdb = tmdb_client(&fake);
    let app = app_with_tmdb(&pool, "", Some(tmdb.clone()));
    let disk = tempfile::tempdir().unwrap();
    let root = disk.path().to_str().unwrap().to_owned();
    denkeeper_db::library::insert_root_folder(&pool, &root)
        .await
        .unwrap();
    let cookie = sign_in(&app, false).await;
    let form = format!(
        "term=possible&tmdbId={SHOW}&title=Possible+Agents&rootFolderPath={}&monitor=all&qualityProfileId=1&seriesType=standard&seasonFolder=on",
        root.replace('/', "%2F")
    );
    let added = signed_in(&app, "POST", "/add/new", &cookie, Some(&form)).await;
    assert_eq!(added.status, StatusCode::SEE_OTHER, "{}", added.body);
    let series = api_json(&app, "/api/v5/series").await[0].clone();
    let id = i32::try_from(series["id"].as_i64().unwrap()).unwrap();
    denkeeper_metadata::refresh_series(&pool, &tmdb, id)
        .await
        .unwrap();
    let episodes = api_json(&app, &format!("/api/v5/episode?seriesId={id}")).await;
    let first = episodes
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["episodeNumber"] == 1)
        .unwrap()["id"]
        .as_i64()
        .unwrap();

    let transmission = transmission_support::FakeTransmission::start().await;
    denkeeper_db::downloads::insert_download_client(
        &pool,
        denkeeper_profiles::Library::Series,
        &denkeeper_db::downloads::DownloadClientDefinition {
            name: "Transmission".to_owned(),
            implementation: "Transmission".to_owned(),
            config_contract: "TransmissionSettings".to_owned(),
            settings: transmission.settings(),
            enable: true,
            protocol: "torrent".to_owned(),
            priority: 1,
            remove_completed_downloads: true,
            remove_failed_downloads: true,
            tags: Vec::new(),
        },
        None,
    )
    .await
    .unwrap();
    let unsearched = signed_in(
        &app,
        "GET",
        &format!("/series/possible-agents/search?episode={first}"),
        &cookie,
        None,
    )
    .await;
    assert!(
        unsearched.body.contains("No indexers to search")
            && unsearched.body.contains(r#"href="/settings/indexers""#),
        "says where to add one: {}",
        unsearched.body
    );
    // D192: the search runs the indexers, so another site can't open it;
    // a link from Denkeeper's own pages can.
    let search_uri = format!("/series/possible-agents/search?episode={first}");
    for (headers, expected) in [
        (
            &[("sec-fetch-site", "cross-site")][..],
            StatusCode::FORBIDDEN,
        ),
        (
            &[("referer", "https://evil.example/")][..],
            StatusCode::FORBIDDEN,
        ),
        (
            &[
                ("sec-fetch-site", "same-origin"),
                ("referer", "http://sonarr.test/series/possible-agents"),
            ][..],
            StatusCode::OK,
        ),
    ] {
        let mut call = Call::get(&search_uri);
        call.cookie = Some(&cookie);
        call.headers = headers;
        let reply = send(&app, call).await;
        assert_eq!(reply.status, expected, "{headers:?}: {}", reply.body);
    }
    for uri in [
        "/movies/some-film/search".to_owned(),
        "/series/possible-agents/versions/1/search?season=1".to_owned(),
        "/music/album/00000000-0000-0000-0000-000000000000/search".to_owned(),
    ] {
        let mut call = Call::get(&uri);
        call.cookie = Some(&cookie);
        call.headers = &[("sec-fetch-site", "cross-site")];
        assert_eq!(
            send(&app, call).await.status,
            StatusCode::FORBIDDEN,
            "{uri}"
        );
    }
    let indexer = indexer_support::FakeIndexer::start().await;
    let item = |guid: &str, title: &str| {
        format!(
            r#"<item><title>{title}</title><guid>{guid}</guid>
<pubDate>Sat, 14 Mar 2015 17:10:42 -0400</pubDate>
<enclosure url="{}/download/{guid}.torrent" length="1073741824" type="application/x-bittorrent"/>
<torznab:attr name="seeders" value="9"/><torznab:attr name="peers" value="11"/></item>"#,
            indexer.base_url()
        )
    };
    indexer.with(|state| {
        state.feed = format!(
            r#"<rss version="2.0" xmlns:torznab="http://torznab.com/schemas/2015/feed"><channel>{}{}</channel></rss>"#,
            item("good", "Possible.Agents.S01E01.720p.HDTV.x264-GRP"),
            item("uhd", "Possible.Agents.S01E01.2160p.WEB-DL-GRP")
        );
        state.files = vec![("good.torrent".to_owned(), TORRENT.to_vec())];
    });
    let (status, created) = api_post(
        &app,
        "/api/v5/indexer?skipTesting=true",
        &json!({
            "name": "Fake tracker", "implementation": "Torznab", "configContract": "TorznabSettings",
            "enableRss": true, "enableAutomaticSearch": true, "enableInteractiveSearch": true,
            "priority": 25, "tags": [],
            "fields": [{"name": "baseUrl", "value": indexer.base_url()}, {"name": "apiPath", "value": "/api"},
                       {"name": "apiKey", "value": "key"}, {"name": "categories", "value": [5000]}]
        }),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{created}");

    let details = signed_in(&app, "GET", "/series/possible-agents", &cookie, None).await;
    assert!(details.body.contains(&format!(
        r#"href="/series/possible-agents/search?episode={first}""#
    )));
    assert!(
        details
            .body
            .contains(r#"href="/series/possible-agents/search?season=1""#)
    );

    let page = signed_in(
        &app,
        "GET",
        &format!("/series/possible-agents/search?episode={first}"),
        &cookie,
        None,
    )
    .await;
    assert_eq!(page.status, StatusCode::OK, "{}", page.body);
    for text in [
        "1x01 - Mission 1",
        "Possible.Agents.S01E01.720p.HDTV.x264-GRP",
        "Possible.Agents.S01E01.2160p.WEB-DL-GRP",
        "Fake tracker",
        "1 GiB",
        "9 / 2",
        "HDTV-720p",
        "not wanted in profile",
    ] {
        assert!(page.body.contains(text), "{text}: {}", page.body);
    }
    let season = signed_in(
        &app,
        "GET",
        "/series/possible-agents/search?season=1",
        &cookie,
        None,
    )
    .await;
    assert!(
        season.body.contains("Season 1") && season.body.contains("x264-GRP"),
        "{}",
        season.body
    );
    let nothing = signed_in(&app, "GET", "/series/possible-agents/search", &cookie, None).await;
    assert_eq!(nothing.status, StatusCode::NOT_FOUND);

    let indexer_id = created["id"].as_i64().unwrap();
    // Blocklisted straight from the results (D191).
    assert!(
        page.body
            .contains("/series/possible-agents/search/blocklist")
    );
    let blocked = signed_in(
        &app,
        "POST",
        "/series/possible-agents/search/blocklist",
        &cookie,
        Some(&format!("guid=uhd&indexerId={indexer_id}")),
    )
    .await;
    assert_eq!(
        blocked.location.as_deref(),
        Some("/series/possible-agents?notice=blocklisted"),
        "{}",
        blocked.body
    );
    let blocklist = api_json(&app, "/api/v5/blocklist?page=1&pageSize=10").await;
    assert_eq!(
        blocklist["records"][0]["sourceTitle"], "Possible.Agents.S01E01.2160p.WEB-DL-GRP",
        "{blocklist}"
    );
    assert_eq!(blocklist["records"][0]["episodeIds"], json!([first]));
    assert_eq!(
        blocklist["records"][0]["message"],
        "Blocklisted from search results"
    );
    let again = signed_in(
        &app,
        "GET",
        &format!("/series/possible-agents/search?episode={first}"),
        &cookie,
        None,
    )
    .await;
    assert!(
        again.body.contains("Release is blocklisted"),
        "{}",
        again.body
    );
    // The user's own words (D191): one text search, its results judged
    // for the episode and grabbable from the cache.
    assert!(again.body.contains(r#"name="q""#), "{}", again.body);
    // The next episode, one step away (D191).
    let next_id = episodes
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["seasonNumber"] == 1 && e["episodeNumber"] == 2)
        .expect("the show has a second episode")["id"]
        .clone();
    assert!(
        again.body.contains(&format!(
            r#"href="/series/possible-agents/search?episode={next_id}" rel="next""#
        )) && !again.body.contains(r#"rel="prev""#),
        "{}",
        again.body
    );
    let worded = signed_in(
        &app,
        "GET",
        &format!("/series/possible-agents/search?episode={first}&q=Agents+Possibles"),
        &cookie,
        None,
    )
    .await;
    assert_eq!(worded.status, StatusCode::OK, "{}", worded.body);
    assert!(
        worded
            .body
            .contains("Possible.Agents.S01E01.720p.HDTV.x264-GRP")
            && worded.body.contains(r#"value="Agents Possibles""#)
            && worded.body.contains("Back to the usual search"),
        "{}",
        worded.body
    );
    assert!(
        indexer
            .requests()
            .iter()
            .any(|query| query.contains("t=search") && query.contains("q=Agents+Possibles")),
        "{:?}",
        indexer.requests()
    );
    let reply = signed_in(
        &app,
        "POST",
        "/series/possible-agents/search/grab",
        &cookie,
        Some(&format!("guid=good&indexerId={indexer_id}&episode={first}")),
    )
    .await;
    assert_eq!(reply.status, StatusCode::SEE_OTHER, "{}", reply.body);
    assert_eq!(
        reply.location.as_deref(),
        Some("/series/possible-agents?notice=grabbed")
    );
    let back = signed_in(
        &app,
        "GET",
        "/series/possible-agents?notice=grabbed",
        &cookie,
        None,
    )
    .await;
    assert!(back.body.contains("Release sent to the download client."));
    let history = api_json(&app, "/api/v5/history?page=1&pageSize=10").await;
    assert_eq!(history["records"][0]["eventType"], "grabbed", "{history}");
    assert_eq!(history["records"][0]["episodeId"], first);
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn a_series_is_added_viewed_edited_and_deleted_through_the_pages(pool: PgPool) {
    setup(&pool).await;
    let fake = FakeTmdb::start().await;
    serve_show(&fake);
    let tmdb = tmdb_client(&fake);
    let app = app_with_tmdb(&pool, "", Some(tmdb.clone()));
    let disk = tempfile::tempdir().unwrap();
    let root = disk.path().to_str().unwrap().to_owned();
    denkeeper_db::library::insert_root_folder(&pool, &root)
        .await
        .unwrap();
    let cookie = sign_in(&app, false).await;

    // Look up, then add.
    let page = signed_in(&app, "GET", "/add/new?term=possible+agents", &cookie, None).await;
    assert_eq!(page.status, StatusCode::OK, "{}", page.body);
    assert!(page.body.contains("Possible Agents"), "{}", page.body);
    assert!(
        page.body
            .contains(&format!(r#"<option value="{root}" selected>"#)),
        "{}",
        page.body
    );
    assert!(
        page.body
            .contains("https://image.tmdb.org/t/p/w185/poster.jpg"),
        "small posters"
    );
    let refused = signed_in(
        &app,
        "POST",
        "/add/new",
        &cookie,
        Some(&format!("term=possible&tmdbId={SHOW}&title=Possible+Agents&rootFolderPath=&monitor=all&qualityProfileId=1&seriesType=standard&seasonFolder=on")),
    )
    .await;
    assert_eq!(refused.status, StatusCode::BAD_REQUEST);
    assert!(
        refused.body.contains("<details open>"),
        "the failed form stays open"
    );
    assert!(refused.body.contains("alert danger"), "{}", refused.body);
    let form = format!(
        "term=possible&tmdbId={SHOW}&title=Possible+Agents&rootFolderPath={}&monitor=all&qualityProfileId=1&seriesType=standard&seasonFolder=on",
        root.replace('/', "%2F")
    );
    let added = signed_in(&app, "POST", "/add/new", &cookie, Some(&form)).await;
    assert_eq!(added.status, StatusCode::SEE_OTHER, "{}", added.body);
    assert_eq!(
        added.location.as_deref(),
        Some("/series/possible-agents?notice=added")
    );
    let series = api_json(&app, "/api/v5/series").await[0].clone();
    let id = i32::try_from(series["id"].as_i64().unwrap()).unwrap();
    denkeeper_metadata::refresh_series(&pool, &tmdb, id)
        .await
        .unwrap();

    // The details page.
    let page = signed_in(
        &app,
        "GET",
        "/series/possible-agents?notice=added",
        &cookie,
        None,
    )
    .await;
    assert_eq!(page.status, StatusCode::OK, "{}", page.body);
    // Pages are found by slug; an unknown slug is a 404 on every page.
    for path in [
        "/series/no-such-series",
        "/series/no-such-series/edit",
        "/series/no-such-series/delete",
        "/series/no-such-series/organize",
    ] {
        let missing = signed_in(&app, "GET", path, &cookie, None).await;
        assert_eq!(missing.status, StatusCode::NOT_FOUND, "{path}");
    }
    for text in [
        "Series added.",
        "Possible Agents",
        "Imaginary Channel",
        "Season 1",
        "Mission 2",
        "Missing",
        "0 / 2",
    ] {
        assert!(page.body.contains(text), "{text}: {}", page.body);
    }
    let mission_two = page.body.find("Mission 2").unwrap();
    assert!(
        mission_two < page.body.find("Mission 1").unwrap(),
        "newest episode first"
    );
    let found = signed_in(&app, "GET", "/series", &cookie, None).await;
    assert!(
        found.body.contains(r#"href="/series/possible-agents""#),
        "the index links here"
    );

    // Monitoring toggles go through the API.
    let episodes = api_json(&app, &format!("/api/v5/episode?seriesId={id}")).await;
    let first = episodes
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["episodeNumber"] == 1)
        .unwrap()["id"]
        .clone();
    let reply = signed_in(
        &app,
        "POST",
        &format!("/series/possible-agents/episode/{first}/monitor"),
        &cookie,
        Some("monitored=false"),
    )
    .await;
    assert_eq!(
        reply.location.as_deref(),
        Some("/series/possible-agents?notice=saved")
    );
    let episode = api_json(&app, &format!("/api/v5/episode/{first}")).await;
    assert_eq!(episode["monitored"], false);

    // A file shows its quality and size; links and seasons fold.
    let mut connection = pool.acquire().await.unwrap();
    denkeeper_db::library::insert_episode_file(
        &mut connection,
        &denkeeper_db::library::NewEpisodeFile {
            series_id: id,
            relative_path: "Season 1/Possible Agents - S01E01.mkv".to_owned(),
            size: 1_610_612_736,
            scene_name: None,
            release_group: Some("GRP".to_owned()),
            quality: json!({"quality": {"id": 7, "name": "Bluray-1080p", "source": "bluray", "resolution": 1080}, "revision": {"version": 1, "real": 0, "isRepack": false}}),
        },
        &[denkeeper_db::library::Coverage {
            episode_id: i32::try_from(first.as_i64().unwrap()).unwrap(),
            part: 0,
        }],
    )
    .await
    .unwrap();
    drop(connection);
    // D186 (20e): extra versions added, changed and removed on the page.
    let added = signed_in(
        &app,
        "POST",
        "/series/possible-agents/versions",
        &cookie,
        Some("name=4K+HDR&qualityProfileId=1&monitored=on"),
    )
    .await;
    assert_eq!(
        added.location.as_deref(),
        Some("/series/possible-agents?notice=versionAdded#versions"),
        "{}",
        added.body
    );
    let taken = signed_in(
        &app,
        "POST",
        "/series/possible-agents/versions",
        &cookie,
        Some("name=4k+hdr&qualityProfileId=1"),
    )
    .await;
    assert_eq!(taken.status, StatusCode::BAD_REQUEST);
    assert!(
        taken.body.contains("already has a version"),
        "{}",
        taken.body
    );
    // D192: a quality's title could end a main file's name.
    let quality_named = signed_in(
        &app,
        "POST",
        "/series/possible-agents/versions",
        &cookie,
        Some("name=webdl-1080p&qualityProfileId=1"),
    )
    .await;
    assert_eq!(quality_named.status, StatusCode::BAD_REQUEST);
    assert!(
        quality_named.body.contains("named as a quality"),
        "{}",
        quality_named.body
    );
    let series_id: i32 = sqlx::query_scalar("SELECT id FROM series LIMIT 1")
        .fetch_one(&pool)
        .await
        .unwrap();
    let version: i32 = sqlx::query_scalar("SELECT id FROM series_versions")
        .fetch_one(&pool)
        .await
        .unwrap();
    let saved = signed_in(
        &app,
        "POST",
        &format!("/series/possible-agents/versions/{version}"),
        &cookie,
        Some("name=Remux&qualityProfileId=1"),
    )
    .await;
    assert_eq!(
        saved.location.as_deref(),
        Some("/series/possible-agents?notice=versionSaved#versions")
    );
    let with_version = signed_in(&app, "GET", "/series/possible-agents", &cookie, None).await;
    assert!(
        with_version
            .body
            .contains("Remux <span class=\"badge muted\">Unmonitored</span>")
            && with_version.body.contains("0 files"),
        "{}",
        with_version.body
    );
    assert!(
        with_version.body.contains(&format!(
            r#"action="/series/possible-agents/versions/{version}/search" method="get""#
        )),
        "{}",
        with_version.body
    );
    let automatic = signed_in(
        &app,
        "POST",
        &format!("/series/possible-agents/versions/{version}/search"),
        &cookie,
        Some("season=1"),
    )
    .await;
    assert_eq!(
        automatic.location.as_deref(),
        Some("/series/possible-agents?notice=SeasonSearch#versions"),
        "{}",
        automatic.body
    );
    let queued: serde_json::Value = sqlx::query_scalar(
        "SELECT body FROM commands WHERE name = 'SeriesVersionsSearch' ORDER BY id DESC LIMIT 1",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(
        (&queued["versionIds"], &queued["seasonNumber"]),
        (&serde_json::json!([version]), &serde_json::json!(1))
    );
    let search = signed_in(
        &app,
        "GET",
        &format!("/series/possible-agents/versions/{version}/search?season=1"),
        &cookie,
        None,
    )
    .await;
    assert_eq!(search.status, StatusCode::OK, "{}", search.body);
    assert!(
        search.body.contains("Season 1 \u{2013} version Remux"),
        "{}",
        search.body
    );
    let stale = signed_in(
        &app,
        "POST",
        &format!("/series/possible-agents/versions/{version}/search/grab"),
        &cookie,
        Some("guid=gone&indexerId=1&season=1"),
    )
    .await;
    assert_eq!(stale.status, StatusCode::BAD_REQUEST);
    assert!(stale.body.contains("try searching again"), "{}", stale.body);
    let unknown = signed_in(
        &app,
        "GET",
        &format!(
            "/series/possible-agents/versions/{}/search?season=1",
            version + 1
        ),
        &cookie,
        None,
    )
    .await;
    assert_eq!(unknown.status, StatusCode::NOT_FOUND);
    let removed = signed_in(
        &app,
        "POST",
        &format!("/series/possible-agents/versions/{version}/delete"),
        &cookie,
        Some(""),
    )
    .await;
    assert_eq!(
        removed.location.as_deref(),
        Some("/series/possible-agents?notice=versionDeleted#versions")
    );
    assert!(
        denkeeper_db::library::series_versions(&pool, Some(&[series_id]))
            .await
            .unwrap()
            .is_empty()
    );
    let page = signed_in(&app, "GET", "/series/possible-agents", &cookie, None).await;
    for text in [
        ">Bluray-1080p</span>",
        "<td class=\"numeric hide-small\">1.5 GiB</td>",
        "Release group: GRP",
        r#"<details class="season" id="season-1""#,
        "https://www.themoviedb.org/tv/",
        "1 / 2",
    ] {
        assert!(page.body.contains(text), "{text}: {}", page.body);
    }
    assert!(
        page.body
            .contains(r#"href="/series/possible-agents/organize?season=1""#)
    );

    // The episode's details, the series' history and one season's renames.
    let episode_page = format!("/series/possible-agents/episode/{first}");
    let page = signed_in(&app, "GET", &episode_page, &cookie, None).await;
    for text in [
        "1x01",
        "Season 1/Possible Agents - S01E01.mkv",
        "1.5 GiB",
        "GRP",
        "No history.",
        "Delete File",
    ] {
        assert!(page.body.contains(text), "{text}: {}", page.body);
    }
    let elsewhere = signed_in(
        &app,
        "GET",
        "/series/possible-agents/episode/999999",
        &cookie,
        None,
    )
    .await;
    assert_eq!(elsewhere.status, StatusCode::NOT_FOUND);
    let page = signed_in(
        &app,
        "GET",
        "/series/possible-agents/history",
        &cookie,
        None,
    )
    .await;
    assert_eq!(page.status, StatusCode::OK);
    assert!(page.body.contains("No history yet"), "{}", page.body);
    let page = signed_in(
        &app,
        "GET",
        "/series/possible-agents/organize?season=1",
        &cookie,
        None,
    )
    .await;
    assert!(
        page.body.contains("Organize Possible Agents: Season 1"),
        "{}",
        page.body
    );
    // Deleting needs the file on disk (an empty root folder is refused).
    let series = api_json(&app, &format!("/api/v5/series/{id}")).await;
    let on_disk = std::path::Path::new(series["path"].as_str().unwrap())
        .join("Season 1/Possible Agents - S01E01.mkv");
    std::fs::create_dir_all(on_disk.parent().unwrap()).unwrap();
    std::fs::write(&on_disk, b"video").unwrap();
    let reply = signed_in(
        &app,
        "POST",
        &format!("{episode_page}/delete-file"),
        &cookie,
        Some(""),
    )
    .await;
    assert_eq!(reply.status, StatusCode::SEE_OTHER, "{}", reply.body);
    assert_eq!(reply.location.as_deref(), Some(episode_page.as_str()));
    let episode = api_json(&app, &format!("/api/v5/episode/{first}")).await;
    assert_eq!(episode["hasFile"], false, "the file is gone: {episode}");
    assert!(!on_disk.exists(), "deleted from disk");
    let page = signed_in(
        &app,
        "GET",
        "/series/possible-agents/history",
        &cookie,
        None,
    )
    .await;
    assert!(
        page.body.contains("Episode file deleted"),
        "the deletion is recorded: {}",
        page.body
    );
    signed_in(
        &app,
        "POST",
        "/series/possible-agents/season/1/monitor",
        &cookie,
        Some("monitored=false"),
    )
    .await;
    signed_in(
        &app,
        "POST",
        "/series/possible-agents/monitor",
        &cookie,
        Some("monitored=false"),
    )
    .await;
    let series = api_json(&app, &format!("/api/v5/series/{id}")).await;
    assert_eq!(series["monitored"], false);
    assert_eq!(series["seasons"][0]["monitored"], false);

    // Buttons queue the API's commands.
    let reply = signed_in(
        &app,
        "POST",
        "/series/possible-agents/command",
        &cookie,
        Some("name=SeasonSearch&seasonNumber=1"),
    )
    .await;
    assert_eq!(
        reply.location.as_deref(),
        Some("/series/possible-agents?notice=SeasonSearch")
    );
    let commands = api_json(&app, "/api/v5/command").await;
    let season_search = commands
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["name"] == "SeasonSearch")
        .unwrap();
    assert_eq!(season_search["body"]["seriesId"], id);
    assert_eq!(season_search["body"]["seasonNumber"], 1);
    let reply = signed_in(
        &app,
        "POST",
        "/series/possible-agents/command",
        &cookie,
        Some("name=Backup"),
    )
    .await;
    assert_eq!(
        reply.status,
        StatusCode::BAD_REQUEST,
        "only the page's commands"
    );

    // Edit: the API's validation shows on the form, then a good save.
    let page = signed_in(&app, "GET", "/series/possible-agents/edit", &cookie, None).await;
    assert!(
        page.body
            .contains(r#"<option value="1" selected>Any</option>"#),
        "{}",
        page.body
    );
    assert!(page.body.contains(r#"name="moveFiles""#), "{}", page.body);
    let path = format!("{root}/Possible Agents")
        .replace('/', "%2F")
        .replace(' ', "+");
    let bad = signed_in(
        &app,
        "POST",
        "/series/possible-agents/edit",
        &cookie,
        Some(&format!(
            "monitored=on&monitorNewItems=all&qualityProfileId=999&seriesType=standard&path={path}"
        )),
    )
    .await;
    assert_eq!(bad.status, StatusCode::BAD_REQUEST);
    assert!(bad.body.contains("alert danger"), "{}", bad.body);
    assert!(
        bad.body.contains(r#"<option value="anime"#)
            && !bad.body.contains(r#"<option value="1" selected>"#),
        "the form keeps what was sent (profile 999), not the stored profile"
    );
    let good = signed_in(
        &app,
        "POST",
        "/series/possible-agents/edit",
        &cookie,
        Some(&format!(
            "monitored=on&monitorNewItems=all&qualityProfileId=4&seriesType=anime&path={path}"
        )),
    )
    .await;
    assert_eq!(
        good.location.as_deref(),
        Some("/series/possible-agents?notice=saved"),
        "{}",
        good.body
    );
    let series = api_json(&app, &format!("/api/v5/series/{id}")).await;
    assert_eq!(
        (
            series["qualityProfileId"].clone(),
            series["seriesType"].clone(),
            series["monitored"].clone()
        ),
        (json!(4), json!("anime"), json!(true))
    );

    // Delete.
    let page = signed_in(&app, "GET", "/series/possible-agents/delete", &cookie, None).await;
    assert!(
        page.body.contains(
            r#"<input type="checkbox" name="deleteFiles" value="on"> Delete Series Folder"#
        ),
        "{}",
        page.body
    );
    let reply = signed_in(
        &app,
        "POST",
        "/series/possible-agents/delete",
        &cookie,
        Some("addImportListExclusion=on&deleteFiles=on"),
    )
    .await;
    assert_eq!(reply.location.as_deref(), Some("/series"));
    let excluded: Vec<String> = sqlx::query_scalar("SELECT title FROM import_list_exclusions")
        .fetch_all(&pool)
        .await
        .unwrap();
    assert_eq!(excluded, ["Possible Agents"]);
    assert_eq!(api_json(&app, "/api/v5/series").await, json!([]));
    let gone = signed_in(&app, "GET", "/series/possible-agents", &cookie, None).await;
    assert_eq!(gone.status, StatusCode::NOT_FOUND);
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn lookups_without_tmdb_say_why(pool: PgPool) {
    setup(&pool).await;
    let app = app(&pool, "");
    let cookie = sign_in(&app, false).await;
    let page = signed_in(&app, "GET", "/add/new?term=anything", &cookie, None).await;
    assert_eq!(page.status, StatusCode::OK);
    assert!(page.body.contains("alert info"), "{}", page.body);
    assert!(page.body.to_lowercase().contains("tmdb"), "{}", page.body);
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn database_changes_reach_the_events_stream(pool: PgPool) {
    use tokio_stream::StreamExt;

    setup(&pool).await;
    let ui = UiState::new(pool.clone());
    let live = ui.live.clone();
    let (stop, stopped) = tokio::sync::oneshot::channel::<()>();
    let listener = {
        let live = live.clone();
        let pool = pool.clone();
        tokio::spawn(async move {
            live.listen(pool, async {
                let _ = stopped.await;
            })
            .await;
        })
    };
    let mut receiver = live.subscribe();
    // The listener connects in the background: poke until it hears. A
    // statement that touches no rows still fires the statement trigger.
    let heard = tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            sqlx::query("DELETE FROM blocklist WHERE false")
                .execute(&pool)
                .await
                .unwrap();
            if let Ok(Ok(topic)) =
                tokio::time::timeout(Duration::from_millis(200), receiver.recv()).await
            {
                return topic;
            }
        }
    })
    .await
    .unwrap();
    assert_eq!(heard, "blocklist");
    sqlx::query("UPDATE tracked_downloads SET state = state WHERE false")
        .execute(&pool)
        .await
        .unwrap();
    let topic = tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            let topic = receiver.recv().await.unwrap();
            if topic != "blocklist" {
                return topic;
            }
        }
    })
    .await
    .unwrap();
    assert_eq!(topic, "queue");

    // The browser side: /events streams topics, and shutdown ends it.
    let app = app_with_ui(&pool, "", None, ui, None);
    let cookie = sign_in(&app, false).await;
    let mut request = Request::get("/events")
        .header(header::HOST, "sonarr.test")
        .header(header::COOKIE, &cookie)
        .body(Body::empty())
        .unwrap();
    request
        .extensions_mut()
        .insert(ConnectInfo(Peer::Tcp(REMOTE.parse().unwrap())));
    let response = app.clone().oneshot(request).await.unwrap();
    assert_eq!(
        response.headers()[header::CONTENT_TYPE],
        "text/event-stream"
    );
    assert_eq!(response.headers()["x-accel-buffering"], "no");
    let mut body = response.into_body().into_data_stream();
    live.publish("history");
    let chunk = tokio::time::timeout(Duration::from_secs(5), body.next())
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    assert_eq!(
        String::from_utf8_lossy(&chunk),
        "event: history\ndata: history\n\n"
    );
    drop(stop);
    listener.await.unwrap();
    let end = tokio::time::timeout(Duration::from_secs(5), body.next())
        .await
        .unwrap();
    assert!(
        end.is_none(),
        "shutdown ends the stream, so it can't hold the server open"
    );
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn the_wanted_pages_list_and_search(pool: PgPool) {
    setup(&pool).await;
    let fake = FakeTmdb::start().await;
    serve_show(&fake);
    let tmdb = tmdb_client(&fake);
    let app = app_with_tmdb(&pool, "", Some(tmdb.clone()));
    let disk = tempfile::tempdir().unwrap();
    let root = disk.path().to_str().unwrap().to_owned();
    denkeeper_db::library::insert_root_folder(&pool, &root)
        .await
        .unwrap();
    let cookie = sign_in(&app, false).await;
    let form = format!(
        "term=possible&tmdbId={SHOW}&title=Possible+Agents&rootFolderPath={}&monitor=all&qualityProfileId=1&seriesType=standard&seasonFolder=on",
        root.replace('/', "%2F")
    );
    signed_in(&app, "POST", "/add/new", &cookie, Some(&form)).await;
    let id = i32::try_from(
        api_json(&app, "/api/v5/series").await[0]["id"]
            .as_i64()
            .unwrap(),
    )
    .unwrap();
    denkeeper_metadata::refresh_series(&pool, &tmdb, id)
        .await
        .unwrap();

    let page = signed_in(&app, "GET", "/wanted/missing", &cookie, None).await;
    assert_eq!(page.status, StatusCode::OK, "{}", page.body);
    for text in [
        "Mission 1",
        "Mission 2",
        "1x01",
        r#"href="/series/possible-agents""#,
        "Search All",
        // TMDB gives no air time, so the date itself shows.
        "Jun 11 2002",
    ] {
        assert!(page.body.contains(text), "{text}: {}", page.body);
    }
    assert!(
        page.body.find("Mission 2").unwrap() < page.body.find("Mission 1").unwrap(),
        "newest first, upstream's default"
    );
    assert!(
        page.body.contains("Search for all 2 missing episodes?"),
        "confirmed first"
    );
    let page = signed_in(
        &app,
        "GET",
        "/wanted/missing?sort=episodes.airDateUtc&dir=asc",
        &cookie,
        None,
    )
    .await;
    assert!(page.body.find("Mission 1").unwrap() < page.body.find("Mission 2").unwrap());
    assert!(
        page.body.contains("sort=episodes.airDateUtc&#38;dir=desc"),
        "the active column flips"
    );
    let episodes = api_json(&app, &format!("/api/v5/episode?seriesId={id}")).await;
    let first = episodes[0]["id"].clone();
    let page = signed_in(&app, "GET", "/wanted/missing?select=1", &cookie, None).await;
    assert!(
        page.body.contains(r#"id="wanted-select""#) && page.body.contains("Unmonitor Selected")
    );
    let back = "%2Fwanted%2Fmissing%3Fmonitored%3Dtrue%26sort%3Depisodes.airDateUtc%26dir%3Ddesc";
    let reply = signed_in(
        &app,
        "POST",
        "/wanted/selected",
        &cookie,
        Some(&format!("back={back}&action=search&ids={first}")),
    )
    .await;
    assert_eq!(
        reply.location.as_deref(),
        Some(
            "/wanted/missing?monitored=true&sort=episodes.airDateUtc&dir=desc&notice=searchSelected"
        )
    );
    let commands = api_json(&app, "/api/v5/command").await;
    let search = commands
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["name"] == "EpisodeSearch")
        .expect("queued");
    assert_eq!(search["body"]["episodeIds"], json!([first]));
    let reply = signed_in(
        &app,
        "POST",
        "/wanted/selected",
        &cookie,
        Some(&format!("back={back}&action=unmonitor&ids={first}")),
    )
    .await;
    assert_eq!(
        reply.location.as_deref(),
        Some("/wanted/missing?monitored=true&sort=episodes.airDateUtc&dir=desc&notice=unmonitored")
    );
    assert_eq!(
        api_json(&app, &format!("/api/v5/episode/{first}")).await["monitored"],
        false
    );
    let page = signed_in(
        &app,
        "GET",
        "/wanted/missing?monitored=false&select=1",
        &cookie,
        None,
    )
    .await;
    assert!(
        page.body.contains("Monitor Selected") && page.body.contains("Mission 1"),
        "the unmonitored episode, to monitor again: {}",
        page.body
    );
    let reply = signed_in(
        &app,
        "POST",
        "/wanted/selected",
        &cookie,
        Some(&format!(
            "back=https%3A%2F%2Fexample.com&action=monitor&ids={first}"
        )),
    )
    .await;
    assert_eq!(
        reply.location.as_deref(),
        Some("/wanted/missing?notice=monitored"),
        "only the Wanted lists are places to go back to"
    );
    assert_eq!(
        api_json(&app, &format!("/api/v5/episode/{first}")).await["monitored"],
        true
    );
    let reply = signed_in(
        &app,
        "POST",
        "/wanted/search",
        &cookie,
        Some(&format!(
            "episodeId={first}&from=%2Fwanted%2Fmissing&monitored=true"
        )),
    )
    .await;
    assert_eq!(
        reply.location.as_deref(),
        Some("/wanted/missing?monitored=true&notice=EpisodeSearch")
    );
    let reply = signed_in(
        &app,
        "POST",
        "/wanted/search",
        &cookie,
        Some("from=%2Fwanted%2Fmissing&monitored=true"),
    )
    .await;
    assert_eq!(
        reply.location.as_deref(),
        Some("/wanted/missing?monitored=true&notice=MissingEpisodeSearch"),
        "{}",
        reply.body
    );
    let commands = api_json(&app, "/api/v5/command").await;
    let all = commands
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["name"] == "MissingEpisodeSearch")
        .unwrap();
    assert_eq!(all["body"]["monitored"], true);
    let page = signed_in(
        &app,
        "GET",
        "/wanted/missing?notice=MissingEpisodeSearch",
        &cookie,
        None,
    )
    .await;
    assert!(
        page.body
            .contains("Search for all missing episodes queued.")
    );
    let page = signed_in(
        &app,
        "GET",
        "/wanted/missing?monitored=false",
        &cookie,
        None,
    )
    .await;
    assert!(page.body.contains("No missing episodes"), "{}", page.body);
    let page = signed_in(&app, "GET", "/wanted/cutoffunmet", &cookie, None).await;
    assert!(
        page.body.contains("No episodes below their cutoff"),
        "{}",
        page.body
    );
    assert!(!page.body.contains("Search All"), "nothing to search");

    // "Search All" on the cutoff list queues upstream's command.
    let reply = signed_in(
        &app,
        "POST",
        "/wanted/search",
        &cookie,
        Some("from=%2Fwanted%2Fcutoffunmet&monitored=true"),
    )
    .await;
    assert_eq!(
        reply.location.as_deref(),
        Some("/wanted/cutoffunmet?monitored=true&notice=CutoffUnmetEpisodeSearch"),
        "{}",
        reply.body
    );
    let commands = api_json(&app, "/api/v5/command").await;
    let all = commands
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["name"] == "CutoffUnmetEpisodeSearch")
        .unwrap();
    assert_eq!(all["body"]["monitored"], true);
    let page = signed_in(
        &app,
        "GET",
        "/wanted/cutoffunmet?notice=CutoffUnmetEpisodeSearch",
        &cookie,
        None,
    )
    .await;
    assert!(
        page.body
            .contains("Search for all episodes below their cutoff queued.")
    );
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn media_management_adds_and_removes_root_folders(pool: PgPool) {
    setup(&pool).await;
    let app = app(&pool, "");
    let cookie = sign_in(&app, false).await;
    let page = signed_in(&app, "GET", "/settings", &cookie, None).await;
    assert!(
        page.body.contains(r#"href="/settings/mediamanagement""#),
        "{}",
        page.body
    );

    let refused = signed_in(
        &app,
        "POST",
        "/settings/mediamanagement/rootfolder",
        &cookie,
        Some("path=%2Fno%2Fsuch%2Ffolder"),
    )
    .await;
    assert_eq!(refused.status, StatusCode::BAD_REQUEST);
    assert!(refused.body.contains("alert danger"), "{}", refused.body);
    assert!(
        refused.body.contains(r#"value="/no/such/folder""#),
        "the path stays in the box"
    );

    let disk = tempfile::tempdir().unwrap();
    std::fs::create_dir(disk.path().join("Unmapped Show")).unwrap();
    let root = disk.path().to_str().unwrap().to_owned();
    let added = signed_in(
        &app,
        "POST",
        "/settings/mediamanagement/rootfolder",
        &cookie,
        Some(&format!("path={}", root.replace('/', "%2F"))),
    )
    .await;
    assert_eq!(
        added.location.as_deref(),
        Some("/settings/mediamanagement?notice=added")
    );
    let page = signed_in(
        &app,
        "GET",
        "/settings/mediamanagement?notice=added",
        &cookie,
        None,
    )
    .await;
    assert!(
        page.body.contains("Root folder added.") && page.body.contains(&root),
        "{}",
        page.body
    );
    assert!(
        page.body.contains(r#"<td class="numeric">1</td>"#),
        "one unmapped folder: {}",
        page.body
    );
    let id = api_json(&app, "/api/v5/rootfolder").await[0]["id"].clone();
    let removed = signed_in(
        &app,
        "POST",
        &format!("/settings/mediamanagement/rootfolder/{id}/delete"),
        &cookie,
        Some(""),
    )
    .await;
    assert_eq!(
        removed.location.as_deref(),
        Some("/settings/mediamanagement?notice=deleted")
    );
    assert_eq!(api_json(&app, "/api/v5/rootfolder").await, json!([]));
}

/// The status the API gives `key` for `GET uri`.
async fn api_status_with(app: &Router, key: &str, uri: &str) -> StatusCode {
    let request = Request::get(uri)
        .header("X-Api-Key", key)
        .body(Body::empty())
        .unwrap();
    app.clone().oneshot(request).await.unwrap().status()
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn the_limited_api_key_is_made_replaced_and_removed_at_once(pool: PgPool) {
    setup(&pool).await;
    let app = app(&pool, "");
    let cookie = sign_in(&app, false).await;
    let page = signed_in(&app, "GET", "/settings/general", &cookie, None).await;
    assert!(
        page.body.contains("Make Key"),
        "no limited key yet: {}",
        page.body
    );

    let made = signed_in(
        &app,
        "POST",
        "/settings/general/limitedkey",
        &cookie,
        Some("action=new"),
    )
    .await;
    assert_eq!(
        made.location.as_deref(),
        Some("/settings/general?notice=limitedKey")
    );
    let first = denkeeper_db::host_settings::limited_api_key(&pool)
        .await
        .unwrap()
        .expect("a limited key was stored");
    let page = signed_in(&app, "GET", "/settings/general", &cookie, None).await;
    assert!(
        page.body.contains(first.expose()),
        "the limited key is shown"
    );
    assert_eq!(
        api_status_with(&app, first.expose(), "/api/v5/series").await,
        StatusCode::OK,
        "it reads at once"
    );
    assert_eq!(
        api_status_with(&app, first.expose(), "/api/v5/settings/general").await,
        StatusCode::FORBIDDEN,
        "it can't read settings"
    );

    signed_in(
        &app,
        "POST",
        "/settings/general/limitedkey",
        &cookie,
        Some("action=new"),
    )
    .await;
    let second = denkeeper_db::host_settings::limited_api_key(&pool)
        .await
        .unwrap()
        .unwrap();
    assert_ne!(first, second, "a new key replaces the old");
    assert_eq!(
        api_status_with(&app, first.expose(), "/api/v5/series").await,
        StatusCode::UNAUTHORIZED,
        "the old key stops"
    );
    assert_eq!(
        api_status_with(&app, second.expose(), "/api/v5/series").await,
        StatusCode::OK,
        "the new key works"
    );

    let removed = signed_in(
        &app,
        "POST",
        "/settings/general/limitedkey",
        &cookie,
        Some("action=remove"),
    )
    .await;
    assert_eq!(
        removed.location.as_deref(),
        Some("/settings/general?notice=limitedKeyRemoved")
    );
    assert_eq!(
        denkeeper_db::host_settings::limited_api_key(&pool)
            .await
            .unwrap(),
        None,
        "removed"
    );
    assert_eq!(
        api_status_with(&app, second.expose(), "/api/v5/series").await,
        StatusCode::UNAUTHORIZED,
        "the removed key stops"
    );
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn general_settings_change_sign_in_and_the_account(pool: PgPool) {
    setup(&pool).await;
    let app = app(&pool, "");
    let cookie = sign_in(&app, false).await;
    let other_browser = sign_in(&app, true).await;
    let page = signed_in(&app, "GET", "/settings/general", &cookie, None).await;
    assert!(page.body.contains(&"k".repeat(32)), "the API key is shown");
    assert!(
        page.body.contains("configuration file"),
        "this app's key isn't the stored one: {}",
        page.body
    );
    assert!(
        page.body.contains(r#"<option value="forms" selected>"#),
        "{}",
        page.body
    );

    // Security.
    let saved = signed_in(
        &app,
        "POST",
        "/settings/general/security",
        &cookie,
        Some("method=forms&required=disabledForLocalAddresses"),
    )
    .await;
    assert_eq!(
        saved.location.as_deref(),
        Some("/settings/general?notice=security")
    );
    let mut call = Call::get("/series");
    call.peer = LOCAL;
    call.host = "192.168.1.5:8989";
    assert_eq!(
        send(&app, call).await.status,
        StatusCode::OK,
        "local addresses skip sign-in now"
    );
    let bad = signed_in(
        &app,
        "POST",
        "/settings/general/security",
        &cookie,
        Some("method=none&required=enabled"),
    )
    .await;
    assert_eq!(bad.status, StatusCode::BAD_REQUEST);
    assert_eq!(
        denkeeper_db::auth::auth_settings(&pool)
            .await
            .unwrap()
            .method,
        "forms",
        "unchanged"
    );

    // Account: the current password is needed, then the change signs out
    // the other browser but not this one.
    let wrong = signed_in(&app, "POST", "/settings/general/account", &cookie,
        Some("username=owner&currentPassword=nope&newPassword=new-secret-1&confirmPassword=new-secret-1")).await;
    assert_eq!(wrong.status, StatusCode::BAD_REQUEST);
    assert!(wrong.body.contains("The current password is wrong."));
    let mismatch = signed_in(
        &app,
        "POST",
        "/settings/general/account",
        &cookie,
        Some(&format!(
            "username=owner&currentPassword={}&newPassword=a&confirmPassword=b",
            PASSWORD.replace(' ', "+")
        )),
    )
    .await;
    assert!(mismatch.body.contains("The new passwords don&#39;t match."));
    let changed = signed_in(&app, "POST", "/settings/general/account", &cookie,
        Some(&format!("username=owner&currentPassword={}&newPassword=new-secret-1&confirmPassword=new-secret-1", PASSWORD.replace(' ', "+")))).await;
    assert_eq!(
        changed.location.as_deref(),
        Some("/settings/general?notice=account"),
        "{}",
        changed.body
    );
    assert_eq!(
        signed_in(&app, "GET", "/series", &cookie, None)
            .await
            .status,
        StatusCode::OK,
        "this browser stays in"
    );
    assert_eq!(
        signed_in(&app, "GET", "/series", &other_browser, None)
            .await
            .status,
        StatusCode::SEE_OTHER,
        "others are out"
    );
    let old = send(
        &app,
        Call::post(
            "/login",
            &format!("username=owner&password={}", PASSWORD.replace(' ', "+")),
        ),
    )
    .await;
    assert_eq!(old.status, StatusCode::UNAUTHORIZED);
    let new = send(
        &app,
        Call::post("/login", "username=owner&password=new-secret-1"),
    )
    .await;
    assert_eq!(new.status, StatusCode::SEE_OTHER);
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn profile_and_quality_settings_save_through_the_api(pool: PgPool) {
    setup(&pool).await;
    let app = app(&pool, "");
    let cookie = sign_in(&app, false).await;
    let page = signed_in(&app, "GET", "/settings/profiles", &cookie, None).await;
    assert!(
        page.body.contains(">HD-720p</a>"),
        "the default profiles: {}",
        page.body
    );

    // A new profile from the schema: nothing allowed is refused.
    let page = signed_in(&app, "GET", "/settings/profiles/new", &cookie, None).await;
    assert!(page.body.contains(r#"name="q4.allowed""#), "{}", page.body);
    let refused = signed_in(
        &app,
        "POST",
        "/settings/profiles/save",
        &cookie,
        Some("id=0&name=Mine"),
    )
    .await;
    assert_eq!(refused.status, StatusCode::BAD_REQUEST);
    assert!(
        refused.body.contains("alert danger") && refused.body.contains(r#"value="Mine""#),
        "{}",
        refused.body
    );
    let saved = signed_in(&app, "POST", "/settings/profiles/save", &cookie,
        Some("id=0&name=Mine&upgradeAllowed=on&q4.allowed=on&q4.max=&q6.allowed=on&q6.position=1&cutoff=4&minUpgradeFormatScore=1")).await;
    assert_eq!(
        saved.location.as_deref(),
        Some("/settings/profiles?notice=saved"),
        "{}",
        saved.body
    );
    let profiles = api_json(&app, "/api/v5/qualityprofile").await;
    let mine = profiles
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["name"] == "Mine")
        .unwrap()
        .clone();
    assert_eq!(
        (mine["upgradeAllowed"].clone(), mine["cutoff"].clone()),
        (json!(true), json!(4))
    );
    let allowed: Vec<i64> = mine["items"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|item| item["allowed"] == true)
        .map(|item| item["quality"]["id"].as_i64().unwrap())
        .collect();
    assert_eq!(
        allowed,
        [4, 6],
        "lowest first; Bluray-720p (6) moved to the top"
    );
    let id = mine["id"].as_i64().unwrap();
    let page = signed_in(
        &app,
        "GET",
        &format!("/settings/profiles/{id}"),
        &cookie,
        None,
    )
    .await;
    assert!(
        page.body
            .contains(r#"<option value="4" selected>HDTV-720p</option>"#),
        "{}",
        page.body
    );
    let removed = signed_in(
        &app,
        "POST",
        &format!("/settings/profiles/{id}/delete"),
        &cookie,
        Some(""),
    )
    .await;
    assert_eq!(
        removed.location.as_deref(),
        Some("/settings/profiles?notice=deleted")
    );

    // Quality titles.
    let page = signed_in(&app, "GET", "/settings/quality", &cookie, None).await;
    let definitions = api_json(&app, "/api/v5/qualitydefinition").await;
    let first = definitions[1]["id"].as_i64().unwrap();
    assert!(
        page.body.contains(&format!(r#"name="title.{first}""#)),
        "{}",
        page.body
    );
    let saved = signed_in(
        &app,
        "POST",
        "/settings/quality",
        &cookie,
        Some(&format!("title.{first}=Standard+TV")),
    )
    .await;
    assert_eq!(
        saved.location.as_deref(),
        Some("/settings/quality?notice=saved"),
        "{}",
        saved.body
    );
    let definitions = api_json(&app, "/api/v5/qualitydefinition").await;
    let changed = definitions
        .as_array()
        .unwrap()
        .iter()
        .find(|d| d["id"] == first)
        .unwrap();
    assert_eq!(changed["title"], "Standard TV");
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn custom_formats_are_built_condition_by_condition(pool: PgPool) {
    setup(&pool).await;
    let app = app(&pool, "");
    let cookie = sign_in(&app, false).await;
    let page = signed_in(&app, "GET", "/settings/customformats/new", &cookie, None).await;
    assert!(
        page.body
            .contains(r#"<option value="ReleaseTitleSpecification">"#),
        "{}",
        page.body
    );

    // Adding a condition shows the form again with it, nothing saved yet.
    let added = signed_in(&app, "POST", "/settings/customformats/save", &cookie,
        Some("id=0&name=x265&conditionCount=0&addImplementation=ReleaseTitleSpecification&intent=add")).await;
    assert_eq!(added.status, StatusCode::OK, "{}", added.body);
    assert!(
        added.body.contains(r#"name="spec.0.field.value""#),
        "{}",
        added.body
    );
    assert!(added.body.contains(r#"value="x265""#), "the name is kept");
    assert_eq!(api_json(&app, "/api/v5/customformat").await, json!([]));

    // A bad pattern is the API's to refuse.
    let refused = signed_in(&app, "POST", "/settings/customformats/save", &cookie,
        Some("id=0&name=x265&conditionCount=1&spec.0.implementation=ReleaseTitleSpecification&spec.0.name=x265&spec.0.field.value=%28unclosed&intent=save")).await;
    assert_eq!(refused.status, StatusCode::BAD_REQUEST, "{}", refused.body);
    assert!(
        refused.body.contains("alert danger") && refused.body.contains("(unclosed"),
        "{}",
        refused.body
    );

    let saved = signed_in(&app, "POST", "/settings/customformats/save", &cookie,
        Some("id=0&name=x265&conditionCount=1&spec.0.implementation=ReleaseTitleSpecification&spec.0.name=x265&spec.0.required=on&spec.0.field.value=%28x%7Ch%29%5C.%3F265&intent=save")).await;
    assert_eq!(
        saved.location.as_deref(),
        Some("/settings/customformats?notice=saved"),
        "{}",
        saved.body
    );
    let formats = api_json(&app, "/api/v5/customformat").await;
    let format = &formats[0];
    assert_eq!(format["specifications"][0]["required"], true);
    assert_eq!(
        format["specifications"][0]["fields"][0]["value"],
        r"(x|h)\.?265"
    );
    let list = signed_in(&app, "GET", "/settings/customformats", &cookie, None).await;
    assert!(list.body.contains("x265*"), "{}", list.body);

    // Edit: add a size condition, then remove the title one and save.
    let id = format["id"].as_i64().unwrap();
    let page = signed_in(
        &app,
        "GET",
        &format!("/settings/customformats/{id}"),
        &cookie,
        None,
    )
    .await;
    assert!(
        page.body.contains(r#"name="conditionCount" value="1""#),
        "{}",
        page.body
    );
    let replaced = signed_in(&app, "POST", "/settings/customformats/save", &cookie, Some(&format!(
        "id={id}&name=Small&conditionCount=2&spec.0.implementation=ReleaseTitleSpecification&spec.0.name=x265&spec.0.remove=on&spec.0.field.value=x\
         &spec.1.implementation=SizeSpecification&spec.1.name=Under+1+GB&spec.1.field.min=0&spec.1.field.max=1&intent=save"))).await;
    assert_eq!(
        replaced.location.as_deref(),
        Some("/settings/customformats?notice=saved"),
        "{}",
        replaced.body
    );
    let format = api_json(&app, &format!("/api/v5/customformat/{id}")).await;
    assert_eq!(format["name"], "Small");
    let kinds: Vec<&str> = format["specifications"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| s["implementation"].as_str().unwrap())
        .collect();
    assert_eq!(kinds, ["SizeSpecification"]);

    let removed = signed_in(
        &app,
        "POST",
        &format!("/settings/customformats/{id}/delete"),
        &cookie,
        Some(""),
    )
    .await;
    assert_eq!(
        removed.location.as_deref(),
        Some("/settings/customformats?notice=deleted")
    );
    assert_eq!(api_json(&app, "/api/v5/customformat").await, json!([]));
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn system_and_calendar_pages(pool: PgPool) {
    setup(&pool).await;
    let fake = FakeTmdb::start().await;
    serve_show(&fake);
    let tmdb = tmdb_client(&fake);
    let app = app_with_tmdb(&pool, "", Some(tmdb.clone()));
    let disk = tempfile::tempdir().unwrap();
    let root = disk.path().to_str().unwrap().to_owned();
    denkeeper_db::library::insert_root_folder(&pool, &root)
        .await
        .unwrap();
    denkeeper_db::commands::ensure_scheduled_task(&pool, "RssSync", 15)
        .await
        .unwrap();
    let cookie = sign_in(&app, false).await;

    let page = signed_in(&app, "GET", "/system/status", &cookie, None).await;
    assert_eq!(page.status, StatusCode::OK, "{}", page.body);
    assert!(
        page.body.contains("PostgreSQL 19") && page.body.contains(&root),
        "{}",
        page.body
    );
    // Health comes first; a fresh setup has no download client or indexer.
    assert!(
        page.body.contains("<h2>Health</h2>")
            && page.body.contains("No download client is available")
            && page
                .body
                .contains("https://wiki.servarr.com/sonarr/system#no-download-client-is-available"),
        "{}",
        page.body
    );
    // Every library's issues, each hidden on its own (D190).
    assert!(
        page.body
            .contains("https://wiki.servarr.com/radarr/system#no-download-client-is-available"),
        "the movies' report too"
    );
    let message = "No download client is available";
    let hidden = signed_in(
        &app,
        "POST",
        "/system/health/dismiss",
        &cookie,
        Some(&format!(
            "library=series&source=DownloadClientCheck&message={}&for=forever",
            message.replace(' ', "+")
        )),
    )
    .await;
    assert_eq!(
        hidden.location.as_deref(),
        Some("/system/status"),
        "{}",
        hidden.body
    );
    let page = signed_in(&app, "GET", "/system/status", &cookie, None).await;
    assert!(
        page.body.contains("Hidden issues (1)")
            && page.body.contains("Dismissed")
            && !page
                .body
                .contains("https://wiki.servarr.com/sonarr/system#no-download-client-is-available")
            && page
                .body
                .contains("https://wiki.servarr.com/radarr/system#no-download-client-is-available"),
        "{}",
        page.body
    );
    let refused = signed_in(
        &app,
        "POST",
        "/system/health/dismiss",
        &cookie,
        Some("library=books&source=X&message=y&for=forever"),
    )
    .await;
    assert_eq!(refused.status, StatusCode::BAD_REQUEST);
    let id = denkeeper_db::health_dismissals::health_dismissals(&pool)
        .await
        .unwrap()[0]
        .id;
    let restored = signed_in(
        &app,
        "POST",
        &format!("/system/health/{id}/restore"),
        &cookie,
        Some(""),
    )
    .await;
    assert_eq!(restored.location.as_deref(), Some("/system/status"));
    let page = signed_in(&app, "GET", "/system/status", &cookie, None).await;
    assert!(
        !page.body.contains("Hidden issues")
            && page
                .body
                .contains("https://wiki.servarr.com/sonarr/system#no-download-client-is-available"),
        "{}",
        page.body
    );

    let page = signed_in(&app, "GET", "/system/tasks", &cookie, None).await;
    assert!(
        page.body.contains("Rss Sync") && page.body.contains("15 minutes"),
        "{}",
        page.body
    );
    let run = signed_in(
        &app,
        "POST",
        "/system/tasks/run",
        &cookie,
        Some("taskName=RssSync"),
    )
    .await;
    assert_eq!(
        run.location.as_deref(),
        Some("/system/tasks?queued=RssSync"),
        "{}",
        run.body
    );
    let page = signed_in(&app, "GET", "/system/tasks?queued=RssSync", &cookie, None).await;
    assert!(
        page.body.contains("RssSync queued.") && page.body.contains(">queued</span>"),
        "{}",
        page.body
    );
    let refused = signed_in(
        &app,
        "POST",
        "/system/tasks/run",
        &cookie,
        Some("taskName=Backup"),
    )
    .await;
    assert_eq!(
        refused.status,
        StatusCode::BAD_REQUEST,
        "only scheduled tasks"
    );
    // The panic buttons (D191): pause, cancel the queued RssSync, resume.
    assert!(page.body.contains("Cancel Queued (1)"), "{}", page.body);
    let paused = signed_in(&app, "POST", "/system/tasks/pause", &cookie, Some("")).await;
    assert_eq!(
        paused.location.as_deref(),
        Some("/system/tasks?done=paused")
    );
    let page = signed_in(&app, "GET", "/system/tasks?done=paused", &cookie, None).await;
    assert!(
        page.body.contains("Tasks are paused") && page.body.contains("Resume Tasks"),
        "{}",
        page.body
    );
    let health = api_json(&app, "/api/v3/health").await;
    assert!(
        health
            .as_array()
            .unwrap()
            .iter()
            .any(|issue| issue["source"] == "TasksPausedCheck"),
        "{health}"
    );
    let cancelled = signed_in(&app, "POST", "/system/tasks/cancel", &cookie, Some("")).await;
    assert_eq!(
        cancelled.location.as_deref(),
        Some("/system/tasks?done=cancelled&count=1")
    );
    let resumed = signed_in(&app, "POST", "/system/tasks/resume", &cookie, Some("")).await;
    assert_eq!(
        resumed.location.as_deref(),
        Some("/system/tasks?done=resumed")
    );
    let page = signed_in(&app, "GET", "/system/tasks", &cookie, None).await;
    assert!(
        page.body.contains("Pause Tasks") && page.body.contains("Cancel Queued (0)"),
        "{}",
        page.body
    );

    // The calendar's week of June 10 2002 holds both episodes (June 11, 12).
    let form = format!(
        "term=possible&tmdbId={SHOW}&title=Possible+Agents&rootFolderPath={}&monitor=all&qualityProfileId=1&seriesType=standard&seasonFolder=on",
        root.replace('/', "%2F")
    );
    signed_in(&app, "POST", "/add/new", &cookie, Some(&form)).await;
    let id = i32::try_from(
        api_json(&app, "/api/v5/series").await[0]["id"]
            .as_i64()
            .unwrap(),
    )
    .unwrap();
    denkeeper_metadata::refresh_series(&pool, &tmdb, id)
        .await
        .unwrap();
    let page = signed_in(&app, "GET", "/calendar?week=2002-06-12", &cookie, None).await;
    assert_eq!(page.status, StatusCode::OK, "{}", page.body);
    for text in [
        "Monday, Jun 10",
        "Mission 1",
        "Mission 2",
        "1x02",
        r#"calendar-event missing"#,
        r#"href="/series/possible-agents""#,
    ] {
        assert!(page.body.contains(text), "{text}: {}", page.body);
    }
    assert!(
        page.body.contains("view=week&#38;date=2002-06-05"),
        "previous week link: {}",
        page.body
    );
    assert!(
        page.body.contains("Search for Missing (2)"),
        "both aired without files"
    );
    assert!(page.body.contains(r#"class="calendar-legend""#));
    assert!(
        page.set_cookie
            .iter()
            .any(|c| c.starts_with("denkeeper-calendar=week.0")),
        "the view is remembered"
    );
    let page = signed_in(
        &app,
        "GET",
        "/calendar?view=month&date=2002-06-20",
        &cookie,
        None,
    )
    .await;
    assert!(page.body.contains("June 2002") && page.body.contains(r#"calendar-event missing"#));
    assert!(page.body.contains("Series Premiere"), "1x01 is marked");
    assert!(
        page.body.contains("view=month&#38;date=2002-07-20"),
        "next month"
    );
    // D182: a date at chrono's end is ignored, not a panic.
    let far = signed_in(
        &app,
        "GET",
        "/calendar?view=month&date=%2B262142-12-31",
        &cookie,
        None,
    )
    .await;
    assert_eq!(far.status, StatusCode::OK);
    let page = signed_in(
        &app,
        "GET",
        "/calendar?view=agenda&date=2002-06-01",
        &cookie,
        None,
    )
    .await;
    assert!(page.body.contains("Tuesday, Jun 11") && !page.body.contains("Monday, Jun 10"));
    let page = signed_in(
        &app,
        "GET",
        "/calendar?view=day&date=2002-06-12",
        &cookie,
        None,
    )
    .await;
    assert!(page.body.contains("Mission 2") && !page.body.contains("Mission 1"));
    let page = signed_in(
        &app,
        "GET",
        "/calendar?view=forecast&date=2002-06-13",
        &cookie,
        None,
    )
    .await;
    assert!(
        page.body.contains("Mission 2") && !page.body.contains("Mission 1"),
        "from June 12"
    );
    let reply = signed_in(
        &app,
        "POST",
        "/calendar/search",
        &cookie,
        Some("view=week&date=2002-06-12&unmonitored=false"),
    )
    .await;
    assert_eq!(
        reply.location.as_deref(),
        Some("/calendar?view=week&date=2002-06-12&unmonitored=false&notice=searching")
    );
    let commands = api_json(&app, "/api/v5/command").await;
    let search = commands
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["name"] == "EpisodeSearch")
        .expect("queued");
    assert_eq!(search["body"]["episodeIds"].as_array().unwrap().len(), 2);
    let feed = format!(
        r#"href="/feed/v5/calendar/Sonarr.ics?apikey={}""#,
        "k".repeat(32)
    );
    assert!(
        page.body.contains(&feed),
        "the iCal feed link: {}",
        page.body
    );
    let page = signed_in(&app, "GET", "/calendar?week=2002-07-01", &cookie, None).await;
    assert!(!page.body.contains("Mission"), "nothing that week");
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn log_files_list_live_and_archived_days(pool: PgPool) {
    setup(&pool).await;
    let folder = tempfile::tempdir().unwrap();
    for day in ["2026-11-01", "2026-12-06"] {
        std::fs::write(
            folder.path().join(format!("denkeeper.{day}.txt")),
            format!("{day}T08:00:00Z  INFO denkeeper_server: started <ok>\n"),
        )
        .unwrap();
    }
    let files = LogFiles::new(folder.path().to_path_buf(), 7, 19, "zstd".to_owned());
    let report = files
        .archive_old(chrono::NaiveDate::from_ymd_opt(2026, 12, 7).unwrap())
        .await
        .unwrap();
    assert_eq!(report.archived, 1);
    let app = app_with_ui(&pool, "", None, UiState::new(pool.clone()), Some(files));

    let list = api_json(&app, "/api/v5/log/file").await;
    let names: Vec<&str> = list
        .as_array()
        .unwrap()
        .iter()
        .map(|f| f["filename"].as_str().unwrap())
        .collect();
    assert_eq!(
        names,
        ["denkeeper.2026-12-06.txt", "denkeeper.2026-11-01.txt"]
    );
    assert_eq!(
        list[1]["contentsUrl"],
        "/api/v5/log/file/denkeeper.2026-11-01.txt"
    );
    assert_eq!(list[1]["downloadUrl"], "/logfile/denkeeper.2026-11-01.txt");
    // Radarr's list: the same files, read through v3 (D169).
    let radarr = api_json(&app, "/api/v3/log/file").await;
    assert_eq!(
        radarr[1]["contentsUrl"],
        "/api/v3/log/file/denkeeper.2026-11-01.txt"
    );
    let request = Request::get("/api/v5/log/file/denkeeper.2026-11-01.txt")
        .header("X-Api-Key", "k".repeat(32))
        .body(Body::empty())
        .unwrap();
    let response = app.clone().oneshot(request).await.unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(
        response.headers()[header::CONTENT_TYPE],
        "text/plain; charset=utf-8"
    );
    let text = body::to_bytes(response.into_body(), 1 << 20).await.unwrap();
    assert_eq!(
        &text[..],
        b"2026-11-01T08:00:00Z  INFO denkeeper_server: started <ok>\n",
        "decompressed on request"
    );
    let request = Request::get("/api/v5/log/file/nope.txt")
        .header("X-Api-Key", "k".repeat(32))
        .body(Body::empty())
        .unwrap();
    assert_eq!(
        app.clone().oneshot(request).await.unwrap().status(),
        StatusCode::NOT_FOUND
    );

    let cookie = sign_in(&app, false).await;
    let page = signed_in(&app, "GET", "/system/logs/files", &cookie, None).await;
    assert!(
        page.body
            .contains(r#"href="/system/logs/files/denkeeper.2026-11-01.txt""#),
        "{}",
        page.body
    );
    let page = signed_in(
        &app,
        "GET",
        "/system/logs/files/denkeeper.2026-11-01.txt",
        &cookie,
        None,
    )
    .await;
    assert!(
        page.body.contains("started &#60;ok&#62;"),
        "escaped: {}",
        page.body
    );
    let download = signed_in(
        &app,
        "GET",
        "/logfile/denkeeper.2026-11-01.txt",
        &cookie,
        None,
    )
    .await;
    assert!(download.body.starts_with("2026-11-01T08:00:00Z"));
    let missing = signed_in(
        &app,
        "GET",
        "/system/logs/files/denkeeper.2020-01-01.txt",
        &cookie,
        None,
    )
    .await;
    assert_eq!(missing.status, StatusCode::NOT_FOUND);
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn the_import_page_queues_an_import_and_shows_its_report(pool: PgPool) {
    setup(&pool).await;
    let app = app(&pool, "");
    let cookie = sign_in(&app, false).await;

    let page = signed_in(&app, "GET", "/settings/import", &cookie, None).await;
    assert_eq!(page.status, StatusCode::OK, "{}", page.body);
    assert!(page.body.contains("Dry Run") && page.body.contains("/var/lib/sonarr/sonarr.db"));
    for option in [
        r#"<option value="sonarr" selected>Sonarr (sonarr.db)</option>"#,
        r#"<option value="radarr">Radarr (radarr.db)</option>"#,
        r#"<option value="lidarr">Lidarr (lidarr.db)</option>"#,
    ] {
        assert!(page.body.contains(option), "{option}\n{}", page.body);
    }
    let index = signed_in(&app, "GET", "/settings", &cookie, None).await;
    assert!(
        index.body.contains("/settings/import")
            && index.body.contains("a Sonarr, Radarr or Lidarr database"),
        "listed in Settings once"
    );
    assert!(!index.body.contains("/settings/movies/import"));

    let relative = signed_in(
        &app,
        "POST",
        "/settings/import",
        &cookie,
        Some("program=sonarr&path=sonarr.db&action=dryRun"),
    )
    .await;
    assert_eq!(relative.status, StatusCode::BAD_REQUEST);
    assert!(
        relative.body.contains("full path to sonarr.db"),
        "{}",
        relative.body
    );

    let queued = signed_in(
        &app,
        "POST",
        "/settings/import",
        &cookie,
        Some("program=sonarr&path=%2Fsrv%2Fsonarr%2Fsonarr.db&action=dryRun"),
    )
    .await;
    assert_eq!(queued.status, StatusCode::SEE_OTHER, "{}", queued.body);
    let location = queued.location.clone().unwrap();
    let id: i32 = location
        .strip_prefix("/settings/import?command=")
        .unwrap()
        .parse()
        .unwrap();
    let body: Value =
        sqlx::query_scalar("SELECT body FROM commands WHERE id = $1 AND name = 'ImportSonarr'")
            .bind(id)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(body["path"], "/srv/sonarr/sonarr.db");
    assert_eq!(body["dryRun"], true);

    let waiting = signed_in(&app, "GET", &location, &cookie, None).await;
    assert!(
        waiting.body.contains(r#"data-live="imports""#),
        "{}",
        waiting.body
    );
    assert!(
        waiting.body.contains("Dry run from Sonarr: queued"),
        "{}",
        waiting.body
    );
    assert!(
        waiting.body.contains(r#"value="/srv/sonarr/sonarr.db""#),
        "the path is kept"
    );

    // One that ended before its run started: why, escaped.
    sqlx::query(
        "UPDATE commands SET status = 'failed', result = 'unsuccessful',
                started_at = now(), ended_at = now(),
                exception = 'Importing from Sonarr failed: <b>' WHERE id = $1",
    )
    .bind(id)
    .execute(&pool)
    .await
    .unwrap();
    let failed = signed_in(&app, "GET", &location, &cookie, None).await;
    assert!(
        failed.body.contains("Dry run from Sonarr: failed"),
        "{}",
        failed.body
    );
    assert!(
        failed
            .body
            .contains("Importing from Sonarr failed: &#60;b&#62;"),
        "the reason is escaped: {}",
        failed.body
    );

    // An import, not a dry run.
    let import = signed_in(
        &app,
        "POST",
        "/settings/import",
        &cookie,
        Some("program=sonarr&path=%2Fsrv%2Fsonarr.db&action=import"),
    )
    .await;
    let id: i32 = import
        .location
        .unwrap()
        .rsplit('=')
        .next()
        .unwrap()
        .parse()
        .unwrap();
    let dry_run: Value = sqlx::query_scalar("SELECT body -> 'dryRun' FROM commands WHERE id = $1")
        .bind(id)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(dry_run, false);
}

/// Radarr and Lidarr databases are imported from the same page, each by
/// its own command; their old pages lead there.
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn the_import_page_queues_radarrs_and_lidarrs_commands(pool: PgPool) {
    setup(&pool).await;
    let app = app(&pool, "");
    let cookie = sign_in(&app, false).await;

    for (program, command, file, needs) in [
        ("radarr", "ImportRadarr", "radarr.db", "a TMDB key"),
        (
            "lidarr",
            "ImportLidarr",
            "lidarr.db",
            "MusicBrainz reachable from here",
        ),
    ] {
        let page = signed_in(
            &app,
            "GET",
            &format!("/settings/import?program={program}"),
            &cookie,
            None,
        )
        .await;
        assert_eq!(page.status, StatusCode::OK, "{}", page.body);
        assert!(
            page.body
                .contains(&format!(r#"<option value="{program}" selected>"#))
                && page.body.contains(&format!("/var/lib/{program}/{file}"))
                && page.body.contains(needs),
            "{}",
            page.body
        );
        let relative = signed_in(
            &app,
            "POST",
            "/settings/import",
            &cookie,
            Some(&format!("program={program}&path={file}&action=dryRun")),
        )
        .await;
        assert_eq!(relative.status, StatusCode::BAD_REQUEST);
        assert!(
            relative.body.contains(&format!("full path to {file}")),
            "{}",
            relative.body
        );
        let queued = signed_in(
            &app,
            "POST",
            "/settings/import",
            &cookie,
            Some(&format!(
                "program={program}&path=%2Fsrv%2F{program}%2F{file}&action=dryRun"
            )),
        )
        .await;
        assert_eq!(queued.status, StatusCode::SEE_OTHER, "{}", queued.body);
        let location = queued.location.clone().unwrap();
        let id: i32 = location
            .strip_prefix("/settings/import?command=")
            .unwrap()
            .parse()
            .unwrap();
        let body: Value =
            sqlx::query_scalar("SELECT body FROM commands WHERE id = $1 AND name = $2")
                .bind(id)
                .bind(command)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(body["path"], format!("/srv/{program}/{file}"));
        assert_eq!(body["dryRun"], true);
        let waiting = signed_in(&app, "GET", &location, &cookie, None).await;
        let app_name = if program == "radarr" {
            "Radarr"
        } else {
            "Lidarr"
        };
        assert!(
            waiting
                .body
                .contains(&format!("Dry run from {app_name}: queued")),
            "{}",
            waiting.body
        );
        assert!(
            waiting
                .body
                .contains(&format!(r#"<option value="{program}" selected>"#)),
            "the command's program is chosen"
        );
    }

    for (old, program) in [
        ("/settings/movies/import", "radarr"),
        ("/settings/music/import", "lidarr"),
    ] {
        let moved = signed_in(&app, "GET", &format!("{old}?command=7"), &cookie, None).await;
        assert_eq!(moved.status, StatusCode::SEE_OTHER);
        assert_eq!(
            moved.location.as_deref(),
            Some(format!("/settings/import?program={program}&command=7").as_str())
        );
    }
}

/// A run's progress (D194, 22f): the library's count and bar, what's
/// being added, the problems so far (escaped), a warning once nothing
/// has moved for a while, and Continue when nothing adds its library.
/// A finished run stops ticking and is listed among the recent ones.
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn the_import_page_shows_a_runs_progress(pool: PgPool) {
    setup(&pool).await;
    let app = app(&pool, "");
    let cookie = sign_in(&app, false).await;
    let run: i32 = sqlx::query_scalar(
        "INSERT INTO import_runs (program, dry_run, path, stage, current, report, updated_at)
         VALUES ('sonarr', false, '/srv/sonarr.db', 'library', 'Adding 4 in the background',
                 'Tags: 2 to create', now() - interval '10 minutes')
         RETURNING id",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO import_items (run_id, position, title, payload, status, outcome, updated_at)
         VALUES ($1, 0, 'First', '{}', 'done', 'First added', now() - interval '10 minutes'),
                ($1, 1, 'Second', '{}', 'failed', 'FAILED Second: TMDB <b>down</b>',
                 now() - interval '10 minutes'),
                ($1, 2, 'Third', '{\"a\": 1}', 'working', NULL, now() - interval '10 minutes'),
                ($1, 3, 'Fourth', '{\"a\": 1}', 'pending', NULL, now() - interval '10 minutes')",
    )
    .bind(run)
    .execute(&pool)
    .await
    .unwrap();
    let here = format!("/settings/import?run={run}");

    let page = signed_in(&app, "GET", &here, &cookie, None).await;
    assert_eq!(page.status, StatusCode::OK, "{}", page.body);
    for part in [
        "Import from Sonarr: Adding the library in the background",
        r#"data-live="imports" data-live-every="20""#,
        "2 of 4 series (50%)",
        r#"style="width: 50%""#,
        "1 failed so far",
        "Adding now: Third",
        "FAILED Second: TMDB &#60;b&#62;down&#60;/b&#62;",
        "Nothing has moved for 10 min",
        r#"value="continue""#,
        "Tags: 2 to create",
        "Recent imports",
    ] {
        assert!(page.body.contains(part), "{part}\n{}", page.body);
    }

    // Continue queues the library again; while it's queued, no Continue.
    let resumed = signed_in(
        &app,
        "POST",
        "/settings/import",
        &cookie,
        Some(&format!("action=continue&run={run}")),
    )
    .await;
    assert_eq!(resumed.status, StatusCode::SEE_OTHER, "{}", resumed.body);
    assert_eq!(resumed.location.as_deref(), Some(here.as_str()));
    let queued: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM commands WHERE name = 'ImportLibrary'
           AND body = jsonb_build_object('runId', $1::integer) AND status = 'queued'",
    )
    .bind(run)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(queued, 1);
    let page = signed_in(&app, "GET", &here, &cookie, None).await;
    assert!(!page.body.contains(r#"value="continue""#), "{}", page.body);

    // Moving again: no warning.
    sqlx::query("UPDATE import_items SET updated_at = now() WHERE run_id = $1 AND position = 2")
        .bind(run)
        .execute(&pool)
        .await
        .unwrap();
    let page = signed_in(&app, "GET", &here, &cookie, None).await;
    assert!(!page.body.contains("Nothing has moved"), "{}", page.body);

    // Done: still live, no longer ticking.
    sqlx::query(
        "UPDATE import_runs SET stage = 'done', current = NULL, finished_at = now() WHERE id = $1",
    )
    .bind(run)
    .execute(&pool)
    .await
    .unwrap();
    let page = signed_in(&app, "GET", &here, &cookie, None).await;
    assert!(
        page.body.contains("Import from Sonarr: Done"),
        "{}",
        page.body
    );
    assert!(page.body.contains(r#"data-live="imports""#));
    assert!(!page.body.contains("data-live-every"), "{}", page.body);
    assert!(
        page.body
            .contains(&format!(r#"href="/settings/import?run={run}""#)),
        "{}",
        page.body
    );
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn cleanup_lists_confirms_and_removes_only_what_is_listed(pool: PgPool) {
    setup(&pool).await;
    let app = app(&pool, "");
    let cookie = sign_in(&app, false).await;
    let folder = tempfile::tempdir().unwrap();
    let downloads = folder.path().join("downloads");
    std::fs::create_dir(&downloads).unwrap();
    let dir = downloads.to_string_lossy().into_owned();
    let fake = transmission_support::FakeTransmission::start().await;
    let mut settings = fake.settings();
    settings.insert("tvDirectory".to_owned(), json!(dir));
    let client = denkeeper_db::downloads::insert_download_client(
        &pool,
        denkeeper_profiles::Library::Series,
        &denkeeper_db::downloads::DownloadClientDefinition {
            name: "Transmission".to_owned(),
            implementation: "Transmission".to_owned(),
            config_contract: "TransmissionSettings".to_owned(),
            settings,
            enable: true,
            protocol: "torrent".to_owned(),
            priority: 1,
            remove_completed_downloads: true,
            remove_failed_downloads: true,
            tags: Vec::new(),
        },
        None,
    )
    .await
    .unwrap();
    let torrent = |hash: &str, name: &str| {
        json!({"hashString": hash, "name": name, "downloadDir": dir, "status": 6,
               "isFinished": true, "totalSize": 2048, "leftUntilDone": 0,
               "labels": [], "eta": -1, "addedDate": 1_700_000_000,
               "secondsSeeding": 7200, "downloadedEver": 2048, "uploadedEver": 4096})
    };
    let failed_hash = "a".repeat(40);
    let unknown_hash = "b".repeat(40);
    fake.with(|state| {
        state.torrents = vec![
            torrent(&failed_hash, "Failed.Show.S01E01"),
            torrent(&unknown_hash, "Unknown.Show.S01E01"),
        ];
    });
    std::fs::write(downloads.join("Failed.Show.S01E01"), b"x").unwrap();
    std::fs::write(downloads.join("Unknown.Show.S01E01"), b"x").unwrap();
    std::fs::write(downloads.join("stray.mkv.part"), b"1234").unwrap();
    let outside = folder.path().join("keep.mkv");
    std::fs::write(&outside, b"keep").unwrap();
    sqlx::query(
        "INSERT INTO tracked_downloads (download_client_id, download_id, protocol, title,
             output_path, total_size, remaining_size, client_status, state)
         VALUES ($1, $2, 'torrent', 'Failed.Show.S01E01', $3, 2048, 0, 'completed', 'failed')",
    )
    .bind(client)
    .bind(failed_hash.to_uppercase())
    .bind(format!("{dir}/Failed.Show.S01E01"))
    .execute(&pool)
    .await
    .unwrap();

    let page = signed_in(&app, "GET", "/activity/cleanup", &cookie, None).await;
    assert_eq!(page.status, StatusCode::OK, "{}", page.body);
    for text in [
        "Failed.Show.S01E01",
        "Never imported",
        "Unknown.Show.S01E01",
        "Not grabbed by Denkeeper",
        "stray.mkv.part",
        "Leftover in the download folder",
        "2.00",
        "2 h",
    ] {
        assert!(page.body.contains(text), "{text}: {}", page.body);
    }
    assert!(
        page.body.contains(r#"href="/activity/cleanup""#),
        "in the sidebar"
    );

    let failed_key = format!("d:{client}:{}", failed_hash.to_uppercase());
    let stray_key = format!("l:{client}:{dir}/stray.mkv.part");
    let forged_key = format!("l:{client}:{}", outside.to_string_lossy());
    let encode = |key: &str| form_urlencoded::byte_serialize(key.as_bytes()).collect::<String>();
    let picked = format!("item={}&item={}", encode(&failed_key), encode(&stray_key));
    let confirm = signed_in(
        &app,
        "POST",
        "/activity/cleanup/confirm",
        &cookie,
        Some(&picked),
    )
    .await;
    assert_eq!(confirm.status, StatusCode::OK, "{}", confirm.body);
    assert!(
        confirm.body.contains("Remove 2 item(s)?"),
        "{}",
        confirm.body
    );
    assert!(
        !confirm.body.contains("Unknown.Show.S01E01"),
        "only what was picked"
    );

    // Not confirmed: nothing happens.
    let refused = signed_in(
        &app,
        "POST",
        "/activity/cleanup/remove",
        &cookie,
        Some(&picked),
    )
    .await;
    assert_eq!(refused.status, StatusCode::BAD_REQUEST);
    assert!(fake.calls("torrent-remove").is_empty());

    // A path that isn't on the list is left alone, whatever the form says.
    let form = format!("confirm=yes&{picked}&item={}", encode(&forged_key));
    let done = signed_in(
        &app,
        "POST",
        "/activity/cleanup/remove",
        &cookie,
        Some(&form),
    )
    .await;
    assert_eq!(
        done.location.as_deref(),
        Some("/activity/cleanup?removed=2&failed=0&skipped=1"),
        "{}",
        done.body
    );
    let removes = fake.calls("torrent-remove");
    assert_eq!(removes.len(), 1, "{removes:?}");
    assert_eq!(removes[0]["delete-local-data"], true, "{removes:?}");
    assert!(!downloads.join("stray.mkv.part").exists());
    assert!(outside.exists(), "not on the list");
    assert!(downloads.join("Unknown.Show.S01E01").exists(), "not picked");

    let after = signed_in(
        &app,
        "GET",
        "/activity/cleanup?removed=2&failed=0&skipped=1",
        &cookie,
        None,
    )
    .await;
    assert!(
        after
            .body
            .contains("2 item(s) removed. 1 were no longer on the list and were left alone."),
        "{}",
        after.body
    );
}

/// A movie copy of a client (D130) lists its own category, `movieCategory`,
/// on the cleanup list: not the shows' default category, nor another's.
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn cleanup_lists_a_movie_copy_by_its_own_category(pool: PgPool) {
    setup(&pool).await;
    let app = app(&pool, "");
    let cookie = sign_in(&app, false).await;
    let fake = transmission_support::FakeTransmission::start().await;
    let mut settings = fake.settings();
    settings.remove("tvCategory");
    settings.insert("movieCategory".to_owned(), json!("radarr"));
    denkeeper_db::downloads::insert_download_client(
        &pool,
        denkeeper_profiles::Library::Movies,
        &denkeeper_db::downloads::DownloadClientDefinition {
            name: "Transmission".to_owned(),
            implementation: "Transmission".to_owned(),
            config_contract: "TransmissionSettings".to_owned(),
            settings,
            enable: true,
            protocol: "torrent".to_owned(),
            priority: 1,
            remove_completed_downloads: true,
            remove_failed_downloads: true,
            tags: Vec::new(),
        },
        None,
    )
    .await
    .unwrap();
    let torrent = |hash: &str, name: &str, label: &str| {
        json!({"hashString": hash, "name": name, "downloadDir": "/downloads", "status": 6,
               "isFinished": true, "totalSize": 2048, "leftUntilDone": 0,
               "labels": [label], "eta": -1, "addedDate": 1_700_000_000,
               "secondsSeeding": 60, "downloadedEver": 2048, "uploadedEver": 0})
    };
    fake.with(|state| {
        state.torrents = vec![
            torrent(&"a".repeat(40), "Some.Movie.2020.1080p", "radarr"),
            torrent(&"b".repeat(40), "Some.Show.S01E01.1080p", "tv-sonarr"),
            torrent(&"c".repeat(40), "Someone.Elses.Download", "other"),
        ];
    });

    let page = signed_in(&app, "GET", "/activity/cleanup", &cookie, None).await;
    assert_eq!(page.status, StatusCode::OK, "{}", page.body);
    assert!(
        page.body.contains("Some.Movie.2020.1080p")
            && page.body.contains("Not grabbed by Denkeeper"),
        "the movie category's stranger is listed: {}",
        page.body
    );
    for other in ["Some.Show.S01E01.1080p", "Someone.Elses.Download"] {
        assert!(
            !page.body.contains(other),
            "{other} is in another category: {}",
            page.body
        );
    }
}

/// Downloads imported as a movie's extra version (D186) are the
/// version's while its file is: Cleanup offers neither the one linked to
/// the version's file nor one hardlinked to it (imported before the
/// link was kept); once the version's file is gone, both are superseded.
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn cleanup_keeps_downloads_imported_as_a_version(pool: PgPool) {
    setup(&pool).await;
    let app = app(&pool, "");
    let cookie = sign_in(&app, false).await;
    let folder = tempfile::tempdir().unwrap();
    let downloads = folder.path().join("downloads");
    let movie_folder = folder.path().join("movies/Possible Heist (2021)");
    std::fs::create_dir_all(&downloads).unwrap();
    std::fs::create_dir_all(&movie_folder).unwrap();
    let dir = downloads.to_string_lossy().into_owned();
    let fake = transmission_support::FakeTransmission::start().await;
    let mut settings = fake.settings();
    settings.remove("tvCategory");
    settings.insert("movieCategory".to_owned(), json!("radarr"));
    let client = denkeeper_db::downloads::insert_download_client(
        &pool,
        denkeeper_profiles::Library::Movies,
        &denkeeper_db::downloads::DownloadClientDefinition {
            name: "Transmission".to_owned(),
            implementation: "Transmission".to_owned(),
            config_contract: "TransmissionSettings".to_owned(),
            settings,
            enable: true,
            protocol: "torrent".to_owned(),
            priority: 1,
            remove_completed_downloads: true,
            remove_failed_downloads: true,
            tags: Vec::new(),
        },
        None,
    )
    .await
    .unwrap();
    let movie: i32 = sqlx::query_scalar(
        "INSERT INTO movies (tmdb_id, title, sort_title, clean_title, title_slug, path,
                             quality_profile_id)
         VALUES (603, 'Possible Heist', 'possible heist', 'possibleheist', 'possible-heist-603',
                 $1, (SELECT min(id) FROM movie_quality_profiles))
         RETURNING id",
    )
    .bind(movie_folder.to_string_lossy().into_owned())
    .fetch_one(&pool)
    .await
    .unwrap();
    let version: i32 = sqlx::query_scalar(
        "INSERT INTO movie_versions (movie_id, name, quality_profile_id)
         VALUES ($1, '2160p', (SELECT min(id) FROM movie_quality_profiles)) RETURNING id",
    )
    .bind(movie)
    .fetch_one(&pool)
    .await
    .unwrap();
    let relative = "Possible Heist (2021) - 2160p.mkv";
    let library_file = movie_folder.join(relative);
    std::fs::write(&library_file, vec![1_u8; 2048]).unwrap();
    let mut connection = pool.acquire().await.unwrap();
    let version_file = denkeeper_db::movies::insert_movie_version_file(
        &mut connection,
        version,
        &denkeeper_db::movies::NewMovieFile {
            movie_id: movie,
            relative_path: relative.to_owned(),
            size: 2048,
            scene_name: None,
            release_group: None,
            edition: None,
            original_file_path: None,
            indexer_flags: 0,
            indexer: None,
            quality_id: 19,
            revision_version: 1,
            revision_real: 0,
            revision_is_repack: false,
            languages: vec![1],
        },
    )
    .await
    .unwrap();
    drop(connection);

    // A copy linked to the version's file, and a hardlink of it whose
    // row names no file.
    let copied = "Possible.Heist.2021.2160p.WEB-DL-GRP.mkv";
    let linked = "Possible.Heist.2021.2160p.UHD.BluRay-GRP.mkv";
    std::fs::write(downloads.join(copied), vec![2_u8; 2048]).unwrap();
    std::fs::hard_link(&library_file, downloads.join(linked)).unwrap();
    let torrent = |hash: &str, name: &str| {
        json!({"hashString": hash, "name": name, "downloadDir": dir, "status": 6,
               "isFinished": true, "totalSize": 2048, "leftUntilDone": 0,
               "labels": ["radarr"], "eta": -1, "addedDate": 1_700_000_000,
               "secondsSeeding": 7200, "downloadedEver": 2048, "uploadedEver": 4096})
    };
    let (copied_hash, linked_hash) = ("c".repeat(40), "d".repeat(40));
    fake.with(|state| {
        state.torrents = vec![torrent(&copied_hash, copied), torrent(&linked_hash, linked)];
    });
    for (hash, name, file) in [
        (&copied_hash, copied, Some(version_file)),
        (&linked_hash, linked, None),
    ] {
        let tracked: i32 = sqlx::query_scalar(
            "INSERT INTO tracked_downloads (download_client_id, download_id, protocol, title,
                 output_path, total_size, remaining_size, client_status, state, movie_id)
             VALUES ($1, $2, 'torrent', $3, $4, 2048, 0, 'completed', 'imported', $5)
             RETURNING id",
        )
        .bind(client)
        .bind(hash.to_uppercase())
        .bind(name)
        .bind(format!("{dir}/{name}"))
        .bind(movie)
        .fetch_one(&pool)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO tracked_download_versions (tracked_download_id, version_id)
             VALUES ($1, $2)",
        )
        .bind(tracked)
        .bind(version)
        .execute(&pool)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO download_files (tracked_download_id, relative_path, size, state,
                                         movie_version_file_id)
             VALUES ($1, '', 2048, 'imported', $2)",
        )
        .bind(tracked)
        .bind(file)
        .execute(&pool)
        .await
        .unwrap();
    }

    let page = signed_in(&app, "GET", "/activity/cleanup", &cookie, None).await;
    assert_eq!(page.status, StatusCode::OK, "{}", page.body);
    for name in [copied, linked] {
        assert!(
            !page.body.contains(name),
            "{name} is the version's: {}",
            page.body
        );
    }

    // The version's file deleted: both downloads are superseded.
    std::fs::remove_file(&library_file).unwrap();
    sqlx::query("DELETE FROM movie_version_files WHERE id = $1")
        .bind(version_file)
        .execute(&pool)
        .await
        .unwrap();
    let page = signed_in(&app, "GET", "/activity/cleanup", &cookie, None).await;
    for name in [copied, linked, "Superseded by an upgrade"] {
        assert!(page.body.contains(name), "{name}: {}", page.body);
    }
}

/// A client copy without its own category lists every download in the
/// client: Cleanup offers what Denkeeper tracked, never a stranger.
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn cleanup_offers_no_stranger_from_a_client_without_a_category(pool: PgPool) {
    setup(&pool).await;
    let app = app(&pool, "");
    let cookie = sign_in(&app, false).await;
    let fake = transmission_support::FakeTransmission::start().await;
    let client = denkeeper_db::downloads::insert_download_client(
        &pool,
        denkeeper_profiles::Library::Series,
        &denkeeper_db::downloads::DownloadClientDefinition {
            name: "Transmission".to_owned(),
            implementation: "Transmission".to_owned(),
            config_contract: "TransmissionSettings".to_owned(),
            settings: fake.settings(),
            enable: true,
            protocol: "torrent".to_owned(),
            priority: 1,
            remove_completed_downloads: true,
            remove_failed_downloads: true,
            tags: Vec::new(),
        },
        None,
    )
    .await
    .unwrap();
    let torrent = |hash: &str, name: &str| {
        json!({"hashString": hash, "name": name, "downloadDir": "/downloads", "status": 6,
               "isFinished": true, "totalSize": 2048, "leftUntilDone": 0,
               "labels": [], "eta": -1, "addedDate": 1_700_000_000,
               "secondsSeeding": 60, "downloadedEver": 2048, "uploadedEver": 0})
    };
    let failed_hash = "a".repeat(40);
    fake.with(|state| {
        state.torrents = vec![
            torrent(&failed_hash, "Failed.Show.S01E01"),
            torrent(&"b".repeat(40), "Someone.Elses.Download"),
        ];
    });
    sqlx::query(
        "INSERT INTO tracked_downloads (download_client_id, download_id, protocol, title,
             output_path, total_size, remaining_size, client_status, state)
         VALUES ($1, $2, 'torrent', 'Failed.Show.S01E01', '/downloads/Failed.Show.S01E01',
             2048, 0, 'completed', 'failed')",
    )
    .bind(client)
    .bind(failed_hash.to_uppercase())
    .execute(&pool)
    .await
    .unwrap();

    let page = signed_in(&app, "GET", "/activity/cleanup", &cookie, None).await;
    assert_eq!(page.status, StatusCode::OK, "{}", page.body);
    assert!(
        page.body.contains("Failed.Show.S01E01") && page.body.contains("Never imported"),
        "what Denkeeper tracked is still offered: {}",
        page.body
    );
    assert!(
        !page.body.contains("Someone.Elses.Download")
            && !page.body.contains("Not grabbed by Denkeeper"),
        "no stranger without a category: {}",
        page.body
    );
}

/// A long cleanup list (D197): pages of 50 in a stable order, the
/// reason filter with counts, a page picked at once, and Clean All taking
/// every item the filter shows, past the first page, to the confirmation,
/// which names each one for the removal.
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn a_long_cleanup_list_pages_filters_and_cleans_all(pool: PgPool) {
    setup(&pool).await;
    let app = app(&pool, "");
    let cookie = sign_in(&app, false).await;
    let folder = tempfile::tempdir().unwrap();
    let downloads = folder.path().join("downloads");
    std::fs::create_dir(&downloads).unwrap();
    let dir = downloads.to_string_lossy().into_owned();
    let fake = transmission_support::FakeTransmission::start().await;
    let mut settings = fake.settings();
    settings.insert("tvDirectory".to_owned(), json!(dir));
    let client = denkeeper_db::downloads::insert_download_client(
        &pool,
        denkeeper_profiles::Library::Series,
        &denkeeper_db::downloads::DownloadClientDefinition {
            name: "Transmission".to_owned(),
            implementation: "Transmission".to_owned(),
            config_contract: "TransmissionSettings".to_owned(),
            settings,
            enable: true,
            protocol: "torrent".to_owned(),
            priority: 1,
            remove_completed_downloads: true,
            remove_failed_downloads: true,
            tags: Vec::new(),
        },
        None,
    )
    .await
    .unwrap();
    let unknown_hash = "c".repeat(40);
    fake.with(|state| {
        state.torrents = vec![json!({
            "hashString": unknown_hash, "name": "Unknown.Show.S01E01", "downloadDir": dir,
            "status": 6, "isFinished": true, "totalSize": 2048, "leftUntilDone": 0,
            "labels": [], "eta": -1, "addedDate": 1_700_000_000, "secondsSeeding": 60,
            "downloadedEver": 2048, "uploadedEver": 0})];
    });
    std::fs::write(downloads.join("Unknown.Show.S01E01"), b"x").unwrap();
    for number in 0..60 {
        std::fs::write(downloads.join(format!("stray-{number:02}.part")), b"1234").unwrap();
    }

    let first = signed_in(&app, "GET", "/activity/cleanup", &cookie, None).await;
    assert_eq!(first.status, StatusCode::OK, "{}", first.body);
    let boxes = |body: &str| body.matches(r#"type="checkbox" name="item""#).count();
    assert_eq!(boxes(&first.body), 50, "a page holds 50");
    assert!(first.body.contains("Page 1 of 2"), "{}", first.body);
    assert!(
        first.body.contains(r#"href="/activity/cleanup?page=2""#),
        "{}",
        first.body
    );
    for text in [
        r#"<span class="count">61</span>"#,
        "<strong>All (61)</strong>",
        r#"href="/activity/cleanup?reason=leftover">Leftover in the download folder (60)</a>"#,
        r#"href="/activity/cleanup?reason=unknown">Not grabbed by Denkeeper (1)</a>"#,
        "Clean All 61",
        r#"href="/activity/cleanup?pick=page">Pick All on This Page</a>"#,
    ] {
        assert!(first.body.contains(text), "{text}\n{}", first.body);
    }
    assert!(!first.body.contains(" checked"), "nothing picked yet");
    // Leftovers rank after downloads not grabbed: page 1 opens with the
    // unknown download, page 2 holds the last eleven strays.
    assert!(first.body.contains("Unknown.Show.S01E01"), "{}", first.body);
    let second = signed_in(&app, "GET", "/activity/cleanup?page=2", &cookie, None).await;
    assert_eq!(boxes(&second.body), 11, "{}", second.body);
    assert!(second.body.contains("stray-59.part") && !second.body.contains("stray-48.part"));
    let beyond = signed_in(&app, "GET", "/activity/cleanup?page=9", &cookie, None).await;
    assert!(
        beyond.body.contains("Page 2 of 2"),
        "a page past the end shows the last"
    );

    let picked = signed_in(
        &app,
        "GET",
        "/activity/cleanup?page=2&pick=page",
        &cookie,
        None,
    )
    .await;
    assert_eq!(
        picked.body.matches(" checked").count(),
        11,
        "{}",
        picked.body
    );
    assert!(
        picked
            .body
            .contains(r#"href="/activity/cleanup?page=2">Unpick This Page</a>"#),
        "{}",
        picked.body
    );

    let leftovers = signed_in(
        &app,
        "GET",
        "/activity/cleanup?reason=leftover",
        &cookie,
        None,
    )
    .await;
    assert!(
        leftovers.body.contains(r#"<span class="count">60</span>"#)
            && leftovers.body.contains(r#"name="reason" value="leftover""#)
            && leftovers
                .body
                .contains(r#"href="/activity/cleanup?reason=leftover&#38;page=2""#)
            && !leftovers.body.contains("Unknown.Show.S01E01"),
        "{}",
        leftovers.body
    );

    // Clean All for the leftovers: every one of them, none of the rest.
    let confirm = signed_in(
        &app,
        "POST",
        "/activity/cleanup/confirm",
        &cookie,
        Some("all=yes&reason=leftover"),
    )
    .await;
    assert_eq!(confirm.status, StatusCode::OK, "{}", confirm.body);
    assert!(
        confirm.body.contains("Remove 60 item(s)?"),
        "{}",
        confirm.body
    );
    assert_eq!(
        confirm.body.matches(r#"type="hidden" name="item""#).count(),
        60,
        "the removal names each"
    );
    assert!(
        !confirm.body.contains("Unknown.Show.S01E01"),
        "not a leftover"
    );
    assert!(
        fake.calls("torrent-remove").is_empty() && downloads.join("stray-00.part").exists(),
        "nothing goes before the removal is confirmed"
    );
    let form: String = std::iter::once("confirm=yes".to_owned())
        .chain((0..60).map(|number| {
            let key = format!("l:{client}:{dir}/stray-{number:02}.part");
            format!(
                "item={}",
                form_urlencoded::byte_serialize(key.as_bytes()).collect::<String>()
            )
        }))
        .collect::<Vec<_>>()
        .join("&");
    let done = signed_in(
        &app,
        "POST",
        "/activity/cleanup/remove",
        &cookie,
        Some(&form),
    )
    .await;
    assert_eq!(
        done.location.as_deref(),
        Some("/activity/cleanup?removed=60&failed=0&skipped=0"),
        "{}",
        done.body
    );
    assert!(
        !downloads.join("stray-59.part").exists(),
        "the second page's went too"
    );
    assert!(
        downloads.join("Unknown.Show.S01E01").exists(),
        "outside the filter"
    );
    assert!(
        fake.calls("torrent-remove").is_empty(),
        "no download was removed"
    );

    // Clean All over every reason takes what's left.
    let all = signed_in(
        &app,
        "POST",
        "/activity/cleanup/confirm",
        &cookie,
        Some("all=yes&reason="),
    )
    .await;
    assert!(all.body.contains("Remove 1 item(s)?"), "{}", all.body);
}

/// Music > Library Import's leftovers (D198) on the cleanup list: under
/// their own reason and the music library, a row whose file is gone
/// dropped, Clean All taking them to the confirmation, and the removal
/// deleting the files, their rows and the folders they emptied.
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn library_import_leftovers_are_listed_and_removed(pool: PgPool) {
    setup(&pool).await;
    let app = app(&pool, "");
    let cookie = sign_in(&app, false).await;
    let disk = tempfile::tempdir().unwrap();
    let root = disk.path().join("music");
    let copy = root.join("First").join("Opus");
    std::fs::create_dir_all(&copy).unwrap();
    let quality = denkeeper_db::music::music_quality_profiles(&pool)
        .await
        .unwrap()[0]
        .id;
    let metadata = denkeeper_db::music::music_metadata_profiles(&pool)
        .await
        .unwrap()[0]
        .id;
    denkeeper_db::music::insert_music_root_folder(
        &pool,
        &root.to_string_lossy(),
        &denkeeper_db::music::MusicRootFolderSettings {
            name: "Music".to_owned(),
            default_metadata_profile_id: metadata,
            default_quality_profile_id: quality,
            default_monitor_option: "all".to_owned(),
            default_new_item_monitor_option: "all".to_owned(),
            default_tags: Vec::new(),
        },
    )
    .await
    .unwrap();
    // The album whose library files they copy: two tracks, each with one.
    let artist_path = root.join("Made Up Band");
    let album_id: i32 = sqlx::query_scalar(
        "WITH m AS (INSERT INTO artist_metadata (foreign_artist_id, name, sort_name)
                    VALUES ('cleanup-artist', 'Made Up Band', 'Made Up Band') RETURNING id),
              a AS (INSERT INTO artists (artist_metadata_id, clean_name, sort_name, path,
                                         quality_profile_id, metadata_profile_id)
                    SELECT m.id, 'madeupband', 'Made Up Band', $1, $2, $3 FROM m)
         INSERT INTO albums (artist_metadata_id, foreign_album_id, title, clean_title, album_type)
         SELECT m.id, 'cleanup-album', 'First', 'first', 'Album' FROM m
         RETURNING id",
    )
    .bind(artist_path.to_string_lossy().into_owned())
    .bind(quality)
    .bind(metadata)
    .fetch_one(&pool)
    .await
    .unwrap();
    sqlx::query(
        "WITH r AS (INSERT INTO album_releases (album_id, foreign_release_id, title, status,
                                                track_count, monitored)
                    VALUES ($1, 'cleanup-release', 'First', 'Official', 2, true) RETURNING id)
         INSERT INTO tracks (album_release_id, foreign_track_id, foreign_recording_id,
                             artist_metadata_id, track_number, absolute_track_number, title,
                             medium_number)
         SELECT r.id, 'cleanup-t' || n, 'cleanup-r' || n,
                (SELECT artist_metadata_id FROM albums WHERE id = $1), n::text, n, 'Song ' || n, 1
         FROM r, generate_series(1, 2) n",
    )
    .bind(album_id)
    .execute(&pool)
    .await
    .unwrap();
    let track_ids: Vec<i32> =
        sqlx::query_scalar("SELECT id FROM tracks ORDER BY absolute_track_number")
            .fetch_all(&pool)
            .await
            .unwrap();
    for (at, track_id) in track_ids.iter().enumerate() {
        sqlx::query(
            "WITH f AS (INSERT INTO track_files (album_id, path, size, modified, quality_id)
                        VALUES ($1, $2, 4, now(),
                                (SELECT min(quality) FROM music_quality_definitions))
                        RETURNING id)
             UPDATE tracks SET track_file_id = (SELECT id FROM f) WHERE id = $3",
        )
        .bind(album_id)
        .bind(
            artist_path
                .join("First")
                .join(format!("0{}.flac", at + 1))
                .to_string_lossy()
                .into_owned(),
        )
        .bind(*track_id)
        .execute(&pool)
        .await
        .unwrap();
    }
    let mut leftovers = Vec::new();
    for name in ["01.opus", "02.opus"] {
        let path = copy.join(name);
        std::fs::write(&path, b"1234").unwrap();
        leftovers.push(path);
    }
    std::fs::write(copy.join("Thumbs.db"), b"x").unwrap();
    leftovers.push(root.join("Gone").join("03.opus"));
    let rows: Vec<denkeeper_db::music::NewMusicLeftover> = leftovers
        .iter()
        .zip([track_ids[0], track_ids[1], track_ids[0]])
        .map(|(path, track_id)| denkeeper_db::music::NewMusicLeftover {
            path: path.to_string_lossy().into_owned(),
            size: 4,
            album_id: Some(album_id),
            track_id,
            reason: "A better copy is in the library".to_owned(),
        })
        .collect();
    denkeeper_db::music::add_music_leftovers(&pool, &rows)
        .await
        .unwrap();

    let page = signed_in(&app, "GET", "/activity/cleanup", &cookie, None).await;
    assert_eq!(page.status, StatusCode::OK, "{}", page.body);
    for text in [
        // One reason only: the filter isn't shown (D197).
        r#"<span class="count">2</span>"#,
        "<td>A better copy is in the library</td>",
        "Music library",
        "01.opus",
        "02.opus",
    ] {
        assert!(page.body.contains(text), "{text}\n{}", page.body);
    }
    assert!(!page.body.contains("03.opus"), "its file is gone");
    let ids: Vec<i64> = sqlx::query_scalar("SELECT id FROM music_library_leftovers ORDER BY path")
        .fetch_all(&pool)
        .await
        .unwrap();
    assert_eq!(ids.len(), 2, "the gone file's row is dropped");

    let confirm = signed_in(
        &app,
        "POST",
        "/activity/cleanup/confirm",
        &cookie,
        Some("all=yes&reason=betterCopy"),
    )
    .await;
    assert!(
        confirm.body.contains("Remove 2 item(s)?"),
        "{}",
        confirm.body
    );
    for id in &ids {
        assert!(
            confirm
                .body
                .contains(&format!(r#"type="hidden" name="item" value="m:{id}""#)),
            "{}",
            confirm.body
        );
    }
    assert!(
        leftovers[0].exists(),
        "nothing goes before the removal is confirmed"
    );
    let form = format!("confirm=yes&item=m%3A{}&item=m%3A{}", ids[0], ids[1]);
    let done = signed_in(
        &app,
        "POST",
        "/activity/cleanup/remove",
        &cookie,
        Some(&form),
    )
    .await;
    assert_eq!(
        done.location.as_deref(),
        Some("/activity/cleanup?removed=2&failed=0&skipped=0"),
        "{}",
        done.body
    );
    assert!(
        !leftovers[0].exists() && !leftovers[1].exists(),
        "the files are deleted"
    );
    let left: i64 = sqlx::query_scalar("SELECT count(*) FROM music_library_leftovers")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(left, 0, "and their rows");
    assert!(
        !root.join("First").exists(),
        "the folders they emptied go, a thumbnail cache with them"
    );
    assert!(root.is_dir(), "the root folder stays");
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn connections_are_added_through_the_connect_page(pool: PgPool) {
    setup(&pool).await;
    let app = app(&pool, "");
    let cookie = sign_in(&app, false).await;
    let receiver = receiver_support::FakeReceiver::start().await;

    let page = signed_in(&app, "GET", "/settings/connect", &cookie, None).await;
    assert_eq!(page.status, StatusCode::OK, "{}", page.body);
    assert!(page.body.contains("Add Connection") && page.body.contains("Webhook"));
    assert!(
        page.body.contains(r#"href="/settings/connect""#),
        "in the sidebar"
    );

    let form = signed_in(
        &app,
        "GET",
        "/settings/connect/new?implementation=Webhook",
        &cookie,
        None,
    )
    .await;
    assert!(
        form.body.contains("On Grab")
            && form.body.contains("Include Health Warnings")
            && form.body.contains(r#"<textarea name="field.headers""#)
            && !form.body.contains(r#"name="priority""#),
        "{}",
        form.body
    );

    let url = form_urlencoded::byte_serialize(receiver.url("/hook").as_bytes()).collect::<String>();
    let posted = format!(
        "id=0&implementation=Webhook&intent=save&name=Hook&onGrab=on&onHealthIssue=on\
         &field.url={url}&field.method=2&field.username=&field.password=secret\
         &field.headers=X-Token%3A+abc"
    );
    let saved = signed_in(
        &app,
        "POST",
        "/settings/connect/save",
        &cookie,
        Some(&posted),
    )
    .await;
    assert_eq!(
        saved.location.as_deref(),
        Some("/settings/connect?notice=saved"),
        "{}",
        saved.body
    );
    let received = receiver.received();
    assert_eq!(received.len(), 1, "saving sends the test");
    assert_eq!(received[0].method, "PUT");
    assert_eq!(received[0].headers["x-token"], "abc");

    let listed = api_json(&app, "/api/v5/connection").await;
    let hook = &listed[0];
    assert_eq!(
        (hook["onGrab"].clone(), hook["onDownload"].clone()),
        (json!(true), json!(false))
    );
    assert_eq!(hook["onHealthIssue"], true);
    let page = signed_in(&app, "GET", "/settings/connect", &cookie, None).await;
    assert!(
        page.body.contains("On Grab") && page.body.contains(">Hook<"),
        "{}",
        page.body
    );
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn a_connection_is_kept_for_both_libraries_from_one_form(pool: PgPool) {
    setup(&pool).await;
    let app = app(&pool, "");
    let cookie = sign_in(&app, false).await;
    let receiver = receiver_support::FakeReceiver::start().await;
    let url = form_urlencoded::byte_serialize(receiver.url("/hook").as_bytes()).collect::<String>();
    let form = |id: i64, other: bool| {
        format!(
            "id={id}&implementation=Webhook&library=series&intent=save&name=Hook&onGrab=on\
             &field.url={url}&field.method=1&field.username=&field.password=secret\
             &field.headers={}",
            if other { "&copy.movies=on" } else { "" }
        )
    };

    // Ticking Movies adds the movies' copy, linked, with the secret as stored.
    let saved = signed_in(
        &app,
        "POST",
        "/settings/connect/save",
        &cookie,
        Some(&form(0, true)),
    )
    .await;
    assert_eq!(
        saved.location.as_deref(),
        Some("/settings/connect?notice=saved"),
        "{}",
        saved.body
    );
    let shows = api_json(&app, "/api/v5/connection").await;
    let movies = api_json(&app, "/api/v3/notification").await;
    assert_eq!(
        (shows[0]["name"].clone(), movies[0]["name"].clone()),
        (json!("Hook"), json!("Hook"))
    );
    assert_eq!(movies[0]["onGrab"], true);
    let (show_id, movie_id) = (
        shows[0]["id"].as_i64().unwrap(),
        movies[0]["id"].as_i64().unwrap(),
    );
    let stored = denkeeper_db::connections::connection(
        &pool,
        denkeeper_profiles::Library::Movies,
        i32::try_from(movie_id).unwrap(),
    )
    .await
    .unwrap()
    .unwrap();
    assert_eq!(stored.definition.settings["password"], "secret");

    // Listed once, with both libraries; each copy's form links the other.
    let page = signed_in(&app, "GET", "/settings/connect", &cookie, None).await;
    assert_eq!(page.body.matches(">Hook<").count(), 1, "{}", page.body);
    assert!(
        page.body.contains(r#"<span class="badge">Movies</span>"#),
        "{}",
        page.body
    );
    let movie_form = signed_in(
        &app,
        "GET",
        &format!("/settings/connect/{movie_id}"),
        &cookie,
        None,
    )
    .await;
    assert!(
        movie_form.body.contains("On Movie Added")
            && movie_form
                .body
                .contains(&format!(r#"href="/settings/connect/{show_id}""#))
            && movie_form.body.contains(r#"value="movies""#),
        "{}",
        movie_form.body
    );

    // Unticking removes the movies' copy; deleting the entry removes both.
    let saved = signed_in(
        &app,
        "POST",
        "/settings/connect/save",
        &cookie,
        Some(&form(show_id, false)),
    )
    .await;
    assert_eq!(
        saved.location.as_deref(),
        Some("/settings/connect?notice=saved"),
        "{}",
        saved.body
    );
    assert_eq!(api_json(&app, "/api/v3/notification").await, json!([]));
    signed_in(
        &app,
        "POST",
        "/settings/connect/save",
        &cookie,
        Some(&form(show_id, true)),
    )
    .await;
    assert_eq!(
        api_json(&app, "/api/v3/notification")
            .await
            .as_array()
            .unwrap()
            .len(),
        1
    );
    let deleted = signed_in(
        &app,
        "POST",
        &format!("/settings/connect/{show_id}/delete"),
        &cookie,
        Some(""),
    )
    .await;
    assert_eq!(
        deleted.location.as_deref(),
        Some("/settings/connect?notice=deleted"),
        "{} {}",
        deleted.status,
        deleted.body
    );
    assert_eq!(api_json(&app, "/api/v5/connection").await, json!([]));
    assert_eq!(api_json(&app, "/api/v3/notification").await, json!([]));
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn an_indexer_is_kept_for_all_three_libraries_from_one_form(pool: PgPool) {
    setup(&pool).await;
    let app = app(&pool, "");
    let cookie = sign_in(&app, false).await;
    // No switch is on, so saving doesn't test it.
    let form = |id: i64, library: &str, copies: &[&str]| {
        let mut body = format!(
            "id={id}&implementation=Torznab&library={library}&intent=save&name=Tracker\
             &priority=25&downloadClientId=0&field.baseUrl=http%3A%2F%2F127.0.0.1%3A1%2F7%2F\
             &field.apiPath=%2Fapi&field.apiKey=secret&field.categories=3000%2C+3010"
        );
        for copy in copies {
            body.push_str(&format!("&copy.{copy}=on"));
        }
        body
    };

    // Saved for the music with both other boxes ticked: three copies,
    // linked, each with its library's categories.
    let saved = signed_in(
        &app,
        "POST",
        "/settings/indexers/save",
        &cookie,
        Some(&form(0, "music", &["series", "movies"])),
    )
    .await;
    assert_eq!(
        saved.location.as_deref(),
        Some("/settings/indexers?notice=saved"),
        "{}",
        saved.body
    );
    let music = api_json(&app, "/api/v1/indexer").await;
    let shows = api_json(&app, "/api/v5/indexer").await;
    let movies = api_json(&app, "/api/v3/indexer").await;
    let categories = |resource: &Value| {
        resource["fields"]
            .as_array()
            .unwrap()
            .iter()
            .find(|field| field["name"] == "categories")
            .unwrap()["value"]
            .clone()
    };
    assert_eq!(categories(&music[0]), json!([3000, 3010]));
    assert_eq!(categories(&shows[0]), json!([5030, 5040]));
    assert_eq!(categories(&movies[0])[0], 2000);
    let music_id = music[0]["id"].as_i64().unwrap();
    let show_id = shows[0]["id"].as_i64().unwrap();
    let stored = denkeeper_db::indexers::indexer(
        &pool,
        denkeeper_profiles::Library::Series,
        i32::try_from(show_id).unwrap(),
    )
    .await
    .unwrap()
    .unwrap();
    assert_eq!(stored.definition.settings["apiKey"], "secret");

    // A bare add link, with no implementation, goes back to the list.
    let bare = signed_in(&app, "GET", "/settings/indexers/new", &cookie, None).await;
    assert_eq!(bare.location.as_deref(), Some("/settings/indexers"));
    // Listed once with three libraries; Add offers each library; the
    // music copy's form ticks and links the other two.
    let page = signed_in(&app, "GET", "/settings/indexers", &cookie, None).await;
    assert_eq!(page.body.matches(">Tracker<").count(), 1, "{}", page.body);
    assert!(
        page.body.contains(r#"<span class="badge">Music</span>"#)
            && page.body.contains("library=music\">Music</a>"),
        "{}",
        page.body
    );
    let music_form = signed_in(
        &app,
        "GET",
        &format!("/settings/indexers/{music_id}"),
        &cookie,
        None,
    )
    .await;
    assert!(
        music_form
            .body
            .contains(r#"name="copy.series" value="on" checked"#)
            && music_form
                .body
                .contains(r#"name="copy.movies" value="on" checked"#)
            && music_form
                .body
                .contains(&format!(r#"href="/settings/indexers/{show_id}""#))
            && music_form.body.contains("Early Download Limit"),
        "{}",
        music_form.body
    );

    // Unticking Movies on the music's form removes only the movies' copy.
    let saved = signed_in(
        &app,
        "POST",
        "/settings/indexers/save",
        &cookie,
        Some(&form(music_id, "music", &["series"])),
    )
    .await;
    assert_eq!(
        saved.location.as_deref(),
        Some("/settings/indexers?notice=saved"),
        "{}",
        saved.body
    );
    assert_eq!(api_json(&app, "/api/v3/indexer").await, json!([]));
    assert_eq!(
        api_json(&app, "/api/v5/indexer")
            .await
            .as_array()
            .unwrap()
            .len(),
        1
    );

    // Deleting the entry removes every copy.
    let deleted = signed_in(
        &app,
        "POST",
        &format!("/settings/indexers/{music_id}/delete"),
        &cookie,
        Some(""),
    )
    .await;
    assert_eq!(
        deleted.location.as_deref(),
        Some("/settings/indexers?notice=deleted"),
        "{} {}",
        deleted.status,
        deleted.body
    );
    assert_eq!(api_json(&app, "/api/v5/indexer").await, json!([]));
    assert_eq!(api_json(&app, "/api/v1/indexer").await, json!([]));
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn naming_settings_are_shown_with_examples_and_saved(pool: PgPool) {
    setup(&pool).await;
    let app = app(&pool, "");
    let cookie = sign_in(&app, false).await;
    let page = signed_in(&app, "GET", "/settings/mediamanagement", &cookie, None).await;
    assert!(
        page.body.contains("Episode Naming") && page.body.contains("Season 1</code>"),
        "{}",
        page.body
    );
    let fields = "colonReplacementFormat=4&multiEpisodeStyle=5&dailyEpisodeFormat=%7BAir-Date%7D&animeEpisodeFormat=%7BSeries+Title%7D+-+S%7Bseason%3A00%7DE%7Bepisode%3A00%7D&seriesFolderFormat=%7BSeries+Title%7D&seasonFolderFormat=Season+%7Bseason%7D&specialsFolderFormat=Specials";
    let refused = signed_in(
        &app,
        "POST",
        "/settings/mediamanagement/naming",
        &cookie,
        Some(&format!(
            "renameEpisodes=on&standardEpisodeFormat=%7BSeries+Title%7D&{fields}"
        )),
    )
    .await;
    assert_eq!(refused.status, StatusCode::BAD_REQUEST);
    assert!(
        refused
            .body
            .contains("Must contain season and episode numbers OR Original Title"),
        "{}",
        refused.body
    );
    let saved = signed_in(
        &app,
        "POST",
        "/settings/mediamanagement/naming",
        &cookie,
        Some(&format!(
            "renameEpisodes=on&replaceIllegalCharacters=on&standardEpisodeFormat=%7BSeries.Title%7D.S%7Bseason%3A00%7DE%7Bepisode%3A00%7D&{fields}"
        )),
    )
    .await;
    assert_eq!(
        saved.location.as_deref(),
        Some("/settings/mediamanagement?notice=naming"),
        "{}",
        saved.body
    );
    let (rename, format): (bool, String) =
        sqlx::query_as("SELECT rename_episodes, standard_episode_format FROM naming_config")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert!(rename);
    assert_eq!(format, "{Series.Title}.S{season:00}E{episode:00}");
    let page = signed_in(&app, "GET", "/settings/mediamanagement", &cookie, None).await;
    assert!(
        page.body.contains("The.Series.Title&#39;s!.S01E01")
            || page.body.contains("The.Series.Title's!.S01E01"),
        "{}",
        page.body
    );
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn remote_path_mappings_are_added_and_removed(pool: PgPool) {
    setup(&pool).await;
    let app = app(&pool, "");
    let cookie = sign_in(&app, false).await;
    let page = signed_in(&app, "GET", "/settings/downloadclients", &cookie, None).await;
    assert!(page.body.contains("No mappings."), "{}", page.body);
    let form = signed_in(
        &app,
        "GET",
        "/settings/downloadclients/remotepath/new",
        &cookie,
        None,
    )
    .await;
    assert!(form.body.contains(r#"name="remotePath""#), "{}", form.body);
    let refused = signed_in(
        &app,
        "POST",
        "/settings/downloadclients/remotepath/save",
        &cookie,
        Some("id=0&host=seedbox&remotePath=%2Fdownloads&localPath=%2Fno%2Fsuch"),
    )
    .await;
    assert_eq!(refused.status, StatusCode::BAD_REQUEST);
    assert!(refused.body.contains("does not exist"), "{}", refused.body);
    let folder = tempfile::tempdir().unwrap();
    let local = folder.path().to_str().unwrap();
    let saved = signed_in(
        &app,
        "POST",
        "/settings/downloadclients/remotepath/save",
        &cookie,
        Some(&format!(
            "id=0&host=seedbox&remotePath=%2Fdownloads&localPath={}",
            local.replace('/', "%2F")
        )),
    )
    .await;
    assert_eq!(
        saved.location.as_deref(),
        Some("/settings/downloadclients?notice=saved"),
        "{}",
        saved.body
    );
    let page = signed_in(&app, "GET", "/settings/downloadclients", &cookie, None).await;
    assert!(page.body.contains("/downloads/"), "{}", page.body);
    let id: i32 = sqlx::query_scalar("SELECT id FROM remote_path_mappings")
        .fetch_one(&pool)
        .await
        .unwrap();
    let edit = signed_in(
        &app,
        "GET",
        &format!("/settings/downloadclients/remotepath/{id}"),
        &cookie,
        None,
    )
    .await;
    assert!(edit.body.contains(r#"value="seedbox""#), "{}", edit.body);
    // A delete the API refuses says so, not "Removed.".
    for statement in [
        "CREATE FUNCTION refuse() RETURNS trigger LANGUAGE plpgsql AS \
         $$ BEGIN RAISE EXCEPTION 'refused for the test'; END $$",
        "CREATE TRIGGER refuse BEFORE DELETE ON remote_path_mappings \
         FOR EACH ROW EXECUTE FUNCTION refuse()",
    ] {
        sqlx::query(statement).execute(&pool).await.unwrap();
    }
    let refused = signed_in(
        &app,
        "POST",
        &format!("/settings/downloadclients/remotepath/{id}/delete"),
        &cookie,
        Some(""),
    )
    .await;
    assert_eq!(refused.status, StatusCode::BAD_REQUEST, "{}", refused.body);
    assert_eq!(refused.location, None, "not sent on to the notice");
    let kept: i64 = sqlx::query_scalar("SELECT count(*) FROM remote_path_mappings")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(kept, 1, "still there");
    sqlx::query("DROP TRIGGER refuse ON remote_path_mappings")
        .execute(&pool)
        .await
        .unwrap();
    let removed = signed_in(
        &app,
        "POST",
        &format!("/settings/downloadclients/remotepath/{id}/delete"),
        &cookie,
        Some(""),
    )
    .await;
    assert_eq!(
        removed.location.as_deref(),
        Some("/settings/downloadclients?notice=deleted")
    );
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn release_profiles_are_added_edited_and_removed(pool: PgPool) {
    setup(&pool).await;
    let app = app(&pool, "");
    let cookie = sign_in(&app, false).await;
    let page = signed_in(&app, "GET", "/settings/profiles", &cookie, None).await;
    assert!(page.body.contains("No release profiles."), "{}", page.body);
    let form = signed_in(&app, "GET", "/settings/profiles/release/new", &cookie, None).await;
    assert!(form.body.contains(r#"name="required""#), "{}", form.body);

    // Nothing to restrict: the API's message.
    let refused = signed_in(
        &app,
        "POST",
        "/settings/profiles/release/save",
        &cookie,
        Some("id=0&name=Empty&enabled=on&airDateGracePeriod=0"),
    )
    .await;
    assert_eq!(refused.status, StatusCode::BAD_REQUEST);
    assert!(refused.body.contains("is required"), "{}", refused.body);

    let saved = signed_in(
        &app,
        "POST",
        "/settings/profiles/release/save",
        &cookie,
        Some("id=0&name=HD&enabled=on&required=1080p%0D%0A%0D%0A720p&ignored=CAM&airDateGracePeriod=0&tags=hd&excludedTags=kids"),
    )
    .await;
    assert_eq!(
        saved.location.as_deref(),
        Some("/settings/profiles?notice=saved"),
        "{}",
        saved.body
    );
    let (id, required): (i32, Vec<String>) =
        sqlx::query_as("SELECT id, required FROM release_profiles")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(required, ["1080p", "720p"]);
    let page = signed_in(&app, "GET", "/settings/profiles", &cookie, None).await;
    assert!(
        page.body.contains(">720p</span>") && page.body.contains("not kids"),
        "{}",
        page.body
    );
    let edit = signed_in(
        &app,
        "GET",
        &format!("/settings/profiles/release/{id}"),
        &cookie,
        None,
    )
    .await;
    assert!(
        edit.body.contains(r#"value="kids""#) && edit.body.contains("1080p\n720p</textarea>"),
        "{}",
        edit.body
    );
    let removed = signed_in(
        &app,
        "POST",
        &format!("/settings/profiles/release/{id}/delete"),
        &cookie,
        Some(""),
    )
    .await;
    assert_eq!(
        removed.location.as_deref(),
        Some("/settings/profiles?notice=deleted")
    );
    let missing = signed_in(
        &app,
        "GET",
        &format!("/settings/profiles/release/{id}"),
        &cookie,
        None,
    )
    .await;
    assert_eq!(missing.status, StatusCode::NOT_FOUND);
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn delay_profiles_are_listed_added_moved_and_removed(pool: PgPool) {
    setup(&pool).await;
    let app = app(&pool, "");
    let cookie = sign_in(&app, false).await;
    let page = signed_in(&app, "GET", "/settings/profiles", &cookie, None).await;
    assert!(
        page.body.contains("Prefer Usenet") && page.body.contains("No Delay"),
        "{}",
        page.body
    );

    let form = signed_in(&app, "GET", "/settings/profiles/delay/new", &cookie, None).await;
    assert!(form.body.contains(r#"name="tags""#), "{}", form.body);
    // No tags: refused with the API's message.
    let refused = signed_in(
        &app,
        "POST",
        "/settings/profiles/delay/save",
        &cookie,
        Some("id=0&enableTorrent=on&preferredProtocol=torrent&torrentDelay=60"),
    )
    .await;
    assert_eq!(refused.status, StatusCode::BAD_REQUEST);
    assert!(
        refused.body.contains("&#39;Tags&#39; must not be empty.")
            || refused.body.contains("'Tags' must not be empty."),
        "{}",
        refused.body
    );
    for tags in ["anime", "kids, docs"] {
        let saved = signed_in(
            &app,
            "POST",
            "/settings/profiles/delay/save",
            &cookie,
            Some(&format!(
                "id=0&enableTorrent=on&preferredProtocol=torrent&torrentDelay=120&tags={tags}"
            )),
        )
        .await;
        assert_eq!(
            saved.location.as_deref(),
            Some("/settings/profiles?notice=saved"),
            "{}",
            saved.body
        );
    }
    let ids: Vec<i32> =
        sqlx::query_scalar("SELECT id FROM delay_profiles WHERE id <> 1 ORDER BY sort_order")
            .fetch_all(&pool)
            .await
            .unwrap();
    let page = signed_in(&app, "GET", "/settings/profiles", &cookie, None).await;
    assert!(
        page.body.contains("Only Torrent") && page.body.contains("2 hours"),
        "{}",
        page.body
    );
    assert!(page.body.contains(">kids</span>"), "{}", page.body);

    // The second moves up.
    let moved = signed_in(
        &app,
        "POST",
        &format!("/settings/profiles/delay/{}/up", ids[1]),
        &cookie,
        Some(""),
    )
    .await;
    assert_eq!(moved.location.as_deref(), Some("/settings/profiles"));
    let order: Vec<i32> =
        sqlx::query_scalar("SELECT id FROM delay_profiles WHERE id <> 1 ORDER BY sort_order")
            .fetch_all(&pool)
            .await
            .unwrap();
    assert_eq!(order, [ids[1], ids[0]]);

    let edit = signed_in(
        &app,
        "GET",
        &format!("/settings/profiles/delay/{}", ids[1]),
        &cookie,
        None,
    )
    .await;
    assert!(edit.body.contains(r#"value="kids, docs""#), "{}", edit.body);
    let removed = signed_in(
        &app,
        "POST",
        &format!("/settings/profiles/delay/{}/delete", ids[0]),
        &cookie,
        Some(""),
    )
    .await;
    assert_eq!(
        removed.location.as_deref(),
        Some("/settings/profiles?notice=deleted")
    );
    let left: i64 = sqlx::query_scalar("SELECT count(*) FROM delay_profiles")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(left, 2);
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn backups_are_listed_downloaded_and_deleted(pool: PgPool) {
    setup(&pool).await;
    let folder = tempfile::tempdir().unwrap();
    let root = folder.path().to_str().unwrap().to_owned();
    denkeeper_db::client_settings::save_general_settings(&pool, &json!({"backupFolder": root}))
        .await
        .unwrap();
    std::fs::create_dir_all(format!("{root}/manual")).unwrap();
    let name = "sonarr_backup_v5.0.0.0_2026.12.14_02.30.00.zip";
    std::fs::write(format!("{root}/manual/{name}"), b"zip bytes").unwrap();
    std::fs::write(format!("{root}/manual/secret.txt"), b"not a backup").unwrap();
    let app = app(&pool, "");
    let cookie = sign_in(&app, false).await;

    let page = signed_in(&app, "GET", "/system/backup", &cookie, None).await;
    assert_eq!(page.status, StatusCode::OK);
    assert!(
        page.body
            .contains(&format!(r#"href="/backup/manual/{name}""#)),
        "{}",
        page.body
    );
    let download = signed_in(
        &app,
        "GET",
        &format!("/backup/manual/{name}"),
        &cookie,
        None,
    )
    .await;
    assert_eq!(download.status, StatusCode::OK);
    assert_eq!(download.body, "zip bytes");
    // Only listed backups are served.
    let other = signed_in(&app, "GET", "/backup/manual/secret.txt", &cookie, None).await;
    assert_eq!(other.status, StatusCode::NOT_FOUND);
    let anonymous = app
        .clone()
        .oneshot(
            Request::get(format!("/backup/manual/{name}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_ne!(anonymous.status(), StatusCode::OK);

    let listed = api_json(&app, "/api/v5/system/backup").await;
    let id = listed[0]["id"].as_i64().unwrap();
    let deleted = signed_in(
        &app,
        "POST",
        &format!("/system/backup/{id}/delete"),
        &cookie,
        Some(""),
    )
    .await;
    assert_eq!(deleted.status, StatusCode::SEE_OTHER, "{}", deleted.body);
    assert!(!std::path::Path::new(&format!("{root}/manual/{name}")).exists());
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn backups_are_restored_after_asking(pool: PgPool) {
    use std::io::Write as _;
    use std::os::unix::fs::PermissionsExt as _;
    setup(&pool).await;
    let folder = tempfile::tempdir().unwrap();
    let root = folder.path().to_str().unwrap().to_owned();
    denkeeper_db::client_settings::save_general_settings(&pool, &json!({"backupFolder": root}))
        .await
        .unwrap();
    std::fs::create_dir_all(format!("{root}/manual")).unwrap();
    let good = "sonarr_backup_v5.0.0.0_2026.12.14_02.30.00.zip";
    let mut zip =
        zip::ZipWriter::new(std::fs::File::create(format!("{root}/manual/{good}")).unwrap());
    zip.start_file("denkeeper.toml", zip::write::SimpleFileOptions::default())
        .unwrap();
    zip.write_all(b"[server]\n").unwrap();
    zip.finish().unwrap();
    let bad = "sonarr_backup_v5.0.0.0_2026.12.13_02.30.00.zip";
    std::fs::write(format!("{root}/manual/{bad}"), b"not a zip").unwrap();
    let app = app(&pool, "");
    let cookie = sign_in(&app, false).await;
    let listed = api_json(&app, "/api/v5/system/backup").await;
    let id_of = |name: &str| {
        listed
            .as_array()
            .unwrap()
            .iter()
            .find(|backup| backup["name"] == name)
            .unwrap()["id"]
            .as_i64()
            .unwrap()
    };

    let page = signed_in(&app, "GET", "/system/backup", &cookie, None).await;
    assert!(
        page.body
            .contains(&format!("/system/backup/{}/restore", id_of(good)))
    );
    let confirm = signed_in(
        &app,
        "GET",
        &format!("/system/backup/{}/restore", id_of(good)),
        &cookie,
        None,
    )
    .await;
    assert_eq!(confirm.status, StatusCode::OK);
    assert!(
        confirm
            .body
            .contains(&format!("Restore <strong>{good}</strong>?"))
    );

    let refused = signed_in(
        &app,
        "POST",
        &format!("/system/backup/{}/restore", id_of(bad)),
        &cookie,
        Some(""),
    )
    .await;
    assert_eq!(refused.status, StatusCode::BAD_REQUEST);
    assert!(
        refused.body.contains("Not a Denkeeper backup"),
        "{}",
        refused.body
    );

    // Only a config file, and the server runs without one: nothing to
    // restore, so no restart.
    let nothing = signed_in(
        &app,
        "POST",
        &format!("/system/backup/{}/restore", id_of(good)),
        &cookie,
        Some(""),
    )
    .await;
    assert_eq!(nothing.status, StatusCode::BAD_REQUEST, "{}", nothing.body);
    assert!(
        nothing
            .body
            .contains("Unable to restore database file from backup"),
        "{}",
        nothing.body
    );
    assert!(
        !nothing.body.contains("Denkeeper is restarting"),
        "{}",
        nothing.body
    );

    // A backup with a dump is staged for the next start, in a temporary
    // staging folder (never the working directory), with stand-ins for
    // PostgreSQL's programs.
    let kept = tempfile::tempdir().unwrap().keep();
    let programs = kept.join("programs");
    std::fs::create_dir_all(&programs).unwrap();
    let ok = programs.join("ok");
    std::fs::write(
        &ok,
        "#!/bin/sh\n\
         [ \"$1\" = --version ] && echo 'pg_restore (PostgreSQL) 19.0'\n\
         [ \"$1\" = --list ] && echo '; Archive created at 2026-12-14 11:00:00 UTC'\n\
         exit 0\n",
    )
    .unwrap();
    std::fs::set_permissions(&ok, std::fs::Permissions::from_mode(0o700)).unwrap();
    let ok = ok.display().to_string();
    denkeeper_server::backup_restore::record(
        &denkeeper_server::config::BackupConfig {
            pg_restore_command: ok.clone(),
            psql_command: ok,
            ..denkeeper_server::config::BackupConfig::default()
        },
        None,
    );
    denkeeper_server::backup_restore::use_staging_folder(kept.join("staging"));
    let with_dump = "sonarr_backup_v5.0.0.0_2026.12.15_02.30.00.zip";
    let mut zip =
        zip::ZipWriter::new(std::fs::File::create(format!("{root}/manual/{with_dump}")).unwrap());
    zip.start_file(
        denkeeper_server::backup::DUMP_NAME,
        zip::write::SimpleFileOptions::default(),
    )
    .unwrap();
    zip.write_all(b"PGDMP").unwrap();
    zip.finish().unwrap();
    let listed = api_json(&app, "/api/v5/system/backup").await;
    let id = listed
        .as_array()
        .unwrap()
        .iter()
        .find(|backup| backup["name"] == with_dump)
        .unwrap()["id"]
        .as_i64()
        .unwrap();
    let restored = signed_in(
        &app,
        "POST",
        &format!("/system/backup/{id}/restore"),
        &cookie,
        Some(""),
    )
    .await;
    assert_eq!(restored.status, StatusCode::OK, "{}", restored.body);
    assert!(
        restored.body.contains("Denkeeper is restarting"),
        "{}",
        restored.body
    );
    assert!(
        restored
            .body
            .contains("the database is loaded from it as Denkeeper starts again"),
        "{}",
        restored.body
    );
    let staging = denkeeper_server::backup_restore::staging_folder();
    assert!(
        staging.starts_with(std::env::temp_dir()),
        "staged in a temporary folder: {staging:?}"
    );
    assert_eq!(
        std::fs::read(staging.join(denkeeper_server::backup::DUMP_NAME)).unwrap(),
        b"PGDMP",
        "the dump waits for the next start"
    );
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn manual_import_lists_rechecks_and_queues(pool: PgPool) {
    use denkeeper_db::library::ExternalProvider;
    setup(&pool).await;
    let fake = FakeTmdb::start().await;
    serve_show(&fake);
    add_series(&pool, "Possible Agents", true).await;
    let series: i32 = sqlx::query_scalar("SELECT id FROM series")
        .fetch_one(&pool)
        .await
        .unwrap();
    let mut connection = pool.acquire().await.unwrap();
    denkeeper_db::library::set_series_external_id(
        &mut connection,
        series,
        ExternalProvider::Tmdb,
        &SHOW.to_string(),
    )
    .await
    .unwrap();
    drop(connection);
    denkeeper_metadata::refresh_series(&pool, &tmdb_client(&fake), series)
        .await
        .unwrap();
    let folder = tempfile::tempdir().unwrap();
    let root = folder.path().to_str().unwrap().to_owned();
    let named = "Possible.Agents.S01E02.720p.HDTV.x264-GRP.mkv";
    std::fs::write(format!("{root}/{named}"), b"video").unwrap();
    std::fs::write(format!("{root}/mystery.mkv"), b"video").unwrap();
    let app = app(&pool, "");
    let cookie = sign_in(&app, false).await;

    let empty = signed_in(&app, "GET", "/wanted/import", &cookie, None).await;
    assert_eq!(empty.status, StatusCode::OK);
    assert!(empty.body.contains(r#"name="folder""#), "{}", empty.body);
    assert!(!empty.body.contains("Folder not found"), "{}", empty.body);
    let gone = signed_in(
        &app,
        "GET",
        "/wanted/import?folder=%2Fno%2Fsuch%2Ffolder",
        &cookie,
        None,
    )
    .await;
    assert!(
        gone.body.contains("Folder not found") && !gone.body.contains("No video files found"),
        "{}",
        gone.body
    );
    let encoded: String = url::form_urlencoded::byte_serialize(root.as_bytes()).collect();
    let page = signed_in(
        &app,
        "GET",
        &format!("/wanted/import?folder={encoded}"),
        &cookie,
        None,
    )
    .await;
    assert_eq!(page.status, StatusCode::OK);
    assert!(page.body.contains(named), "{}", page.body);
    assert!(page.body.contains(r#"value="1x02""#), "{}", page.body);
    assert!(page.body.contains("Unknown Series"), "{}", page.body);
    let index_of = |body: &str, file: &str| {
        let at = body.find(&format!(r#"value="{file}""#)).unwrap();
        let name = &body[..at];
        let start = name.rfind("relativePath_").unwrap() + "relativePath_".len();
        name[start..].split('"').next().unwrap().to_owned()
    };
    let known = index_of(&page.body, named);
    let unknown = index_of(&page.body, "mystery.mkv");
    let form = |action: &str, mystery_episodes: &str, import_mystery: bool| {
        let pair = |key: &str, value: &str| {
            format!(
                "{key}={}",
                url::form_urlencoded::byte_serialize(value.as_bytes()).collect::<String>()
            )
        };
        let mut fields = vec![
            pair("folder", &root),
            pair("action", action),
            pair("importMode", "copy"),
            pair(&format!("path_{known}"), &format!("{root}/{named}")),
            pair(&format!("relativePath_{known}"), named),
            pair(&format!("import_{known}"), "on"),
            pair(&format!("series_{known}"), &series.to_string()),
            pair(&format!("episodes_{known}"), "1x02"),
            pair(&format!("quality_{known}"), "4"),
            pair(&format!("language_{known}"), "1"),
            // The listing's flags (a grab's), carried in a hidden field.
            pair(&format!("indexerFlags_{known}"), "9"),
            pair(&format!("path_{unknown}"), &format!("{root}/mystery.mkv")),
            pair(&format!("relativePath_{unknown}"), "mystery.mkv"),
            pair(&format!("series_{unknown}"), &series.to_string()),
            pair(&format!("episodes_{unknown}"), mystery_episodes),
            pair(&format!("quality_{unknown}"), "1"),
            pair(&format!("language_{unknown}"), "1"),
        ];
        if import_mystery {
            fields.push(pair(&format!("import_{unknown}"), "on"));
        }
        fields.join("&")
    };

    // Recheck: the mystery file, now for the series and 1x01.
    let rechecked = signed_in(
        &app,
        "POST",
        "/wanted/import",
        &cookie,
        Some(&form("recheck", "S01E01", false)),
    )
    .await;
    assert_eq!(rechecked.status, StatusCode::OK, "{}", rechecked.body);
    assert!(
        !rechecked.body.contains("Unknown Series"),
        "{}",
        rechecked.body
    );
    assert!(
        rechecked.body.contains(r#"value="1x01""#),
        "{}",
        rechecked.body
    );
    assert!(
        rechecked.body.contains(&format!(
            r#"<input type="hidden" name="indexerFlags_{known}" value="9">"#
        )),
        "the rechecked row keeps its indexer flags: {}",
        rechecked.body
    );
    // A code the series doesn't have.
    let wrong = signed_in(
        &app,
        "POST",
        "/wanted/import",
        &cookie,
        Some(&form("recheck", "3x09", false)),
    )
    .await;
    assert!(wrong.body.contains("has no episode 3x09"), "{}", wrong.body);
    // Importing a checked row without episodes is refused.
    let refused = signed_in(
        &app,
        "POST",
        "/wanted/import",
        &cookie,
        Some(&form("import", "", true)),
    )
    .await;
    assert!(
        refused
            .body
            .contains("Choose a series and episodes for: mystery.mkv"),
        "{}",
        refused.body
    );

    let queued = signed_in(
        &app,
        "POST",
        "/wanted/import",
        &cookie,
        Some(&form("import", "1x01", true)),
    )
    .await;
    assert_eq!(
        queued.location.as_deref(),
        Some("/system/tasks?queued=ManualImport"),
        "{}",
        queued.body
    );
    let body: Value = sqlx::query_scalar("SELECT body FROM commands WHERE name = 'ManualImport'")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(body["importMode"], "copy");
    let files = body["files"].as_array().unwrap();
    assert_eq!(files.len(), 2, "{body}");
    // Rows come in the folder's order, which the disk decides.
    let file = |path: String| {
        files
            .iter()
            .find(|file| file["path"] == path)
            .unwrap()
            .clone()
    };
    let picked = file(format!("{root}/{named}"));
    assert_eq!(picked["seriesId"], series);
    assert_eq!(picked["quality"]["quality"]["id"], 4);
    assert_eq!(
        picked["indexerFlags"], 9,
        "the row's indexer flags are posted: {picked}"
    );
    let mystery = file(format!("{root}/mystery.mkv"));
    assert_eq!(mystery["episodeIds"].as_array().unwrap().len(), 1);
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn library_import_adds_series_from_their_folders(pool: PgPool) {
    setup(&pool).await;
    let fake = FakeTmdb::start().await;
    serve_show(&fake);
    let app = app_with_tmdb(&pool, "", Some(tmdb_client(&fake)));
    let cookie = sign_in(&app, false).await;
    let disk = tempfile::tempdir().unwrap();
    let root = disk.path().to_str().unwrap().to_owned();
    std::fs::create_dir_all(format!("{root}/Possible Agents (2002)")).unwrap();
    denkeeper_db::library::insert_root_folder(&pool, &root)
        .await
        .unwrap();

    let roots = signed_in(&app, "GET", "/add/import", &cookie, None).await;
    assert_eq!(roots.status, StatusCode::OK);
    let encoded: String = url::form_urlencoded::byte_serialize(root.as_bytes()).collect();
    assert!(roots.body.contains("/add/import?root="), "{}", roots.body);
    let folders = signed_in(
        &app,
        "GET",
        &format!("/add/import?root={encoded}"),
        &cookie,
        None,
    )
    .await;
    assert_eq!(folders.status, StatusCode::OK, "{}", folders.body);
    assert!(
        folders.body.contains("Possible Agents (2002)"),
        "{}",
        folders.body
    );
    assert!(
        folders
            .body
            .contains(&format!(r#"value="{SHOW}|Possible Agents""#)),
        "{}",
        folders.body
    );

    let nothing = signed_in(
        &app,
        "POST",
        "/add/import",
        &cookie,
        Some(&format!(
            "root={encoded}&monitor=all&qualityProfileId=1&seriesType=standard"
        )),
    )
    .await;
    assert_eq!(nothing.status, StatusCode::BAD_REQUEST);
    assert!(
        nothing.body.contains("Pick at least one folder"),
        "{}",
        nothing.body
    );

    let folder: String =
        url::form_urlencoded::byte_serialize(format!("{root}/Possible Agents (2002)").as_bytes())
            .collect();
    let picked: String =
        url::form_urlencoded::byte_serialize(format!("{SHOW}|Possible Agents").as_bytes())
            .collect();
    let imported = signed_in(
        &app,
        "POST",
        "/add/import",
        &cookie,
        Some(&format!(
            "root={encoded}&import_0=on&path_0={folder}&match_0={picked}&monitor=all&qualityProfileId=1&seriesType=standard&seasonFolder=on"
        )),
    )
    .await;
    assert_eq!(
        imported.location.as_deref(),
        Some("/?notice=imported&count=1"),
        "{}",
        imported.body
    );
    let series = api_json(&app, "/api/v5/series").await;
    assert_eq!(series[0]["path"], format!("{root}/Possible Agents (2002)"));
    assert_eq!(series[0]["tmdbId"], SHOW);
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn kodi_metadata_is_turned_on_from_the_metadata_page(pool: PgPool) {
    setup(&pool).await;
    let app = app(&pool, "");
    let cookie = sign_in(&app, false).await;

    let page = signed_in(&app, "GET", "/settings/metadata", &cookie, None).await;
    assert_eq!(page.status, StatusCode::OK, "{}", page.body);
    assert!(
        page.body.contains("Kodi (XBMC) / Emby") && page.body.contains("Disabled"),
        "{}",
        page.body
    );
    assert!(
        !page.body.contains("Add Metadata") && !page.body.contains("/delete"),
        "one per implementation: nothing to add or remove"
    );
    assert!(
        page.body.contains(r#"href="/settings/metadata""#),
        "in the sidebar"
    );

    let id = api_json(&app, "/api/v5/metadata").await[0]["id"]
        .as_i64()
        .unwrap();
    let form = signed_in(
        &app,
        "GET",
        &format!("/settings/metadata/{id}"),
        &cookie,
        None,
    )
    .await;
    assert!(
        form.body.contains("Series Metadata") && form.body.contains("Episode Images"),
        "{}",
        form.body
    );

    let posted = format!(
        "id={id}&implementation=XbmcMetadata&intent=save&name=Kodi+%28XBMC%29+%2F+Emby\
         &enable=on&field.seriesMetadata=on&field.episodeMetadata=on"
    );
    let saved = signed_in(
        &app,
        "POST",
        "/settings/metadata/save",
        &cookie,
        Some(&posted),
    )
    .await;
    assert_eq!(
        saved.location.as_deref(),
        Some("/settings/metadata?notice=saved"),
        "{}",
        saved.body
    );
    let kodi = &api_json(&app, "/api/v5/metadata").await[0];
    assert_eq!(kodi["enable"], true);
    let value = |name: &str| {
        kodi["fields"]
            .as_array()
            .unwrap()
            .iter()
            .find(|field| field["name"] == name)
            .map(|field| field["value"].clone())
    };
    assert_eq!(value("seriesMetadata"), Some(json!(true)));
    assert_eq!(value("seriesImages"), Some(json!(false)), "unchecked");

    // The movies' consumers are listed too, each edited on its own (D148).
    assert!(page.body.contains("Emby (Legacy)"), "{}", page.body);
    let movie_kodi = api_json(&app, "/api/v3/metadata")
        .await
        .as_array()
        .unwrap()
        .iter()
        .find(|consumer| consumer["implementation"] == "XbmcMetadata")
        .unwrap()["id"]
        .as_i64()
        .unwrap();
    let form = signed_in(
        &app,
        "GET",
        &format!("/settings/metadata/{movie_kodi}"),
        &cookie,
        None,
    )
    .await;
    assert!(
        form.body.contains("Use movie.nfo") && form.body.contains("Movie Metadata Language"),
        "{}",
        form.body
    );
    let posted = format!(
        "id={movie_kodi}&implementation=XbmcMetadata&intent=save&name=Kodi+%28XBMC%29+%2F+Emby\
         &enable=on&field.movieMetadata=on&field.movieMetadataLanguage=2&field.movieImages=on"
    );
    let saved = signed_in(
        &app,
        "POST",
        "/settings/metadata/save",
        &cookie,
        Some(&posted),
    )
    .await;
    assert_eq!(
        saved.location.as_deref(),
        Some("/settings/metadata?notice=saved"),
        "{}",
        saved.body
    );
    let movies = api_json(&app, "/api/v3/metadata").await;
    let kodi = movies
        .as_array()
        .unwrap()
        .iter()
        .find(|consumer| consumer["id"] == movie_kodi)
        .unwrap();
    assert_eq!(kodi["enable"], true);
    assert_eq!(kodi["fields"][1]["value"], false, "useMovieNfo unchecked");
    assert_eq!(kodi["fields"][2]["value"], 2, "French");
    assert_eq!(
        api_json(&app, "/api/v5/metadata").await[0]["fields"][0]["name"],
        "seriesMetadata",
        "the shows' Kodi is apart"
    );

    // And the music's, Lidarr's three (D177).
    let music_wdtv = api_json(&app, "/api/v1/metadata").await[2]["id"]
        .as_i64()
        .unwrap();
    let form = signed_in(
        &app,
        "GET",
        &format!("/settings/metadata/{music_wdtv}"),
        &cookie,
        None,
    )
    .await;
    assert!(form.body.contains("Track Metadata"), "{}", form.body);
    let posted =
        format!("id={music_wdtv}&implementation=WdtvMetadata&intent=save&name=WDTV&enable=on");
    let saved = signed_in(
        &app,
        "POST",
        "/settings/metadata/save",
        &cookie,
        Some(&posted),
    )
    .await;
    assert_eq!(
        saved.location.as_deref(),
        Some("/settings/metadata?notice=saved"),
        "{}",
        saved.body
    );
    let wdtv = &api_json(&app, "/api/v1/metadata").await[2];
    assert_eq!(wdtv["enable"], true);
    assert_eq!(wdtv["fields"][0]["value"], false, "trackMetadata unchecked");
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn options_pages_save_through_the_settings_api(pool: PgPool) {
    setup(&pool).await;
    let app = app(&pool, "");
    let cookie = sign_in(&app, false).await;

    let indexers = signed_in(&app, "GET", "/settings/indexers", &cookie, None).await;
    assert!(
        indexers
            .body
            .contains(r#"href="/settings/indexers/options">Options</a>"#),
        "{}",
        indexers.body
    );
    let page = signed_in(&app, "GET", "/settings/indexers/options", &cookie, None).await;
    assert_eq!(page.status, StatusCode::OK);
    assert!(
        page.body.contains("Minimum Age")
            && page.body.contains(r#"name="rssSyncInterval" value="15""#),
        "{}",
        page.body
    );
    let refused = signed_in(
        &app,
        "POST",
        "/settings/indexers/options",
        &cookie,
        Some("minimumAge=0&retention=30&maximumSize=0&rssSyncInterval=5"),
    )
    .await;
    assert_eq!(refused.status, StatusCode::BAD_REQUEST);
    assert!(
        refused.body.contains("danger-text"),
        "the error by its field: {}",
        refused.body
    );
    assert!(
        refused.body.contains(r#"name="retention" value="30""#),
        "what was posted stays"
    );
    let saved = signed_in(
        &app,
        "POST",
        "/settings/indexers/options",
        &cookie,
        Some(
            "minimumAge=0&retention=30&maximumSize=0&rssSyncInterval=60\
             &availabilityDelay=3&whitelistedHardcodedSubs=eng&allowHardcodedSubs=on",
        ),
    )
    .await;
    assert_eq!(
        saved.location.as_deref(),
        Some("/settings/indexers/options?notice=saved")
    );
    let stored = api_json(&app, "/api/v5/settings/indexer").await;
    assert_eq!(
        (
            stored["retention"].clone(),
            stored["rssSyncInterval"].clone()
        ),
        (json!(30), json!(60))
    );
    let movies = api_json(&app, "/api/v3/config/indexer").await;
    assert_eq!(
        (
            movies["availabilityDelay"].clone(),
            movies["whitelistedHardcodedSubs"].clone(),
            movies["allowHardcodedSubs"].clone(),
            movies["preferIndexerFlags"].clone(),
        ),
        (json!(3), json!("eng"), json!(true), json!(false)),
        "the movies' options are on the same page"
    );

    let saved = signed_in(
        &app,
        "POST",
        "/settings/downloadclients/options",
        &cookie,
        Some(
            "downloadClientWorkingFolders=_UNPACK_&autoRedownloadFailed=on&stalledDownloadMinutes=90",
        ),
    )
    .await;
    assert_eq!(
        saved.location.as_deref(),
        Some("/settings/downloadclients/options?notice=saved")
    );
    let stored = api_json(&app, "/api/v5/settings/downloadclient").await;
    assert_eq!(stored["enableCompletedDownloadHandling"], false, "unticked");
    assert_eq!(stored["downloadClientWorkingFolders"], "_UNPACK_");
    assert!(
        stored.get("stalledDownloadMinutes").is_none(),
        "Denkeeper's own setting stays out of Sonarr's resource"
    );
    assert_eq!(
        denkeeper_db::downloads::stalled_download_minutes(&pool)
            .await
            .unwrap(),
        90
    );
    assert!(
        !denkeeper_db::downloads::remove_deleted_downloads(&pool)
            .await
            .unwrap(),
        "unticked: deleted items' downloads are kept"
    );
    let shown = signed_in(
        &app,
        "GET",
        "/settings/downloadclients/options",
        &cookie,
        None,
    )
    .await;
    assert!(
        shown.body.contains("Fail Stalled Downloads After") && shown.body.contains("value=\"90\""),
        "{}",
        shown.body
    );
    let refused = signed_in(
        &app,
        "POST",
        "/settings/downloadclients/options",
        &cookie,
        Some("downloadClientWorkingFolders=_UNPACK_&stalledDownloadMinutes=99999"),
    )
    .await;
    assert_eq!(refused.status, StatusCode::BAD_REQUEST);
    assert!(refused.body.contains("from 0 to 10080"), "{}", refused.body);
    assert_eq!(
        denkeeper_db::downloads::stalled_download_minutes(&pool)
            .await
            .unwrap(),
        90,
        "unchanged"
    );

    let media = signed_in(
        &app,
        "GET",
        "/settings/mediamanagement/options",
        &cookie,
        None,
    )
    .await;
    assert!(
        media.body.contains("Rescan Series Folder after Refresh"),
        "{}",
        media.body
    );
    let refused = signed_in(
        &app,
        "POST",
        "/settings/mediamanagement/options",
        &cookie,
        Some(
            "recycleBin=%2Fnowhere%2Fbin&recycleBinCleanupDays=7&minimumFreeSpaceWhenImporting=100",
        ),
    )
    .await;
    assert_eq!(refused.status, StatusCode::BAD_REQUEST, "{}", refused.body);
    assert!(
        !denkeeper_server::media_settings::hardlinks_only(&pool)
            .await
            .unwrap(),
        "refused: nothing saved, and off by default"
    );
    // A mask upstream's `FolderChmodValidator` refuses is shown by its field.
    let refused = signed_in(
        &app,
        "POST",
        "/settings/mediamanagement/options",
        &cookie,
        Some("chmodFolder=75x&recycleBinCleanupDays=7&minimumFreeSpaceWhenImporting=100"),
    )
    .await;
    assert_eq!(refused.status, StatusCode::BAD_REQUEST, "{}", refused.body);
    assert!(
        refused
            .body
            .contains("Must contain a valid Unix permissions octal"),
        "{}",
        refused.body
    );
    let stored = api_json(&app, "/api/v5/settings/mediamanagement").await;
    assert_eq!(stored["chmodFolder"], "755", "refused: the default kept");
    // Hardlinks Only (D191), kept beside upstream's options.
    let saved = signed_in(
        &app,
        "POST",
        "/settings/mediamanagement/options",
        &cookie,
        Some("copyUsingHardlinks=on&hardlinksOnly=on&recycleBinCleanupDays=7&minimumFreeSpaceWhenImporting=100"),
    )
    .await;
    assert_eq!(saved.status, StatusCode::SEE_OTHER, "{}", saved.body);
    assert!(
        denkeeper_server::media_settings::hardlinks_only(&pool)
            .await
            .unwrap()
    );
    let stored = api_json(&app, "/api/v5/settings/mediamanagement").await;
    assert!(
        stored.get("hardlinksOnly").is_none(),
        "not in Sonarr's resource"
    );
    assert_eq!(stored["copyUsingHardlinks"], true);
    let shown = signed_in(
        &app,
        "GET",
        "/settings/mediamanagement/options",
        &cookie,
        None,
    )
    .await;
    assert!(shown.body.contains("Hardlinks Only"), "{}", shown.body);

    let ui = signed_in(&app, "GET", "/settings/ui", &cookie, None).await;
    assert_eq!(ui.status, StatusCode::OK);
    assert!(
        ui.body.contains(r#"<html lang="en" data-theme="auto">"#),
        "upstream's defaults: Auto, full colour (D125): {}",
        ui.body
    );
    let saved = signed_in(
        &app,
        "POST",
        "/settings/ui",
        &cookie,
        Some("firstDayOfWeek=1&shortDateFormat=YYYY-MM-DD&longDateFormat=dddd%2C+D+MMMM+YYYY&timeFormat=HH%3Amm&theme=dark&headerColor=gradient&enableColorImpairedMode=on&calendarWeekColumnHeader=ddd+D%2FM"),
    )
    .await;
    assert_eq!(
        saved.location.as_deref(),
        Some("/settings/ui?notice=saved"),
        "{}",
        saved.body
    );
    let stored = api_json(&app, "/api/v5/settings/ui").await;
    assert_eq!(stored["firstDayOfWeek"], 1);
    assert_eq!(stored["shortDateFormat"], "YYYY-MM-DD");
    let styled =
        r#"<html lang="en" data-theme="dark" data-header-color="gradient" data-color-impaired>"#;
    let series = signed_in(&app, "GET", "/series", &cookie, None).await;
    assert!(series.body.contains(styled), "{}", series.body);
    let login = send(&app, Call::get("/login")).await;
    assert!(login.body.contains(styled), "{}", login.body);
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn media_management_options_save_the_movies_and_the_musics_own(pool: PgPool) {
    setup(&pool).await;
    let app = app(&pool, "");
    let cookie = sign_in(&app, false).await;
    // Options only the APIs set (stored only, D171, D177): a save from the
    // page keeps them.
    denkeeper_db::client_settings::save_media_management_settings(
        &pool,
        &json!({"movieFileDate": "cinemas", "autoRenameFolders": true,
                "watchLibraryForChanges": false}),
    )
    .await
    .unwrap();

    let page = signed_in(
        &app,
        "GET",
        "/settings/mediamanagement/options",
        &cookie,
        None,
    )
    .await;
    assert_eq!(page.status, StatusCode::OK, "{}", page.body);
    for shown in [
        "Create Empty Movie Folders",
        "Unmonitor Deleted Movies",
        "Create Empty Artist Folders",
        "Allow Fingerprinting",
        r#"name="movies.createEmptyMovieFolders""#,
        r#"name="music.fileDate""#,
    ] {
        assert!(page.body.contains(shown), "{shown} shown: {}", page.body);
    }

    let saved = signed_in(
        &app,
        "POST",
        "/settings/mediamanagement/options",
        &cookie,
        Some(
            "recycleBinCleanupDays=7&minimumFreeSpaceWhenImporting=100&fileDate=utcAirDate\
             &movies.createEmptyMovieFolders=on\
             &music.createEmptyArtistFolders=on&music.autoUnmonitorPreviouslyDownloadedTracks=on\
             &music.allowFingerprinting=never&music.fileDate=albumReleaseDate",
        ),
    )
    .await;
    assert_eq!(
        saved.location.as_deref(),
        Some("/settings/mediamanagement/options?notice=saved"),
        "{}",
        saved.body
    );
    let shows = api_json(&app, "/api/v5/settings/mediamanagement").await;
    assert_eq!(
        shows["fileDate"], "utcAirDate",
        "the shows' file date, not undone by the movies' and the music's saves after it"
    );
    let movies = api_json(&app, "/api/v3/config/mediamanagement").await;
    assert_eq!(
        (
            movies["createEmptyMovieFolders"].clone(),
            movies["autoUnmonitorPreviouslyDownloadedMovies"].clone(),
            movies["fileDate"].clone(),
            movies["autoRenameFolders"].clone(),
        ),
        (json!(true), json!(false), json!("cinemas"), json!(true)),
        "the movies' own options saved, the stored-only ones kept: {movies}"
    );
    let music = api_json(&app, "/api/v1/config/mediamanagement").await;
    assert_eq!(
        (
            music["createEmptyArtistFolders"].clone(),
            music["autoUnmonitorPreviouslyDownloadedTracks"].clone(),
            music["allowFingerprinting"].clone(),
            music["fileDate"].clone(),
            music["watchLibraryForChanges"].clone(),
        ),
        (
            json!(true),
            json!(true),
            json!("never"),
            json!("albumReleaseDate"),
            json!(false),
        ),
        "the music's own options saved, the stored-only one kept: {music}"
    );
    assert_eq!(
        denkeeper_server::media_settings::movie_media_management(&pool)
            .await
            .unwrap(),
        denkeeper_server::media_settings::MovieMediaSettings {
            auto_unmonitor_previously_downloaded_movies: false,
            create_empty_movie_folders: true,
        },
        "as the movies read them"
    );
    let read = denkeeper_server::media_settings::music_media_management(&pool)
        .await
        .unwrap();
    assert!(
        read.create_empty_artist_folders && read.album_release_date,
        "as the music reads them: {read:?}"
    );

    let shown = signed_in(
        &app,
        "GET",
        "/settings/mediamanagement/options",
        &cookie,
        None,
    )
    .await;
    assert!(
        shown
            .body
            .contains(r#"name="movies.createEmptyMovieFolders" value="on" checked"#)
            && shown
                .body
                .contains(r#"<option value="albumReleaseDate" selected>"#),
        "the saved values shown: {}",
        shown.body
    );

    // Unticked, a movie option is off again; the music's choice changes.
    let saved = signed_in(
        &app,
        "POST",
        "/settings/mediamanagement/options",
        &cookie,
        Some(
            "recycleBinCleanupDays=7&minimumFreeSpaceWhenImporting=100&fileDate=utcAirDate\
             &music.allowFingerprinting=allFiles&music.fileDate=albumReleaseDate",
        ),
    )
    .await;
    assert_eq!(saved.status, StatusCode::SEE_OTHER, "{}", saved.body);
    let movies = api_json(&app, "/api/v3/config/mediamanagement").await;
    assert_eq!(movies["createEmptyMovieFolders"], false, "unticked");
    let music = api_json(&app, "/api/v1/config/mediamanagement").await;
    assert_eq!(music["allowFingerprinting"], "allFiles", "{music}");

    // Lidarr's resource refuses a file date of its own; the page says so.
    let refused = signed_in(
        &app,
        "POST",
        "/settings/mediamanagement/options",
        &cookie,
        Some(
            "recycleBinCleanupDays=7&minimumFreeSpaceWhenImporting=100&fileDate=utcAirDate\
             &music.allowFingerprinting=allFiles&music.fileDate=localAirDate",
        ),
    )
    .await;
    assert!(
        refused.location.is_none() && refused.body.contains("Invalid fileDate"),
        "{}",
        refused.body
    );
    let music = api_json(&app, "/api/v1/config/mediamanagement").await;
    assert_eq!(music["fileDate"], "albumReleaseDate", "refused: kept");
}

/// A fictional movie; nothing here is real TMDB data.
const MOVIE: i64 = 910_001;

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn a_movie_is_added_viewed_edited_and_deleted_through_the_pages(pool: PgPool) {
    setup(&pool).await;
    let fake = FakeTmdb::start().await;
    fake.serve(
        &format!("/movie/{MOVIE}"),
        json!({"id": MOVIE, "imdb_id": "tt9100010", "title": "Possible Heist",
               "release_date": "2021-03-05", "runtime": 118, "overview": "One last job.",
               "poster_path": "/poster.jpg", "genres": [{"id": 80, "name": "Crime"}],
               "release_dates": {"results": [{"iso_3166_1": "US", "release_dates": [
                   {"type": 3, "release_date": "2021-03-05T00:00:00.000Z", "certification": "PG-13"}]}]}}),
    );
    fake.serve(
        "/search/movie",
        json!({"results": [{"id": MOVIE, "title": "Possible Heist", "release_date": "2021-03-05",
                            "poster_path": "/poster.jpg"}]}),
    );
    let app = app_with_tmdb(&pool, "", Some(tmdb_client(&fake)));
    let cookie = sign_in(&app, false).await;

    // Movies sits under Series in the sidebar.
    let index = signed_in(&app, "GET", "/movies", &cookie, None).await;
    assert_eq!(index.status, StatusCode::OK, "{}", index.body);
    assert!(index.body.contains("No movies yet"), "{}", index.body);
    let series_at = index.body.find(r#"href="/series""#).unwrap();
    let movies_at = index.body.find(r#"href="/movies""#).unwrap();
    let calendar_at = index.body.find(r#"href="/calendar""#).unwrap();
    assert!(
        series_at < movies_at && movies_at < calendar_at,
        "Series, Movies, Calendar"
    );

    // Settings > Movies holds the movie root folders.
    let settings = signed_in(&app, "GET", "/settings", &cookie, None).await;
    assert!(settings.body.contains(r#"href="/settings/movies""#));
    let disk = tempfile::tempdir().unwrap();
    let root = disk.path().to_str().unwrap().to_owned();
    let added_root = signed_in(
        &app,
        "POST",
        "/settings/movies/rootfolder",
        &cookie,
        Some(&format!("path={}", root.replace('/', "%2F"))),
    )
    .await;
    assert_eq!(
        added_root.location.as_deref(),
        Some("/settings/movies?notice=added")
    );
    let settings = signed_in(&app, "GET", "/settings/movies", &cookie, None).await;
    assert!(settings.body.contains(&root), "{}", settings.body);
    assert!(settings.body.contains("HD-1080p"), "the movie profiles");
    let shows = signed_in(&app, "GET", "/settings/mediamanagement", &cookie, None).await;
    assert!(!shows.body.contains(&root), "not a series root folder");

    // Look up, then add.
    let page = signed_in(
        &app,
        "GET",
        "/movies/add?term=possible+heist",
        &cookie,
        None,
    )
    .await;
    assert_eq!(page.status, StatusCode::OK, "{}", page.body);
    assert!(page.body.contains("Possible Heist"), "{}", page.body);
    assert!(
        page.body.contains(r#"selected>HD-1080p</option>"#),
        "Radarr's starting profile"
    );
    let form = format!(
        "term=possible&tmdbId={MOVIE}&title=Possible+Heist&rootFolderPath={}&qualityProfileId=4&minimumAvailability=released&monitored=on",
        root.replace('/', "%2F")
    );
    let added = signed_in(&app, "POST", "/movies/add", &cookie, Some(&form)).await;
    assert_eq!(added.status, StatusCode::SEE_OTHER, "{}", added.body);
    let slug = format!("possible-heist-{MOVIE}");
    assert_eq!(added.location, Some(format!("/movies/{slug}?notice=added")));
    let twice = signed_in(&app, "POST", "/movies/add", &cookie, Some(&form)).await;
    assert_eq!(twice.status, StatusCode::BAD_REQUEST);
    assert!(
        twice.body.contains("Already in your library"),
        "the result now links to the library: {}",
        twice.body
    );

    let details = signed_in(
        &app,
        "GET",
        &format!("/movies/{slug}?notice=added"),
        &cookie,
        None,
    )
    .await;
    assert_eq!(details.status, StatusCode::OK);
    assert!(details.body.contains("Movie added."));
    assert!(details.body.contains("PG-13"));
    assert!(
        details
            .body
            .contains(&format!("{root}/Possible Heist (2021)"))
    );
    let index = signed_in(&app, "GET", "/movies", &cookie, None).await;
    assert!(index.body.contains("Possible Heist"));
    assert!(index.body.contains("HD-1080p"));
    assert!(
        index.body.contains(r#"class="episode-state "#)
            && !index.body.contains(r#"episode-state downloaded"#),
        "the index shows the movie has no file: {}",
        index.body
    );

    // Monitoring, refresh, edit.
    let toggled = signed_in(
        &app,
        "POST",
        &format!("/movies/{slug}/monitor"),
        &cookie,
        Some(""),
    )
    .await;
    assert_eq!(toggled.status, StatusCode::SEE_OTHER, "{}", toggled.body);
    assert_eq!(api_json(&app, "/api/v3/movie").await[0]["monitored"], false);
    let refreshed = signed_in(
        &app,
        "POST",
        &format!("/movies/{slug}/command"),
        &cookie,
        Some("name=RefreshMovie"),
    )
    .await;
    assert_eq!(
        refreshed.location,
        Some(format!("/movies/{slug}?notice=RefreshMovie"))
    );
    let edit = signed_in(&app, "GET", &format!("/movies/{slug}/edit"), &cookie, None).await;
    assert!(edit.body.contains("Minimum Availability"));
    let saved = signed_in(
        &app,
        "POST",
        &format!("/movies/{slug}/edit"),
        &cookie,
        Some(&format!(
            "monitored=on&minimumAvailability=announced&qualityProfileId=5&path={}",
            format!("{root}/Possible Heist (2021)")
                .replace('/', "%2F")
                .replace(' ', "+")
        )),
    )
    .await;
    assert_eq!(saved.status, StatusCode::SEE_OTHER, "{}", saved.body);
    let movie = api_json(&app, "/api/v3/movie").await;
    assert_eq!(movie[0]["minimumAvailability"], "announced");
    assert_eq!(movie[0]["qualityProfileId"], 5);
    assert_eq!(movie[0]["monitored"], true);

    // The title it goes by, chosen among its others (D191).
    assert!(
        !edit.body.contains(r#"name="title""#),
        "only TMDB's title yet"
    );
    sqlx::query(
        "INSERT INTO movie_alternative_titles (movie_id, title, clean_title) \
         SELECT id, 'Le Casse Possible', 'lecassepossible' FROM movies",
    )
    .execute(&pool)
    .await
    .unwrap();
    let edit = signed_in(&app, "GET", &format!("/movies/{slug}/edit"), &cookie, None).await;
    assert!(
        edit.body.contains(r#"<option value="Le Casse Possible">"#)
            && edit.body.contains("Possible Heist (TMDB)"),
        "{}",
        edit.body
    );
    let form = |title: &str| {
        format!(
            "title={title}&monitored=on&minimumAvailability=announced&qualityProfileId=5&path={}",
            format!("{root}/Possible Heist (2021)")
                .replace('/', "%2F")
                .replace(' ', "+")
        )
    };
    let refused = signed_in(
        &app,
        "POST",
        &format!("/movies/{slug}/edit"),
        &cookie,
        Some(&form("Nope")),
    )
    .await;
    assert_eq!(refused.status, StatusCode::BAD_REQUEST);
    assert!(
        refused.body.contains("one of this movie&#39;s titles"),
        "{}",
        refused.body
    );
    let chosen = signed_in(
        &app,
        "POST",
        &format!("/movies/{slug}/edit"),
        &cookie,
        Some(&form("Le+Casse+Possible")),
    )
    .await;
    assert_eq!(chosen.status, StatusCode::SEE_OTHER, "{}", chosen.body);
    assert_eq!(
        api_json(&app, "/api/v3/movie").await[0]["title"],
        "Le Casse Possible"
    );
    let edit = signed_in(&app, "GET", &format!("/movies/{slug}/edit"), &cookie, None).await;
    assert!(
        edit.body
            .contains(r#"<option value="Le Casse Possible" selected>"#),
        "{}",
        edit.body
    );
    let cleared = signed_in(
        &app,
        "POST",
        &format!("/movies/{slug}/edit"),
        &cookie,
        Some(&form("")),
    )
    .await;
    assert_eq!(cleared.status, StatusCode::SEE_OTHER, "{}", cleared.body);
    assert_eq!(
        api_json(&app, "/api/v3/movie").await[0]["title"],
        "Possible Heist"
    );

    // Interactive search, with no movie indexers to ask.
    let search = signed_in(
        &app,
        "GET",
        &format!("/movies/{slug}/search"),
        &cookie,
        None,
    )
    .await;
    assert_eq!(search.status, StatusCode::OK, "{}", search.body);
    assert!(search.body.contains("Interactive Search: Possible Heist"));
    assert!(search.body.contains("Possible Heist (2021)"));
    assert!(search.body.contains("No indexers to search"));
    assert!(search.body.contains("Back to Movie"));
    let stale = signed_in(
        &app,
        "POST",
        &format!("/movies/{slug}/search/grab"),
        &cookie,
        Some("guid=gone&indexerId=1"),
    )
    .await;
    assert_eq!(stale.status, StatusCode::BAD_REQUEST);
    assert!(stale.body.contains("try searching again"), "{}", stale.body);

    // A release blocklisted from the results (D191).
    let indexer = indexer_support::FakeIndexer::start().await;
    indexer.with(|state| {
        state.feed = format!(
            r#"<rss version="2.0" xmlns:torznab="http://torznab.com/schemas/2015/feed"><channel><item><title>Possible.Heist.2021.1080p.WEB-DL-GRP</title><guid>heist</guid>
<pubDate>Sat, 14 Mar 2015 17:10:42 -0400</pubDate>
<enclosure url="{}/download/heist.torrent" length="1073741824" type="application/x-bittorrent"/>
<torznab:attr name="seeders" value="9"/><torznab:attr name="tmdbid" value="{MOVIE}"/></item></channel></rss>"#,
            indexer.base_url()
        );
    });
    let (status, created) = api_post(
        &app,
        "/api/v3/indexer?skipTesting=true",
        &json!({
            "name": "Fake movie tracker", "implementation": "Torznab", "configContract": "TorznabSettings",
            "enableRss": true, "enableAutomaticSearch": true, "enableInteractiveSearch": true,
            "priority": 25, "downloadClientId": 0, "tags": [],
            "fields": [{"name": "baseUrl", "value": indexer.base_url()}, {"name": "apiPath", "value": "/api"},
                       {"name": "apiKey", "value": "key"}, {"name": "categories", "value": [2000]}]
        }),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{created}");
    let search = signed_in(
        &app,
        "GET",
        &format!("/movies/{slug}/search"),
        &cookie,
        None,
    )
    .await;
    assert!(
        search.body.contains("Possible.Heist.2021.1080p.WEB-DL-GRP")
            && search
                .body
                .contains(&format!("/movies/{slug}/search/blocklist")),
        "{}",
        search.body
    );
    let blocked = signed_in(
        &app,
        "POST",
        &format!("/movies/{slug}/search/blocklist"),
        &cookie,
        Some(&format!("guid=heist&indexerId={}", created["id"])),
    )
    .await;
    assert_eq!(
        blocked.location.as_deref(),
        Some(format!("/movies/{slug}?notice=blocklisted").as_str()),
        "{}",
        blocked.body
    );
    let blocklist = api_json(&app, "/api/v3/blocklist?page=1&pageSize=10").await;
    assert_eq!(
        blocklist["records"][0]["sourceTitle"], "Possible.Heist.2021.1080p.WEB-DL-GRP",
        "{blocklist}"
    );
    assert_eq!(blocklist["records"][0]["indexer"], "Fake movie tracker");
    let search = signed_in(
        &app,
        "GET",
        &format!("/movies/{slug}/search"),
        &cookie,
        None,
    )
    .await;
    assert!(
        search.body.contains("Release is blocklisted"),
        "{}",
        search.body
    );
    let shown = signed_in(
        &app,
        "GET",
        &format!("/movies/{slug}?notice=blocklisted"),
        &cookie,
        None,
    )
    .await;
    assert!(shown.body.contains("Release blocklisted"), "{}", shown.body);
    // The rest of the test searches with no indexer.
    let request = Request::delete(format!("/api/v3/indexer/{}", created["id"]))
        .header("X-Api-Key", "k".repeat(32))
        .body(Body::empty())
        .unwrap();
    let removed = app.clone().oneshot(request).await.unwrap();
    assert_eq!(removed.status(), StatusCode::OK);

    // Versions (D186): added, refused when the name is taken or bad,
    // changed and removed; the Radarr API never shows them.
    let profile = api_json(&app, "/api/v3/qualityprofile").await[0]["id"].clone();
    let add_version = |form: String| {
        let (app, cookie, slug) = (app.clone(), cookie.clone(), slug.clone());
        async move {
            signed_in(
                &app,
                "POST",
                &format!("/movies/{slug}/versions"),
                &cookie,
                Some(&form),
            )
            .await
        }
    };
    let added = add_version(format!(
        "name=2160p&qualityProfileId={profile}&monitored=on"
    ))
    .await;
    assert_eq!(
        added.location.as_deref(),
        Some(format!("/movies/{slug}?notice=versionAdded").as_str())
    );
    let taken = add_version(format!("name=2160P&qualityProfileId={profile}")).await;
    assert_eq!(taken.status, StatusCode::BAD_REQUEST);
    assert!(
        taken.body.contains("already has a version"),
        "{}",
        taken.body
    );
    let bad = add_version(format!("name=a%2Fb&qualityProfileId={profile}")).await;
    assert_eq!(bad.status, StatusCode::BAD_REQUEST);
    assert!(bad.body.contains("1 to 32 letters"), "{}", bad.body);
    let page = signed_in(&app, "GET", &format!("/movies/{slug}"), &cookie, None).await;
    assert!(
        page.body.contains("<td>2160p</td>")
            && page
                .body
                .contains(r#"<span class="episode-state missing">Missing</span>"#),
        "{}",
        page.body
    );
    let version: i32 = denkeeper_db::sqlx::query_scalar("SELECT id FROM movie_versions")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert!(
        page.body
            .contains(&format!("/movies/{slug}/versions/{version}/delete"))
    );
    let saved = signed_in(
        &app,
        "POST",
        &format!("/movies/{slug}/versions/{version}"),
        &cookie,
        Some(&format!("name=4K+HDR&qualityProfileId={profile}")),
    )
    .await;
    assert_eq!(
        saved.location.as_deref(),
        Some(format!("/movies/{slug}?notice=versionSaved").as_str())
    );
    let page = signed_in(&app, "GET", &format!("/movies/{slug}"), &cookie, None).await;
    assert!(
        page.body.contains("4K HDR") && page.body.contains("Unmonitored"),
        "{}",
        page.body
    );
    let listed = api_json(&app, "/api/v3/movie").await;
    assert!(!listed.to_string().contains("4K HDR"), "{listed}");
    // The version's file: shown, and deleted to the recycle bin.
    let movie_id: i32 = listed[0]["id"].as_i64().unwrap().try_into().unwrap();
    let movie_folder = std::path::PathBuf::from(listed[0]["path"].as_str().unwrap());
    std::fs::create_dir_all(&movie_folder).unwrap();
    let version_file = movie_folder.join("Possible Heist (2021) - 4K HDR.mkv");
    std::fs::write(&version_file, vec![1_u8; 4096]).unwrap();
    let mut connection = pool.acquire().await.unwrap();
    denkeeper_db::movies::insert_movie_version_file(
        &mut connection,
        version,
        &denkeeper_db::movies::NewMovieFile {
            movie_id,
            relative_path: "Possible Heist (2021) - 4K HDR.mkv".to_owned(),
            size: 4096,
            scene_name: None,
            release_group: None,
            edition: None,
            original_file_path: None,
            indexer_flags: 0,
            indexer: None,
            quality_id: 19,
            revision_version: 1,
            revision_real: 0,
            revision_is_repack: false,
            languages: vec![1],
        },
    )
    .await
    .unwrap();
    drop(connection);
    let page = signed_in(&app, "GET", &format!("/movies/{slug}"), &cookie, None).await;
    assert!(
        page.body.contains("Possible Heist (2021) - 4K HDR.mkv")
            && page.body.contains("4 KiB")
            && page
                .body
                .contains(&format!("/versions/{version}/file/delete")),
        "{}",
        page.body
    );
    // A new name renames the version's file with it (D192), and back.
    for (name, form) in [("4K DV", "4K+DV"), ("4K HDR", "4K+HDR")] {
        let renamed = signed_in(
            &app,
            "POST",
            &format!("/movies/{slug}/versions/{version}"),
            &cookie,
            Some(&format!("name={form}&qualityProfileId={profile}")),
        )
        .await;
        assert_eq!(
            renamed.location.as_deref(),
            Some(format!("/movies/{slug}?notice=versionSaved").as_str()),
            "{}",
            renamed.body
        );
        let relative = format!("Possible Heist (2021) - {name}.mkv");
        assert!(movie_folder.join(&relative).exists(), "{relative}");
        let recorded = denkeeper_db::movies::movie_version_files(&pool, &[movie_id])
            .await
            .unwrap();
        assert_eq!(recorded[0].file.relative_path, relative);
    }
    assert!(
        !movie_folder
            .join("Possible Heist (2021) - 4K DV.mkv")
            .exists()
    );
    let deleted = signed_in(
        &app,
        "POST",
        &format!("/movies/{slug}/versions/{version}/file/delete"),
        &cookie,
        Some(""),
    )
    .await;
    assert_eq!(
        deleted.location.as_deref(),
        Some(format!("/movies/{slug}?notice=fileDeleted").as_str()),
        "{}",
        deleted.body
    );
    assert!(!version_file.exists());
    assert!(
        denkeeper_db::movies::movie_version_files(&pool, &[movie_id])
            .await
            .unwrap()
            .is_empty()
    );
    let search = signed_in(
        &app,
        "GET",
        &format!("/movies/{slug}/versions/{version}/search"),
        &cookie,
        None,
    )
    .await;
    assert_eq!(search.status, StatusCode::OK, "{}", search.body);
    assert!(
        search.body.contains("version 4K HDR") && search.body.contains("No indexers to search"),
        "{}",
        search.body
    );
    let stale = signed_in(
        &app,
        "POST",
        &format!("/movies/{slug}/versions/{version}/search/grab"),
        &cookie,
        Some("guid=gone&indexerId=1"),
    )
    .await;
    assert_eq!(stale.status, StatusCode::BAD_REQUEST);
    assert!(stale.body.contains("try searching again"), "{}", stale.body);
    let automatic = signed_in(
        &app,
        "POST",
        &format!("/movies/{slug}/versions/{version}/search"),
        &cookie,
        Some(""),
    )
    .await;
    assert_eq!(
        automatic.location.as_deref(),
        Some(format!("/movies/{slug}?notice=MoviesSearch").as_str()),
        "{}",
        automatic.body
    );
    let queued: serde_json::Value = sqlx::query_scalar(
        "SELECT body FROM commands WHERE name = 'MovieVersionsSearch' ORDER BY id DESC LIMIT 1",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(queued["versionIds"], serde_json::json!([version]));
    let unknown = signed_in(
        &app,
        "POST",
        &format!("/movies/{slug}/versions/{}/search", version + 1),
        &cookie,
        Some(""),
    )
    .await;
    assert_eq!(unknown.status, StatusCode::NOT_FOUND);
    let missing = signed_in(
        &app,
        "GET",
        &format!("/movies/{slug}/versions/{}/search", version + 1),
        &cookie,
        None,
    )
    .await;
    assert_eq!(missing.status, StatusCode::NOT_FOUND);
    let removed = signed_in(
        &app,
        "POST",
        &format!("/movies/{slug}/versions/{version}/delete"),
        &cookie,
        Some(""),
    )
    .await;
    assert_eq!(
        removed.location.as_deref(),
        Some(format!("/movies/{slug}?notice=versionDeleted").as_str())
    );
    let left: i64 = denkeeper_db::sqlx::query_scalar("SELECT count(*) FROM movie_versions")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(left, 0);

    // The list's filter, sorting and select mode.
    let id = api_json(&app, "/api/v3/movie").await[0]["id"].clone();
    let downloaded = signed_in(&app, "GET", "/movies?filter=downloaded", &cookie, None).await;
    assert!(
        downloaded.body.contains("No movies match the filter")
            && downloaded.body.contains("Filter: Downloaded")
            && !downloaded.body.contains(r#"href="/movies/possible-heist"#),
        "{}",
        downloaded.body
    );
    // Custom filters with OR (D189), the movies' own.
    let filters = signed_in(&app, "GET", "/movies/filters", &cookie, None).await;
    assert!(
        filters.body.contains("No custom filters yet") && filters.body.contains("Back to Movies"),
        "{}",
        filters.body
    );
    let form = signed_in(&app, "GET", "/movies/filters/new", &cookie, None).await;
    assert!(
        form.body
            .contains(r#"<option value="imdbRating">IMDb Rating</option>"#),
        "Radarr's fields: {}",
        form.body
    );
    let nope = signed_in(
        &app,
        "POST",
        "/movies/filters/save",
        &cookie,
        Some("id=0&label=Nope&key_0=title&type_0=contains&value_0=zzz&action=save"),
    )
    .await;
    let nope_page = nope.location.clone().unwrap();
    let shown = signed_in(&app, "GET", &nope_page, &cookie, None).await;
    assert!(
        shown.body.contains("Filter: Nope") && shown.body.contains("No movies match the filter"),
        "{}",
        shown.body
    );
    let either = signed_in(
        &app,
        "POST",
        "/movies/filters/save",
        &cookie,
        Some(
            "id=0&label=Either&key_0=title&type_0=contains&value_0=zzz\
             &join_1=or&key_1=year&type_1=greaterThan&value_1=1900&action=save",
        ),
    )
    .await;
    let shown = signed_in(&app, "GET", &either.location.unwrap(), &cookie, None).await;
    assert!(
        shown.body.contains("Filter: Either")
            && shown.body.contains(r#"href="/movies/possible-heist"#),
        "either group: {}",
        shown.body
    );
    assert!(shown.body.contains(">Nope</a>"), "saved ones in the menu");
    let saved = api_json(&app, "/api/v3/customfilter").await;
    assert_eq!(saved[1]["type"], "movieIndex");
    assert_eq!(saved[1]["filters"][1]["group"], 1);
    let series_filters = signed_in(&app, "GET", "/series/filters", &cookie, None).await;
    assert!(
        series_filters.body.contains("No custom filters yet"),
        "the series' list keeps its own"
    );

    let sorted = signed_in(&app, "GET", "/movies?sort=year&dir=desc", &cookie, None).await;
    assert!(
        sorted.body.contains("Possible Heist")
            && sorted
                .body
                .contains(r#"href="/movies?sort=year">Year <span aria-hidden="true">"#),
        "the year heading sorts the other way next: {}",
        sorted.body
    );
    let selecting = signed_in(&app, "GET", "/movies?select=1", &cookie, None).await;
    assert!(
        selecting
            .body
            .contains(&format!(r#"name="ids" value="{id}" form="movie-select""#)),
        "{}",
        selecting.body
    );
    let none = signed_in(&app, "POST", "/movies/select", &cookie, Some("action=edit")).await;
    assert_eq!(
        none.location.as_deref(),
        Some("/movies?select=1&notice=noneSelected")
    );
    let searched = signed_in(
        &app,
        "POST",
        "/movies/select",
        &cookie,
        Some(&format!("action=search&ids={id}")),
    )
    .await;
    assert_eq!(
        searched.location.as_deref(),
        Some("/movies?select=1&notice=searching")
    );
    let commands = api_json(&app, "/api/v3/command").await;
    let search = commands
        .as_array()
        .unwrap()
        .iter()
        .find(|command| command["name"] == "MoviesSearch")
        .expect("MoviesSearch queued");
    assert_eq!(search["body"]["movieIds"], json!([id]));
    let options = signed_in(
        &app,
        "POST",
        "/movies/select",
        &cookie,
        Some(&format!("action=edit&ids={id}")),
    )
    .await;
    assert!(
        options.body.contains("Edit Selected Movies") && options.body.contains("Possible Heist"),
        "{}",
        options.body
    );
    let edited = signed_in(
        &app,
        "POST",
        "/movies/select/apply",
        &cookie,
        Some(&format!(
            "action=edit&ids={id}&monitored=false&qualityProfileId=&minimumAvailability=inCinemas&rootFolderPath="
        )),
    )
    .await;
    assert_eq!(
        edited.location.as_deref(),
        Some("/movies?select=1&notice=edited")
    );
    let movie = api_json(&app, "/api/v3/movie").await;
    assert_eq!(movie[0]["monitored"], false);
    assert_eq!(movie[0]["minimumAvailability"], "inCinemas");
    let reloaded = signed_in(&app, "GET", "/movies/select/apply", &cookie, None).await;
    assert_eq!(reloaded.location.as_deref(), Some("/movies?select=1"));

    // Rename Files previews each file's new name first (D191).
    let movie_id: i32 = id.as_i64().unwrap().try_into().unwrap();
    let mut connection = pool.acquire().await.unwrap();
    denkeeper_db::movies::NewMovieFile {
        movie_id,
        relative_path: "odd name.mkv".to_owned(),
        size: 4096,
        scene_name: None,
        release_group: None,
        edition: None,
        original_file_path: None,
        indexer_flags: 0,
        indexer: None,
        quality_id: 7,
        revision_version: 1,
        revision_real: 0,
        revision_is_repack: false,
        languages: vec![1],
    }
    .insert(&mut connection)
    .await
    .unwrap();
    drop(connection);
    let mut naming = api_json(&app, "/api/v3/config/naming").await;
    naming["renameMovies"] = json!(true);
    let request = Request::put("/api/v3/config/naming/1")
        .header("X-Api-Key", "k".repeat(32))
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(naming.to_string()))
        .unwrap();
    let saved = app.clone().oneshot(request).await.unwrap();
    assert_eq!(saved.status(), StatusCode::ACCEPTED);
    let preview = signed_in(
        &app,
        "POST",
        "/movies/select",
        &cookie,
        Some(&format!("action=rename&ids={id}")),
    )
    .await;
    assert!(
        preview.body.contains("Rename Files")
            && preview.body.contains("<td>odd name.mkv</td>")
            && preview.body.contains("Possible Heist (2021)"),
        "{}",
        preview.body
    );
    let renamed = signed_in(
        &app,
        "POST",
        "/movies/select/apply",
        &cookie,
        Some(&format!("action=rename&ids={id}")),
    )
    .await;
    assert_eq!(
        renamed.location.as_deref(),
        Some("/movies?select=1&notice=renaming")
    );
    let commands = api_json(&app, "/api/v3/command").await;
    let rename = commands
        .as_array()
        .unwrap()
        .iter()
        .find(|command| command["name"] == "RenameMovie")
        .expect("RenameMovie queued");
    assert_eq!(rename["body"]["movieIds"], json!([id]));

    // Delete.
    let confirm = signed_in(
        &app,
        "GET",
        &format!("/movies/{slug}/delete"),
        &cookie,
        None,
    )
    .await;
    assert!(confirm.body.contains("Delete Movie Folder"));
    assert!(confirm.body.contains("Add List Exclusion"));
    let deleted = signed_in(
        &app,
        "POST",
        &format!("/movies/{slug}/delete"),
        &cookie,
        Some("addImportExclusion=on"),
    )
    .await;
    assert_eq!(deleted.location.as_deref(), Some("/movies"));
    assert_eq!(api_json(&app, "/api/v3/movie").await, json!([]));
    let excluded = api_json(&app, "/api/v3/exclusions").await;
    assert_eq!(excluded.as_array().unwrap().len(), 1, "{excluded}");
    let gone = signed_in(&app, "GET", &format!("/movies/{slug}"), &cookie, None).await;
    assert_eq!(gone.status, StatusCode::NOT_FOUND);
}

/// A finished command, as the worker would start it.
fn movie_command(name: &str, body: Value) -> denkeeper_db::commands::Command {
    use denkeeper_db::commands::{Command, CommandResult, Priority, Status, Trigger};
    Command {
        id: 1,
        name: name.to_owned(),
        body,
        priority: Priority::Normal,
        trigger: Trigger::Manual,
        status: Status::Started,
        result: CommandResult::Unknown,
        message: None,
        exception: None,
        requires_disk_access: false,
        is_exclusive: false,
        is_long_running: false,
        send_updates_to_client: true,
        update_scheduled_task: true,
        client_user_agent: None,
        queued_at: chrono::Utc::now(),
        started_at: None,
        ended_at: None,
        state_changed_at: chrono::Utc::now(),
        attempts: 1,
        max_attempts: 1,
        suppress_messages: false,
    }
}

/// Movies > Discover: TMDB's trending and popular movies filtered and
/// sorted, the selected ones added or excluded (D164).
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn movies_are_discovered_added_and_excluded_through_the_page(pool: PgPool) {
    setup(&pool).await;
    let fake = FakeTmdb::start().await;
    fake.serve(
        "/trending/movie/week",
        json!({"results": [
            {"id": 920_030, "title": "Trendy Heist", "release_date": "2024-01-01", "popularity": 50.0},
            {"id": 920_031, "title": "Quiet Heist", "release_date": "2019-05-01", "popularity": 80.0}
        ]}),
    );
    fake.serve(
        "/movie/popular",
        json!({"results": [
            {"id": 920_032, "title": "Popular Heist", "release_date": "2020-02-02", "popularity": 90.0}
        ]}),
    );
    fake.serve(
        "/movie/920030",
        json!({"id": 920_030, "imdb_id": "tt9100030", "title": "Trendy Heist",
               "release_date": "2024-01-01", "runtime": 101}),
    );
    let app = app_with_tmdb(&pool, "", Some(tmdb_client(&fake)));
    let cookie = sign_in(&app, false).await;
    let disk = tempfile::tempdir().unwrap();
    let root = disk.path().display().to_string();
    let (status, _) = api_post(&app, "/api/v3/rootfolder", &json!({"path": root})).await;
    assert_eq!(status, StatusCode::CREATED);

    let page = signed_in(&app, "GET", "/movies/discover", &cookie, None).await;
    assert_eq!(page.status, StatusCode::OK, "{}", page.body);
    let order: Vec<usize> = ["Popular Heist", "Quiet Heist", "Trendy Heist"]
        .iter()
        .map(|title| {
            page.body
                .find(title)
                .unwrap_or_else(|| panic!("{title}: {}", page.body))
        })
        .collect();
    assert!(order.is_sorted(), "by popularity, descending: {order:?}");
    assert!(
        page.body.contains(r#"href="/movies/discover""#),
        "the sidebar"
    );
    let trending = signed_in(
        &app,
        "GET",
        "/movies/discover?options=1&filter=all&sort=title&trending=on",
        &cookie,
        None,
    )
    .await;
    assert!(!trending.body.contains("Popular Heist"), "popular left out");
    assert!(
        trending.body.find("Quiet Heist").unwrap() < trending.body.find("Trendy Heist").unwrap(),
        "by title"
    );

    let added = signed_in(
        &app,
        "POST",
        "/movies/discover",
        &cookie,
        Some(&format!(
            "tmdbId=920030&monitor=movieOnly&qualityProfileId=4&minimumAvailability=released\
             &rootFolderPath={}&intent=add",
            root.replace('/', "%2F")
        )),
    )
    .await;
    assert_eq!(added.status, StatusCode::SEE_OTHER, "{}", added.body);
    assert_eq!(added.location.as_deref(), Some("/movies/discover?added=1"));
    let movies = api_json(&app, "/api/v3/movie").await;
    assert_eq!(movies[0]["tmdbId"], 920_030);
    assert_eq!(movies[0]["monitored"], true);

    let excluded = signed_in(
        &app,
        "POST",
        "/movies/discover",
        &cookie,
        Some("tmdbId=920031&intent=exclude"),
    )
    .await;
    assert_eq!(
        excluded.location.as_deref(),
        Some("/movies/discover?excluded=1")
    );
    let exclusions = api_json(&app, "/api/v3/exclusions").await;
    assert_eq!(exclusions[0]["tmdbId"], 920_031);
    assert_eq!(exclusions[0]["movieTitle"], "Quiet Heist");
    assert_eq!(exclusions[0]["movieYear"], 2019);

    // The default filter leaves out what is in the library or excluded.
    let page = signed_in(&app, "GET", "/movies/discover?added=1", &cookie, None).await;
    assert!(page.body.contains("Movies added: 1."));
    assert!(page.body.contains("Popular Heist"));
    assert!(!page.body.contains("Quiet Heist"));
    assert!(!page.body.contains("Trendy Heist"));
    let all = signed_in(
        &app,
        "GET",
        "/movies/discover?options=1&filter=all&trending=on&popular=on",
        &cookie,
        None,
    )
    .await;
    assert!(all.body.contains("Excluded"));
    assert!(
        all.body
            .contains(r#"<a href="/movies/trendy-heist-920030">Trendy Heist</a>"#),
        "{}",
        all.body
    );
}

/// Settings > Movies > Import Lists: Radarr's lists, their options and
/// the movie exclusions (D163).
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn movie_import_lists_are_managed_through_the_pages(pool: PgPool) {
    setup(&pool).await;
    let app = app_with_tmdb(&pool, "", None);
    let cookie = sign_in(&app, false).await;
    let disk = tempfile::tempdir().unwrap();
    let root = disk.path().display().to_string();
    let (status, _) = api_post(&app, "/api/v3/rootfolder", &json!({"path": root})).await;
    assert_eq!(status, StatusCode::CREATED);
    let here = "/settings/movies/importlists";
    let page = signed_in(&app, "GET", here, &cookie, None).await;
    assert_eq!(page.status, StatusCode::OK);
    for text in [
        "Movie Import Lists",
        "StevenLu Custom",
        "Remove and Delete",
        "No exclusions.",
    ] {
        assert!(page.body.contains(text), "{text}: {}", page.body);
    }
    let settings = signed_in(&app, "GET", "/settings/movies", &cookie, None).await;
    assert!(
        settings
            .body
            .contains(r#"href="/settings/movies/importlists""#)
    );

    let new = signed_in(
        &app,
        "GET",
        &format!("{here}/new?implementation=RSSImport"),
        &cookie,
        None,
    )
    .await;
    assert_eq!(new.status, StatusCode::OK);
    assert!(
        new.body.contains(r#"<option value="movieOnly" selected>"#),
        "{}",
        new.body
    );
    assert!(new.body.contains(r#"<option value="released" selected>"#));
    let saved = signed_in(
        &app,
        "POST",
        &format!("{here}/save"),
        &cookie,
        Some(&format!(
            "implementation=RSSImport&name=Heist+Feed&enableAuto=on&monitor=movieAndCollection\
             &minimumAvailability=inCinemas&qualityProfileId=4&rootFolderPath={}\
             &field.link=https%3A%2F%2Frss.example%2Flist",
            root.replace('/', "%2F")
        )),
    )
    .await;
    assert_eq!(saved.status, StatusCode::SEE_OTHER, "{}", saved.body);
    assert_eq!(
        saved.location.as_deref(),
        Some("/settings/movies/importlists?notice=saved")
    );
    let lists = api_json(&app, "/api/v3/importlist").await;
    let list = &lists[0];
    assert_eq!(
        (
            &list["enabled"],
            &list["enableAuto"],
            &list["monitor"],
            &list["minimumAvailability"]
        ),
        (
            &json!(false),
            &json!(true),
            &json!("movieAndCollection"),
            &json!("inCinemas")
        )
    );
    assert_eq!(list["fields"][0]["value"], "https://rss.example/list");
    let id = list["id"].as_i64().unwrap();
    let edit = signed_in(&app, "GET", &format!("{here}/{id}"), &cookie, None).await;
    assert_eq!(edit.status, StatusCode::OK);
    assert!(edit.body.contains("Heist Feed"));
    let shows = signed_in(&app, "GET", "/settings/importlists", &cookie, None).await;
    assert!(
        !shows.body.contains("Heist Feed"),
        "the shows' lists are apart"
    );

    let level = signed_in(
        &app,
        "POST",
        &format!("{here}/sync/save"),
        &cookie,
        Some("listSyncLevel=keepAndUnmonitor"),
    )
    .await;
    assert_eq!(level.status, StatusCode::SEE_OTHER);
    let config = api_json(&app, "/api/v3/config/importlist").await;
    assert_eq!(config["listSyncLevel"], "keepAndUnmonitor");

    let exclude = |form: &'static str| {
        signed_in(
            &app,
            "POST",
            "/settings/movies/importlists/exclusion/save",
            &cookie,
            Some(form),
        )
    };
    let added = exclude("tmdbId=603&movieTitle=The+Matrix&movieYear=1999").await;
    assert_eq!(
        added.location.as_deref(),
        Some("/settings/movies/importlists?notice=excluded")
    );
    let again = exclude("tmdbId=603&movieTitle=The+Matrix").await;
    assert_eq!(
        again.location.as_deref(),
        Some("/settings/movies/importlists?notice=notexcluded")
    );
    let page = signed_in(&app, "GET", here, &cookie, None).await;
    assert!(page.body.contains("The Matrix"));
    assert!(page.body.contains("1999"));
    let exclusions = api_json(&app, "/api/v3/exclusions").await;
    let exclusion = exclusions[0]["id"].as_i64().unwrap();
    let removed = signed_in(
        &app,
        "POST",
        &format!("{here}/exclusion/{exclusion}/delete"),
        &cookie,
        Some(""),
    )
    .await;
    assert_eq!(removed.status, StatusCode::SEE_OTHER);
    assert_eq!(api_json(&app, "/api/v3/exclusions").await, json!([]));

    let deleted = signed_in(
        &app,
        "POST",
        &format!("{here}/{id}/delete"),
        &cookie,
        Some(""),
    )
    .await;
    assert_eq!(deleted.status, StatusCode::SEE_OTHER);
    assert_eq!(api_json(&app, "/api/v3/importlist").await, json!([]));
}

/// Settings > Music > Import Lists: Lidarr's lists and the music
/// exclusions (D177).
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn music_import_lists_are_managed_through_the_pages(pool: PgPool) {
    setup(&pool).await;
    let app = app_with_tmdb(&pool, "", None);
    let cookie = sign_in(&app, false).await;
    let disk = tempfile::tempdir().unwrap();
    let root = disk.path().display().to_string();
    let metadata = api_json(&app, "/api/v1/metadataprofile").await[0]["id"].clone();
    let quality = api_json(&app, "/api/v1/qualityprofile").await[0]["id"].clone();
    let (status, _) = api_post(
        &app,
        "/api/v1/rootfolder",
        &json!({"name": "Music", "path": root, "defaultMetadataProfileId": metadata,
                "defaultQualityProfileId": quality}),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
    let here = "/settings/music/importlists";
    let page = signed_in(&app, "GET", here, &cookie, None).await;
    assert_eq!(page.status, StatusCode::OK);
    for text in [
        "Music Import Lists",
        "Last.fm User",
        "MusicBrainz Series",
        "No exclusions.",
    ] {
        assert!(page.body.contains(text), "{text}: {}", page.body);
    }
    let settings = signed_in(&app, "GET", "/settings/music", &cookie, None).await;
    assert!(
        settings
            .body
            .contains(r#"href="/settings/music/importlists""#)
    );

    let new = signed_in(
        &app,
        "GET",
        &format!("{here}/new?implementation=LastFmUser"),
        &cookie,
        None,
    )
    .await;
    assert_eq!(new.status, StatusCode::OK);
    for text in [
        r#"<option value="entireArtist" selected>"#,
        r#"<option value="all" selected>"#,
        "Monitor existing albums",
        "Metadata Profile",
    ] {
        assert!(new.body.contains(text), "{text}: {}", new.body);
    }
    // Lidarr tests an enabled list as it saves it: a list served here.
    let list_url = {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let router = axum::Router::new().route(
            "/artists",
            axum::routing::get(|| async {
                axum::Json(json!([{"MusicBrainzId": "11111111-2222-3333-4444-555555555555"}]))
            }),
        );
        tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
        format!("http://127.0.0.1:{port}/artists")
    };
    let saved = signed_in(
        &app,
        "POST",
        &format!("{here}/save"),
        &cookie,
        Some(&format!(
            "implementation=CustomImport&name=Friends&enableAutomaticAdd=on&shouldSearch=on\
             &shouldMonitor=specificAlbum&monitorNewItems=new&qualityProfileId={quality}\
             &metadataProfileId={metadata}&rootFolderPath={}&field.baseUrl={}",
            root.replace('/', "%2F"),
            list_url.replace(':', "%3A").replace('/', "%2F")
        )),
    )
    .await;
    assert_eq!(saved.status, StatusCode::SEE_OTHER, "{}", saved.body);
    assert_eq!(
        saved.location.as_deref(),
        Some("/settings/music/importlists?notice=saved")
    );
    let lists = api_json(&app, "/api/v1/importlist").await;
    let list = &lists[0];
    for (key, value) in [
        ("enableAutomaticAdd", json!(true)),
        ("shouldMonitorExisting", json!(false)),
        ("shouldSearch", json!(true)),
        ("shouldMonitor", json!("specificAlbum")),
        ("monitorNewItems", json!("new")),
        ("rootFolderPath", json!(root)),
        ("qualityProfileId", quality.clone()),
        ("metadataProfileId", metadata.clone()),
    ] {
        assert_eq!(list[key], value, "{key}");
    }
    assert_eq!(list["fields"][0]["value"], list_url);
    let id = list["id"].as_i64().unwrap();
    let edit = signed_in(&app, "GET", &format!("{here}/{id}"), &cookie, None).await;
    assert_eq!(edit.status, StatusCode::OK);
    assert!(edit.body.contains("Friends"));
    assert!(
        edit.body
            .contains(r#"<option value="specificAlbum" selected>"#)
    );
    let movies = signed_in(&app, "GET", "/settings/movies/importlists", &cookie, None).await;
    assert!(
        !movies.body.contains("Friends"),
        "each library's lists apart"
    );

    let exclude = |form: &'static str| {
        signed_in(
            &app,
            "POST",
            "/settings/music/importlists/exclusion/save",
            &cookie,
            Some(form),
        )
    };
    let added =
        exclude("foreignId=11111111-2222-3333-4444-555555555555&artistName=Made+Up+Band").await;
    assert_eq!(
        added.location.as_deref(),
        Some("/settings/music/importlists?notice=excluded")
    );
    let again =
        exclude("foreignId=11111111-2222-3333-4444-555555555555&artistName=Made+Up+Band").await;
    assert_eq!(
        again.location.as_deref(),
        Some("/settings/music/importlists?notice=notexcludedmusic")
    );
    let page = signed_in(&app, "GET", here, &cookie, None).await;
    assert!(page.body.contains("Made Up Band"));
    assert!(page.body.contains("11111111-2222-3333-4444-555555555555"));
    let exclusions = api_json(&app, "/api/v1/importlistexclusion").await;
    let exclusion = exclusions[0]["id"].as_i64().unwrap();
    let removed = signed_in(
        &app,
        "POST",
        &format!("{here}/exclusion/{exclusion}/delete"),
        &cookie,
        Some(""),
    )
    .await;
    assert_eq!(removed.status, StatusCode::SEE_OTHER);
    assert_eq!(
        api_json(&app, "/api/v1/importlistexclusion").await,
        json!([])
    );

    let deleted = signed_in(
        &app,
        "POST",
        &format!("{here}/{id}/delete"),
        &cookie,
        Some(""),
    )
    .await;
    assert_eq!(deleted.status, StatusCode::SEE_OTHER);
    assert_eq!(api_json(&app, "/api/v1/importlist").await, json!([]));
}

/// Movies > Collections: the collections with their movies, one edited,
/// and a refresh queued (D158).
/// Movies on the calendar by their release days and in the movies'
/// Wanted lists, with Radarr's searches (D175).
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn movies_show_on_the_calendar_and_wanted_pages(pool: PgPool) {
    setup(&pool).await;
    let fake = FakeTmdb::start().await;
    fake.serve(
        &format!("/movie/{MOVIE}"),
        json!({"id": MOVIE, "imdb_id": "tt9100010", "title": "Possible Heist",
               "release_date": "2021-03-05", "runtime": 118,
               "release_dates": {"results": [{"iso_3166_1": "US", "release_dates": [
                   {"type": 3, "release_date": "2021-03-05T00:00:00.000Z", "certification": "PG-13"},
                   {"type": 4, "release_date": "2021-04-20T00:00:00.000Z", "certification": ""}]}]}}),
    );
    let app = app_with_tmdb(&pool, "", Some(tmdb_client(&fake)));
    let cookie = sign_in(&app, false).await;
    let disk = tempfile::tempdir().unwrap();
    let root = disk.path().display().to_string();
    let (status, _) = api_post(&app, "/api/v3/rootfolder", &json!({"path": root})).await;
    assert_eq!(status, StatusCode::CREATED);
    let (status, added) = api_post(
        &app,
        "/api/v3/movie",
        &json!({"tmdbId": MOVIE, "qualityProfileId": 4, "rootFolderPath": root}),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{added}");
    let movie_id = added["id"].as_i64().unwrap();

    // The calendar: on its cinema day, missing (available, no file).
    let page = signed_in(
        &app,
        "GET",
        "/calendar?view=month&date=2021-03-10&unmonitored=false",
        &cookie,
        None,
    )
    .await;
    assert_eq!(page.status, StatusCode::OK, "{}", page.body);
    assert!(
        page.body.contains(&format!(
            r#"<a class="calendar-event movie missing" href="/movies/possible-heist-{MOVIE}" title="Possible Heist (Cinemas)">"#
        )) && page.body.contains("Search for Missing (1)")
            && page.body.contains("/feed/v3/calendar/radarr.ics?apikey="),
        "{}",
        page.body
    );
    let page = signed_in(
        &app,
        "GET",
        "/calendar?view=agenda&date=2021-04-20",
        &cookie,
        None,
    )
    .await;
    assert!(
        page.body
            .contains(r#"<li class="agenda-episode movie missing">"#)
            && page.body.contains(r#"<span class="muted">Digital</span>"#),
        "{}",
        page.body
    );
    let searched = signed_in(
        &app,
        "POST",
        "/calendar/search",
        &cookie,
        Some("view=month&date=2021-03-10&unmonitored=false"),
    )
    .await;
    assert_eq!(
        searched.location.as_deref(),
        Some("/calendar?view=month&date=2021-03-10&unmonitored=false&notice=searching")
    );
    let queued: (String, Value) = sqlx::query_as(
        "SELECT name, body FROM commands WHERE name = 'MoviesSearch' ORDER BY id DESC LIMIT 1",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(queued.1["movieIds"], json!([movie_id]));

    // Wanted: the episodes' list links the movies'.
    let page = signed_in(&app, "GET", "/wanted/missing", &cookie, None).await;
    assert!(
        page.body
            .contains(r#"href="/wanted/movies/missing">Movies</a>"#)
    );
    let page = signed_in(&app, "GET", "/wanted/movies/missing", &cookie, None).await;
    assert_eq!(page.status, StatusCode::OK, "{}", page.body);
    assert!(
        page.body.contains(&format!(
            r#"<a href="/movies/possible-heist-{MOVIE}">Possible Heist</a>"#
        )) && page.body.contains("Mar 5 2021")
            && page.body.contains("Apr 20 2021"),
        "{}",
        page.body
    );
    let page = signed_in(&app, "GET", "/wanted/movies/cutoffunmet", &cookie, None).await;
    assert!(
        page.body.contains("No movies below their cutoff"),
        "{}",
        page.body
    );
    let searched = signed_in(
        &app,
        "POST",
        "/wanted/movies/search",
        &cookie,
        Some(&format!(
            "movieId={movie_id}&from=%2Fwanted%2Fmovies%2Fmissing&monitored=true"
        )),
    )
    .await;
    assert_eq!(
        searched.location.as_deref(),
        Some("/wanted/movies/missing?monitored=true&notice=MoviesSearch")
    );
    let all = signed_in(
        &app,
        "POST",
        "/wanted/movies/search",
        &cookie,
        Some("from=%2Fwanted%2Fmovies%2Fmissing&monitored=true"),
    )
    .await;
    assert_eq!(
        all.location.as_deref(),
        Some("/wanted/movies/missing?monitored=true&notice=MissingMoviesSearch"),
        "{}",
        all.body
    );
    let unmonitored = signed_in(
        &app,
        "POST",
        "/wanted/movies/selected",
        &cookie,
        Some(&format!(
            "back=%2Fwanted%2Fmovies%2Fmissing&action=unmonitor&ids={movie_id}"
        )),
    )
    .await;
    assert_eq!(
        unmonitored.location.as_deref(),
        Some("/wanted/movies/missing?notice=unmonitored")
    );
    assert_eq!(api_json(&app, "/api/v3/movie").await[0]["monitored"], false);
    let page = signed_in(&app, "GET", "/wanted/movies/missing", &cookie, None).await;
    assert!(page.body.contains("No missing movies"), "{}", page.body);
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn movie_collections_are_shown_and_edited_through_the_pages(pool: PgPool) {
    setup(&pool).await;
    let fake = FakeTmdb::start().await;
    fake.serve(
        &format!("/movie/{MOVIE}"),
        json!({"id": MOVIE, "imdb_id": "tt9100010", "title": "Possible Heist",
               "release_date": "2021-03-05", "runtime": 118}),
    );
    let app = app_with_tmdb(&pool, "", Some(tmdb_client(&fake)));
    let cookie = sign_in(&app, false).await;
    let disk = tempfile::tempdir().unwrap();
    let root = disk.path().display().to_string();
    let (status, _) = api_post(&app, "/api/v3/rootfolder", &json!({"path": root})).await;
    assert_eq!(status, StatusCode::CREATED);
    let (status, added) = api_post(
        &app,
        "/api/v3/movie",
        &json!({"tmdbId": MOVIE, "qualityProfileId": 4, "rootFolderPath": root}),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{added}");
    let empty = signed_in(&app, "GET", "/movies/collections", &cookie, None).await;
    assert_eq!(empty.status, StatusCode::OK);
    assert!(empty.body.contains("No collections yet"), "{}", empty.body);
    let part = |tmdb_id: i32, title: &str, year: i32| denkeeper_db::movies::CollectionPartInfo {
        tmdb_id,
        title: title.to_owned(),
        clean_title: title.to_lowercase().replace(' ', ""),
        sort_title: title.to_lowercase(),
        status: "released".to_owned(),
        overview: None,
        year,
        images: json!([]),
        ratings: json!({}),
    };
    let id = denkeeper_db::movies::add_movie_collection(
        &pool,
        &denkeeper_db::movies::CollectionInfo {
            tmdb_id: 920_001,
            title: "Possible Heist Collection".to_owned(),
            clean_title: "possibleheistcollection".to_owned(),
            sort_title: "possible heist collection".to_owned(),
            overview: Some("Every job.".to_owned()),
            images: json!([]),
            parts: vec![
                part(i32::try_from(MOVIE).unwrap(), "Possible Heist", 2021),
                part(920_010, "Possible Heist 2", 2023),
            ],
        },
        &denkeeper_db::movies::CollectionSettings {
            monitored: false,
            search_on_add: false,
            quality_profile_id: 4,
            minimum_availability: "released".to_owned(),
            root_folder_path: root.clone(),
            tags: Vec::new(),
        },
    )
    .await
    .unwrap()
    .unwrap();

    // The list: each movie, linked when in the library.
    let page = signed_in(&app, "GET", "/movies/collections", &cookie, None).await;
    assert!(
        page.body.contains("Possible Heist Collection"),
        "{}",
        page.body
    );
    assert!(page.body.contains("Every job."));
    assert!(page.body.contains("Unmonitored"));
    assert!(page.body.contains("1 missing"));
    assert!(
        page.body.contains(&format!(
            r#"<a href="/movies/possible-heist-{MOVIE}">Possible Heist</a>"#
        )),
        "{}",
        page.body
    );
    assert!(page.body.contains("Possible Heist 2"));
    assert!(
        page.body.contains(r#"href="/movies/collections""#),
        "the sidebar"
    );

    // One edited.
    let edit_uri = format!("/movies/collections/{id}/edit");
    let edit = signed_in(&app, "GET", &edit_uri, &cookie, None).await;
    assert_eq!(edit.status, StatusCode::OK);
    assert!(
        edit.body
            .contains(&format!(r#"<option value="{root}" selected>"#)),
        "{}",
        edit.body
    );
    let saved = signed_in(
        &app,
        "POST",
        &edit_uri,
        &cookie,
        Some(&format!(
            "monitored=on&searchOnAdd=on&qualityProfileId=4&minimumAvailability=inCinemas&rootFolderPath={}",
            root.replace('/', "%2F")
        )),
    )
    .await;
    assert_eq!(saved.status, StatusCode::SEE_OTHER, "{}", saved.body);
    assert_eq!(
        saved.location.as_deref(),
        Some("/movies/collections?notice=saved")
    );
    let stored = api_json(&app, &format!("/api/v3/collection/{id}")).await;
    assert_eq!(stored["monitored"], true);
    assert_eq!(stored["searchOnAdd"], true);
    assert_eq!(stored["minimumAvailability"], "inCinemas");
    let bad = signed_in(
        &app,
        "POST",
        &edit_uri,
        &cookie,
        Some("qualityProfileId=999&minimumAvailability=released&rootFolderPath=%2Fx"),
    )
    .await;
    assert_eq!(bad.status, StatusCode::BAD_REQUEST);
    assert!(
        bad.body.contains("Quality Profile does not exist"),
        "{}",
        bad.body
    );
    let missing = signed_in(
        &app,
        "GET",
        "/movies/collections/999999/edit",
        &cookie,
        None,
    )
    .await;
    assert_eq!(missing.status, StatusCode::NOT_FOUND);

    // A refresh by hand.
    let refresh = signed_in(
        &app,
        "POST",
        "/movies/collections/refresh",
        &cookie,
        Some(""),
    )
    .await;
    assert_eq!(
        refresh.location.as_deref(),
        Some("/movies/collections?notice=refresh")
    );
    let names: Vec<String> = sqlx::query_scalar("SELECT name FROM commands")
        .fetch_all(&pool)
        .await
        .unwrap();
    assert!(
        names.iter().any(|name| name == "RefreshCollections"),
        "{names:?}"
    );
    let noticed = signed_in(
        &app,
        "GET",
        "/movies/collections?notice=refresh",
        &cookie,
        None,
    )
    .await;
    assert!(noticed.body.contains("Collection refresh queued."));
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn a_movie_file_is_imported_shown_and_named_through_the_pages(pool: PgPool) {
    setup(&pool).await;
    let fake = FakeTmdb::start().await;
    fake.serve(
        &format!("/movie/{MOVIE}"),
        json!({"id": MOVIE, "imdb_id": "tt9100010", "title": "Possible Heist",
               "release_date": "2021-03-05", "runtime": 118, "overview": "One last job.",
               "genres": [{"id": 80, "name": "Crime"}]}),
    );
    let client = tmdb_client(&fake);
    let app = app_with_tmdb(&pool, "", Some(client.clone()));
    let cookie = sign_in(&app, false).await;
    let disk = tempfile::tempdir().unwrap();
    let root = disk.path().join("movies");
    std::fs::create_dir_all(&root).unwrap();
    let root = root.to_str().unwrap().to_owned();
    let (status, _) = api_post(&app, "/api/v3/rootfolder", &json!({"path": root})).await;
    assert_eq!(status, StatusCode::CREATED);
    let (status, added) = api_post(
        &app,
        "/api/v3/movie",
        &json!({"tmdbId": MOVIE, "title": "Possible Heist", "qualityProfileId": 4,
                "rootFolderPath": root, "monitored": true, "minimumAvailability": "released"}),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{added}");
    let slug = format!("possible-heist-{MOVIE}");

    // Settings > Movies > Naming, with Radarr's examples.
    let settings = signed_in(&app, "GET", "/settings/movies", &cookie, None).await;
    assert!(settings.body.contains(r#"href="/settings/movies/naming""#));
    assert!(
        settings
            .body
            .contains(r#"<option value="us" selected>United States</option>"#),
        "{}",
        settings.body
    );
    let country = signed_in(
        &app,
        "POST",
        "/settings/movies/metadata",
        &cookie,
        Some("certificationCountry=gb"),
    )
    .await;
    assert_eq!(
        country.location.as_deref(),
        Some("/settings/movies?notice=metadata"),
        "{}",
        country.body
    );
    assert_eq!(
        api_json(&app, "/api/v3/config/metadata").await["certificationCountry"],
        "gb"
    );
    let naming = signed_in(&app, "GET", "/settings/movies/naming", &cookie, None).await;
    assert_eq!(naming.status, StatusCode::OK, "{}", naming.body);
    assert!(naming.body.contains("Rename Movies"), "{}", naming.body);
    assert!(
        naming.body.contains(r#"value="smart" selected"#),
        "{}",
        naming.body
    );
    assert!(naming.body.contains("Example: <code>"), "{}", naming.body);
    let empty = signed_in(
        &app,
        "POST",
        "/settings/movies/naming",
        &cookie,
        Some("renameMovies=on&colonReplacementFormat=dash&standardMovieFormat=&movieFolderFormat=%7BMovie+Title%7D"),
    )
    .await;
    assert_eq!(empty.status, StatusCode::OK);
    assert!(empty.body.contains("standardMovieFormat"), "{}", empty.body);
    assert!(empty.body.contains("No valid example"), "{}", empty.body);
    let saved = signed_in(
        &app,
        "POST",
        "/settings/movies/naming",
        &cookie,
        Some("renameMovies=on&replaceIllegalCharacters=on&colonReplacementFormat=dash&standardMovieFormat=%7BMovie+Title%7D+%7BRelease+Year%7D+%7BQuality+Full%7D&movieFolderFormat=%7BMovie+Title%7D+%28%7BRelease+Year%7D%29"),
    )
    .await;
    assert_eq!(
        saved.location.as_deref(),
        Some("/settings/movies/naming?notice=saved"),
        "{}",
        saved.body
    );
    let stored = api_json(&app, "/api/v3/config/naming").await;
    assert_eq!(stored["renameMovies"], true);
    assert_eq!(stored["colonReplacementFormat"], "dash");
    assert_eq!(
        stored["standardMovieFormat"],
        "{Movie Title} {Release Year} {Quality Full}"
    );

    // The details page: no file yet, the commands and Manual Import.
    let details = signed_in(&app, "GET", &format!("/movies/{slug}"), &cookie, None).await;
    assert_eq!(details.status, StatusCode::OK, "{}", details.body);
    assert!(details.body.contains("No file yet."), "{}", details.body);
    let movie_id = added["id"].as_i64().unwrap();
    assert!(
        details
            .body
            .contains(&format!(r#"href="/movies/import?movieId={movie_id}""#)),
        "{}",
        details.body
    );
    for name in ["RescanMovie", "MoviesSearch", "RenameMovie"] {
        let queued = signed_in(
            &app,
            "POST",
            &format!("/movies/{slug}/command"),
            &cookie,
            Some(&format!("name={name}")),
        )
        .await;
        assert_eq!(
            queued.location,
            Some(format!("/movies/{slug}?notice={name}")),
            "{}",
            queued.body
        );
    }
    let commands = api_json(&app, "/api/v3/command").await;
    let names: Vec<&str> = commands
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|command| command["name"].as_str())
        .collect();
    assert!(names.contains(&"RescanMovie"), "{names:?}");
    let unknown = signed_in(
        &app,
        "POST",
        &format!("/movies/{slug}/command"),
        &cookie,
        Some("name=Backup"),
    )
    .await;
    assert_eq!(unknown.status, StatusCode::BAD_REQUEST);

    // Manual import of a download folder.
    let downloads = tempfile::tempdir().unwrap();
    let release = "Possible.Heist.2021.1080p.BluRay.x264-GROUP";
    let folder = downloads.path().join(release);
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::write(folder.join(format!("{release}.mkv")), vec![1_u8; 4096]).unwrap();
    std::fs::write(
        downloads.path().join("Unrelated.Film.1999.720p.mkv"),
        vec![1_u8; 512],
    )
    .unwrap();
    let path = downloads.path().to_str().unwrap().to_owned();
    let index = signed_in(&app, "GET", "/movies", &cookie, None).await;
    assert!(
        index.body.contains(r#"href="/movies/import""#),
        "the sidebar"
    );
    let listed = signed_in(
        &app,
        "GET",
        &format!("/movies/import?folder={}", path.replace('/', "%2F")),
        &cookie,
        None,
    )
    .await;
    assert_eq!(listed.status, StatusCode::OK, "{}", listed.body);
    assert!(
        listed.body.contains(&format!("{release}.mkv")),
        "{}",
        listed.body
    );
    assert!(
        listed.body.contains(&format!(
            r#"<option value="{movie_id}" selected>Possible Heist (2021)</option>"#
        )),
        "{}",
        listed.body
    );
    assert!(listed.body.contains("Unknown Movie"), "{}", listed.body);

    // Recheck keeps the unknown file unknown.
    let file = format!("{}/{release}.mkv", folder.to_str().unwrap());
    let stray = downloads.path().join("Unrelated.Film.1999.720p.mkv");
    let encode =
        |text: &str| -> String { url::form_urlencoded::byte_serialize(text.as_bytes()).collect() };
    let rows = format!(
        "folder={}&downloadId=&movieId=0&import_0=on&path_0={}&relativePath_0={}&folderName_0={release}&downloadId_0=&revisionVersion_0=1&revisionReal_0=0&movie_0={movie_id}&quality_0=7&language_0=1&releaseGroup_0=GROUP&indexerFlags_0=9&path_1={}&relativePath_1=Unrelated.Film.1999.720p.mkv&folderName_1=&downloadId_1=&revisionVersion_1=1&revisionReal_1=0&movie_1=0&quality_1=4&language_1=1&releaseGroup_1=&importMode=copy",
        encode(&path),
        encode(&file),
        encode(&format!("{release}/{release}.mkv")),
        encode(stray.to_str().unwrap()),
    );
    let rechecked = signed_in(
        &app,
        "POST",
        "/movies/import",
        &cookie,
        Some(&format!("{rows}&action=recheck")),
    )
    .await;
    assert_eq!(rechecked.status, StatusCode::OK, "{}", rechecked.body);
    assert!(
        rechecked.body.contains("Unknown Movie"),
        "{}",
        rechecked.body
    );
    assert!(
        rechecked.body.contains("Bluray-1080p"),
        "{}",
        rechecked.body
    );
    assert!(
        rechecked
            .body
            .contains(r#"<input type="hidden" name="indexerFlags_0" value="9">"#),
        "the rechecked row keeps its indexer flags: {}",
        rechecked.body
    );
    let imported = signed_in(
        &app,
        "POST",
        "/movies/import",
        &cookie,
        Some(&format!("{rows}&action=import")),
    )
    .await;
    assert_eq!(
        imported.location.as_deref(),
        Some("/system/tasks?queued=ManualImport"),
        "{}",
        imported.body
    );
    let commands = api_json(&app, "/api/v3/command").await;
    let queued = commands
        .as_array()
        .unwrap()
        .iter()
        .find(|command| command["name"] == "ManualImport")
        .expect("ManualImport queued")
        .clone();
    let body = queued["body"].clone();
    assert_eq!(body["files"][0]["movieId"], movie_id);
    assert_eq!(
        body["files"][0]["indexerFlags"], 9,
        "the row's indexer flags are posted: {body}"
    );
    assert_eq!(body["files"].as_array().unwrap().len(), 1);

    // Run it as the worker would; the file shows on the movie's page.
    let registry = denkeeper_server::commands::registry(pool.clone(), Some(client), None);
    registry
        .get("ManualImport")
        .unwrap()
        .start(movie_command("ManualImport", body))
        .await
        .unwrap();
    let details = signed_in(&app, "GET", &format!("/movies/{slug}"), &cookie, None).await;
    assert!(
        details
            .body
            .contains("Possible Heist 2021 Bluray-1080p.mkv"),
        "{}",
        details.body
    );
    assert!(details.body.contains("GROUP"), "{}", details.body);
    let index = signed_in(&app, "GET", "/movies", &cookie, None).await;
    assert!(
        index
            .body
            .contains(r#"<span class="episode-state downloaded">Downloaded</span>"#),
        "the index shows the file: {}",
        index.body
    );
    let file_id = api_json(&app, &format!("/api/v3/moviefile?movieId={movie_id}")).await[0]["id"]
        .as_i64()
        .unwrap();
    let other = signed_in(
        &app,
        "POST",
        &format!("/movies/no-such-movie/file/{file_id}/delete"),
        &cookie,
        Some(""),
    )
    .await;
    assert_eq!(other.status, StatusCode::NOT_FOUND);
    let deleted = signed_in(
        &app,
        "POST",
        &format!("/movies/{slug}/file/{file_id}/delete"),
        &cookie,
        Some(""),
    )
    .await;
    assert_eq!(
        deleted.location,
        Some(format!("/movies/{slug}?notice=fileDeleted")),
        "{}",
        deleted.body
    );
    assert_eq!(
        api_json(&app, &format!("/api/v3/moviefile?movieId={movie_id}")).await,
        json!([])
    );
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn movie_profiles_and_quality_sizes_save_through_the_api(pool: PgPool) {
    setup(&pool).await;
    let app = app(&pool, "");
    let cookie = sign_in(&app, false).await;
    let settings = signed_in(&app, "GET", "/settings/movies", &cookie, None).await;
    assert!(
        settings
            .body
            .contains(r#"href="/settings/movies/profiles""#)
    );

    let list = signed_in(&app, "GET", "/settings/movies/profiles", &cookie, None).await;
    assert_eq!(list.status, StatusCode::OK, "{}", list.body);
    assert!(list.body.contains("<h1>Movie Profiles</h1>"));
    assert!(list.body.contains("Ultra-HD"));
    assert!(
        list.body
            .contains(r#"href="/settings/movies/profiles/delay/1""#),
        "the movies' own delay profiles (D105)"
    );

    let form = signed_in(&app, "GET", "/settings/movies/profiles/4", &cookie, None).await;
    assert_eq!(form.status, StatusCode::OK);
    assert!(form.body.contains("Remux-1080p"));
    assert!(
        !form.body.contains("Preferred</th>"),
        "Radarr's profiles carry no sizes"
    );

    // A new profile: nothing allowed is refused with upstream's messages.
    let refused = signed_in(
        &app,
        "POST",
        "/settings/movies/profiles/save",
        &cookie,
        Some("id=0&name=Remux&cutoff=30"),
    )
    .await;
    assert_eq!(refused.status, StatusCode::BAD_REQUEST);
    assert!(
        refused
            .body
            .contains("Must contain at least one allowed quality"),
        "{}",
        refused.body
    );
    let saved = signed_in(
        &app,
        "POST",
        "/settings/movies/profiles/save",
        &cookie,
        Some("id=0&name=Remux&upgradeAllowed=on&cutoff=31&q30.allowed=on&q31.allowed=on&minUpgradeFormatScore=1"),
    )
    .await;
    assert_eq!(
        saved.location.as_deref(),
        Some("/settings/movies/profiles?notice=saved"),
        "{}",
        saved.body
    );
    let profiles = api_json(&app, "/api/v3/qualityprofile").await;
    let remux = profiles
        .as_array()
        .unwrap()
        .iter()
        .find(|profile| profile["name"] == "Remux")
        .unwrap();
    assert_eq!(remux["cutoff"], 31);
    assert_eq!(remux["upgradeAllowed"], true);
    let id = remux["id"].as_i64().unwrap();
    let removed = signed_in(
        &app,
        "POST",
        &format!("/settings/movies/profiles/{id}/delete"),
        &cookie,
        Some(""),
    )
    .await;
    assert_eq!(
        removed.location.as_deref(),
        Some("/settings/movies/profiles?notice=deleted")
    );

    // Quality titles and sizes.
    let quality = signed_in(&app, "GET", "/settings/movies/quality", &cookie, None).await;
    assert!(quality.body.contains("TELESYNC"));
    let definitions = api_json(&app, "/api/v3/qualitydefinition").await;
    let cam = definitions
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["quality"]["name"] == "CAM")
        .unwrap();
    let cam_id = cam["id"].as_i64().unwrap();
    let saved = signed_in(
        &app,
        "POST",
        "/settings/movies/quality",
        &cookie,
        Some(&format!(
            "title.{cam_id}=Camcorder&min.{cam_id}=1&preferred.{cam_id}=20&max.{cam_id}="
        )),
    )
    .await;
    assert_eq!(
        saved.location.as_deref(),
        Some("/settings/movies/quality?notice=saved"),
        "{}",
        saved.body
    );
    let definitions = api_json(&app, "/api/v3/qualitydefinition").await;
    let cam = definitions
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["id"] == cam_id)
        .unwrap();
    assert_eq!(cam["title"], "Camcorder");
    assert_eq!(cam["preferredSize"], 20.0);
    assert!(cam.get("maxSize").is_none(), "empty is no limit");
    let refused = signed_in(
        &app,
        "POST",
        "/settings/movies/quality",
        &cookie,
        Some(&format!("min.{cam_id}=50&preferred.{cam_id}=20")),
    )
    .await;
    assert_eq!(refused.status, StatusCode::BAD_REQUEST);
    assert!(
        refused
            .body
            .contains("&#39;Min Size&#39; must be less than or equal to"),
        "{}",
        refused.body
    );
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn music_profiles_and_quality_sizes_save_through_lidarrs_api(pool: PgPool) {
    setup(&pool).await;
    let app = app(&pool, "");
    let cookie = sign_in(&app, false).await;
    let settings = signed_in(&app, "GET", "/settings/music", &cookie, None).await;
    assert!(settings.body.contains(r#"href="/settings/music/profiles""#));
    assert!(
        settings
            .body
            .contains(r#"href="/settings/music/profiles/metadata""#)
    );
    assert!(settings.body.contains(r#"href="/settings/music/quality""#));

    // Quality profiles: Lidarr's, without delay or release profiles yet.
    let list = signed_in(&app, "GET", "/settings/music/profiles", &cookie, None).await;
    assert_eq!(list.status, StatusCode::OK, "{}", list.body);
    assert!(list.body.contains("<h1>Music Profiles</h1>"));
    assert!(list.body.contains("Lossless"));
    assert!(
        list.body
            .contains(r#"href="/settings/music/profiles/delay/1""#)
    );
    let form = signed_in(&app, "GET", "/settings/music/profiles/1", &cookie, None).await;
    assert_eq!(form.status, StatusCode::OK);
    assert!(form.body.contains("FLAC"));
    assert!(
        !form.body.contains("Preferred</th>"),
        "sizes are the definitions'"
    );
    assert!(
        !form.body.contains("minUpgradeFormatScore"),
        "Lidarr has none"
    );
    let refused = signed_in(
        &app,
        "POST",
        "/settings/music/profiles/save",
        &cookie,
        Some("id=0&name=Wave&cutoff=13"),
    )
    .await;
    assert_eq!(refused.status, StatusCode::BAD_REQUEST);
    assert!(
        refused
            .body
            .contains("Must contain at least one allowed quality")
    );
    let saved = signed_in(
        &app,
        "POST",
        "/settings/music/profiles/save",
        &cookie,
        Some("id=0&name=Wave&upgradeAllowed=on&cutoff=13&q13.allowed=on"),
    )
    .await;
    assert_eq!(
        saved.location.as_deref(),
        Some("/settings/music/profiles?notice=saved"),
        "{}",
        saved.body
    );
    let profiles = api_json(&app, "/api/v1/qualityprofile").await;
    let wave = profiles
        .as_array()
        .unwrap()
        .iter()
        .find(|profile| profile["name"] == "Wave")
        .unwrap();
    assert_eq!(wave["cutoff"], 13);
    let id = wave["id"].as_i64().unwrap();
    let removed = signed_in(
        &app,
        "POST",
        &format!("/settings/music/profiles/{id}/delete"),
        &cookie,
        Some(""),
    )
    .await;
    assert_eq!(
        removed.location.as_deref(),
        Some("/settings/music/profiles?notice=deleted")
    );

    // Delay and release profiles: the music library's own.
    let saved = signed_in(&app, "POST", "/settings/music/profiles/delay/save", &cookie,
        Some("id=0&enableTorrent=on&preferredProtocol=torrent&usenetDelay=0&torrentDelay=45&minimumCustomFormatScore=0&tags=vinyl")).await;
    assert_eq!(
        saved.location.as_deref(),
        Some("/settings/music/profiles?notice=saved"),
        "{}",
        saved.body
    );
    let delays = api_json(&app, "/api/v1/delayprofile").await;
    assert_eq!(delays[1]["torrentDelay"], 45);
    assert_eq!(
        api_json(&app, "/api/v3/delayprofile")
            .await
            .as_array()
            .unwrap()
            .len(),
        1
    );
    let form = signed_in(
        &app,
        "GET",
        "/settings/music/profiles/release/new",
        &cookie,
        None,
    )
    .await;
    assert_eq!(form.status, StatusCode::OK, "{}", form.body);
    assert!(
        !form.body.contains(r#"name="name""#),
        "Lidarr's have no name"
    );
    assert!(form.body.contains("artists with any of these tags"));
    let saved = signed_in(
        &app,
        "POST",
        "/settings/music/profiles/release/save",
        &cookie,
        Some("id=0&enabled=on&required=flac&ignored=mp3&indexerId=0&tags=vinyl"),
    )
    .await;
    assert_eq!(
        saved.location.as_deref(),
        Some("/settings/music/profiles?notice=saved"),
        "{}",
        saved.body
    );
    let releases = api_json(&app, "/api/v1/releaseprofile").await;
    assert_eq!(releases[0]["required"], json!(["flac"]));
    assert_eq!(releases[0]["tags"], delays[1]["tags"]);
    let release = releases[0]["id"].as_i64().unwrap();
    let removed = signed_in(
        &app,
        "POST",
        &format!("/settings/music/profiles/release/{release}/delete"),
        &cookie,
        Some(""),
    )
    .await;
    assert_eq!(
        removed.location.as_deref(),
        Some("/settings/music/profiles?notice=deleted")
    );
    assert_eq!(api_json(&app, "/api/v1/releaseprofile").await, json!([]));

    // Quality titles and sizes, in kilobits a second.
    let quality = signed_in(&app, "GET", "/settings/music/quality", &cookie, None).await;
    assert!(quality.body.contains("kilobits a second"));
    assert!(
        !quality.body.contains(r#"max="2000""#),
        "Lidarr sets no bound"
    );
    let definitions = api_json(&app, "/api/v1/qualitydefinition").await;
    let wav = definitions
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["quality"]["name"] == "WAV")
        .unwrap()["id"]
        .as_i64()
        .unwrap();
    let saved = signed_in(
        &app,
        "POST",
        "/settings/music/quality",
        &cookie,
        Some(&format!(
            "title.{wav}=Wave&min.{wav}=0&preferred.{wav}=1400&max.{wav}=3000"
        )),
    )
    .await;
    assert_eq!(
        saved.location.as_deref(),
        Some("/settings/music/quality?notice=saved"),
        "{}",
        saved.body
    );
    let wav = api_json(&app, &format!("/api/v1/qualitydefinition/{wav}")).await;
    assert_eq!(wav["title"], "Wave");
    assert_eq!(wav["maxSize"], 3000.0);

    // Metadata profiles: None is listed, not edited.
    let metadata = api_json(&app, "/api/v1/metadataprofile").await;
    let none = metadata
        .as_array()
        .unwrap()
        .iter()
        .find(|profile| profile["name"] == "None")
        .unwrap()["id"]
        .clone();
    let list = signed_in(
        &app,
        "GET",
        "/settings/music/profiles/metadata",
        &cookie,
        None,
    )
    .await;
    assert_eq!(list.status, StatusCode::OK, "{}", list.body);
    assert!(list.body.contains("Standard"));
    assert!(!list.body.contains(&format!(
        r#"href="/settings/music/profiles/metadata/{none}""#
    )));
    let form = signed_in(
        &app,
        "GET",
        "/settings/music/profiles/metadata/new",
        &cookie,
        None,
    )
    .await;
    assert!(form.body.contains("Audio drama"), "{}", form.body);
    let refused = signed_in(
        &app,
        "POST",
        "/settings/music/profiles/metadata/save",
        &cookie,
        Some("id=0&name=Live"),
    )
    .await;
    assert_eq!(refused.status, StatusCode::BAD_REQUEST);
    assert!(
        refused
            .body
            .contains("Must have at least one allowed primary type")
    );
    let saved = signed_in(
        &app,
        "POST",
        "/settings/music/profiles/metadata/save",
        &cookie,
        Some("id=0&name=Live&primary.0=on&secondary.6=on&status.0=on"),
    )
    .await;
    assert_eq!(
        saved.location.as_deref(),
        Some("/settings/music/profiles/metadata?notice=saved"),
        "{}",
        saved.body
    );
    let metadata = api_json(&app, "/api/v1/metadataprofile").await;
    let live = metadata
        .as_array()
        .unwrap()
        .iter()
        .find(|profile| profile["name"] == "Live")
        .unwrap()["id"]
        .clone();
    let form = signed_in(
        &app,
        "GET",
        &format!("/settings/music/profiles/metadata/{live}"),
        &cookie,
        None,
    )
    .await;
    assert!(
        form.body
            .contains(r#"name="secondary.6" value="on" checked"#)
    );
    assert!(
        !form
            .body
            .contains(r#"name="secondary.0" value="on" checked"#)
    );
    let kept = signed_in(
        &app,
        "POST",
        &format!("/settings/music/profiles/metadata/{none}/delete"),
        &cookie,
        Some(""),
    )
    .await;
    assert_eq!(kept.status, StatusCode::BAD_REQUEST);
    assert!(kept.body.contains("Metadata profile [None] is in use."));
    let removed = signed_in(
        &app,
        "POST",
        &format!("/settings/music/profiles/metadata/{live}/delete"),
        &cookie,
        Some(""),
    )
    .await;
    assert_eq!(
        removed.location.as_deref(),
        Some("/settings/music/profiles/metadata?notice=deleted")
    );
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn music_custom_formats_have_their_own_pages(pool: PgPool) {
    setup(&pool).await;
    let app = app(&pool, "");
    let cookie = sign_in(&app, false).await;
    let settings = signed_in(&app, "GET", "/settings/music", &cookie, None).await;
    assert!(
        settings
            .body
            .contains(r#"href="/settings/music/customformats""#)
    );
    let page = signed_in(
        &app,
        "GET",
        "/settings/music/customformats/new",
        &cookie,
        None,
    )
    .await;
    assert_eq!(page.status, StatusCode::OK, "{}", page.body);
    assert!(
        page.body
            .contains(r#"<option value="IndexerFlagSpecification">"#)
    );
    assert!(
        !page
            .body
            .contains(r#"<option value="LanguageSpecification">"#),
        "Lidarr's four kinds only"
    );
    let saved = signed_in(&app, "POST", "/settings/music/customformats/save", &cookie,
        Some("id=0&name=Scene&conditionCount=1&spec.0.implementation=IndexerFlagSpecification&spec.0.name=Scene&spec.0.field.value=16&intent=save")).await;
    assert_eq!(
        saved.location.as_deref(),
        Some("/settings/music/customformats?notice=saved"),
        "{}",
        saved.body
    );
    let formats = api_json(&app, "/api/v1/customformat").await;
    assert_eq!(formats[0]["specifications"][0]["fields"][0]["value"], 16);
    assert_eq!(api_json(&app, "/api/v3/customformat").await, json!([]));
    let list = signed_in(&app, "GET", "/settings/music/customformats", &cookie, None).await;
    assert!(list.body.contains("Music Custom Formats") && list.body.contains("Scene"));
    let profile = signed_in(&app, "GET", "/settings/music/profiles/1", &cookie, None).await;
    assert!(profile.body.contains("Score for Scene"), "{}", profile.body);
    let profile = signed_in(&app, "GET", "/settings/movies/profiles/1", &cookie, None).await;
    assert!(!profile.body.contains("Score for Scene"));
    let id = formats[0]["id"].as_i64().unwrap();
    let deleted = signed_in(
        &app,
        "POST",
        &format!("/settings/music/customformats/{id}/delete"),
        &cookie,
        Some(""),
    )
    .await;
    assert_eq!(
        deleted.location.as_deref(),
        Some("/settings/music/customformats?notice=deleted")
    );
    assert_eq!(api_json(&app, "/api/v1/customformat").await, json!([]));
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn movie_custom_formats_have_their_own_pages(pool: PgPool) {
    setup(&pool).await;
    let app = app(&pool, "");
    let cookie = sign_in(&app, false).await;
    let settings = signed_in(&app, "GET", "/settings/movies", &cookie, None).await;
    assert!(
        settings.body.contains("/settings/movies/customformats"),
        "{}",
        settings.body
    );
    let page = signed_in(
        &app,
        "GET",
        "/settings/movies/customformats/new",
        &cookie,
        None,
    )
    .await;
    assert_eq!(page.status, StatusCode::OK, "{}", page.body);
    assert!(
        page.body.contains(r#"<option value="YearSpecification">"#)
            && page
                .body
                .contains(r#"<option value="EditionSpecification">"#),
        "{}",
        page.body
    );
    assert!(
        !page
            .body
            .contains(r#"<option value="ReleaseTypeSpecification">"#)
    );

    let added = signed_in(
        &app,
        "POST",
        "/settings/movies/customformats/save",
        &cookie,
        Some("id=0&name=Modern&conditionCount=0&addImplementation=YearSpecification&intent=add"),
    )
    .await;
    assert_eq!(added.status, StatusCode::OK, "{}", added.body);
    assert!(
        added.body.contains(r#"name="spec.0.field.min""#),
        "{}",
        added.body
    );
    let saved = signed_in(&app, "POST", "/settings/movies/customformats/save", &cookie,
        Some("id=0&name=Modern&conditionCount=1&spec.0.implementation=YearSpecification&spec.0.name=Years&spec.0.field.min=2000&spec.0.field.max=2030&intent=save")).await;
    assert_eq!(
        saved.location.as_deref(),
        Some("/settings/movies/customformats?notice=saved"),
        "{}",
        saved.body
    );
    let formats = api_json(&app, "/api/v3/customformat").await;
    assert_eq!(formats[0]["specifications"][0]["fields"][1]["value"], 2030);
    assert_eq!(api_json(&app, "/api/v5/customformat").await, json!([]));
    let list = signed_in(&app, "GET", "/settings/movies/customformats", &cookie, None).await;
    assert!(
        list.body.contains("Movie Custom Formats") && list.body.contains("Modern"),
        "{}",
        list.body
    );

    // The movie profiles score it; the series profiles don't see it.
    let profile = signed_in(&app, "GET", "/settings/movies/profiles/1", &cookie, None).await;
    assert!(
        profile.body.contains("Score for Modern"),
        "{}",
        profile.body
    );
    let profile = signed_in(&app, "GET", "/settings/profiles/1", &cookie, None).await;
    assert!(!profile.body.contains("Score for Modern"));

    let id = formats[0]["id"].as_i64().unwrap();
    let deleted = signed_in(
        &app,
        "POST",
        &format!("/settings/movies/customformats/{id}/delete"),
        &cookie,
        Some(""),
    )
    .await;
    assert_eq!(
        deleted.location.as_deref(),
        Some("/settings/movies/customformats?notice=deleted"),
        "{} {}",
        deleted.status,
        deleted.body
    );
    assert_eq!(api_json(&app, "/api/v3/customformat").await, json!([]));
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn movie_delay_and_release_profiles_have_their_own_forms(pool: PgPool) {
    setup(&pool).await;
    let app = app(&pool, "");
    let cookie = sign_in(&app, false).await;
    let page = signed_in(&app, "GET", "/settings/movies/profiles", &cookie, None).await;
    assert!(
        page.body.contains("/settings/movies/profiles/delay/1")
            && page.body.contains("/settings/movies/profiles/release/new"),
        "{}",
        page.body
    );

    let saved = signed_in(&app, "POST", "/settings/movies/profiles/delay/save", &cookie,
        Some("id=0&enableUsenet=on&preferredProtocol=usenet&usenetDelay=90&torrentDelay=0&minimumCustomFormatScore=0&tags=kids")).await;
    assert_eq!(
        saved.location.as_deref(),
        Some("/settings/movies/profiles?notice=saved"),
        "{}",
        saved.body
    );
    let delays = api_json(&app, "/api/v3/delayprofile").await;
    assert_eq!(delays.as_array().unwrap().len(), 2);
    assert_eq!(delays[1]["usenetDelay"], 90);
    assert_eq!(
        api_json(&app, "/api/v5/delayprofile")
            .await
            .as_array()
            .unwrap()
            .len(),
        1
    );

    let form = signed_in(
        &app,
        "GET",
        "/settings/movies/profiles/release/new",
        &cookie,
        None,
    )
    .await;
    assert!(
        form.body.contains(r#"name="indexerId""#) && !form.body.contains("airDateRestriction"),
        "{}",
        form.body
    );
    let saved = signed_in(
        &app,
        "POST",
        "/settings/movies/profiles/release/save",
        &cookie,
        Some("id=0&name=No+cams&enabled=on&required=&ignored=cam%0Ats&indexerId=0&tags=kids"),
    )
    .await;
    assert_eq!(
        saved.location.as_deref(),
        Some("/settings/movies/profiles?notice=saved"),
        "{}",
        saved.body
    );
    let releases = api_json(&app, "/api/v3/releaseprofile").await;
    assert_eq!(releases[0]["ignored"], json!(["cam", "ts"]));
    assert_eq!(releases[0]["tags"], delays[1]["tags"]);
    let page = signed_in(&app, "GET", "/settings/movies/profiles", &cookie, None).await;
    assert!(page.body.contains("No cams"), "{}", page.body);

    let id = releases[0]["id"].as_i64().unwrap();
    let deleted = signed_in(
        &app,
        "POST",
        &format!("/settings/movies/profiles/release/{id}/delete"),
        &cookie,
        Some(""),
    )
    .await;
    assert_eq!(
        deleted.location.as_deref(),
        Some("/settings/movies/profiles?notice=deleted")
    );
    assert_eq!(api_json(&app, "/api/v3/releaseprofile").await, json!([]));
}

/// A made-up artist; nothing here is real MusicBrainz data.
const ARTIST: &str = "11111111-2222-3333-4444-555555555555";

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn an_artist_is_looked_up_and_added_through_the_music_pages(pool: PgPool) {
    setup(&pool).await;
    let fake = music_brainz::FakeMusicBrainz::start().await;
    fake.serve(
        "/artist?limit=25&query=made up band",
        json!({"artists": [{"id": ARTIST, "name": "Made Up Band", "disambiguation": "UK",
                            "type": "Group", "genres": [{"name": "rock", "count": 1}]}]}),
    );
    fake.serve(
        &format!("/artist/{ARTIST}?inc=aliases+genres+ratings+url-rels"),
        json!({"id": ARTIST, "name": "Made Up Band", "sort-name": "Band, Made Up"}),
    );
    fake.serve(
        "/release-group?limit=25&query=made up band",
        json!({"release-groups": [{"id": "a5", "title": "Fifth", "primary-type": "Album",
               "first-release-date": "2010",
               "artist-credit": [{"artist": {"id": ARTIST, "name": "Made Up Band"}}]}]}),
    );
    fake.serve(
        "/release-group/a5?inc=artist-credits",
        json!({"id": "a5", "title": "Fifth", "primary-type": "Album",
               "first-release-date": "2010",
               "artist-credit": [{"artist": {"id": ARTIST, "name": "Made Up Band"}}]}),
    );
    fake.serve(
        "/release?inc=media+recordings+artist-credits+labels&limit=100&offset=0&release-group=a5",
        json!({"release-count": 1, "releases": [{"id": "b5", "title": "Fifth",
               "status": "Official", "media": [{"position": 1, "format": "CD", "tracks": [
                   {"id": "b5-t1", "number": "1", "title": "One", "position": 1,
                    "length": 1000, "recording": {"id": "b5-r1"}}]}]}]}),
    );
    let client =
        Arc::new(MusicBrainzClient::with_base_url(fake.base_url.clone(), Duration::ZERO).unwrap());
    let app = app_with_musicbrainz(&pool, client);
    let cookie = sign_in(&app, false).await;

    // Music sits under Movies in the sidebar.
    let index = signed_in(&app, "GET", "/music", &cookie, None).await;
    assert_eq!(index.status, StatusCode::OK, "{}", index.body);
    assert!(index.body.contains("No artists yet"), "{}", index.body);
    let movies_at = index.body.find(r#"href="/movies""#).unwrap();
    let music_at = index.body.find(r#"href="/music""#).unwrap();
    let calendar_at = index.body.find(r#"href="/calendar""#).unwrap();
    assert!(movies_at < music_at && music_at < calendar_at);

    // Settings > Music holds the music root folders and their defaults.
    let settings = signed_in(&app, "GET", "/settings", &cookie, None).await;
    assert!(settings.body.contains(r#"href="/settings/music""#));
    let quality = api_json(&app, "/api/v1/qualityprofile").await[0]["id"].clone();
    let metadata = api_json(&app, "/api/v1/metadataprofile").await[0]["id"].clone();
    let disk = tempfile::tempdir().unwrap();
    let root = disk.path().to_str().unwrap().to_owned();
    let encoded = root.replace('/', "%2F");
    let refused = signed_in(
        &app,
        "POST",
        "/settings/music/rootfolder",
        &cookie,
        Some(&format!(
            "name=&path={encoded}&defaultQualityProfileId={quality}&defaultMetadataProfileId={metadata}&defaultMonitorOption=latest&defaultNewItemMonitorOption=new"
        )),
    )
    .await;
    assert_eq!(refused.status, StatusCode::BAD_REQUEST);
    assert!(
        refused.body.contains(&root),
        "the form keeps what was typed"
    );
    let added_root = signed_in(
        &app,
        "POST",
        "/settings/music/rootfolder",
        &cookie,
        Some(&format!(
            "name=Music&path={encoded}&defaultQualityProfileId={quality}&defaultMetadataProfileId={metadata}&defaultMonitorOption=latest&defaultNewItemMonitorOption=new"
        )),
    )
    .await;
    assert_eq!(
        added_root.location.as_deref(),
        Some("/settings/music?notice=added")
    );
    let settings = signed_in(&app, "GET", "/settings/music", &cookie, None).await;
    assert!(settings.body.contains(&root), "{}", settings.body);
    assert!(settings.body.contains("Latest Album"), "{}", settings.body);
    let movies = signed_in(&app, "GET", "/settings/movies", &cookie, None).await;
    assert!(!movies.body.contains(&root), "not a movie root folder");

    // D181: writing audio tags is set here, as the retag page says.
    assert!(
        settings
            .body
            .contains(r#"<option value="no" selected>Never</option>"#),
        "{}",
        settings.body
    );
    let saved = signed_in(
        &app,
        "POST",
        "/settings/music/tags",
        &cookie,
        Some("writeAudioTags=sync&scrubAudioTags=true"),
    )
    .await;
    assert_eq!(
        saved.location.as_deref(),
        Some("/settings/music?notice=tags")
    );
    let provider = api_json(&app, "/api/v1/config/metadataprovider").await;
    assert_eq!(provider["writeAudioTags"], "sync");
    assert_eq!(provider["scrubAudioTags"], true);
    assert_eq!(provider["embedCoverArt"], false, "unticked");
    // Back to the defaults, which the retag page below expects.
    signed_in(
        &app,
        "POST",
        "/settings/music/tags",
        &cookie,
        Some("writeAudioTags=no&embedCoverArt=true"),
    )
    .await;
    let provider = api_json(&app, "/api/v1/config/metadataprovider").await;
    assert_eq!(
        (&provider["writeAudioTags"], &provider["embedCoverArt"]),
        (&json!("no"), &json!(true))
    );

    // Look up: the form starts on the root folder's defaults; then add.
    // A link pasted from MusicBrainz looks its artist up (D191).
    let linked = signed_in(
        &app,
        "GET",
        &format!("/music/add?term=https%3A%2F%2Fmusicbrainz.org%2Fartist%2F{ARTIST}"),
        &cookie,
        None,
    )
    .await;
    assert!(
        linked.body.contains("Made Up Band") && linked.body.contains(ARTIST),
        "{}",
        linked.body
    );
    let page = signed_in(&app, "GET", "/music/add?term=made+up+band", &cookie, None).await;
    assert_eq!(page.status, StatusCode::OK, "{}", page.body);
    assert!(page.body.contains("Made Up Band"), "{}", page.body);
    assert!(
        page.body.contains(r#"<option value="latest" selected>"#),
        "{}",
        page.body
    );
    assert!(
        page.body.contains(r#"<option value="new" selected>"#),
        "{}",
        page.body
    );
    let form = format!(
        "term=made+up+band&foreignArtistId={ARTIST}&artistName=Made+Up+Band&rootFolderPath={encoded}&monitor=latest&monitorNewItems=new&qualityProfileId={quality}&metadataProfileId={metadata}"
    );
    let added = signed_in(&app, "POST", "/music/add", &cookie, Some(&form)).await;
    assert_eq!(added.status, StatusCode::SEE_OTHER, "{}", added.body);
    assert_eq!(
        added.location,
        Some(format!("/music/{ARTIST}?notice=added"))
    );
    let twice = signed_in(&app, "POST", "/music/add", &cookie, Some(&form)).await;
    assert_eq!(twice.status, StatusCode::BAD_REQUEST);
    assert!(
        twice.body.contains("This artist has already been added."),
        "{}",
        twice.body
    );
    let stored = api_json(&app, "/api/v1/artist").await;
    assert_eq!(stored[0]["monitorNewItems"], "new");
    assert_eq!(stored[0]["addOptions"]["monitor"], "latest");

    let index = signed_in(&app, "GET", "/music", &cookie, None).await;
    assert!(index.body.contains("Made Up Band"), "{}", index.body);
    assert!(index.body.contains(&format!(r#"href="/music/{ARTIST}""#)));
    let again = signed_in(&app, "GET", "/music/add?term=made+up+band", &cookie, None).await;
    assert!(
        again.body.contains("Already in your library"),
        "{}",
        again.body
    );
    // The artist's page: no albums until a refresh brings them; one
    // stored here stands in for it.
    let page = signed_in(
        &app,
        "GET",
        &format!("/music/{ARTIST}?notice=added"),
        &cookie,
        None,
    )
    .await;
    assert_eq!(page.status, StatusCode::OK, "{}", page.body);
    assert!(page.body.contains("Artist added"), "{}", page.body);
    assert!(page.body.contains("No albums yet"), "{}", page.body);
    let album: i32 = denkeeper_db::sqlx::query_scalar(
        "INSERT INTO albums (artist_metadata_id, foreign_album_id, title, clean_title, album_type,
                             release_date, monitored)
         SELECT artist_metadata_id, 'a1', 'Made Up Album', 'madeupalbum', 'EP', '2004-05-06', false
         FROM artists RETURNING id",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    let page = signed_in(&app, "GET", &format!("/music/{ARTIST}"), &cookie, None).await;
    assert!(page.body.contains("<h2>EP"), "{}", page.body);
    assert!(page.body.contains("Made Up Album"), "{}", page.body);
    assert!(page.body.contains("2004-05-06"), "{}", page.body);
    let monitored = signed_in(
        &app,
        "POST",
        &format!("/music/{ARTIST}/album/{album}/monitor"),
        &cookie,
        Some("monitored=true"),
    )
    .await;
    assert_eq!(
        monitored.location,
        Some(format!("/music/{ARTIST}?notice=monitor"))
    );
    let albums = api_json(&app, "/api/v1/album").await;
    assert_eq!(albums[0]["monitored"], true);
    // A whole type at once (D191): the EPs, not the albums.
    denkeeper_db::sqlx::query(
        "INSERT INTO albums (artist_metadata_id, foreign_album_id, title, clean_title, album_type,
                             release_date, monitored)
         SELECT artist_metadata_id, 'a2', 'Other EP', 'otherep', 'EP', DATE '2005-05-06', true
         FROM artists UNION ALL
         SELECT artist_metadata_id, 'a3', 'Long Player', 'longplayer', 'Album', DATE '2006-05-06', true
         FROM artists",
    )
    .execute(&pool)
    .await
    .unwrap();
    let page = signed_in(&app, "GET", &format!("/music/{ARTIST}"), &cookie, None).await;
    assert!(
        page.body
            .contains(&format!(r#"action="/music/{ARTIST}/albums/monitor""#))
            && page.body.contains(r#"name="albumType" value="EP""#),
        "{}",
        page.body
    );
    let unmonitored = signed_in(
        &app,
        "POST",
        &format!("/music/{ARTIST}/albums/monitor"),
        &cookie,
        Some("albumType=EP&monitored=false"),
    )
    .await;
    assert_eq!(
        unmonitored.location,
        Some(format!("/music/{ARTIST}?notice=monitor"))
    );
    let monitored_titles: Vec<String> =
        denkeeper_db::sqlx::query_scalar("SELECT title FROM albums WHERE monitored ORDER BY title")
            .fetch_all(&pool)
            .await
            .unwrap();
    assert_eq!(monitored_titles, ["Long Player"]);
    denkeeper_db::sqlx::query("DELETE FROM albums WHERE foreign_album_id IN ('a2', 'a3')")
        .execute(&pool)
        .await
        .unwrap();
    denkeeper_db::sqlx::query("UPDATE albums SET monitored = true WHERE foreign_album_id = 'a1'")
        .execute(&pool)
        .await
        .unwrap();
    // The album's page: its releases, the monitored one's tracks.
    denkeeper_db::sqlx::query(
        "WITH r AS (
             INSERT INTO album_releases (album_id, foreign_release_id, title, status, media,
                                         track_count, monitored, countries)
             VALUES ($1, 'b1', 'Made Up Album', 'Official',
                     '[{\"mediumNumber\": 1, \"mediumName\": \"\", \"mediumFormat\": \"CD\"}]', 2,
                     true, '{GB}'),
                    ($1, 'b2', 'Made Up Album', 'Official', '[]', 0, false, '{US}')
             RETURNING id, foreign_release_id)
         INSERT INTO tracks (album_release_id, foreign_track_id, foreign_recording_id,
                             artist_metadata_id, track_number, absolute_track_number, title,
                             duration, medium_number)
         SELECT r.id, 't' || n, 'rec' || n, (SELECT artist_metadata_id FROM artists), n::text, n,
                'Song ' || n, 61000 * n, 1
         FROM r, generate_series(1, 2) n WHERE r.foreign_release_id = 'b1'",
    )
    .bind(album)
    .execute(&pool)
    .await
    .unwrap();
    let page = signed_in(&app, "GET", &format!("/music/{ARTIST}"), &cookie, None).await;
    assert!(
        page.body.contains(r#"href="/music/album/a1""#),
        "{}",
        page.body
    );
    let page = signed_in(&app, "GET", "/music/album/a1", &cookie, None).await;
    assert_eq!(page.status, StatusCode::OK, "{}", page.body);
    assert!(page.body.contains("Disc 1 (CD)"), "{}", page.body);
    assert!(page.body.contains("Song 2"), "{}", page.body);
    assert!(page.body.contains("2:02"), "{}", page.body);
    assert!(
        page.body.contains("(CD, 2 tracks, United Kingdom)"),
        "{}",
        page.body
    );
    assert!(page.body.contains(&format!(r#"href="/music/{ARTIST}""#)));
    // Its searches, Manual Import on the artist's folder, each track's state.
    assert!(
        page.body
            .contains(r#"href="/music/album/a1/search">Interactive Search"#)
            && page.body.contains(r#"href="/music/import?folder="#)
            && page
                .body
                .contains(r#"<span class="episode-state missing">Missing</span>"#),
        "{}",
        page.body
    );
    let search = signed_in(&app, "GET", "/music/album/a1/search", &cookie, None).await;
    assert_eq!(search.status, StatusCode::OK, "{}", search.body);
    assert!(
        search.body.contains("Back to Album") && search.body.contains("No indexers to search"),
        "{}",
        search.body
    );
    // In the artist's folder under the root, which a delete refuses to
    // touch while it is empty (an unmounted disk).
    let kept_path = disk.path().join("Made Up Band").join("01 Song 1.flac");
    std::fs::create_dir_all(kept_path.parent().unwrap()).unwrap();
    std::fs::write(&kept_path, vec![0_u8; 2048]).unwrap();
    let file_id: i32 = denkeeper_db::sqlx::query_scalar(
        "WITH f AS (INSERT INTO track_files (album_id, path, size, modified, quality_id)
                    VALUES ($1, $2, 2048, now(), 6) RETURNING id),
              t AS (UPDATE tracks SET track_file_id = (SELECT id FROM f)
                    WHERE foreign_track_id = 't1')
         SELECT id FROM f",
    )
    .bind(album)
    .bind(kept_path.to_str().unwrap())
    .fetch_one(&pool)
    .await
    .unwrap();
    let page = signed_in(&app, "GET", "/music/album/a1", &cookie, None).await;
    assert!(
        page.body
            .contains(r#"<span class="episode-state downloaded">"#)
            && page.body.contains(kept_path.to_str().unwrap())
            && page
                .body
                .contains(&format!("/music/album/a1/file/{file_id}/delete")),
        "the track's file and its row: {}",
        page.body
    );
    let deleted = signed_in(
        &app,
        "POST",
        &format!("/music/album/a1/file/{file_id}/delete"),
        &cookie,
        Some(""),
    )
    .await;
    assert_eq!(
        deleted.location.as_deref(),
        Some("/music/album/a1?notice=fileDeleted"),
        "{} {}",
        deleted.status,
        deleted.body
    );
    assert_eq!(
        api_json(&app, &format!("/api/v1/trackfile?albumId={album}")).await,
        json!([])
    );
    let other_release: i64 = denkeeper_db::sqlx::query_scalar(
        "SELECT id::int8 FROM album_releases WHERE foreign_release_id = 'b2'",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    let chosen = signed_in(
        &app,
        "POST",
        "/music/album/a1/release",
        &cookie,
        Some(&format!("releaseId={other_release}")),
    )
    .await;
    assert_eq!(
        chosen.location.as_deref(),
        Some("/music/album/a1?notice=release")
    );
    let stored = api_json(&app, &format!("/api/v1/album/{album}")).await;
    assert_eq!(stored["anyReleaseOk"], false);
    assert_eq!(stored["releases"][1]["monitored"], true);
    assert_eq!(stored["releases"][0]["monitored"], false);
    let page = signed_in(&app, "GET", "/music/album/a1", &cookie, None).await;
    assert!(
        page.body.contains("No tracks"),
        "the chosen release has none"
    );
    let searched = signed_in(&app, "POST", "/music/album/a1/search", &cookie, Some("")).await;
    assert_eq!(
        searched.location.as_deref(),
        Some("/music/album/a1?notice=AlbumSearch")
    );
    let search = api_json(&app, "/api/v1/command").await;
    let search = search
        .as_array()
        .unwrap()
        .iter()
        .find(|command| command["name"] == "AlbumSearch")
        .expect("AlbumSearch queued")
        .clone();
    assert_eq!(search["body"]["albumIds"], json!([album]));
    let flipped = signed_in(&app, "POST", "/music/album/a1/monitor", &cookie, Some("")).await;
    assert_eq!(
        flipped.location.as_deref(),
        Some("/music/album/a1?notice=monitor")
    );
    assert_eq!(
        api_json(&app, &format!("/api/v1/album/{album}")).await["monitored"],
        false
    );
    let missing = signed_in(&app, "GET", "/music/album/nope", &cookie, None).await;
    assert_eq!(missing.status, StatusCode::NOT_FOUND);

    let other = signed_in(
        &app,
        "POST",
        &format!("/music/{ARTIST}/album/9999/monitor"),
        &cookie,
        Some("monitored=true"),
    )
    .await;
    assert_eq!(other.status, StatusCode::NOT_FOUND);
    let flipped = signed_in(
        &app,
        "POST",
        &format!("/music/{ARTIST}/monitor"),
        &cookie,
        Some(""),
    )
    .await;
    assert_eq!(
        flipped.location,
        Some(format!("/music/{ARTIST}?notice=monitor"))
    );
    assert_eq!(
        api_json(&app, "/api/v1/artist").await[0]["monitored"],
        false
    );
    let refreshed = signed_in(
        &app,
        "POST",
        &format!("/music/{ARTIST}/refresh"),
        &cookie,
        Some(""),
    )
    .await;
    assert_eq!(
        refreshed.location,
        Some(format!("/music/{ARTIST}?notice=RefreshArtist"))
    );
    let queued: i64 = denkeeper_db::sqlx::query_scalar(
        "SELECT count(*) FROM commands WHERE name = 'RefreshArtist'",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(queued, 2, "the add's and this one");
    let searched = signed_in(
        &app,
        "POST",
        &format!("/music/{ARTIST}/search"),
        &cookie,
        Some(""),
    )
    .await;
    assert_eq!(
        searched.location,
        Some(format!("/music/{ARTIST}?notice=ArtistSearch")),
        "{:?} {}",
        searched.status,
        searched.body
    );
    let search = api_json(&app, "/api/v1/command").await;
    let search = search
        .as_array()
        .unwrap()
        .iter()
        .find(|command| command["name"] == "ArtistSearch")
        .expect("ArtistSearch queued")
        .clone();
    assert_eq!(
        search["body"]["artistId"],
        api_json(&app, "/api/v1/artist").await[0]["id"]
    );

    // Music > Manual Import: a folder's files matched to the album's
    // tracks; Import queues Lidarr's `ManualImport`, refused for a row
    // whose album changed without a Recheck.
    let offered = tempfile::tempdir().unwrap();
    let folder = offered.path().join("Made Up Band - Made Up Album (2004)");
    std::fs::create_dir_all(&folder).unwrap();
    for number in [1, 2] {
        tagged_flac(
            &folder.join(format!("0{number} Song {number}.flac")),
            "Made Up Album",
            &format!("Song {number}"),
            number,
        );
    }
    let encode =
        |text: &str| -> String { url::form_urlencoded::byte_serialize(text.as_bytes()).collect() };
    let folder_text = folder.display().to_string();
    let listed = signed_in(
        &app,
        "GET",
        &format!("/music/import?folder={}", encode(&folder_text)),
        &cookie,
        None,
    )
    .await;
    assert_eq!(listed.status, StatusCode::OK, "{}", listed.body);
    assert!(
        listed.body.contains(r#"href="/music/import""#),
        "in the sidebar"
    );
    assert!(listed.body.contains("01 Song 1"), "{}", listed.body);
    assert!(listed.body.contains("1. Song 1"), "{}", listed.body);
    assert!(
        listed.body.contains(&format!(
            r#"<option value="{album}" selected>Made Up Album (2004)</option>"#
        )),
        "{}",
        listed.body
    );
    let (release, track): (i32, i32) = denkeeper_db::sqlx::query_as(
        "SELECT r.id, t.id FROM tracks t JOIN album_releases r ON r.id = t.album_release_id
         WHERE r.foreign_release_id = 'b1' AND t.title = 'Song 1'",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    let path = encode(&folder.join("01 Song 1.flac").display().to_string());
    let form = |checked_album: i32| {
        format!(
            "folder={}&importMode=copy&action=import&import_0=on&path_0={path}&name_0=01+Song+1&album_0={album}&checkedAlbum_0={checked_album}&release_0={release}&trackIds_0={track}&quality_0=6&revisionVersion_0=1&revisionReal_0=0&releaseGroup_0=",
            encode(&folder_text)
        )
    };
    let unchecked = signed_in(&app, "POST", "/music/import", &cookie, Some(&form(0))).await;
    assert!(
        unchecked
            .body
            .contains("Choose an album and Recheck for: 01 Song 1"),
        "{}",
        unchecked.body
    );
    let imported = signed_in(&app, "POST", "/music/import", &cookie, Some(&form(album))).await;
    assert_eq!(
        imported.location.as_deref(),
        Some("/system/tasks?queued=ManualImport")
    );
    let queued: Value =
        denkeeper_db::sqlx::query_scalar("SELECT body FROM commands WHERE name = 'ManualImport'")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(queued["files"][0]["albumId"], json!(album));
    assert_eq!(queued["files"][0]["trackIds"], json!([track]));
    assert_eq!(queued["importMode"], "copy");
    assert!(queued["files"][0]["artistId"].is_i64(), "{queued}");

    // Edit, with the API's validation on the form.
    let edit = signed_in(&app, "GET", &format!("/music/{ARTIST}/edit"), &cookie, None).await;
    assert!(
        edit.body.contains(r#"<option value="new" selected>"#),
        "{}",
        edit.body
    );
    let bad = signed_in(
        &app,
        "POST",
        &format!("/music/{ARTIST}/edit"),
        &cookie,
        Some(&format!(
            "monitored=on&monitorNewItems=none&qualityProfileId=9999&metadataProfileId={metadata}&path={encoded}%2FMade+Up+Band"
        )),
    )
    .await;
    assert_eq!(bad.status, StatusCode::BAD_REQUEST);
    assert!(
        bad.body.contains("Quality Profile does not exist"),
        "{}",
        bad.body
    );
    let saved = signed_in(
        &app,
        "POST",
        &format!("/music/{ARTIST}/edit"),
        &cookie,
        Some(&format!(
            "monitored=on&monitorNewItems=none&qualityProfileId={quality}&metadataProfileId={metadata}&path={encoded}%2FElsewhere"
        )),
    )
    .await;
    assert_eq!(
        saved.location,
        Some(format!("/music/{ARTIST}?notice=saved"))
    );
    let stored = api_json(&app, "/api/v1/artist").await;
    assert_eq!(stored[0]["monitorNewItems"], "none");
    assert_eq!(stored[0]["monitored"], true);
    assert_eq!(stored[0]["path"], format!("{root}/Elsewhere"));

    // Delete.
    let confirm = signed_in(
        &app,
        "GET",
        &format!("/music/{ARTIST}/delete"),
        &cookie,
        None,
    )
    .await;
    assert!(
        confirm.body.contains("Delete Artist Folder"),
        "{}",
        confirm.body
    );
    assert!(confirm.body.contains("Add List Exclusion"));
    let again = signed_in(&app, "GET", "/music/add?term=made+up+band", &cookie, None).await;
    // Albums are found too; one for the library's artist is added to it
    // (Lidarr's add album modal).
    assert!(again.body.contains("Fifth"), "{}", again.body);
    let artist_path = api_json(&app, "/api/v1/artist").await[0]["path"]
        .as_str()
        .unwrap()
        .to_owned();
    assert!(
        again
            .body
            .contains(&format!(r#"name="path" value="{artist_path}""#)),
        "{}",
        again.body
    );
    let form = format!(
        "term=made+up+band&foreignAlbumId=a5&foreignArtistId={ARTIST}&artistName=Made+Up+Band&path={}&qualityProfileId={quality}&metadataProfileId={metadata}&monitored=on",
        artist_path.replace('/', "%2F").replace(' ', "+")
    );
    let added = signed_in(&app, "POST", "/music/add/album", &cookie, Some(&form)).await;
    assert_eq!(
        added.location.as_deref(),
        Some("/music/album/a5?notice=added"),
        "{}",
        added.body
    );
    let album = api_json(&app, "/api/v1/album?foreignAlbumId=a5").await;
    assert_eq!(album[0]["monitored"], true, "{album}");
    let twice = signed_in(&app, "POST", "/music/add/album", &cookie, Some(&form)).await;
    assert_eq!(twice.status, StatusCode::BAD_REQUEST);
    assert!(
        twice.body.contains("This album has already been added."),
        "{}",
        twice.body
    );
    let page = signed_in(&app, "GET", "/music/album/a5?notice=added", &cookie, None).await;
    assert!(page.body.contains("Album added."), "{}", page.body);

    // The calendar shows the album on its release day (D177).
    let released = api_json(&app, "/api/v1/album?foreignAlbumId=a5").await[0]["releaseDate"]
        .as_str()
        .unwrap()[..10]
        .to_owned();
    let calendar = signed_in(
        &app,
        "GET",
        &format!("/calendar?view=agenda&date={released}&unmonitored=true"),
        &cookie,
        None,
    )
    .await;
    assert_eq!(calendar.status, StatusCode::OK, "{}", calendar.body);
    assert!(
        calendar
            .body
            .contains(r#"<a href="/music/album/a5">Fifth</a>"#)
            && calendar
                .body
                .contains("/feed/v1/calendar/lidarr.ics?apikey="),
        "{}",
        calendar.body
    );
    let searched = signed_in(
        &app,
        "POST",
        "/calendar/search",
        &cookie,
        Some(&format!("view=day&date={released}&unmonitored=true")),
    )
    .await;
    assert!(
        searched
            .location
            .as_deref()
            .is_some_and(|to| to.ends_with("notice=searching")),
        "{} {}",
        searched.status,
        searched.body
    );
    let album_id = api_json(&app, "/api/v1/album?foreignAlbumId=a5").await[0]["id"].clone();
    let queued: Value = denkeeper_db::sqlx::query_scalar(
        "SELECT body FROM commands WHERE name = 'AlbumSearch' ORDER BY id DESC LIMIT 1",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(queued["albumIds"], json!([album_id]));

    // Wanted: the episodes' and movies' lists link the music's.
    let page = signed_in(&app, "GET", "/wanted/missing", &cookie, None).await;
    assert!(
        page.body
            .contains(r#"href="/wanted/music/missing">Music</a>"#)
    );
    let page = signed_in(&app, "GET", "/wanted/movies/cutoffunmet", &cookie, None).await;
    assert!(
        page.body
            .contains(r#"href="/wanted/music/cutoffunmet">Music</a>"#)
    );
    let page = signed_in(&app, "GET", "/wanted/music/missing", &cookie, None).await;
    assert_eq!(page.status, StatusCode::OK, "{}", page.body);
    assert!(
        page.body.contains(r#"<a href="/music/album/a5">Fifth</a>"#)
            && page
                .body
                .contains(&format!(r#"<a href="/music/{ARTIST}">Made Up Band</a>"#)),
        "{}",
        page.body
    );
    let page = signed_in(&app, "GET", "/wanted/music/cutoffunmet", &cookie, None).await;
    assert!(
        page.body.contains("No albums below their cutoff"),
        "{}",
        page.body
    );
    let searched = signed_in(
        &app,
        "POST",
        "/wanted/music/search",
        &cookie,
        Some("from=%2Fwanted%2Fmusic%2Fmissing&monitored=true"),
    )
    .await;
    assert_eq!(
        searched.location.as_deref(),
        Some("/wanted/music/missing?monitored=true&notice=MissingAlbumSearch")
    );
    let unmonitored = signed_in(
        &app,
        "POST",
        "/wanted/music/selected",
        &cookie,
        Some(&format!(
            "back=%2Fwanted%2Fmusic%2Fmissing%3Fmonitored%3Dtrue&action=unmonitor&ids={album_id}"
        )),
    )
    .await;
    assert_eq!(
        unmonitored.location.as_deref(),
        Some("/wanted/music/missing?monitored=true&notice=unmonitored")
    );
    assert_eq!(
        api_json(&app, "/api/v1/album?foreignAlbumId=a5").await[0]["monitored"],
        false
    );

    // Preview Rename and Preview Retag on the artist's page (no files
    // here), each queuing its command for the checked files.
    let page = signed_in(&app, "GET", &format!("/music/{ARTIST}"), &cookie, None).await;
    assert!(
        page.body.contains(&format!(
            r#"href="/music/{ARTIST}/retag">Preview Retag</a>"#
        )),
        "{}",
        page.body
    );
    let retag = signed_in(
        &app,
        "GET",
        &format!("/music/{ARTIST}/retag"),
        &cookie,
        None,
    )
    .await;
    assert_eq!(retag.status, StatusCode::OK, "{}", retag.body);
    assert!(
        retag.body.contains("Writing audio tags is off")
            && retag
                .body
                .contains("Every file's tags already match the library."),
        "{}",
        retag.body
    );
    let rename = signed_in(
        &app,
        "GET",
        &format!("/music/{ARTIST}/rename"),
        &cookie,
        None,
    )
    .await;
    assert!(
        rename
            .body
            .contains("Every file is already named as the settings say."),
        "{}",
        rename.body
    );
    let queued = signed_in(
        &app,
        "POST",
        &format!("/music/{ARTIST}/retag"),
        &cookie,
        Some(""),
    )
    .await;
    assert_eq!(
        queued.location,
        Some(format!("/music/{ARTIST}?notice=RetagFiles"))
    );
    let page = signed_in(
        &app,
        "GET",
        &format!("/music/{ARTIST}?notice=RetagFiles"),
        &cookie,
        None,
    )
    .await;
    assert!(page.body.contains("Retag queued."), "{}", page.body);
    let missing = signed_in(&app, "GET", "/music/0000/retag", &cookie, None).await;
    assert_eq!(missing.status, StatusCode::NOT_FOUND);

    let deleted = signed_in(
        &app,
        "POST",
        &format!("/music/{ARTIST}/delete"),
        &cookie,
        Some("addImportListExclusion=on"),
    )
    .await;
    assert_eq!(deleted.location.as_deref(), Some("/music"));
    assert_eq!(api_json(&app, "/api/v1/artist").await, json!([]));
    let excluded = api_json(&app, "/api/v1/importlistexclusion").await;
    assert_eq!(excluded[0]["foreignId"], ARTIST, "excluded as asked");
    let gone = signed_in(&app, "GET", &format!("/music/{ARTIST}"), &cookie, None).await;
    assert_eq!(gone.status, StatusCode::NOT_FOUND);

    let folder = api_json(&app, "/api/v1/rootfolder").await[0]["id"].clone();
    let removed = signed_in(
        &app,
        "POST",
        &format!("/settings/music/rootfolder/{folder}/delete"),
        &cookie,
        Some(""),
    )
    .await;
    assert_eq!(
        removed.location.as_deref(),
        Some("/settings/music?notice=deleted")
    );
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn music_naming_is_shown_with_examples_and_saved(pool: PgPool) {
    setup(&pool).await;
    let app = app(&pool, "");
    let cookie = sign_in(&app, false).await;
    let settings = signed_in(&app, "GET", "/settings/music", &cookie, None).await;
    assert!(
        settings.body.contains(r#"href="/settings/music/naming""#),
        "{}",
        settings.body
    );
    let naming = signed_in(&app, "GET", "/settings/music/naming", &cookie, None).await;
    assert_eq!(naming.status, StatusCode::OK, "{}", naming.body);
    assert!(naming.body.contains("Rename Tracks"), "{}", naming.body);
    assert!(
        naming.body.contains(r#"value="4" selected"#),
        "Lidarr's smart replace: {}",
        naming.body
    );
    assert!(
        naming.body.contains("Example: <code>The Artist Name"),
        "{}",
        naming.body
    );
    let empty = signed_in(
        &app,
        "POST",
        "/settings/music/naming",
        &cookie,
        Some("renameTracks=on&colonReplacementFormat=1&standardTrackFormat=&multiDiscTrackFormat=%7Btrack%3A00%7D+%7BTrack+Title%7D&artistFolderFormat=%7BArtist+Name%7D"),
    )
    .await;
    assert_eq!(empty.status, StatusCode::OK);
    assert!(empty.body.contains("StandardTrackFormat"), "{}", empty.body);
    assert!(empty.body.contains("No valid example"), "{}", empty.body);
    let saved = signed_in(
        &app,
        "POST",
        "/settings/music/naming",
        &cookie,
        Some("renameTracks=on&replaceIllegalCharacters=on&colonReplacementFormat=1&standardTrackFormat=%7BAlbum+Title%7D%2F%7Btrack%3A00%7D+-+%7BTrack+Title%7D&multiDiscTrackFormat=%7BAlbum+Title%7D%2F%7Bmedium%3A0%7D-%7Btrack%3A00%7D+-+%7BTrack+Title%7D&artistFolderFormat=%7BArtist+Name%7D"),
    )
    .await;
    assert_eq!(
        saved.location.as_deref(),
        Some("/settings/music/naming?notice=saved"),
        "{}",
        saved.body
    );
    let stored = api_json(&app, "/api/v1/config/naming").await;
    assert_eq!(stored["renameTracks"], true);
    assert_eq!(stored["colonReplacementFormat"], 1);
    assert_eq!(
        stored["standardTrackFormat"],
        "{Album Title}/{track:00} - {Track Title}"
    );
    let shown = signed_in(
        &app,
        "GET",
        "/settings/music/naming?notice=saved",
        &cookie,
        None,
    )
    .await;
    assert!(shown.body.contains("Naming saved."), "{}", shown.body);
    assert!(
        shown.body.contains(r#"value="1" selected"#),
        "{}",
        shown.body
    );
}

/// A minimal FLAC file with Vorbis comments, as the music suites write
/// them: one second of silence, tagged for Made Up Band in 2004.
fn tagged_flac(path: &std::path::Path, album: &str, title: &str, track: u32) {
    use lofty::config::WriteOptions;
    use lofty::prelude::{Accessor, ItemKey, TagExt};
    use lofty::tag::{Tag, TagType};
    let mut bytes = b"fLaC".to_vec();
    bytes.extend([0x80, 0, 0, 34]);
    bytes.extend(4096u16.to_be_bytes());
    bytes.extend(4096u16.to_be_bytes());
    bytes.extend([0; 6]);
    let packed: u64 = (44_100 << 44) | (1 << 41) | (15 << 36) | 44_100;
    bytes.extend(packed.to_be_bytes());
    bytes.extend([0; 16]);
    std::fs::write(path, bytes).unwrap();
    let mut tag = Tag::new(TagType::VorbisComments);
    tag.set_title(title.to_owned());
    tag.set_artist("Made Up Band".to_owned());
    tag.insert_text(ItemKey::AlbumArtist, "Made Up Band".to_owned());
    tag.set_album(album.to_owned());
    tag.set_track(track);
    tag.set_disk(1);
    tag.insert_text(ItemKey::RecordingDate, "2004".to_owned());
    tag.save_to_path(path, WriteOptions::default()).unwrap();
}

/// System > Recycle Bin (D191): a series' file restored to its folder,
/// another deleted, the rest emptied.
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn the_recycle_bin_page_restores_deletes_and_empties(pool: PgPool) {
    setup(&pool).await;
    let fake = FakeTmdb::start().await;
    serve_show(&fake);
    let tmdb = tmdb_client(&fake);
    let app = app_with_tmdb(&pool, "", Some(tmdb));
    let disk = tempfile::tempdir().unwrap();
    let root = disk.path().join("tv");
    std::fs::create_dir_all(&root).unwrap();
    let root = root.to_str().unwrap().to_owned();
    denkeeper_db::library::insert_root_folder(&pool, &root)
        .await
        .unwrap();
    let cookie = sign_in(&app, false).await;

    let page = signed_in(&app, "GET", "/system/recyclebin", &cookie, None).await;
    assert!(page.body.contains("No recycle bin"), "{}", page.body);
    // Without a bin a restore is refused, never read against the working
    // folder; and only fixed texts show, never a link's own words (D192).
    let refused = signed_in(
        &app,
        "POST",
        "/system/recyclebin/restore",
        &cookie,
        Some("path=Show%2Fx.mkv"),
    )
    .await;
    assert_eq!(
        refused.location.as_deref(),
        Some("/system/recyclebin?error=no-bin"),
        "{}",
        refused.body
    );
    let page = signed_in(
        &app,
        "GET",
        "/system/recyclebin?error=no-bin",
        &cookie,
        None,
    )
    .await;
    assert!(page.body.contains("No recycle bin is set"), "{}", page.body);
    let page = signed_in(
        &app,
        "GET",
        "/system/recyclebin?error=Visit+evil.example",
        &cookie,
        None,
    )
    .await;
    assert!(!page.body.contains("evil.example"), "{}", page.body);

    let form = format!(
        "term=possible&tmdbId={SHOW}&title=Possible+Agents&rootFolderPath={}&monitor=all&qualityProfileId=1&seriesType=standard&seasonFolder=on",
        root.replace('/', "%2F")
    );
    signed_in(&app, "POST", "/add/new", &cookie, Some(&form)).await;
    let series_path = api_json(&app, "/api/v5/series").await[0]["path"]
        .as_str()
        .unwrap()
        .to_owned();
    let folder = std::path::Path::new(&series_path)
        .file_name()
        .unwrap()
        .to_str()
        .unwrap()
        .to_owned();
    let bin = disk.path().join("bin");
    std::fs::create_dir_all(bin.join(&folder).join("Season 1")).unwrap();
    std::fs::create_dir_all(bin.join("Gone Show")).unwrap();
    let kept = format!("{folder}/Season 1/Possible Agents - S01E01.mkv");
    let dropped = format!("{folder}/Season 1/Possible Agents - S01E02.mkv");
    std::fs::write(bin.join(&kept), b"one").unwrap();
    std::fs::write(bin.join(&dropped), b"two").unwrap();
    std::fs::write(bin.join("Gone Show/old.mkv"), b"old").unwrap();
    denkeeper_db::client_settings::save_media_management_settings(
        &pool,
        &json!({"recycleBin": bin.to_str().unwrap()}),
    )
    .await
    .unwrap();

    let page = signed_in(&app, "GET", "/system/recyclebin", &cookie, None).await;
    assert_eq!(page.status, StatusCode::OK, "{}", page.body);
    assert!(
        page.body.contains("Possible Agents - S01E01.mkv")
            && page.body.contains("Gone Show/old.mkv")
            && page.body.contains(&format!(
                "Restores to {series_path}/Season 1/Possible Agents - S01E01.mkv"
            )),
        "{}",
        page.body
    );
    let encode =
        |text: &str| -> String { form_urlencoded::byte_serialize(text.as_bytes()).collect() };

    let restored = signed_in(
        &app,
        "POST",
        "/system/recyclebin/restore",
        &cookie,
        Some(&format!("path={}", encode(&kept))),
    )
    .await;
    assert_eq!(
        restored.location.as_deref(),
        Some("/system/recyclebin?done=restored"),
        "{}",
        restored.body
    );
    let back = std::path::Path::new(&series_path).join("Season 1/Possible Agents - S01E01.mkv");
    assert_eq!(std::fs::read(&back).unwrap(), b"one");
    let commands = api_json(&app, "/api/v5/command").await;
    assert!(
        commands
            .as_array()
            .unwrap()
            .iter()
            .any(|command| command["name"] == "RescanSeries"),
        "{commands}"
    );
    // A deleted item's folder can't be restored; a path out of the bin is refused.
    let refused = signed_in(
        &app,
        "POST",
        "/system/recyclebin/restore",
        &cookie,
        Some(&format!("path={}", encode("Gone Show/old.mkv"))),
    )
    .await;
    assert!(
        refused.location.as_deref().unwrap().contains("error="),
        "{:?}",
        refused.location
    );
    let outside = signed_in(
        &app,
        "POST",
        "/system/recyclebin/delete",
        &cookie,
        Some(&format!("path={}", encode("../tv"))),
    )
    .await;
    assert!(outside.location.as_deref().unwrap().contains("error="));
    assert!(std::path::Path::new(&root).is_dir());

    let deleted = signed_in(
        &app,
        "POST",
        "/system/recyclebin/delete",
        &cookie,
        Some(&format!("path={}", encode(&dropped))),
    )
    .await;
    assert_eq!(
        deleted.location.as_deref(),
        Some("/system/recyclebin?done=deleted")
    );
    assert!(!bin.join(&dropped).exists());

    let emptied = signed_in(&app, "POST", "/system/recyclebin/empty", &cookie, Some("")).await;
    assert_eq!(
        emptied.location.as_deref(),
        Some("/system/recyclebin?done=emptied&count=1")
    );
    let page = signed_in(
        &app,
        "GET",
        "/system/recyclebin?done=emptied&count=1",
        &cookie,
        None,
    )
    .await;
    assert!(
        page.body.contains("Removed 1 file(s)") && page.body.contains("The recycle bin is empty"),
        "{}",
        page.body
    );
}

/// Music > Library Import (D198): a music root folder's albums listed
/// with the release each is taken for, filtered by status and paged; a
/// confirmation, a pick not offered refused, a local album, a search, an
/// album left out and back, and the bulk confirmations written at once;
/// Add queues the confirmed albums' add, and an added album says so.
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn the_music_library_import_page_reviews_albums_before_adding(pool: PgPool) {
    use denkeeper_db::music::{self, FolderAlbumIdentification, FoundFolderAlbum};
    const RELEASE: &str = "21111111-2222-3333-4444-555555555555";
    setup(&pool).await;
    let fake = music_brainz::FakeMusicBrainz::start().await;
    let client =
        Arc::new(MusicBrainzClient::with_base_url(fake.base_url.clone(), Duration::ZERO).unwrap());
    let app = app_with_musicbrainz(&pool, client);
    let cookie = sign_in(&app, false).await;
    let settings = music::MusicRootFolderSettings {
        name: "Music".to_owned(),
        default_metadata_profile_id: music::music_metadata_profiles(&pool).await.unwrap()[0].id,
        default_quality_profile_id: music::music_quality_profiles(&pool).await.unwrap()[0].id,
        default_monitor_option: "all".to_owned(),
        default_new_item_monitor_option: "all".to_owned(),
        default_tags: Vec::new(),
    };
    let root_id = music::insert_music_root_folder(&pool, "/music", &settings)
        .await
        .unwrap()
        .id;

    // The sidebar and the music index lead to the page, which lists the
    // music root folders.
    let index = signed_in(&app, "GET", "/music/libraryimport", &cookie, None).await;
    assert_eq!(index.status, StatusCode::OK, "{}", index.body);
    assert!(
        index.body.contains(r#"href="/music/libraryimport""#)
            && index
                .body
                .contains(&format!(r#"href="/music/libraryimport?root={root_id}""#)),
        "{}",
        index.body
    );
    let music_index = signed_in(&app, "GET", "/music", &cookie, None).await;
    assert!(
        music_index
            .body
            .contains(r#"class="tool-button" href="/music/libraryimport""#),
        "{}",
        music_index.body
    );

    // Looking at the folders queues their walk and identification.
    let looked = signed_in(
        &app,
        "POST",
        "/music/libraryimport",
        &cookie,
        Some(&format!("root={root_id}&action=identify")),
    )
    .await;
    assert_eq!(looked.status, StatusCode::SEE_OTHER, "{}", looked.body);
    assert!(
        looked
            .location
            .as_deref()
            .is_some_and(|to| to.starts_with(&format!("/music/libraryimport?root={root_id}&"))),
        "{:?}",
        looked.location
    );
    let queued: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM commands
         WHERE name = 'IdentifyMusicFolders'
           AND body = jsonb_build_object('rootFolderId', $1::integer)",
    )
    .bind(root_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(queued, 1, "the identification is queued");

    // The stub registry runs nothing: 55 albums are listed here, four of
    // them identified as a match, one to check, a local album and a
    // failed lookup.
    let found: Vec<FoundFolderAlbum> = (1..=55)
        .map(|n| FoundFolderAlbum {
            folder: format!("/music/Album {n:02}"),
            name: format!("Album {n:02}"),
            group_key: String::new(),
            files: vec![format!("/music/Album {n:02}/01.flac")],
            tag_album: Some(format!("Album {n:02}")),
            tag_artist: Some("Made Up Band".to_owned()),
            tag_year: Some(2001),
        })
        .collect();
    music::sync_folder_albums(&pool, root_id, &found)
        .await
        .unwrap();
    let rows = music::folder_albums(&pool, root_id, &[], 0, 100)
        .await
        .unwrap();
    assert_eq!(rows.len(), 55, "all listed");
    let id = |n: usize| rows[n - 1].id;
    let candidates = json!([{
        "foreignReleaseId": RELEASE, "foreignAlbumId": "31111111-2222-3333-4444-555555555555",
        "title": "First", "artistName": "Made Up Band",
        "foreignArtistId": "11111111-2222-3333-4444-555555555555", "year": 2001,
        "trackCount": 1, "matched": 1, "distance": 0.02, "worstTrack": 0.0, "existing": false,
        "format": "CD", "country": ""
    }]);
    for (n, status, chosen, offered, message) in [
        (1, "proposed", Some(RELEASE), true, None),
        (2, "guessed", Some(RELEASE), true, Some("Not a sure match")),
        (
            3,
            "local",
            Some("local"),
            false,
            Some("MusicBrainz has nothing like it"),
        ),
        (
            4,
            "error",
            None,
            false,
            Some("MusicBrainz failed (made up)"),
        ),
    ] {
        let identification = FolderAlbumIdentification {
            status: status.to_owned(),
            basis: (status != "error").then(|| "tags".to_owned()),
            term: Some(format!("Album {n:02} by Made Up Band")),
            candidates: if offered {
                candidates.clone()
            } else {
                json!([])
            },
            chosen: chosen.map(str::to_owned),
            message: message.map(str::to_owned),
        };
        assert!(
            music::write_folder_album_identification(
                &pool,
                id(n),
                &rows[n - 1].files,
                &identification
            )
            .await
            .unwrap(),
            "album {n} identified"
        );
    }
    let here = format!("/music/libraryimport?root={root_id}");
    let shown = signed_in(&app, "GET", &here, &cookie, None).await;
    assert_eq!(shown.status, StatusCode::OK, "{}", shown.body);
    for expected in [
        r#"data-live="musicfolders" data-live-every="10""#,
        "4 of 55 albums identified",
        "All (55)",
        "Match (1)",
        "Check (1)",
        "Local (1)",
        "Needs you (1)",
        "First - Made Up Band (2001) CD, 1 of 1 tracks, 98% match",
        "Local album: Album 03 by Made Up Band",
        "1 file, FLAC",
        "Confirm the 1 sure matches",
        "Confirm the 1 local albums",
        "Page 1 of 2",
        "Album 50",
    ] {
        assert!(shown.body.contains(expected), "{expected}: {}", shown.body);
    }
    assert!(
        !shown.body.contains("Album 51"),
        "50 a page: {}",
        shown.body
    );
    let second = signed_in(
        &app,
        "GET",
        &format!("{here}&show=all&page=2"),
        &cookie,
        None,
    )
    .await;
    assert!(
        second.body.contains("Album 51")
            && second.body.contains("Page 2 of 2")
            && !second.body.contains("Album 50"),
        "{}",
        second.body
    );
    let matches = signed_in(&app, "GET", &format!("{here}&show=match"), &cookie, None).await;
    assert!(
        matches.body.contains("Album 01") && !matches.body.contains("Album 02"),
        "{}",
        matches.body
    );

    // A pick that wasn't offered is refused; each choice is written at
    // once, back on the same filter.
    let refused = signed_in(
        &app,
        "POST",
        "/music/libraryimport",
        &cookie,
        Some(&format!(
            "root={root_id}&show=check&page=1&action=confirm%3A{id}&choice_{id}=nope",
            id = id(2)
        )),
    )
    .await;
    assert_eq!(refused.status, StatusCode::BAD_REQUEST, "{}", refused.body);
    assert!(
        refused.body.contains("Pick one of the releases offered"),
        "{}",
        refused.body
    );
    let confirmed = signed_in(
        &app,
        "POST",
        "/music/libraryimport",
        &cookie,
        Some(&format!(
            "root={root_id}&show=check&page=1&action=confirm%3A{id}&choice_{id}={RELEASE}",
            id = id(2)
        )),
    )
    .await;
    assert_eq!(
        confirmed.status,
        StatusCode::SEE_OTHER,
        "{}",
        confirmed.body
    );
    assert!(
        confirmed
            .location
            .as_deref()
            .is_some_and(|to| to.contains("show=check&page=1&notice=confirmed")),
        "{:?}",
        confirmed.location
    );
    for form in [
        format!("root={root_id}&action=local%3A{}", id(5)),
        format!("root={root_id}&action=skip%3A{}", id(6)),
        format!("root={root_id}&action=skip%3A{}", id(7)),
        format!("root={root_id}&action=include%3A{}", id(7)),
        format!("root={root_id}&action=confirmLocal"),
        format!("root={root_id}&action=confirmSure"),
        format!(
            "root={root_id}&action=search%3A{id}&term_{id}=First",
            id = id(3)
        ),
        // Enter in a search field searches for that album.
        format!(
            "root={root_id}&action=search&term_{}=&term_{}=Second",
            id(8),
            id(9)
        ),
    ] {
        let done = signed_in(&app, "POST", "/music/libraryimport", &cookie, Some(&form)).await;
        assert_eq!(done.status, StatusCode::SEE_OTHER, "{form}: {}", done.body);
    }
    let state = |n: usize| {
        let pool = pool.clone();
        let id = id(n);
        async move {
            let row = music::folder_album(&pool, id).await.unwrap().unwrap();
            (row.status, row.chosen, row.basis, row.term)
        }
    };
    let search = || Some("search".to_owned());
    assert_eq!(
        (state(1).await.0, state(2).await.0),
        ("confirmed".to_owned(), "confirmed".to_owned()),
        "the sure match and the checked one confirmed"
    );
    assert_eq!(
        state(5).await,
        ("confirmed".to_owned(), Some("local".to_owned()), None, None),
        "a waiting album confirmed as a local album"
    );
    assert_eq!(state(6).await.0, "skipped", "left out");
    assert_eq!(state(7).await.0, "pending", "back, never identified");
    assert_eq!(
        state(3).await,
        (
            "pending".to_owned(),
            Some("local".to_owned()),
            search(),
            Some("First".to_owned())
        ),
        "confirmed as local, then searched: pending with the search"
    );
    assert_eq!(
        (state(8).await.2, state(9).await.3),
        (None, Some("Second".to_owned())),
        "Enter searches for the album whose field has text"
    );
    let any_artist: bool = sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM artists)")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert!(!any_artist, "nothing is added before Add");

    // Add queues the confirmed albums' add.
    let added = signed_in(
        &app,
        "POST",
        "/music/libraryimport",
        &cookie,
        Some(&format!("root={root_id}&action=add")),
    )
    .await;
    assert_eq!(added.status, StatusCode::SEE_OTHER, "{}", added.body);
    assert!(
        added
            .location
            .as_deref()
            .is_some_and(|to| to.contains("notice=adding&count=3")),
        "{:?}",
        added.location
    );
    let adds: i64 =
        sqlx::query_scalar("SELECT count(*) FROM commands WHERE name = 'AddMusicFolders'")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(adds, 1, "the add is queued");
    let waiting = signed_in(&app, "GET", &here, &cookie, None).await;
    assert!(
        waiting
            .body
            .contains("Adding the confirmed albums: 3 to go"),
        "{}",
        waiting.body
    );

    // An album the add finished says what it did.
    music::finish_folder_album(&pool, id(1), "added", Some("Added with its 1 file"), None)
        .await
        .unwrap();
    let after = signed_in(&app, "GET", &format!("{here}&show=added"), &cookie, None).await;
    assert!(
        after.body.contains("Added with its 1 file") && after.body.contains(">Added<"),
        "{}",
        after.body
    );
}
