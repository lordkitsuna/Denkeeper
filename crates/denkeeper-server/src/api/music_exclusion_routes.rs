//! Lidarr's `/api/v1/importlistexclusion` (`ImportListExclusionController`,
//! `ImportListExclusionExistsValidator`; D177): artists and albums by
//! MusicBrainz id.

use axum::Json;
use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use denkeeper_api::ValidationFailure;
use denkeeper_db::music::{self, MusicExclusionRow};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::api::api_error::ApiError;
use crate::api::api_state::ApiState;
use crate::api::series_edit::read_body;

const ALREADY_ADDED: &str = "This exclusion has already been added.";

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct ExclusionRequest {
    foreign_id: Option<String>,
    artist_name: Option<String>,
}

fn resource(row: &MusicExclusionRow) -> Value {
    json!({"id": row.id, "foreignId": row.foreign_id, "artistName": row.name})
}

pub async fn list(State(api): State<ApiState>) -> Result<Json<Vec<Value>>, ApiError> {
    Ok(Json(
        music::music_exclusions(&api.pool)
            .await?
            .iter()
            .map(resource)
            .collect(),
    ))
}

pub async fn get(
    State(api): State<ApiState>,
    Path(id): Path<i32>,
) -> Result<Json<Value>, ApiError> {
    music::music_exclusion(&api.pool, id)
        .await?
        .map(|row| Json(resource(&row)))
        .ok_or(ApiError::NotFound)
}

/// .NET's `Guid.TryParse`: 32 hex digits, bare (`N`), hyphenated 8-4-4-4-12
/// (`D`), or that in braces (`B`) or parentheses (`P`).
fn is_guid(text: &str) -> bool {
    let inner = match (text.chars().next(), text.chars().last()) {
        (Some('{'), Some('}')) | (Some('('), Some(')')) if text.len() == 38 => &text[1..37],
        _ => text,
    };
    let hex = |part: &str| part.chars().all(|c| c.is_ascii_hexdigit());
    match inner.len() {
        32 => hex(inner) && inner == text,
        36 => {
            let parts: Vec<&str> = inner.split('-').collect();
            parts.iter().map(|part| part.len()).eq([8, 4, 4, 4, 12]) && parts.iter().all(|p| hex(p))
        }
        _ => false,
    }
}

/// Lidarr's rules: a foreign id that is a GUID not excluded yet (other
/// than by `id` itself), and a name. The row to save.
async fn validate(
    api: &ApiState,
    id: i32,
    request: ExclusionRequest,
) -> Result<MusicExclusionRow, ApiError> {
    let foreign_id = request.foreign_id.unwrap_or_default().trim().to_owned();
    let name = request.artist_name.unwrap_or_default().trim().to_owned();
    let mut failures = Vec::new();
    if foreign_id.is_empty() {
        failures.push(ValidationFailure::rule(
            "ForeignId",
            "NotEmptyValidator",
            "'Foreign Id' must not be empty.".to_owned(),
            Value::String(foreign_id.clone()),
        ));
    } else if !is_guid(&foreign_id) {
        failures.push(ValidationFailure::rule(
            "ForeignId",
            "GuidValidator",
            "String is not a valid Guid".to_owned(),
            Value::String(foreign_id.clone()),
        ));
    } else if music::conflicting_music_exclusion(&api.pool, id, &foreign_id)
        .await?
        .is_some()
    {
        failures.push(ValidationFailure::rule(
            "ForeignId",
            "ImportListExclusionExistsValidator",
            ALREADY_ADDED.to_owned(),
            Value::String(foreign_id.clone()),
        ));
    }
    if name.is_empty() {
        failures.push(ValidationFailure::rule(
            "ArtistName",
            "NotEmptyValidator",
            "'Artist Name' must not be empty.".to_owned(),
            Value::String(name.clone()),
        ));
    }
    if !failures.is_empty() {
        return Err(ApiError::Validation(failures));
    }
    Ok(MusicExclusionRow {
        id,
        foreign_id,
        name,
    })
}

/// A save that lost a race with another for the same foreign id.
fn save_error(error: denkeeper_db::sqlx::Error) -> ApiError {
    if error
        .as_database_error()
        .is_some_and(|db| db.is_unique_violation())
    {
        ApiError::BadRequest(ALREADY_ADDED.to_owned())
    } else {
        error.into()
    }
}

/// `POST`: 201 with the new exclusion.
pub async fn create(
    State(api): State<ApiState>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, ApiError> {
    let request: ExclusionRequest = read_body(&headers, &body, "import list exclusion")?;
    let row = validate(&api, 0, request).await?;
    let stored = music::insert_music_exclusion(&api.pool, &row.foreign_id, &row.name)
        .await
        .map_err(save_error)?;
    let location = format!("{}/api/v1/importlistexclusion/{}", api.url_base, stored.id);
    Ok((
        StatusCode::CREATED,
        [(header::LOCATION, location)],
        Json(resource(&stored)),
    )
        .into_response())
}

/// `PUT /{id}`: 202, as Lidarr.
pub async fn update(
    State(api): State<ApiState>,
    Path(id): Path<i32>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, ApiError> {
    let request: ExclusionRequest = read_body(&headers, &body, "import list exclusion")?;
    let row = validate(&api, id, request).await?;
    if !music::update_music_exclusion(&api.pool, &row)
        .await
        .map_err(save_error)?
    {
        return Err(ApiError::NotFound);
    }
    Ok((StatusCode::ACCEPTED, Json(resource(&row))).into_response())
}

/// `DELETE /{id}`: 200, also for an unknown id.
pub async fn delete(
    State(api): State<ApiState>,
    Path(id): Path<i32>,
) -> Result<StatusCode, ApiError> {
    music::delete_music_exclusion(&api.pool, id).await?;
    Ok(StatusCode::OK)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn guids_are_read_as_dotnet_reads_them() {
        let d = "11111111-2222-3333-4444-555555555555";
        assert!(is_guid(d));
        assert!(is_guid(&format!("{{{d}}}")));
        assert!(is_guid(&format!("({d})")));
        assert!(is_guid(&d.replace('-', "")));
        assert!(!is_guid(&format!("{{{}}}", d.replace('-', ""))));
        assert!(!is_guid("not-a-guid"));
        assert!(!is_guid("11111111-2222-3333-4444-55555555555g"));
    }
}
