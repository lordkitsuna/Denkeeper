//! `/api/v5/importlistexclusion` (upstream's v5
//! `ImportListExclusionController`; D46): paged, with `tmdbId` beside
//! upstream's `tvdbId`.

use axum::Json;
use axum::body::Bytes;
use axum::extract::{Path, RawQuery, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use denkeeper_api::{
    ImportListExclusionBulkResource, ImportListExclusionResource, PagingResource, ValidationFailure,
};
use denkeeper_db::import_lists::{self, ExclusionRow, ExclusionSort};
use serde_json::{Value, json};

use crate::api::api_error::ApiError;
use crate::api::api_state::ApiState;
use crate::api::query::Query;
use crate::api::series_edit::read_body;

const ALREADY_ADDED: &str = "This exclusion has already been added.";

fn resource(row: ExclusionRow) -> ImportListExclusionResource {
    ImportListExclusionResource {
        id: row.id,
        tvdb_id: row.tvdb_id.unwrap_or_default(),
        tmdb_id: row.tmdb_id.unwrap_or_default(),
        title: Some(row.title),
    }
}

/// Upstream's sort keys and `tmdbId` (case ignored); anything else sorts
/// by id.
fn sort(key: Option<&str>) -> (ExclusionSort, &'static str) {
    let key = key.map(str::trim).unwrap_or_default();
    [
        ("id", ExclusionSort::Id),
        ("title", ExclusionSort::Title),
        ("tvdbId", ExclusionSort::TvdbId),
        ("tmdbId", ExclusionSort::TmdbId),
    ]
    .into_iter()
    .find(|(name, _)| name.eq_ignore_ascii_case(key))
    .map_or((ExclusionSort::Id, "id"), |(name, sort)| (sort, name))
}

/// Newest first by default, as upstream.
pub async fn list(
    State(api): State<ApiState>,
    RawQuery(raw): RawQuery,
) -> Result<Json<PagingResource<ImportListExclusionResource>>, ApiError> {
    let query = Query::parse(raw.as_deref())?;
    let page = query.int("page")?.unwrap_or(1).max(1);
    let page_size = query.int("pageSize")?.unwrap_or(10).max(1);
    let (sort, sort_key) = sort(query.text("sortKey"));
    let ascending = query
        .text("sortDirection")
        .map(str::trim)
        .is_some_and(|direction| direction.eq_ignore_ascii_case("ascending"));
    let total = import_lists::exclusion_count(&api.pool).await?;
    let rows = import_lists::exclusion_page(
        &api.pool,
        sort,
        ascending,
        i64::from(page_size),
        i64::from(page - 1) * i64::from(page_size),
    )
    .await?;
    Ok(Json(PagingResource {
        page,
        page_size,
        sort_key: Some(sort_key.to_owned()),
        sort_direction: if ascending { "ascending" } else { "descending" }.to_owned(),
        total_records: i32::try_from(total).unwrap_or(i32::MAX),
        records: rows.into_iter().map(resource).collect(),
    }))
}

pub async fn get(
    State(api): State<ApiState>,
    Path(id): Path<i32>,
) -> Result<Json<ImportListExclusionResource>, ApiError> {
    import_lists::exclusion(&api.pool, id)
        .await?
        .map(|row| Json(resource(row)))
        .ok_or(ApiError::NotFound)
}

/// Upstream's rules: an id (`tvdbId`, or here `tmdbId`) not excluded yet
/// and a title. Returns the row to save.
async fn validate(
    api: &ApiState,
    id: i32,
    request: ImportListExclusionResource,
) -> Result<ExclusionRow, ApiError> {
    let tvdb_id = (request.tvdb_id > 0).then_some(request.tvdb_id);
    let tmdb_id = (request.tmdb_id > 0).then_some(request.tmdb_id);
    let title = request.title.unwrap_or_default().trim().to_owned();
    let mut failures = Vec::new();
    if tvdb_id.is_none() && tmdb_id.is_none() {
        failures.push(ValidationFailure::rule(
            "TvdbId",
            "NotEmptyValidator",
            "'Tvdb Id' must not be empty.".to_owned(),
            json!(request.tvdb_id),
        ));
    } else if import_lists::conflicting_exclusion(&api.pool, id, tvdb_id, tmdb_id)
        .await?
        .is_some()
    {
        let (property, value) = if tvdb_id.is_some() {
            ("TvdbId", request.tvdb_id)
        } else {
            ("TmdbId", request.tmdb_id)
        };
        failures.push(ValidationFailure::rule(
            property,
            "ImportListExclusionExistsValidator",
            ALREADY_ADDED.to_owned(),
            json!(value),
        ));
    }
    if title.is_empty() {
        failures.push(ValidationFailure::rule(
            "Title",
            "NotEmptyValidator",
            "'Title' must not be empty.".to_owned(),
            Value::String(title.clone()),
        ));
    }
    if !failures.is_empty() {
        return Err(ApiError::Validation(failures));
    }
    Ok(ExclusionRow {
        id,
        tvdb_id,
        tmdb_id,
        title,
    })
}

/// A save that lost a race with another for the same id.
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

/// 201 with the new exclusion.
pub async fn create(
    State(api): State<ApiState>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, ApiError> {
    let request: ImportListExclusionResource = read_body(&headers, &body, "import list exclusion")?;
    let row = validate(&api, 0, request).await?;
    let id = import_lists::insert_exclusion(&api.pool, row.tvdb_id, row.tmdb_id, &row.title)
        .await
        .map_err(save_error)?;
    let location = format!("{}/api/v5/importlistexclusion/{id}", api.url_base);
    Ok((
        StatusCode::CREATED,
        [(header::LOCATION, location)],
        Json(resource(ExclusionRow { id, ..row })),
    )
        .into_response())
}

/// 202, as upstream; the route's id names the exclusion.
pub async fn update(
    State(api): State<ApiState>,
    Path(id): Path<i32>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, ApiError> {
    let request: ImportListExclusionResource = read_body(&headers, &body, "import list exclusion")?;
    let row = validate(&api, id, request).await?;
    if !import_lists::update_exclusion(&api.pool, &row)
        .await
        .map_err(save_error)?
    {
        return Err(ApiError::NotFound);
    }
    Ok((StatusCode::ACCEPTED, Json(resource(row))).into_response())
}

/// 204, also for an unknown id, as upstream.
pub async fn delete(
    State(api): State<ApiState>,
    Path(id): Path<i32>,
) -> Result<StatusCode, ApiError> {
    import_lists::delete_exclusions(&api.pool, &[id]).await?;
    Ok(StatusCode::NO_CONTENT)
}

pub async fn bulk_delete(
    State(api): State<ApiState>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<StatusCode, ApiError> {
    let request: ImportListExclusionBulkResource =
        read_body(&headers, &body, "import list exclusions")?;
    import_lists::delete_exclusions(&api.pool, &request.ids).await?;
    Ok(StatusCode::NO_CONTENT)
}
