//! Radarr's `/api/v3/alttitle` (`AlternativeTitleController`) and
//! `/api/v3/config/metadata` (`MetadataConfigController`; D155).

use axum::Json;
use axum::body::Bytes;
use axum::extract::{Path, RawQuery, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use denkeeper_api::{AlternativeTitleResource, MovieMetadataConfigResource};
use denkeeper_db::movies;
use serde_json::{Value, json};

use crate::api::api_error::ApiError;
use crate::api::api_state::ApiState;
use crate::api::query::Query;
use crate::api::series_edit::read_body;

/// Radarr's `TMDbCountryCode` names, by number.
const COUNTRIES: [&str; 13] = [
    "au", "br", "ca", "fr", "de", "gb", "in", "ie", "it", "nz", "ro", "es", "us",
];

/// A stored title as `(movie id, title id, title, clean title, source)`.
/// The movie's id stands for Radarr's metadata id: a movie here has one
/// metadata.
fn title_resource(
    (movie_id, id, title, clean, source): (i32, i32, String, String, String),
) -> AlternativeTitleResource {
    AlternativeTitleResource {
        id,
        source_type: source,
        movie_metadata_id: movie_id,
        title,
        clean_title: clean,
    }
}

/// `GET /api/v3/alttitle`: a movie's titles by `movieMetadataId` (here
/// the movie's id) or `movieId` (404 for one that doesn't exist, as
/// Radarr's `GetMovie`), or every title.
pub async fn list(
    State(api): State<ApiState>,
    RawQuery(raw): RawQuery,
) -> Result<Json<Vec<AlternativeTitleResource>>, ApiError> {
    let query = Query::parse(raw.as_deref())?;
    let ids = match (query.int("movieMetadataId")?, query.int("movieId")?) {
        (Some(id), _) => vec![id],
        (None, Some(id)) => {
            movies::movie(&api.pool, id)
                .await?
                .ok_or(ApiError::NotFound)?;
            vec![id]
        }
        (None, None) => movies::movies(&api.pool)
            .await?
            .iter()
            .map(|movie| movie.id)
            .collect(),
    };
    Ok(Json(
        movies::alternative_titles(&api.pool, &ids)
            .await?
            .into_iter()
            .map(title_resource)
            .collect(),
    ))
}

pub async fn get(
    State(api): State<ApiState>,
    Path(id): Path<i32>,
) -> Result<Json<AlternativeTitleResource>, ApiError> {
    movies::alternative_title(&api.pool, id)
        .await?
        .map(|row| Json(title_resource(row)))
        .ok_or(ApiError::NotFound)
}

fn config_resource(country: String) -> MovieMetadataConfigResource {
    MovieMetadataConfigResource {
        id: 1,
        certification_country: json!(country),
    }
}

/// A country by name (any case) or number, as ASP.NET binds an enum.
fn country_of(value: &Value) -> Option<&'static str> {
    match value {
        Value::Number(number) => COUNTRIES
            .get(usize::try_from(number.as_u64()?).ok()?)
            .copied(),
        Value::String(text) => match text.trim().parse::<usize>() {
            Ok(number) => COUNTRIES.get(number).copied(),
            Err(_) => COUNTRIES
                .iter()
                .copied()
                .find(|name| name.eq_ignore_ascii_case(text.trim())),
        },
        _ => None,
    }
}

pub async fn config(
    State(api): State<ApiState>,
) -> Result<Json<MovieMetadataConfigResource>, ApiError> {
    Ok(Json(config_resource(
        movies::movie_certification_country(&api.pool).await?,
    )))
}

/// Any id answers with the one row, as Radarr.
pub async fn config_by_id(
    State(api): State<ApiState>,
    Path(_id): Path<i32>,
) -> Result<Json<MovieMetadataConfigResource>, ApiError> {
    config(State(api)).await
}

/// 202 with the settings saved. A country Radarr doesn't have is a 400,
/// as its JSON reader refuses an unknown enum name; none keeps the saved
/// one. Movies show the new country's certification after their next
/// refresh, as in Radarr.
pub async fn update_config(
    State(api): State<ApiState>,
    Path(_id): Path<i32>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, ApiError> {
    let request: MovieMetadataConfigResource = read_body(&headers, &body, "metadata config")?;
    let country = if request.certification_country.is_null() {
        movies::movie_certification_country(&api.pool).await?
    } else {
        let country = country_of(&request.certification_country).ok_or_else(|| {
            ApiError::BadRequest(format!(
                "Invalid certificationCountry: {}",
                request.certification_country
            ))
        })?;
        movies::save_movie_certification_country(&api.pool, country).await?;
        country.to_owned()
    };
    Ok((StatusCode::ACCEPTED, Json(config_resource(country))).into_response())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn countries_by_name_or_number() {
        assert_eq!(country_of(&json!("GB")), Some("gb"));
        assert_eq!(country_of(&json!(12)), Some("us"));
        assert_eq!(country_of(&json!("0")), Some("au"));
        assert_eq!(country_of(&json!("xx")), None);
        assert_eq!(country_of(&json!(13)), None);
    }
}
