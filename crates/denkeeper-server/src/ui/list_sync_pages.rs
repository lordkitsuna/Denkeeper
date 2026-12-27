//! The list sync options and "Sync Now" under Settings > Import Lists
//! (D47), through `/api/v5/settings/importlist` and `/api/v5/command`.
//! Upstream: `frontend/src/Settings/ImportLists/Options`.

use axum::Extension;
use axum::body::Bytes;
use axum::extract::State;
use axum::http::Method;
use axum::response::{IntoResponse, Redirect, Response};
use denkeeper_db::commands::command_names;
use serde_json::{Value, json};

use crate::client_info::ClientInfo;
use crate::ui::api_client::ApiCallError;
use crate::ui::delay_profile_pages::tag_labels;
use crate::ui::form::{field, number, posted};
use crate::ui::page_frame;
use crate::ui::ui_state::UiState;

/// The clean library levels with upstream's labels.
const LEVELS: [(&str, &str); 4] = [
    ("disabled", "Disabled"),
    ("logOnly", "Log Only"),
    ("keepAndUnmonitor", "Keep and Unmonitor"),
    ("keepAndTag", "Keep and Tag"),
];

/// What the import lists page shows of the sync settings.
pub struct ListSyncSection {
    /// Value, label and whether it is the saved one.
    pub levels: Vec<(&'static str, &'static str, bool)>,
    /// Tag id, label and whether it is the saved one, by label.
    pub tags: Vec<(i64, String, bool)>,
    pub no_tag: bool,
}

/// The saved settings and the tags to choose from.
///
/// # Errors
/// The API's answer.
pub async fn list_sync_section(ui: &UiState) -> Result<ListSyncSection, ApiCallError> {
    let settings: Value = ui.api().get("/api/v5/settings/importlist").await?;
    let level = settings["listSyncLevel"].as_str().unwrap_or("disabled");
    let tag = settings["listSyncTag"].as_i64().unwrap_or_default();
    let mut tags: Vec<(i64, String, bool)> = tag_labels(ui)
        .await?
        .into_iter()
        .map(|(id, label)| (id, label, id == tag))
        .collect();
    tags.sort_by_key(|(_, label, _)| label.to_lowercase());
    Ok(ListSyncSection {
        levels: LEVELS
            .iter()
            .map(|(value, label)| (*value, *label, *value == level))
            .collect(),
        no_tag: !tags.iter().any(|(_, _, chosen)| *chosen),
        tags,
    })
}

fn back(ui: &UiState, notice: &str) -> Response {
    Redirect::to(&format!(
        "{}/settings/importlists?notice={notice}",
        ui.url_base
    ))
    .into_response()
}

/// `POST /settings/importlists/sync/save`.
pub async fn save_list_sync(
    State(ui): State<UiState>,
    Extension(client): Extension<ClientInfo>,
    body: Bytes,
) -> Response {
    let posted = posted(&body);
    let settings = json!({
        "id": 1,
        "listSyncLevel": field(&posted, "listSyncLevel").unwrap_or("disabled"),
        "listSyncTag": number(&posted, "listSyncTag"),
    });
    match ui
        .api()
        .send(
            Method::PUT,
            "/api/v5/settings/importlist/1",
            Some(&settings),
            Some(&client),
        )
        .await
    {
        Ok(_) => back(&ui, "saved"),
        Err(ApiCallError::Validation(_)) => back(&ui, "synctag"),
        Err(error) => page_frame::server_error(&error),
    }
}

/// `POST /settings/importlists/sync/run`: queues `ImportListSync` for
/// every list, as upstream's "Sync Lists" button does.
pub async fn run_list_sync(
    State(ui): State<UiState>,
    Extension(client): Extension<ClientInfo>,
) -> Response {
    let body = json!({"name": command_names::IMPORT_LIST_SYNC});
    match ui
        .api()
        .send(Method::POST, "/api/v5/command", Some(&body), Some(&client))
        .await
    {
        Ok(_) => back(&ui, "syncing"),
        Err(error) => page_frame::server_error(&error),
    }
}
