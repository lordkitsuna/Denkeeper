//! Settings > Import Lists > Movies' own parts (D163): Radarr's list
//! sync level, "Sync Lists" and the movie exclusions, through
//! `/api/v3/config/importlist`, `/api/v3/command` and
//! `/api/v3/exclusions`. Radarr: `frontend/src/Settings/ImportLists/
//! Options` and `ImportListExclusions`.

use axum::Extension;
use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::http::Method;
use axum::response::{IntoResponse, Redirect, Response};
use denkeeper_db::commands::command_names;
use serde_json::{Value, json};

use crate::client_info::ClientInfo;
use crate::ui::api_client::ApiCallError;
use crate::ui::form::{field, number, posted};
use crate::ui::page_frame;
use crate::ui::ui_state::UiState;

/// Radarr's clean library levels with its labels.
const LEVELS: [(&str, &str); 5] = [
    ("disabled", "Disabled"),
    ("logOnly", "Log Only"),
    ("keepAndUnmonitor", "Keep and Unmonitor"),
    ("removeAndKeep", "Remove and Keep"),
    ("removeAndDelete", "Remove and Delete"),
];

/// One movie exclusion.
pub struct MovieExclusionRow {
    pub id: i64,
    pub title: String,
    pub year: i64,
    pub tmdb_id: i64,
}

/// What the movie import lists page shows besides the lists.
pub struct MovieListSection {
    /// Value, label and whether it is the saved one.
    pub levels: Vec<(&'static str, &'static str, bool)>,
    pub exclusions: Vec<MovieExclusionRow>,
}

/// The saved level and the exclusions, by title.
///
/// # Errors
/// The API's answer.
pub async fn movie_list_section(ui: &UiState) -> Result<MovieListSection, ApiCallError> {
    let config: Value = ui.api().get("/api/v3/config/importlist").await?;
    let level = config["listSyncLevel"].as_str().unwrap_or("disabled");
    let found: Vec<Value> = ui.api().get("/api/v3/exclusions").await?;
    let mut exclusions: Vec<MovieExclusionRow> = found
        .iter()
        .map(|exclusion| MovieExclusionRow {
            id: exclusion["id"].as_i64().unwrap_or_default(),
            title: exclusion["movieTitle"]
                .as_str()
                .unwrap_or_default()
                .to_owned(),
            year: exclusion["movieYear"].as_i64().unwrap_or_default(),
            tmdb_id: exclusion["tmdbId"].as_i64().unwrap_or_default(),
        })
        .collect();
    exclusions.sort_by_key(|exclusion| exclusion.title.to_lowercase());
    Ok(MovieListSection {
        levels: LEVELS
            .iter()
            .map(|(value, label)| (*value, *label, *value == level))
            .collect(),
        exclusions,
    })
}

fn back(ui: &UiState, notice: &str) -> Response {
    Redirect::to(&format!(
        "{}/settings/movies/importlists?notice={notice}",
        ui.url_base
    ))
    .into_response()
}

/// `POST /settings/movies/importlists/sync/save`.
pub async fn save_sync(
    State(ui): State<UiState>,
    Extension(client): Extension<ClientInfo>,
    body: Bytes,
) -> Response {
    let posted = posted(&body);
    let config = json!({
        "id": 1,
        "listSyncLevel": field(&posted, "listSyncLevel").unwrap_or("disabled"),
    });
    match ui
        .api()
        .send(
            Method::PUT,
            "/api/v3/config/importlist/1",
            Some(&config),
            Some(&client),
        )
        .await
    {
        Ok(_) => back(&ui, "saved"),
        Err(error) => page_frame::server_error(&error),
    }
}

/// `POST /settings/movies/importlists/sync/run`: Radarr's "Sync Lists",
/// `ImportListSync` for every list (the shows' too: the command is
/// shared, D161).
pub async fn run_sync(
    State(ui): State<UiState>,
    Extension(client): Extension<ClientInfo>,
) -> Response {
    let body = json!({"name": command_names::IMPORT_LIST_SYNC});
    match ui
        .api()
        .send(Method::POST, "/api/v3/command", Some(&body), Some(&client))
        .await
    {
        Ok(_) => back(&ui, "syncing"),
        Err(error) => page_frame::server_error(&error),
    }
}

/// `POST /settings/movies/importlists/exclusion/save`: a TMDB id, title
/// and year, as Radarr's exclusion form.
pub async fn add_exclusion(
    State(ui): State<UiState>,
    Extension(client): Extension<ClientInfo>,
    body: Bytes,
) -> Response {
    let posted = posted(&body);
    let exclusion = json!({
        "tmdbId": number(&posted, "tmdbId"),
        "movieTitle": field(&posted, "movieTitle").unwrap_or_default().trim(),
        "movieYear": number(&posted, "movieYear"),
    });
    match ui
        .api()
        .send(
            Method::POST,
            "/api/v3/exclusions",
            Some(&exclusion),
            Some(&client),
        )
        .await
    {
        Ok(_) => back(&ui, "excluded"),
        Err(ApiCallError::Validation(_)) => back(&ui, "notexcluded"),
        Err(error) => page_frame::server_error(&error),
    }
}

/// `POST /settings/movies/importlists/exclusion/{id}/delete`.
pub async fn delete_exclusion(
    State(ui): State<UiState>,
    Extension(client): Extension<ClientInfo>,
    Path(id): Path<i32>,
) -> Response {
    match ui
        .api()
        .send(
            Method::DELETE,
            &format!("/api/v3/exclusions/{id}"),
            None,
            Some(&client),
        )
        .await
    {
        Ok(_) => back(&ui, "deleted"),
        Err(error) => page_frame::server_error(&error),
    }
}
