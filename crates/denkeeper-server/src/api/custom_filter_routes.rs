//! `/api/v5/customfilter` (upstream's v5 `CustomFilterController`; D110):
//! the saved filters of the list pages, stored as sent.

use axum::Json;
use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use denkeeper_api::{
    CustomFilterRequest, CustomFilterResource, MAX_FILTER_ROWS, ValidationFailure,
};
use denkeeper_db::custom_filter::{self, CustomFilterRow};
use serde_json::{Value, json};

use crate::api::api_error::ApiError;
use crate::api::api_state::ApiState;
use crate::api::body::read_body;

/// A validation failure when the request has more than
/// [`MAX_FILTER_ROWS`] rows.
fn check_rows(request: &CustomFilterRequest) -> Result<(), ApiError> {
    let rows = request.filters.as_ref().map_or(0, Vec::len);
    if rows > MAX_FILTER_ROWS {
        return Err(ApiError::Validation(vec![ValidationFailure::rule(
            "Filters",
            "",
            format!("A custom filter takes at most {MAX_FILTER_ROWS} rows."),
            json!(rows),
        )]));
    }
    Ok(())
}

fn resource(row: CustomFilterRow) -> CustomFilterResource {
    let filters = match row.filters {
        Value::Array(filters) => filters,
        _ => Vec::new(),
    };
    CustomFilterResource {
        id: row.id,
        kind: row.kind,
        label: row.label,
        filters,
    }
}

/// The request as a row. Upstream's columns are not null and it has no
/// validator, so a missing type or label is stored empty.
fn row(id: i32, request: CustomFilterRequest) -> CustomFilterRow {
    CustomFilterRow {
        id,
        kind: request.kind.unwrap_or_default(),
        label: request.label.unwrap_or_default(),
        filters: Value::Array(request.filters.unwrap_or_default()),
    }
}

pub async fn list(
    State(api): State<ApiState>,
) -> Result<Json<Vec<CustomFilterResource>>, ApiError> {
    let rows = custom_filter::custom_filters(&api.pool).await?;
    Ok(Json(rows.into_iter().map(resource).collect()))
}

pub async fn get(
    State(api): State<ApiState>,
    Path(id): Path<i32>,
) -> Result<Json<CustomFilterResource>, ApiError> {
    custom_filter::custom_filter(&api.pool, id)
        .await?
        .map(|row| Json(resource(row)))
        .ok_or(ApiError::NotFound)
}

/// 201 with the stored filter.
pub async fn create(
    State(api): State<ApiState>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, ApiError> {
    create_at(&api, &headers, &body, "v5").await
}

/// Radarr's `/api/v3/customfilter`: the same filters (the libraries'
/// pages tell theirs apart by `type`), its own Location (D172).
pub async fn create_v3(
    State(api): State<ApiState>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, ApiError> {
    create_at(&api, &headers, &body, "v3").await
}

/// Lidarr's `/api/v1/customfilter`, as Radarr's (D177).
pub async fn create_v1(
    State(api): State<ApiState>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, ApiError> {
    create_at(&api, &headers, &body, "v1").await
}

/// Radarr and Lidarr answer a delete with 200.
pub async fn delete_v3(state: State<ApiState>, id: Path<i32>) -> Result<StatusCode, ApiError> {
    delete(state, id).await.map(|_| StatusCode::OK)
}

async fn create_at(
    api: &ApiState,
    headers: &HeaderMap,
    body: &Bytes,
    version: &str,
) -> Result<Response, ApiError> {
    let request: CustomFilterRequest = read_body(headers, body, "custom filter")?;
    check_rows(&request)?;
    let new = row(0, request);
    let id =
        custom_filter::insert_custom_filter(&api.pool, &new.kind, &new.label, &new.filters).await?;
    let stored = CustomFilterRow { id, ..new };
    let location = format!("{}/api/{version}/customfilter/{id}", api.url_base);
    Ok((
        StatusCode::CREATED,
        [(header::LOCATION, location)],
        Json(resource(stored)),
    )
        .into_response())
}

/// 202 with the stored filter; the id is the route's.
pub async fn update(
    State(api): State<ApiState>,
    Path(id): Path<i32>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, ApiError> {
    let request: CustomFilterRequest = read_body(&headers, &body, "custom filter")?;
    check_rows(&request)?;
    let changed = row(id, request);
    if !custom_filter::update_custom_filter(&api.pool, &changed).await? {
        return Err(ApiError::NotFound);
    }
    Ok((StatusCode::ACCEPTED, Json(resource(changed))).into_response())
}

/// 204.
pub async fn delete(
    State(api): State<ApiState>,
    Path(id): Path<i32>,
) -> Result<StatusCode, ApiError> {
    custom_filter::delete_custom_filter(&api.pool, id).await?;
    Ok(StatusCode::NO_CONTENT)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rows_are_capped() {
        let with = |rows: usize| CustomFilterRequest {
            filters: Some(vec![json!({"key": "monitored", "value": [true]}); rows]),
            ..CustomFilterRequest::default()
        };
        assert!(
            check_rows(&CustomFilterRequest::default()).is_ok(),
            "a filter without rows is accepted"
        );
        assert!(
            check_rows(&with(MAX_FILTER_ROWS)).is_ok(),
            "a filter at the row cap is accepted"
        );
        let refused = check_rows(&with(MAX_FILTER_ROWS + 1));
        assert!(
            matches!(&refused, Err(ApiError::Validation(failures)) if failures.len() == 1),
            "{refused:?}"
        );
    }
}
