//! `/api/v5/tag` and `/api/v5/tag/detail` (upstream's v5 `TagController`
//! and `TagDetailsController`).

use axum::Json;
use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use denkeeper_api::{TagDetailsResource, TagRequest, TagResource, ValidationFailure};
use denkeeper_db::library::{self, Tag, TagChangeError, TagUsage};
use serde_json::json;

use crate::api::api_error::ApiError;
use crate::api::api_state::ApiState;
use crate::api::series_edit::read_body;

fn resource(tag: Tag) -> TagResource {
    TagResource {
        id: tag.id,
        label: tag.label,
    }
}

fn details(usage: TagUsage) -> TagDetailsResource {
    TagDetailsResource {
        id: usage.id,
        label: usage.label,
        delay_profile_ids: usage.delay_profile_ids,
        import_list_ids: usage.import_list_ids,
        notification_ids: usage.connection_ids,
        restriction_ids: usage.release_profile_ids,
        excluded_release_profile_ids: usage.excluded_release_profile_ids,
        indexer_ids: usage.indexer_ids,
        download_client_ids: usage.download_client_ids,
        auto_tag_ids: usage.auto_tag_ids,
        series_ids: usage.series_ids,
    }
}

/// Upstream's rule: not empty, then `^[a-z0-9-]+$` (any case).
fn valid_label(request: &TagRequest) -> Result<String, ApiError> {
    let label = request.label.clone().unwrap_or_default();
    if label.trim().is_empty() {
        return Err(ApiError::Validation(vec![ValidationFailure::not_blank(
            "Label",
            json!(request.label),
        )]));
    }
    if !label.chars().all(|c| c.is_ascii_alphanumeric() || c == '-') {
        return Err(ApiError::Validation(vec![ValidationFailure::rule(
            "Label",
            "RegularExpressionValidator",
            "Allowed characters a-z, 0-9 and -".to_owned(),
            json!(label),
        )]));
    }
    Ok(label)
}

fn change_error(error: TagChangeError) -> ApiError {
    match error {
        TagChangeError::InUse(_) | TagChangeError::LabelTaken(_) => {
            ApiError::Conflict(error.to_string())
        }
        TagChangeError::Database(error) => error.into(),
    }
}

/// Every tag by label, as upstream.
pub async fn list(State(api): State<ApiState>) -> Result<Json<Vec<TagResource>>, ApiError> {
    let mut tags = library::tags(&api.pool).await?;
    tags.sort_by(|a, b| a.label.cmp(&b.label));
    Ok(Json(tags.into_iter().map(resource).collect()))
}

pub async fn get(
    State(api): State<ApiState>,
    Path(id): Path<i32>,
) -> Result<Json<TagResource>, ApiError> {
    library::tag(&api.pool, id)
        .await?
        .map(|tag| Json(resource(tag)))
        .ok_or(ApiError::NotFound)
}

/// 201; a label that exists (any case) gives that tag.
pub async fn create(
    State(api): State<ApiState>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, ApiError> {
    let request: TagRequest = read_body(&headers, &body, "tag")?;
    let label = valid_label(&request)?;
    let id = library::add_tag(&api.pool, &label).await?;
    let tag = library::tag(&api.pool, id)
        .await?
        .ok_or(ApiError::NotFound)?;
    let location = format!("{}/api/v5/tag/{id}", api.url_base);
    Ok((
        StatusCode::CREATED,
        [(header::LOCATION, location)],
        Json(resource(tag)),
    )
        .into_response())
}

pub async fn update(
    State(api): State<ApiState>,
    Path(id): Path<i32>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, ApiError> {
    let request: TagRequest = read_body(&headers, &body, "tag")?;
    let label = valid_label(&request)?;
    if !library::rename_tag(&api.pool, id, &label)
        .await
        .map_err(change_error)?
    {
        return Err(ApiError::NotFound);
    }
    let tag = library::tag(&api.pool, id)
        .await?
        .ok_or(ApiError::NotFound)?;
    Ok((StatusCode::ACCEPTED, Json(resource(tag))).into_response())
}

/// 204; 409 while something uses the tag.
pub async fn delete(
    State(api): State<ApiState>,
    Path(id): Path<i32>,
) -> Result<StatusCode, ApiError> {
    library::delete_tag(&api.pool, id)
        .await
        .map_err(change_error)?;
    Ok(StatusCode::NO_CONTENT)
}

pub async fn list_details(
    State(api): State<ApiState>,
) -> Result<Json<Vec<TagDetailsResource>>, ApiError> {
    Ok(Json(
        library::tag_usage(&api.pool)
            .await?
            .into_iter()
            .map(details)
            .collect(),
    ))
}

pub async fn get_details(
    State(api): State<ApiState>,
    Path(id): Path<i32>,
) -> Result<Json<TagDetailsResource>, ApiError> {
    library::tag_usage(&api.pool)
        .await?
        .into_iter()
        .find(|usage| usage.id == id)
        .map(|usage| Json(details(usage)))
        .ok_or(ApiError::NotFound)
}
