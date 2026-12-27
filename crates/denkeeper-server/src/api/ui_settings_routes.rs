//! `/api/v5/settings/ui` (upstream's v5 `UiSettingsController`; D55): the
//! UI options. The server-rendered UI uses the theme, header colour and
//! colour-impaired mode (D125); the rest are kept for clients.

use axum::Json;
use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use denkeeper_api::{UiSettingsResource, ValidationFailure};
use denkeeper_db::client_settings;
use denkeeper_parser::language::Language;
use serde_json::{Value, json};

use crate::api::api_error::ApiError;
use crate::api::api_state::ApiState;
use crate::api::body::{laid_over, read_body};

pub async fn get(State(api): State<ApiState>) -> Result<Json<UiSettingsResource>, ApiError> {
    get_by_id(State(api), Path(1)).await
}

/// Upstream answers with the id asked (`GetResourceById`).
pub async fn get_by_id(
    State(api): State<ApiState>,
    Path(id): Path<i32>,
) -> Result<Json<UiSettingsResource>, ApiError> {
    let stored = client_settings::ui_settings(&api.pool).await?;
    let mut settings: UiSettingsResource = denkeeper_api::case_insensitive::from_value(stored)
        .unwrap_or_else(|error| {
            tracing::warn!(%error, "UI settings unreadable; upstream's defaults used");
            UiSettingsResource::default()
        });
    settings.id = id;
    Ok(Json(settings))
}

/// 202 with the settings saved, the fields sent laid over the stored ones
/// (a field left out keeps its value); upstream's rules on the language
/// and the header colour.
pub async fn update(
    State(api): State<ApiState>,
    Path(id): Path<i32>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, ApiError> {
    let sent: Value = read_body(&headers, &body, "UI settings")?;
    let Json(current) = get_by_id(State(api.clone()), Path(id)).await?;
    let mut request: UiSettingsResource = laid_over(&current, &sent, "UI settings")?;
    let mut failures = Vec::new();
    if Language::by_id(request.ui_language).is_none() {
        failures.push(ValidationFailure::rule(
            "UiLanguage",
            "",
            "Invalid UI Language value".to_owned(),
            json!(request.ui_language),
        ));
    }
    if request.ui_language < 1 {
        failures.push(ValidationFailure::rule(
            "UiLanguage",
            "GreaterThanOrEqualValidator",
            "The UI Language value cannot be less than 1".to_owned(),
            json!(request.ui_language),
        ));
    }
    if let Some(color) = request.header_color.as_deref()
        && color != "gradient"
        && color != "fullColor"
    {
        failures.push(ValidationFailure::rule(
            "HeaderColor",
            "PredicateValidator",
            "Header Color must be 'gradient' or 'fullColor'".to_owned(),
            json!(color),
        ));
    }
    if !failures.is_empty() {
        return Err(ApiError::Validation(failures));
    }
    request.id = 1;
    let stored =
        serde_json::to_value(&request).map_err(|error| ApiError::Internal(error.to_string()))?;
    client_settings::save_ui_settings(&api.pool, &stored).await?;
    request.id = id;
    Ok((StatusCode::ACCEPTED, Json(request)).into_response())
}
