//! Settings > Music > Import Lists' own part (D177): Lidarr's import
//! list exclusions, through `/api/v1/importlistexclusion`. Lidarr:
//! `frontend/src/Settings/ImportLists/ImportListExclusions`.

use axum::Extension;
use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::http::Method;
use axum::response::{IntoResponse, Redirect, Response};
use serde_json::{Value, json};

use crate::client_info::ClientInfo;
use crate::ui::api_client::ApiCallError;
use crate::ui::delay_profile_pages::{field, posted};
use crate::ui::page_frame;
use crate::ui::ui_state::UiState;

/// One music exclusion: an artist's or an album's MusicBrainz id.
pub struct MusicExclusionRow {
    pub id: i64,
    pub name: String,
    pub foreign_id: String,
}

/// The exclusions, by name.
///
/// # Errors
/// The API's answer.
pub async fn music_exclusion_rows(ui: &UiState) -> Result<Vec<MusicExclusionRow>, ApiCallError> {
    let found: Vec<Value> = ui.api().get("/api/v1/importlistexclusion").await?;
    let mut rows: Vec<MusicExclusionRow> = found
        .iter()
        .map(|exclusion| MusicExclusionRow {
            id: exclusion["id"].as_i64().unwrap_or_default(),
            name: exclusion["artistName"]
                .as_str()
                .unwrap_or_default()
                .to_owned(),
            foreign_id: exclusion["foreignId"]
                .as_str()
                .unwrap_or_default()
                .to_owned(),
        })
        .collect();
    rows.sort_by_key(|row| row.name.to_lowercase());
    Ok(rows)
}

fn back(ui: &UiState, notice: &str) -> Response {
    Redirect::to(&format!(
        "{}/settings/music/importlists?notice={notice}",
        ui.url_base
    ))
    .into_response()
}

/// `POST /settings/music/importlists/exclusion/save`: a MusicBrainz id
/// and a name, as Lidarr's exclusion form.
pub async fn add_exclusion(
    State(ui): State<UiState>,
    Extension(client): Extension<ClientInfo>,
    body: Bytes,
) -> Response {
    let posted = posted(&body);
    let exclusion = json!({
        "foreignId": field(&posted, "foreignId").unwrap_or_default().trim(),
        "artistName": field(&posted, "artistName").unwrap_or_default().trim(),
    });
    match ui
        .api()
        .send(
            Method::POST,
            "/api/v1/importlistexclusion",
            Some(&exclusion),
            Some(&client),
        )
        .await
    {
        Ok(_) => back(&ui, "excluded"),
        Err(ApiCallError::Validation(_)) => back(&ui, "notexcludedmusic"),
        Err(error) => page_frame::server_error(&error),
    }
}

/// `POST /settings/music/importlists/exclusion/{id}/delete`.
pub async fn delete_exclusion(
    State(ui): State<UiState>,
    Extension(client): Extension<ClientInfo>,
    Path(id): Path<i32>,
) -> Response {
    match ui
        .api()
        .send(
            Method::DELETE,
            &format!("/api/v1/importlistexclusion/{id}"),
            None,
            Some(&client),
        )
        .await
    {
        Ok(_) => back(&ui, "deleted"),
        Err(error) => page_frame::server_error(&error),
    }
}
