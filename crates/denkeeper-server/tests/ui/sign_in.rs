//! Sign-in, sessions, the first account, access rules and the pages'
//! frame.

use axum::body::Body;
use axum::http::{Request, StatusCode, header};
use denkeeper_db::sqlx::PgPool;
use denkeeper_server::credentials::{self, InitialUser};
use denkeeper_test_support::html;
use denkeeper_test_support::page::{Call, PASSWORD, send, sign_in};
use tower::ServiceExt;

use crate::{LOCAL, app, setup};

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
    assert_eq!(
        html::input_value(&login.body, "returnUrl").as_deref(),
        Some("/series"),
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
        html::has_text(&page.body, "span", "header-user", "denkeeper"),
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
    assert!(
        reply.set_cookie[0].contains("Max-Age=0"),
        "signing out expires the session cookie: {:?}",
        reply.set_cookie
    );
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
        assert!(
            reply.body.contains("Incorrect username or password."),
            "a failed sign-in says why: {}",
            reply.body
        );
        assert_eq!(
            html::input_value(&reply.body, "username").as_deref(),
            Some("denkeeper"),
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
        html::has_link(&page.body, "/tv/activity/queue"),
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
            .is_some(),
        "a session hours from expiry is still valid"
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
            .is_none(),
        "a session past its expiry is no longer valid"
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
    assert!(
        text.contains("beforeunload") && text.contains(".form-actions"),
        "the script carries the unsaved-form warning"
    );
}
