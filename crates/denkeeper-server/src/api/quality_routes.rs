//! `/api/v5/qualitydefinition` and `/api/v5/qualityprofile` (upstream's
//! `QualityDefinitionController`, `QualityProfileController` and
//! `QualityProfileSchemaController`; D24).

use axum::Json;
use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use denkeeper_api::{
    QualityDefinitionResource, QualityProfileResource, QualityResource, ValidationFailure,
};
use denkeeper_db::profiles::{self, DeleteProfileError, QualityDefinitionRow};
use denkeeper_profiles::QualityProfile;
use denkeeper_profiles::profile_validation::validate_profile;
use denkeeper_profiles::quality_profile::default_profile;
use serde_json::{Value, json};

use crate::api::api_error::ApiError;
use crate::api::api_state::ApiState;
use crate::api::series_edit::read_body;

fn definition_resource(row: &QualityDefinitionRow) -> QualityDefinitionResource {
    QualityDefinitionResource {
        id: row.id,
        quality: Some(QualityResource::from(row.quality)),
        title: Some(row.title.clone()),
        weight: row.weight(),
    }
}

pub async fn list_definitions(
    State(api): State<ApiState>,
) -> Result<Json<Vec<QualityDefinitionResource>>, ApiError> {
    let rows = profiles::quality_definitions(&api.pool).await?;
    Ok(Json(rows.iter().map(definition_resource).collect()))
}

pub async fn get_definition(
    State(api): State<ApiState>,
    Path(id): Path<i32>,
) -> Result<Json<QualityDefinitionResource>, ApiError> {
    let row = profiles::quality_definition(&api.pool, id)
        .await?
        .ok_or(ApiError::NotFound)?;
    Ok(Json(definition_resource(&row)))
}

/// A blank title keeps upstream's resource shape but would show nothing:
/// refused, as the database refuses it.
fn title_of(resource: &QualityDefinitionResource) -> Result<String, ApiError> {
    match resource.title.as_deref().map(str::trim) {
        Some(title) if !title.is_empty() => Ok(title.to_owned()),
        _ => Err(ApiError::Validation(vec![ValidationFailure::not_blank(
            "Title",
            resource.title.clone().map_or(Value::Null, Value::String),
        )])),
    }
}

/// 202 with the definition; only the title changes (D24).
pub async fn update_definition(
    State(api): State<ApiState>,
    Path(id): Path<i32>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, ApiError> {
    let resource: QualityDefinitionResource = read_body(&headers, &body, "quality definition")?;
    let title = title_of(&resource)?;
    let mut connection = api.pool.acquire().await?;
    let missing = profiles::update_definition_titles(&mut connection, &[(id, title)]).await?;
    if !missing.is_empty() {
        return Err(ApiError::NotFound);
    }
    let row = profiles::quality_definition(&api.pool, id)
        .await?
        .ok_or(ApiError::NotFound)?;
    Ok((StatusCode::ACCEPTED, Json(definition_resource(&row))).into_response())
}

/// 200 with every definition; all titles change or none (404 for an
/// unknown id).
pub async fn update_definitions(
    State(api): State<ApiState>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Json<Vec<QualityDefinitionResource>>, ApiError> {
    let resources: Vec<QualityDefinitionResource> =
        read_body(&headers, &body, "quality definitions")?;
    let titles = resources
        .iter()
        .map(|resource| Ok((resource.id, title_of(resource)?)))
        .collect::<Result<Vec<_>, ApiError>>()?;
    let mut connection = api.pool.acquire().await?;
    let missing = profiles::update_definition_titles(&mut connection, &titles).await?;
    if let Some(id) = missing.first() {
        return Err(ApiError::Missing(format!(
            "Quality definition {id} does not exist"
        )));
    }
    list_definitions(State(api)).await
}

/// Every custom format's id and name, newest first (upstream's order in a
/// profile's `formatItems`).
pub async fn format_names(
    pool: &denkeeper_db::sqlx::PgPool,
) -> Result<Vec<(i32, String)>, ApiError> {
    let mut formats: Vec<(i32, String)> = profiles::custom_formats(pool)
        .await?
        .into_iter()
        .map(|format| (format.id, format.name))
        .collect();
    formats.sort_by_key(|(id, _)| std::cmp::Reverse(*id));
    Ok(formats)
}

pub async fn list_profiles(
    State(api): State<ApiState>,
) -> Result<Json<Vec<QualityProfileResource>>, ApiError> {
    let rows = profiles::quality_profiles(&api.pool).await?;
    let formats = format_names(&api.pool).await?;
    Ok(Json(
        rows.iter()
            .map(|profile| QualityProfileResource::from_profile(profile, &formats))
            .collect(),
    ))
}

pub async fn get_profile(
    State(api): State<ApiState>,
    Path(id): Path<i32>,
) -> Result<Json<QualityProfileResource>, ApiError> {
    let profile = profiles::quality_profile(&api.pool, id)
        .await?
        .ok_or(ApiError::NotFound)?;
    let formats = format_names(&api.pool).await?;
    Ok(Json(QualityProfileResource::from_profile(
        &profile, &formats,
    )))
}

/// Upstream's `GetDefaultProfile("")`: every quality, none allowed, every
/// custom format at 0.
pub async fn profile_schema(
    State(api): State<ApiState>,
) -> Result<Json<QualityProfileResource>, ApiError> {
    let formats = format_names(&api.pool).await?;
    Ok(Json(QualityProfileResource::from_profile(
        &default_profile("", None, &[]),
        &formats,
    )))
}

/// The request as a valid profile, or upstream's validation failures.
fn valid_profile(
    resource: &QualityProfileResource,
    formats: &[(i32, String)],
) -> Result<QualityProfile, ApiError> {
    // Upstream: every format, and no other, must be in the request.
    let mut sent: Vec<i32> = resource
        .format_items
        .iter()
        .flatten()
        .map(|item| item.format)
        .collect();
    sent.sort_unstable();
    let mut known: Vec<i32> = formats.iter().map(|(id, _)| *id).collect();
    known.sort_unstable();
    if sent != known {
        return Err(ApiError::Validation(vec![ValidationFailure::rule(
            "FormatItems",
            "PredicateValidator",
            "All Custom Formats and no extra ones need to be present inside your Profile! Try refreshing your browser.".to_owned(),
            json!(resource.format_items),
        )]));
    }
    let profile = resource.to_model().map_err(|id| {
        ApiError::Validation(vec![ValidationFailure::rule(
            "Items",
            "QualityValidator",
            format!("Unknown quality {id}"),
            json!(id),
        )])
    })?;
    let issues = validate_profile(&profile);
    if issues.is_empty() {
        return Ok(profile);
    }
    Err(ApiError::Validation(
        issues
            .into_iter()
            .map(|issue| {
                let attempted = match issue.property.as_str() {
                    "Name" => resource.name.clone().map_or(Value::Null, Value::String),
                    "Cutoff" => json!(resource.cutoff),
                    "MinUpgradeFormatScore" => json!(resource.min_upgrade_format_score),
                    "Items" => json!(resource.items),
                    _ => Value::Null,
                };
                ValidationFailure::rule(&issue.property, issue.code, issue.message, attempted)
            })
            .collect(),
    ))
}

/// 201 with the new profile and its `Location`.
pub async fn create_profile(
    State(api): State<ApiState>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, ApiError> {
    let resource: QualityProfileResource = read_body(&headers, &body, "quality profile")?;
    let formats = format_names(&api.pool).await?;
    let profile = valid_profile(&resource, &formats)?;
    let id = profiles::insert_quality_profile(&api.pool, &profile).await?;
    let stored = profiles::quality_profile(&api.pool, id)
        .await?
        .ok_or(ApiError::NotFound)?;
    let location = format!("{}/api/v5/qualityprofile/{id}", api.url_base);
    Ok((
        StatusCode::CREATED,
        [(header::LOCATION, location)],
        Json(QualityProfileResource::from_profile(&stored, &formats)),
    )
        .into_response())
}

/// 202 with the profile; the route's id names it.
pub async fn update_profile(
    State(api): State<ApiState>,
    Path(id): Path<i32>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, ApiError> {
    let resource: QualityProfileResource = read_body(&headers, &body, "quality profile")?;
    let formats = format_names(&api.pool).await?;
    let profile = QualityProfile {
        id,
        ..valid_profile(&resource, &formats)?
    };
    if !profiles::update_quality_profile(&api.pool, &profile).await? {
        return Err(ApiError::NotFound);
    }
    let stored = profiles::quality_profile(&api.pool, id)
        .await?
        .ok_or(ApiError::NotFound)?;
    Ok((
        StatusCode::ACCEPTED,
        Json(QualityProfileResource::from_profile(&stored, &formats)),
    )
        .into_response())
}

/// 204, also for a missing profile; 400 while a series uses it.
pub async fn delete_profile(
    State(api): State<ApiState>,
    Path(id): Path<i32>,
) -> Result<StatusCode, ApiError> {
    match profiles::delete_quality_profile(&api.pool, id).await {
        Ok(()) => Ok(StatusCode::NO_CONTENT),
        Err(error @ DeleteProfileError::InUse(_)) => Err(ApiError::BadRequest(error.to_string())),
        Err(DeleteProfileError::Database(error)) => Err(error.into()),
    }
}
