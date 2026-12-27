//! Import list exclusions under Settings > Import Lists (D46), through
//! `/api/v5/importlistexclusion`. Upstream:
//! `frontend/src/Settings/ImportLists/ImportListExclusions`.

use askama::Template;
use axum::Extension;
use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::http::{Method, StatusCode};
use axum::response::{IntoResponse, Redirect, Response};
use serde_json::{Value, json};

use crate::client_info::ClientInfo;
use crate::ui::api_client::ApiCallError;
use crate::ui::delay_profile_pages::{field, number, posted};
use crate::ui::other_pages;
use crate::ui::page_frame::{self, PageFrame};
use crate::ui::ui_access::Viewer;
use crate::ui::ui_state::UiState;

/// One row of the import lists page's exclusion table.
pub struct ExclusionRow {
    pub id: i64,
    pub title: String,
    /// Empty when unknown.
    pub tvdb_id: String,
    pub tmdb_id: String,
}

fn id_text(value: &Value) -> String {
    value
        .as_i64()
        .filter(|id| *id > 0)
        .map(|id| id.to_string())
        .unwrap_or_default()
}

/// Every exclusion, by title.
///
/// # Errors
/// The API's answer.
pub async fn exclusion_rows(ui: &UiState) -> Result<Vec<ExclusionRow>, ApiCallError> {
    let page: Value = ui
        .api()
        .get("/api/v5/importlistexclusion?pageSize=100000&sortKey=title&sortDirection=ascending")
        .await?;
    Ok(page["records"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|exclusion| ExclusionRow {
            id: exclusion["id"].as_i64().unwrap_or_default(),
            title: exclusion["title"].as_str().unwrap_or_default().to_owned(),
            tvdb_id: id_text(&exclusion["tvdbId"]),
            tmdb_id: id_text(&exclusion["tmdbId"]),
        })
        .collect())
}

#[derive(Template)]
#[template(path = "settings_exclusion_form.html")]
struct ExclusionFormPage {
    frame: PageFrame,
    back: String,
    action: String,
    id: i64,
    title: String,
    tvdb_id: String,
    tmdb_id: String,
    errors: Vec<String>,
}

fn form(ui: &UiState, viewer: &Viewer, exclusion: &Value, errors: Vec<String>) -> Response {
    let id = exclusion["id"].as_i64().unwrap_or_default();
    let path = if id > 0 {
        format!("/settings/importlists/exclusion/{id}")
    } else {
        "/settings/importlists/exclusion/new".to_owned()
    };
    let page = ExclusionFormPage {
        frame: PageFrame::new(
            ui,
            viewer,
            if id > 0 {
                "Edit Import List Exclusion"
            } else {
                "Add Import List Exclusion"
            },
            &path,
        ),
        back: format!("{}/settings/importlists", ui.url_base),
        action: format!("{}/settings/importlists/exclusion/save", ui.url_base),
        id,
        title: exclusion["title"].as_str().unwrap_or_default().to_owned(),
        tvdb_id: id_text(&exclusion["tvdbId"]),
        tmdb_id: id_text(&exclusion["tmdbId"]),
        errors: errors.clone(),
    };
    let status = if errors.is_empty() {
        StatusCode::OK
    } else {
        StatusCode::BAD_REQUEST
    };
    page_frame::render(&page, status)
}

pub async fn new_exclusion(
    State(ui): State<UiState>,
    Extension(viewer): Extension<Viewer>,
) -> Response {
    form(
        &ui,
        &viewer,
        &json!({"id": 0, "title": "", "tvdbId": 0, "tmdbId": 0}),
        Vec::new(),
    )
}

pub async fn edit_exclusion(
    State(ui): State<UiState>,
    Extension(viewer): Extension<Viewer>,
    Path(id): Path<i32>,
) -> Response {
    match ui
        .api()
        .get::<Value>(&format!("/api/v5/importlistexclusion/{id}"))
        .await
    {
        Ok(exclusion) => form(&ui, &viewer, &exclusion, Vec::new()),
        Err(ApiCallError::NotFound) => {
            other_pages::not_found_page(&ui, &viewer, "/settings/importlists")
        }
        Err(error) => page_frame::server_error(&error),
    }
}

/// `POST /settings/importlists/exclusion/save`.
pub async fn save_exclusion(
    State(ui): State<UiState>,
    Extension(viewer): Extension<Viewer>,
    Extension(client): Extension<ClientInfo>,
    body: Bytes,
) -> Response {
    let posted = posted(&body);
    let id = number(&posted, "id");
    let exclusion = json!({
        "id": id,
        "title": field(&posted, "title").unwrap_or_default().trim(),
        "tvdbId": number(&posted, "tvdbId"),
        "tmdbId": number(&posted, "tmdbId"),
    });
    let (method, path) = if id > 0 {
        (Method::PUT, format!("/api/v5/importlistexclusion/{id}"))
    } else {
        (Method::POST, "/api/v5/importlistexclusion".to_owned())
    };
    match ui
        .api()
        .send(method, &path, Some(&exclusion), Some(&client))
        .await
    {
        Ok(_) => Redirect::to(&format!(
            "{}/settings/importlists?notice=saved",
            ui.url_base
        ))
        .into_response(),
        Err(ApiCallError::Validation(errors)) => {
            let messages = errors.into_iter().map(|error| error.message).collect();
            form(&ui, &viewer, &exclusion, messages)
        }
        Err(error) => form(&ui, &viewer, &exclusion, vec![error.summary()]),
    }
}

/// `POST /settings/importlists/exclusion/{id}/delete`.
pub async fn delete_exclusion(
    State(ui): State<UiState>,
    Extension(client): Extension<ClientInfo>,
    Path(id): Path<i32>,
) -> Response {
    let path = format!("/api/v5/importlistexclusion/{id}");
    // As the providers' delete on the same page: a refusal is shown, not
    // "Removed.".
    if let Err(error) = ui
        .api()
        .send(Method::DELETE, &path, None, Some(&client))
        .await
    {
        return (StatusCode::BAD_REQUEST, error.summary()).into_response();
    }
    Redirect::to(&format!(
        "{}/settings/importlists?notice=deleted",
        ui.url_base
    ))
    .into_response()
}
