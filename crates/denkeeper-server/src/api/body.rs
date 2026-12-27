//! JSON request bodies, read as upstream's model binder reads them.

use axum::body::Bytes;
use axum::http::HeaderMap;
use serde::de::DeserializeOwned;
use serde_json::Value;

use crate::api::api_error::ApiError;
use crate::api::command_routes::is_json;

/// A JSON body read case-insensitively, as upstream's binder.
pub(crate) fn read_body<T: DeserializeOwned>(
    headers: &HeaderMap,
    body: &Bytes,
    what: &str,
) -> Result<T, ApiError> {
    if !is_json(headers) {
        return Err(ApiError::UnsupportedMediaType);
    }
    let value = serde_json::from_slice::<Value>(body)
        .map_err(|error| ApiError::BadRequest(format!("Invalid JSON: {error}")))?;
    denkeeper_api::case_insensitive::from_value(value)
        .map_err(|error| ApiError::BadRequest(format!("Invalid {what}: {error}")))
}
