//! `/login` and `/logout` (D29; upstream's `AuthenticationController`).

use std::time::Instant;

use askama::Template;
use axum::Extension;
use axum::Form;
use axum::extract::{Query, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Redirect, Response};
use chrono::Utc;
use denkeeper_db::Secret;
use serde::Deserialize;

use crate::client_info::ClientInfo;
use crate::ui::appearance::Appearance;
use crate::ui::assets;
use crate::ui::credentials;
use crate::ui::page_frame;
use crate::ui::ui_access::{self, CookieLife, Viewer};
use crate::ui::ui_state::UiState;

#[derive(Template)]
#[template(path = "login.html")]
struct LoginPage {
    base: String,
    css: String,
    js: String,
    logo: String,
    return_url: String,
    username: String,
    error: Option<String>,
    appearance: Appearance,
}

impl LoginPage {
    fn new(ui: &UiState, return_url: &str, appearance: Appearance) -> Self {
        Self {
            base: ui.url_base.to_string(),
            css: assets::asset_url(&ui.url_base, "denkeeper.css"),
            js: assets::asset_url(&ui.url_base, "denkeeper.js"),
            logo: assets::asset_url(&ui.url_base, "logo.svg"),
            return_url: return_url.to_owned(),
            username: String::new(),
            error: None,
            appearance,
        }
    }
}

#[derive(Debug, Deserialize)]
pub struct LoginQuery {
    #[serde(rename = "returnUrl")]
    return_url: Option<String>,
}

/// `GET /login`. Someone already signed in, or with nothing to sign in to
/// (external method, through a trusted proxy), goes straight on.
pub async fn show(
    State(ui): State<UiState>,
    Query(query): Query<LoginQuery>,
    client: Option<Extension<ClientInfo>>,
    headers: HeaderMap,
) -> Response {
    let trusted = client.is_some_and(|Extension(client)| client.via_trusted_proxy);
    let return_path = ui_access::safe_return_path(query.return_url.as_deref());
    match already_in(&ui, &headers, trusted).await {
        Ok(true) => Redirect::to(&format!("{}{return_path}", ui.url_base)).into_response(),
        Ok(false) => page_frame::render(
            &LoginPage::new(&ui, return_path, Appearance::read(&ui.pool).await),
            StatusCode::OK,
        ),
        Err(error) => page_frame::server_error(&error),
    }
}

async fn already_in(
    ui: &UiState,
    headers: &HeaderMap,
    via_trusted_proxy: bool,
) -> Result<bool, denkeeper_db::sqlx::Error> {
    if via_trusted_proxy && denkeeper_db::auth::auth_settings(&ui.pool).await?.method == "external"
    {
        return Ok(true);
    }
    let Some(token) = ui_access::cookie(headers, ui_access::SESSION_COOKIE) else {
        return Ok(false);
    };
    let now = Utc::now();
    let session = denkeeper_db::auth::session(
        &ui.pool,
        &credentials::token_hash(token),
        now,
        now + ui_access::SESSION_LIFETIME,
    )
    .await?;
    Ok(session.is_some())
}

#[derive(Deserialize)]
pub struct LoginForm {
    username: String,
    password: String,
    #[serde(rename = "rememberMe")]
    remember_me: Option<String>,
    #[serde(rename = "returnUrl")]
    return_url: Option<String>,
}

/// `POST /login`: checks the password (upstream's lockout applies per
/// address), starts a session and goes where the user was headed.
pub async fn submit(
    State(ui): State<UiState>,
    Extension(client): Extension<ClientInfo>,
    Form(form): Form<LoginForm>,
) -> Response {
    let address = client.ip;
    let return_path = ui_access::safe_return_path(form.return_url.as_deref()).to_owned();
    let appearance = Appearance::read(&ui.pool).await;
    let refuse = |message: String, status: StatusCode| {
        let mut page = LoginPage::new(&ui, &return_path, appearance);
        page.username = form.username.clone();
        page.error = Some(message);
        page_frame::render(&page, status)
    };
    // Counted as a failure from here until it succeeds, so attempts sent
    // side by side can't all slip past the lockout.
    if let Err(until) = ui.lockout.begin_attempt(address, Instant::now()) {
        let minutes = until
            .saturating_duration_since(Instant::now())
            .as_secs()
            .div_ceil(60);
        return refuse(
            format!("Too many failed sign-in attempts. Try again in {minutes} minute(s)."),
            StatusCode::TOO_MANY_REQUESTS,
        );
    }
    let user = match denkeeper_db::auth::find_user(&ui.pool, form.username.trim()).await {
        Ok(user) => user,
        Err(error) => return page_frame::server_error(&error),
    };
    let stored = user.as_ref().map(|user| user.password_hash.clone());
    let matches = credentials::verify_password(Secret::new(form.password.clone()), stored).await;
    let Some(user) = user.filter(|_| matches) else {
        tracing::warn!(address = ?address, "sign-in failed");
        return refuse(
            "Incorrect username or password.".to_owned(),
            StatusCode::UNAUTHORIZED,
        );
    };
    ui.lockout.record_success(address);

    let (token, hash) = match credentials::new_session_token() {
        Ok(token) => token,
        Err(error) => return page_frame::server_error(&error),
    };
    let life = if form.remember_me.is_some() {
        CookieLife::Persistent
    } else {
        CookieLife::Browser
    };
    let expires_at = Utc::now() + ui_access::SESSION_LIFETIME;
    if let Err(error) = denkeeper_db::auth::create_session(
        &ui.pool,
        &hash,
        user.id,
        life == CookieLife::Persistent,
        expires_at,
    )
    .await
    {
        return page_frame::server_error(&error);
    }
    tracing::info!(username = %user.username, "signed in");
    let cookie = ui_access::session_cookie(&ui, Some(&client), Some(&token), life);
    (
        [(header::SET_COOKIE, cookie)],
        Redirect::to(&format!("{}{return_path}", ui.url_base)),
    )
        .into_response()
}

/// `POST /logout`: ends the session and clears the cookie.
pub async fn logout(
    State(ui): State<UiState>,
    Extension(client): Extension<ClientInfo>,
    Extension(viewer): Extension<Viewer>,
) -> Response {
    if let Some(session) = &viewer.session
        && let Err(error) = denkeeper_db::auth::delete_session(&ui.pool, session).await
    {
        return page_frame::server_error(&error);
    }
    let cookie = ui_access::session_cookie(&ui, Some(&client), None, CookieLife::Browser);
    (
        [(header::SET_COOKIE, cookie)],
        Redirect::to(&format!("{}/login", ui.url_base)),
    )
        .into_response()
}
