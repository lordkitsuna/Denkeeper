//! Radarr's `/api/v3/credit` (its `CreditController`; D147): movies' cast
//! and crew.

use axum::Json;
use axum::extract::{Path, RawQuery, State};
use denkeeper_api::CreditResource;
use denkeeper_db::movies::{self, MovieCredit};
use serde_json::json;

use crate::api::api_error::ApiError;
use crate::api::api_state::ApiState;
use crate::api::query::Query;

/// Radarr's resource. The headshot's `url` is TMDB's own: Radarr routes
/// it through its cover proxy, which Denkeeper doesn't have.
fn resource(credit: MovieCredit) -> CreditResource {
    CreditResource {
        id: credit.id,
        person_name: credit.name,
        credit_tmdb_id: credit.credit_tmdb_id,
        person_tmdb_id: credit.person_tmdb_id,
        movie_metadata_id: credit.movie_id,
        images: credit
            .headshot_url
            .map(|url| json!({"coverType": "headshot", "url": url, "remoteUrl": url}))
            .into_iter()
            .collect(),
        department: credit.department,
        job: credit.job,
        character: credit.character,
        order: credit.credit_order,
        kind: credit.kind,
    }
}

/// A movie's credits by `movieMetadataId` or `movieId` (the same id
/// here), every movie's without either.
pub async fn list(
    State(api): State<ApiState>,
    RawQuery(raw): RawQuery,
) -> Result<Json<Vec<CreditResource>>, ApiError> {
    let query = Query::parse(raw.as_deref())?;
    let movie_id = match query.int("movieMetadataId")? {
        Some(id) => Some(id),
        None => query.int("movieId")?,
    };
    Ok(Json(
        movies::movie_credits(&api.pool, movie_id)
            .await?
            .into_iter()
            .map(resource)
            .collect(),
    ))
}

pub async fn get(
    State(api): State<ApiState>,
    Path(id): Path<i32>,
) -> Result<Json<CreditResource>, ApiError> {
    movies::movie_credit(&api.pool, id)
        .await?
        .map(|credit| Json(resource(credit)))
        .ok_or(ApiError::NotFound)
}
