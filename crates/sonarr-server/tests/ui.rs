//! The web UI against a real PostgreSQL 19: sign-in, sessions, access
//! rules and the pages (D29).
//! Run: DATABASE_URL=postgres://... cargo test -p sonarr-server --features db-tests --test ui
#![cfg(feature = "db-tests")]
// Test code, which STYLE.md exempts from `expect` over `unwrap`.
#![allow(clippy::unwrap_used)]

use std::net::SocketAddr;
use std::sync::Arc;

use axum::Router;
use axum::body::{self, Body};
use axum::extract::ConnectInfo;
use axum::http::{Request, StatusCode, header};
use sonarr_db::Secret;
use sonarr_db::commands::Registry;
use sonarr_db::sqlx::PgPool;
use sonarr_server::api::ApiState;
use sonarr_server::app_state::AppState;
use sonarr_server::client_info::Peer;
use sonarr_server::config::Config;
use sonarr_server::ping::FixedHealth;
use sonarr_server::ui::credentials::{self, InitialUser};
use sonarr_server::ui::ui_state::UiState;
use tower::ServiceExt;

const PASSWORD: &str = "correct horse battery";
const REMOTE: &str = "203.0.113.7:50000";
const LOCAL: &str = "192.168.1.20:50000";

fn app(pool: &PgPool, url_base: &str) -> Router {
    let env = [("SONARR_RS_URL_BASE", url_base.to_owned())];
    let config = Config::from_sources(None, |name| {
        env.iter()
            .find(|(key, _)| *key == name)
            .map(|(_, value)| value.clone())
    })
    .unwrap();
    sonarr_server::app::router(
        &config.server,
        AppState {
            health: Arc::new(FixedHealth::Healthy),
            ui: UiState::new(pool.clone()),
            api: ApiState {
                api_key: Arc::new(Secret::new("k".repeat(32))),
                pool: pool.clone(),
                registry: Arc::new(Registry::new()),
                url_base: url_base.into(),
                tmdb: None,
                releases: Arc::default(),
            },
        },
    )
}

/// The settings row (made by the API key at start) and the account.
async fn setup(pool: &PgPool) {
    sonarr_db::host_settings::api_key(pool).await.unwrap();
    let created =
        credentials::ensure_initial_user(pool, None, Some(&Secret::new(PASSWORD.to_owned())))
            .await
            .unwrap();
    assert_eq!(
        created,
        InitialUser::Configured {
            username: "sonarr".to_owned()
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
    cookie: Option<&'a str>,
    origin: Option<&'a str>,
    form: Option<&'a str>,
}

impl<'a> Call<'a> {
    fn get(uri: &'a str) -> Self {
        Self {
            method: "GET",
            uri,
            peer: REMOTE,
            cookie: None,
            origin: None,
            form: None,
        }
    }

    fn post(uri: &'a str, form: &'a str) -> Self {
        Self {
            method: "POST",
            uri,
            peer: REMOTE,
            cookie: None,
            origin: Some("http://sonarr.test"),
            form: Some(form),
        }
    }
}

async fn send(app: &Router, call: Call<'_>) -> Reply {
    let mut request = Request::builder()
        .method(call.method)
        .uri(call.uri)
        .header(header::HOST, "sonarr.test");
    if let Some(cookie) = call.cookie {
        request = request.header(header::COOKIE, cookie);
    }
    if let Some(origin) = call.origin {
        request = request.header(header::ORIGIN, origin);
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
        "username=Sonarr&password={}&returnUrl=%2Fseries{}",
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

#[sqlx::test(migrator = "sonarr_db::MIGRATOR")]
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
    assert!(page.body.contains(">sonarr</span>"), "the account is shown");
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

#[sqlx::test(migrator = "sonarr_db::MIGRATOR")]
async fn wrong_passwords_lock_the_address_out(pool: PgPool) {
    setup(&pool).await;
    let app = app(&pool, "");
    for _ in 0..5 {
        let reply = send(&app, Call::post("/login", "username=sonarr&password=nope")).await;
        assert_eq!(reply.status, StatusCode::UNAUTHORIZED);
        assert!(reply.body.contains("Incorrect username or password."));
        assert!(reply.body.contains(r#"value="sonarr""#), "the name is kept");
    }
    let form = format!("username=sonarr&password={}", PASSWORD.replace(' ', "+"));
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

#[sqlx::test(migrator = "sonarr_db::MIGRATOR")]
async fn posts_from_other_sites_are_refused(pool: PgPool) {
    setup(&pool).await;
    let app = app(&pool, "");
    let form = format!("username=sonarr&password={}", PASSWORD.replace(' ', "+"));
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

#[sqlx::test(migrator = "sonarr_db::MIGRATOR")]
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

    let mut settings = sonarr_db::auth::auth_settings(&pool).await.unwrap();
    settings.required = "disabledForLocalAddresses".to_owned();
    sonarr_db::auth::set_auth_settings(&pool, &settings)
        .await
        .unwrap();
    let mut call = Call::get("/tv/series");
    call.peer = LOCAL;
    let page = send(&app, call).await;
    assert_eq!(page.status, StatusCode::OK);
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
    sonarr_db::auth::set_auth_settings(&pool, &settings)
        .await
        .unwrap();
    assert_eq!(
        send(&app, Call::get("/tv/series")).await.status,
        StatusCode::OK
    );
}

#[sqlx::test(migrator = "sonarr_db::MIGRATOR")]
async fn the_first_account_is_made_once_and_can_be_reset(pool: PgPool) {
    sonarr_db::host_settings::api_key(&pool).await.unwrap();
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
    use sonarr_db::library::{MetadataProvider, NewSeries, SeriesType};

    let mut connection = pool.acquire().await.unwrap();
    sonarr_db::library::insert_series(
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

#[sqlx::test(migrator = "sonarr_db::MIGRATOR")]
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

#[sqlx::test(migrator = "sonarr_db::MIGRATOR")]
async fn the_pages_render(pool: PgPool) {
    setup(&pool).await;
    let app = app(&pool, "");
    let cookie = sign_in(&app, false).await;
    for (path, status, text) in [
        ("/series", StatusCode::OK, "<h1>Series</h1>"),
        ("/activity/queue", StatusCode::OK, "Not built yet"),
        (
            "/settings/general",
            StatusCode::OK,
            "<title>General - sonarr-rs</title>",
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
        .find(|part| part.starts_with("/static/sonarr-rs.css?v="))
        .unwrap()
        .to_owned();
    let request = Request::get(&css).body(Body::empty()).unwrap();
    let response = app.clone().oneshot(request).await.unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(
        response.headers()[header::CACHE_CONTROL],
        "public, max-age=31536000, immutable"
    );
}
