//! Radarr's `/api/v3/exclusions` (`ImportListExclusionController` and
//! `ImportListExclusionExistsValidator`; D159).

use axum::Json;
use axum::body::Bytes;
use axum::extract::{Path, RawQuery, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use denkeeper_api::{
    ImportListExclusionBulkResource, MovieExclusionResource, PagingResource, ValidationFailure,
};
use denkeeper_db::movies::{self, MovieExclusionRow, MovieExclusionSort};
use serde_json::{Value, json};

use crate::api::api_error::ApiError;
use crate::api::api_state::ApiState;
use crate::api::query::Query;
use crate::api::series_edit::read_body;

const ALREADY_ADDED: &str = "This exclusion has already been added.";

fn resource(row: MovieExclusionRow) -> MovieExclusionResource {
    MovieExclusionResource {
        id: row.id,
        tmdb_id: row.tmdb_id,
        movie_title: Some(row.movie_title),
        movie_year: row.movie_year,
    }
}

/// `GET /api/v3/exclusions`: every exclusion (Radarr marks it
/// deprecated for the paged list).
pub async fn list(
    State(api): State<ApiState>,
) -> Result<Json<Vec<MovieExclusionResource>>, ApiError> {
    Ok(Json(
        movies::movie_exclusions(&api.pool)
            .await?
            .into_iter()
            .map(resource)
            .collect(),
    ))
}

/// Radarr's sort keys, case ignored; anything else sorts by id.
fn sort(key: Option<&str>) -> (MovieExclusionSort, &'static str) {
    let key = key.map(str::trim).unwrap_or_default();
    [
        ("id", MovieExclusionSort::Id),
        ("movieTitle", MovieExclusionSort::MovieTitle),
        ("movieYear", MovieExclusionSort::MovieYear),
        ("tmdbId", MovieExclusionSort::TmdbId),
    ]
    .into_iter()
    .find(|(name, _)| name.eq_ignore_ascii_case(key))
    .map_or((MovieExclusionSort::Id, "id"), |(name, sort)| (sort, name))
}

/// `GET /api/v3/exclusions/paged`: newest first by default, as Radarr.
pub async fn paged(
    State(api): State<ApiState>,
    RawQuery(raw): RawQuery,
) -> Result<Json<PagingResource<MovieExclusionResource>>, ApiError> {
    let query = Query::parse(raw.as_deref())?;
    let page = query.int("page")?.unwrap_or(1).max(1);
    let page_size = query.int("pageSize")?.unwrap_or(10).max(1);
    let (sort, sort_key) = sort(query.text("sortKey"));
    let ascending = query
        .text("sortDirection")
        .map(str::trim)
        .is_some_and(|direction| direction.eq_ignore_ascii_case("ascending"));
    let total = movies::movie_exclusion_count(&api.pool).await?;
    let rows = movies::movie_exclusion_page(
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
) -> Result<Json<MovieExclusionResource>, ApiError> {
    movies::movie_exclusion(&api.pool, id)
        .await?
        .map(|row| Json(resource(row)))
        .ok_or(ApiError::NotFound)
}

/// Radarr's rules: a TMDB id not excluded yet (other than by `id`
/// itself), a title, a year not below 0. The row to save.
async fn validate(
    api: &ApiState,
    id: i32,
    request: MovieExclusionResource,
) -> Result<MovieExclusionRow, ApiError> {
    let title = request.movie_title.unwrap_or_default().trim().to_owned();
    let mut failures = Vec::new();
    if request.tmdb_id <= 0 {
        failures.push(ValidationFailure::rule(
            "TmdbId",
            "NotEmptyValidator",
            "'Tmdb Id' must not be empty.".to_owned(),
            json!(request.tmdb_id),
        ));
    } else if movies::conflicting_movie_exclusion(&api.pool, id, request.tmdb_id)
        .await?
        .is_some()
    {
        failures.push(ValidationFailure::rule(
            "TmdbId",
            "ImportListExclusionExistsValidator",
            ALREADY_ADDED.to_owned(),
            json!(request.tmdb_id),
        ));
    }
    if title.is_empty() {
        failures.push(ValidationFailure::rule(
            "MovieTitle",
            "NotEmptyValidator",
            "'Movie Title' must not be empty.".to_owned(),
            Value::String(title.clone()),
        ));
    }
    if request.movie_year < 0 {
        failures.push(ValidationFailure::rule(
            "MovieYear",
            "GreaterThanOrEqualValidator",
            "'Movie Year' must be greater than or equal to '0'.".to_owned(),
            json!(request.movie_year),
        ));
    }
    if !failures.is_empty() {
        return Err(ApiError::Validation(failures));
    }
    Ok(MovieExclusionRow {
        id,
        tmdb_id: request.tmdb_id,
        movie_title: title,
        movie_year: request.movie_year,
    })
}

/// A save that lost a race with another for the same TMDB id.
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

/// `POST /api/v3/exclusions`: 201 with the new exclusion.
pub async fn create(
    State(api): State<ApiState>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, ApiError> {
    let request: MovieExclusionResource = read_body(&headers, &body, "import list exclusion")?;
    let row = validate(&api, 0, request).await?;
    let mut connection = api.pool.acquire().await?;
    let stored = movies::add_movie_exclusions(
        &mut connection,
        &[(row.tmdb_id, row.movie_title, row.movie_year)],
    )
    .await
    .map_err(save_error)?
    .pop()
    .ok_or_else(|| ApiError::Internal("The exclusion was not stored".to_owned()))?;
    let location = format!("{}/api/v3/exclusions/{}", api.url_base, stored.id);
    Ok((
        StatusCode::CREATED,
        [(header::LOCATION, location)],
        Json(resource(stored)),
    )
        .into_response())
}

/// `POST /api/v3/exclusions/bulk`: each one not excluded yet is stored;
/// the stored exclusion of every TMDB id given comes back. Entries
/// without a TMDB id or title are skipped.
pub async fn bulk_create(
    State(api): State<ApiState>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Json<Vec<MovieExclusionResource>>, ApiError> {
    let request: Vec<MovieExclusionResource> =
        read_body(&headers, &body, "import list exclusions")?;
    let wanted: Vec<(i32, String, i32)> = request
        .into_iter()
        .filter_map(|exclusion| {
            let title = exclusion.movie_title.unwrap_or_default().trim().to_owned();
            (exclusion.tmdb_id > 0 && !title.is_empty()).then_some((
                exclusion.tmdb_id,
                title,
                exclusion.movie_year.max(0),
            ))
        })
        .collect();
    let mut connection = api.pool.acquire().await?;
    let stored = movies::add_movie_exclusions(&mut connection, &wanted).await?;
    Ok(Json(stored.into_iter().map(resource).collect()))
}

/// `PUT /api/v3/exclusions/{id}`: 202, as Radarr.
pub async fn update(
    State(api): State<ApiState>,
    Path(id): Path<i32>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, ApiError> {
    let request: MovieExclusionResource = read_body(&headers, &body, "import list exclusion")?;
    let row = validate(&api, id, request).await?;
    if !movies::update_movie_exclusion(&api.pool, &row)
        .await
        .map_err(save_error)?
    {
        return Err(ApiError::NotFound);
    }
    Ok((StatusCode::ACCEPTED, Json(resource(row))).into_response())
}

/// `DELETE /api/v3/exclusions/{id}`: 200, also for an unknown id.
pub async fn delete(
    State(api): State<ApiState>,
    Path(id): Path<i32>,
) -> Result<StatusCode, ApiError> {
    movies::delete_movie_exclusions(&api.pool, &[id]).await?;
    Ok(StatusCode::OK)
}

/// `DELETE /api/v3/exclusions/bulk`: 200 with `{}`.
pub async fn bulk_delete(
    State(api): State<ApiState>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Json<Value>, ApiError> {
    let request: ImportListExclusionBulkResource =
        read_body(&headers, &body, "import list exclusions")?;
    movies::delete_movie_exclusions(&api.pool, &request.ids).await?;
    Ok(Json(json!({})))
}
