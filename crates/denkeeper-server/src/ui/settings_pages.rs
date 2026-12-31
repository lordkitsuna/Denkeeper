//! `/settings`, `/settings/mediamanagement` (root folders, episode naming)
//! and
//! `/settings/general` (sign-in, account, API key): upstream's settings
//! pages of the same names (step 8e1).

use askama::Template;
use axum::Extension;
use axum::Form;
use axum::extract::{Path, Query, State};
use axum::http::{Method, StatusCode};
use axum::response::{IntoResponse, Redirect, Response};
use denkeeper_db::Secret;
use denkeeper_db::auth::AuthSettings;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::client_info::ClientInfo;
use crate::credentials;
use crate::ui::api_client::ApiCallError;
use crate::ui::format::format_bytes;
use crate::ui::naming_form::{self, NamingForm};
use crate::ui::page_frame::{self, PageFrame};
use crate::ui::series_edit_page::{Choice, choices};
use crate::ui::ui_access::Viewer;
use crate::ui::ui_state::UiState;

/// Fixed messages a redirect may ask for (nothing from the link is shown).
fn notice(key: Option<&str>) -> Option<&'static str> {
    Some(match key? {
        "added" => "Root folder added.",
        "deleted" => "Root folder removed.",
        "naming" => "Naming settings saved.",
        "security" => "Security settings saved.",
        "account" => "Account saved. Other browsers were signed out.",
        "limitedKey" => "A new limited API key was made. The old one no longer works.",
        "limitedKeyRemoved" => "The limited API key was removed.",
        _ => return None,
    })
}

#[derive(Debug, Deserialize)]
pub struct NoticeQuery {
    notice: Option<String>,
}

// ---- Index ----

#[derive(Template)]
#[template(path = "settings_index.html")]
struct SettingsIndexPage {
    frame: PageFrame,
    sections: Vec<(&'static str, String, &'static str)>,
}

/// `GET /settings`: upstream's list of settings sections.
pub async fn index(State(ui): State<UiState>, Extension(viewer): Extension<Viewer>) -> Response {
    let sections = [
        (
            "Media Management",
            "/settings/mediamanagement",
            "Root folders, naming and file handling",
        ),
        (
            "Movies",
            "/settings/movies",
            "Movie root folders and quality profiles",
        ),
        (
            "Music",
            "/settings/music",
            "Music root folders and their add defaults",
        ),
        ("Profiles", "/settings/profiles", "Quality profiles"),
        ("Quality", "/settings/quality", "Quality sizes"),
        (
            "Custom Formats",
            "/settings/customformats",
            "Release matching and scores",
        ),
        (
            "Indexers",
            "/settings/indexers",
            "Newznab and Torznab indexers",
        ),
        (
            "Download Clients",
            "/settings/downloadclients",
            "Transmission and others",
        ),
        (
            "Import Lists",
            "/settings/importlists",
            "Lists series, movies and music are added from",
        ),
        (
            "Connect",
            "/settings/connect",
            "Discord, Emby / Jellyfin, Telegram and webhooks",
        ),
        (
            "Metadata",
            "/settings/metadata",
            "NFO files and images for Kodi, Emby and Jellyfin",
        ),
        (
            "Tags",
            "/settings/tags",
            "What each tag is on; deleting unused tags",
        ),
        (
            "General",
            "/settings/general",
            "Sign-in, account and API key",
        ),
        ("UI", "/settings/ui", "Dates, times and calendar"),
        (
            "Import",
            "/settings/import",
            "Series, movies, music and settings from a Sonarr, Radarr or Lidarr database",
        ),
    ]
    .into_iter()
    .map(|(title, path, about)| (title, format!("{}{path}", ui.url_base), about))
    .collect();
    let page = SettingsIndexPage {
        frame: PageFrame::new(&ui, &viewer, "Settings", "/settings"),
        sections,
    };
    page_frame::render(&page, StatusCode::OK)
}

// ---- Media management ----

#[derive(Template)]
#[template(path = "settings_media_management.html")]
struct MediaManagementPage {
    frame: PageFrame,
    action: String,
    /// Media Management > Options (D92).
    options: String,
    notice: Option<&'static str>,
    error: Option<String>,
    path: String,
    folders: Vec<FolderRow>,
    naming: NamingForm,
}

struct FolderRow {
    id: i64,
    path: String,
    accessible: bool,
    free_space: String,
    unmapped: usize,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct RootFolder {
    id: i64,
    path: String,
    accessible: bool,
    free_space: Option<i64>,
    #[serde(default)]
    unmapped_folders: Vec<Value>,
}

async fn media_management_page(
    ui: &UiState,
    viewer: &Viewer,
    notice: Option<&'static str>,
    error: Option<String>,
    path: String,
) -> Response {
    let naming = match naming_form::saved_form(ui).await {
        Ok(naming) => naming,
        Err(error) => return page_frame::server_error(&error),
    };
    media_management_render(ui, viewer, notice, error, path, naming).await
}

/// The page with the naming section as posted, its errors shown.
pub async fn media_management_with_naming(
    ui: &UiState,
    viewer: &Viewer,
    naming: NamingForm,
) -> Response {
    media_management_render(ui, viewer, None, None, String::new(), naming).await
}

async fn media_management_render(
    ui: &UiState,
    viewer: &Viewer,
    notice: Option<&'static str>,
    error: Option<String>,
    path: String,
    naming: NamingForm,
) -> Response {
    let folders: Vec<RootFolder> = match ui.api().get("/api/v5/rootfolder").await {
        Ok(folders) => folders,
        Err(error) => return page_frame::server_error(&error),
    };
    let status = if error.is_some() || !naming.errors.is_empty() {
        StatusCode::BAD_REQUEST
    } else {
        StatusCode::OK
    };
    let page = MediaManagementPage {
        naming,
        frame: PageFrame::new(ui, viewer, "Media Management", "/settings/mediamanagement"),
        action: format!("{}/settings/mediamanagement/rootfolder", ui.url_base),
        options: format!("{}/settings/mediamanagement/options", ui.url_base),
        notice,
        error,
        path,
        folders: folders
            .into_iter()
            .map(|folder| FolderRow {
                id: folder.id,
                path: folder.path,
                accessible: folder.accessible,
                free_space: folder.free_space.map(format_bytes).unwrap_or_default(),
                unmapped: folder.unmapped_folders.len(),
            })
            .collect(),
    };
    page_frame::render(&page, status)
}

pub async fn media_management(
    State(ui): State<UiState>,
    Extension(viewer): Extension<Viewer>,
    Query(query): Query<NoticeQuery>,
) -> Response {
    media_management_page(
        &ui,
        &viewer,
        notice(query.notice.as_deref()),
        None,
        String::new(),
    )
    .await
}

#[derive(Debug, Deserialize)]
pub struct RootFolderForm {
    path: String,
}

/// `POST /settings/mediamanagement/rootfolder`: `POST /api/v5/rootfolder`,
/// its validation messages shown on the page.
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
            "/api/v5/rootfolder",
            Some(&body),
            Some(&client),
        )
        .await
    {
        Ok(_) => Redirect::to(&format!(
            "{}/settings/mediamanagement?notice=added",
            ui.url_base
        ))
        .into_response(),
        Err(error @ (ApiCallError::Validation(_) | ApiCallError::Refused { .. })) => {
            media_management_page(&ui, &viewer, None, Some(error.summary()), form.path).await
        }
        Err(error) => page_frame::server_error(&error),
    }
}

/// `POST /settings/mediamanagement/rootfolder/{id}/delete`.
pub async fn delete_root_folder(
    State(ui): State<UiState>,
    Extension(viewer): Extension<Viewer>,
    Extension(client): Extension<ClientInfo>,
    Path(id): Path<i32>,
) -> Response {
    let path = format!("/api/v5/rootfolder/{id}");
    match ui
        .api()
        .send(Method::DELETE, &path, None, Some(&client))
        .await
    {
        Ok(_) => Redirect::to(&format!(
            "{}/settings/mediamanagement?notice=deleted",
            ui.url_base
        ))
        .into_response(),
        Err(error) => {
            media_management_page(&ui, &viewer, None, Some(error.summary()), String::new()).await
        }
    }
}

// ---- General ----

const METHODS: &[(&str, &str)] = &[
    ("forms", "Forms (login page)"),
    ("external", "External (a proxy signs in)"),
];
const REQUIRED: &[(&str, &str)] = &[
    ("enabled", "Enabled"),
    ("disabledForLocalAddresses", "Disabled for local addresses"),
];

#[derive(Template)]
#[template(path = "settings_general.html")]
struct GeneralPage {
    frame: PageFrame,
    here: String,
    notice: Option<&'static str>,
    security_error: Option<String>,
    account_error: Option<String>,
    methods: Vec<Choice>,
    required: Vec<Choice>,
    /// The account's name; `None` before one exists.
    username: Option<String>,
    api_key: String,
    /// The key comes from the configuration, not the database.
    api_key_configured: bool,
    /// The limited key (D199), if one was made.
    limited_key: Option<String>,
    /// Dry run mode (D178): chosen for the next start.
    dry_run_chosen: bool,
    /// Chosen unlike now: what the next restart changes.
    dry_run_pending: Option<&'static str>,
}

#[derive(Default)]
struct GeneralErrors {
    security: Option<String>,
    account: Option<String>,
}

async fn general_page(
    ui: &UiState,
    viewer: &Viewer,
    notice: Option<&'static str>,
    errors: GeneralErrors,
) -> Response {
    let settings = match denkeeper_db::auth::auth_settings(&ui.pool).await {
        Ok(settings) => settings,
        Err(error) => return page_frame::server_error(&error),
    };
    let user = match denkeeper_db::auth::first_user(&ui.pool).await {
        Ok(user) => user,
        Err(error) => return page_frame::server_error(&error),
    };
    let stored_key = match denkeeper_db::host_settings::api_key(&ui.pool).await {
        Ok(key) => key,
        Err(error) => return page_frame::server_error(&error),
    };
    let dry_run_chosen = match denkeeper_db::host_settings::dry_run(&ui.pool).await {
        Ok(chosen) => chosen,
        Err(error) => return page_frame::server_error(&error),
    };
    let api_key = ui.api().api_key();
    let status = if errors.security.is_some() || errors.account.is_some() {
        StatusCode::BAD_REQUEST
    } else {
        StatusCode::OK
    };
    let page = GeneralPage {
        frame: PageFrame::new(ui, viewer, "General", "/settings/general"),
        here: format!("{}/settings/general", ui.url_base),
        notice,
        security_error: errors.security,
        account_error: errors.account,
        methods: choices(METHODS, &settings.method),
        required: choices(REQUIRED, &settings.required),
        username: user.map(|user| user.username),
        api_key: api_key.expose().to_owned(),
        api_key_configured: stored_key.expose() != api_key.expose(),
        limited_key: ui
            .api()
            .limited_key()
            .current()
            .await
            .map(|key| key.expose().to_owned()),
        dry_run_chosen,
        dry_run_pending: crate::ui::dry_run_page::pending_change(dry_run_chosen),
    };
    page_frame::render(&page, status)
}

pub async fn general(
    State(ui): State<UiState>,
    Extension(viewer): Extension<Viewer>,
    Query(query): Query<NoticeQuery>,
) -> Response {
    general_page(
        &ui,
        &viewer,
        notice(query.notice.as_deref()),
        GeneralErrors::default(),
    )
    .await
}

#[derive(Debug, Deserialize)]
pub struct SecurityForm {
    method: String,
    required: String,
}

/// `POST /settings/general/security`: the sign-in method and when it's
/// required (D29).
pub async fn save_security(
    State(ui): State<UiState>,
    Extension(viewer): Extension<Viewer>,
    Form(form): Form<SecurityForm>,
) -> Response {
    let known = METHODS.iter().any(|(value, _)| *value == form.method)
        && REQUIRED.iter().any(|(value, _)| *value == form.required);
    if !known {
        let errors = GeneralErrors {
            security: Some("Unknown sign-in choice.".to_owned()),
            ..GeneralErrors::default()
        };
        return general_page(&ui, &viewer, None, errors).await;
    }
    let settings = AuthSettings {
        method: form.method,
        required: form.required,
    };
    if let Err(error) = denkeeper_db::auth::set_auth_settings(&ui.pool, &settings).await {
        return page_frame::server_error(&error);
    }
    tracing::info!(method = %settings.method, required = %settings.required, "sign-in settings changed");
    Redirect::to(&format!("{}/settings/general?notice=security", ui.url_base)).into_response()
}

#[derive(Debug, Deserialize)]
pub struct LimitedKeyForm {
    action: String,
}

/// `POST /settings/general/limitedkey`: makes a new limited API key
/// (`action=new`) or removes it (`action=remove`), in the database and
/// then in the API's copy, so it applies at once (D199).
pub async fn save_limited_key(
    State(ui): State<UiState>,
    Extension(viewer): Extension<Viewer>,
    Form(form): Form<LimitedKeyForm>,
) -> Response {
    let (key, notice) = match form.action.as_str() {
        "new" => match denkeeper_db::host_settings::new_limited_api_key(&ui.pool).await {
            Ok(key) => (Some(key), "limitedKey"),
            Err(error) => return page_frame::server_error(&error),
        },
        "remove" => match denkeeper_db::host_settings::remove_limited_api_key(&ui.pool).await {
            Ok(()) => (None, "limitedKeyRemoved"),
            Err(error) => return page_frame::server_error(&error),
        },
        _ => {
            let errors = GeneralErrors {
                security: Some("Unknown limited key action.".to_owned()),
                ..GeneralErrors::default()
            };
            return general_page(&ui, &viewer, None, errors).await;
        }
    };
    let made = key.is_some();
    ui.api().limited_key().replace(key).await;
    tracing::info!(made, "limited API key changed");
    Redirect::to(&format!("{}/settings/general?notice={notice}", ui.url_base)).into_response()
}

#[derive(Debug, Deserialize)]
pub struct AccountForm {
    username: String,
    #[serde(rename = "currentPassword")]
    current_password: String,
    #[serde(rename = "newPassword", default)]
    new_password: String,
    #[serde(rename = "confirmPassword", default)]
    confirm_password: String,
}

/// `POST /settings/general/account`: renames the account and, when a new
/// password is given, changes it. The current password is always needed;
/// every other session is signed out.
pub async fn save_account(
    State(ui): State<UiState>,
    Extension(viewer): Extension<Viewer>,
    Form(form): Form<AccountForm>,
) -> Response {
    let refuse = |message: &str| GeneralErrors {
        account: Some(message.to_owned()),
        ..GeneralErrors::default()
    };
    let user = match denkeeper_db::auth::first_user(&ui.pool).await {
        Ok(Some(user)) => user,
        Ok(None) => {
            return general_page(&ui, &viewer, None, refuse("There is no account yet.")).await;
        }
        Err(error) => return page_frame::server_error(&error),
    };
    let username = form.username.trim();
    if username.is_empty() {
        return general_page(&ui, &viewer, None, refuse("Username can't be empty.")).await;
    }
    if !form.new_password.is_empty() && form.new_password != form.confirm_password {
        return general_page(&ui, &viewer, None, refuse("The new passwords don't match.")).await;
    }
    let current_ok = credentials::verify_password(
        Secret::new(form.current_password.clone()),
        Some(user.password_hash.clone()),
    )
    .await;
    if !current_ok {
        tracing::warn!("account change refused: wrong current password");
        return general_page(&ui, &viewer, None, refuse("The current password is wrong.")).await;
    }
    let hash = if form.new_password.is_empty() {
        user.password_hash.clone()
    } else {
        match credentials::hash_password(Secret::new(form.new_password.clone())).await {
            Ok(hash) => hash,
            Err(error) => return page_frame::server_error(&error),
        }
    };
    let keep = viewer.session.as_deref();
    match denkeeper_db::auth::update_user(&ui.pool, user.id, username, &hash, keep).await {
        Ok(()) => {}
        Err(denkeeper_db::sqlx::Error::Database(error)) if error.is_unique_violation() => {
            return general_page(&ui, &viewer, None, refuse("That username is taken.")).await;
        }
        Err(error) => return page_frame::server_error(&error),
    }
    tracing::info!(username, "account changed");
    Redirect::to(&format!("{}/settings/general?notice=account", ui.url_base)).into_response()
}
