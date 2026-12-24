//! Editing Lidarr's quality definitions, quality profiles and metadata
//! profiles in `/api/v1` (D177), as its controllers: `PUT
//! /qualitydefinition/{id}` and `/update`, and `POST`, `PUT`, `DELETE`
//! and `GET /schema` for both kinds of profile.

use axum::Json;
use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use denkeeper_api::ValidationFailure;
use denkeeper_db::music::{
    self, DeleteMusicProfileError, MusicMetadataProfileInput, MusicMetadataProfileRow,
    MusicQualityDefinitionInput, MusicQualityProfileInput, MusicQualityProfileRow,
};
use denkeeper_parser::music_quality::MusicQuality;
use denkeeper_profiles::custom_format::CustomFormat;
use denkeeper_profiles::music_profiles::{
    AUDIOBOOK, AlbumKind, MetadataItem, MusicProfileItem, NONE_PROFILE_NAME, PRIMARY_ALBUM_TYPES,
    RELEASE_STATUSES, SECONDARY_ALBUM_TYPES, add_missing_qualities, music_default_profile,
    validate_music_profile, with_every_status,
};
use serde_json::{Value, json};

use crate::api::api_error::ApiError;
use crate::api::api_state::ApiState;
use crate::api::lidarr_routes::{self, metadata_profile_resource, music_formats, profile_resource};
use crate::api::radarr_routes::{int, read_item};
use crate::api::series_edit::read_body;

// ---- Quality definitions ----

/// A definition's user fields from a request. Lidarr checks no sizes;
/// an empty title keeps the stored one.
fn read_definition(value: &Value) -> Option<MusicQualityDefinitionInput> {
    Some(MusicQualityDefinitionInput {
        id: i32::try_from(value["id"].as_i64()?).ok()?,
        title: value["title"]
            .as_str()
            .unwrap_or_default()
            .trim()
            .to_owned(),
        min_size: value["minSize"].as_f64(),
        max_size: value["maxSize"].as_f64(),
        preferred_size: value["preferredSize"].as_f64(),
    })
}

/// Fills empty titles from the stored definitions; drops unknown ids.
async fn with_titles(
    api: &ApiState,
    inputs: Vec<MusicQualityDefinitionInput>,
) -> Result<Vec<MusicQualityDefinitionInput>, ApiError> {
    let current = music::music_quality_definitions(&api.pool).await?;
    Ok(inputs
        .into_iter()
        .filter_map(|input| {
            let stored = current.iter().find(|row| row.id == input.id)?;
            Some(MusicQualityDefinitionInput {
                title: if input.title.is_empty() {
                    stored.title.clone()
                } else {
                    input.title.clone()
                },
                ..input
            })
        })
        .collect())
}

/// `PUT /api/v1/qualitydefinition/{id}`: 202 with the definition.
pub async fn update_definition(
    State(api): State<ApiState>,
    Path(id): Path<i32>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, ApiError> {
    let mut value: Value = read_body(&headers, &body, "quality definition")?;
    value["id"] = json!(id);
    let input = read_definition(&value)
        .ok_or_else(|| ApiError::BadRequest("Invalid quality definition".to_owned()))?;
    let inputs = with_titles(&api, vec![input]).await?;
    if inputs.is_empty() {
        return Err(ApiError::NotFound);
    }
    music::update_music_quality_definitions(&api.pool, &inputs).await?;
    let Json(updated) = lidarr_routes::get_definition(State(api), Path(id)).await?;
    Ok((StatusCode::ACCEPTED, Json(updated)).into_response())
}

/// `PUT /api/v1/qualitydefinition/update`: every definition sent; 202
/// with all of them.
pub async fn update_definitions(
    State(api): State<ApiState>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, ApiError> {
    let values: Vec<Value> = read_body(&headers, &body, "quality definitions")?;
    let inputs = with_titles(&api, values.iter().filter_map(read_definition).collect()).await?;
    music::update_music_quality_definitions(&api.pool, &inputs).await?;
    let Json(all) = lidarr_routes::list_definitions(State(api)).await?;
    Ok((StatusCode::ACCEPTED, Json(all)).into_response())
}

// ---- Quality profiles ----

/// A profile from a request, checked as Lidarr's
/// `QualityProfileController` validators.
fn read_profile(
    value: &Value,
    formats: &[CustomFormat],
) -> Result<MusicQualityProfileInput, ApiError> {
    let format_items: Vec<(i32, i32)> = value["formatItems"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|item| (int(item, "format", 0), int(item, "score", 0)))
        .collect();
    let mut items: Vec<MusicProfileItem> = value["items"]
        .as_array()
        .map(|items| items.iter().map(read_item).collect())
        .unwrap_or_default();
    // Lidarr's clients know its 38 qualities, not DSD (D191): any the
    // profile doesn't list is added, not allowed, where the defaults rank
    // it (D192). An empty list stays empty, for its own message.
    if !items.is_empty() {
        add_missing_qualities(&mut items);
    }
    let profile = MusicQualityProfileInput {
        name: value["name"].as_str().unwrap_or_default().trim().to_owned(),
        upgrade_allowed: value["upgradeAllowed"].as_bool().unwrap_or(false),
        cutoff: int(value, "cutoff", 0),
        min_format_score: int(value, "minFormatScore", 0),
        cutoff_format_score: int(value, "cutoffFormatScore", 0),
        items,
        format_items: format_items.clone(),
    };
    let mut failures = Vec::new();
    if profile.name.is_empty() {
        failures.push(ValidationFailure::rule(
            "Name",
            "NotEmptyValidator",
            "'Name' must not be empty.".to_owned(),
            value["name"].clone(),
        ));
    }
    for (property, message) in validate_music_profile(&profile.items, profile.cutoff) {
        failures.push(ValidationFailure::rule(
            property,
            "PredicateValidator",
            message.to_owned(),
            if property == "Cutoff" {
                json!(profile.cutoff)
            } else {
                Value::Null
            },
        ));
    }
    // Upstream: every music format, and no other, with a score.
    let sent: Vec<i32> = format_items.iter().map(|(id, _)| *id).collect();
    let all: Vec<i32> = formats.iter().map(|format| format.id).collect();
    if all.iter().any(|id| !sent.contains(id)) || sent.iter().any(|id| !all.contains(id)) {
        failures.push(ValidationFailure::rule(
            "FormatItems",
            "PredicateValidator",
            "All Custom Formats and no extra ones need to be present inside your Profile! Try refreshing your browser.".to_owned(),
            value["formatItems"].clone(),
        ));
    } else if !format_items.is_empty() {
        let scores = format_items.iter().map(|(_, score)| *score);
        let positive: i32 = scores.clone().filter(|score| *score > 0).sum();
        let highest = scores.max().unwrap_or(0);
        if positive < profile.min_format_score && highest < profile.min_format_score {
            failures.push(ValidationFailure::rule(
                "",
                "",
                "Minimum Custom Format Score can never be satisfied".to_owned(),
                Value::Null,
            ));
        }
    }
    if failures.is_empty() {
        Ok(profile)
    } else {
        Err(ApiError::Validation(failures))
    }
}

/// `POST /api/v1/qualityprofile`: 201 with the profile.
pub async fn create_profile(
    State(api): State<ApiState>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, ApiError> {
    let value: Value = read_body(&headers, &body, "quality profile")?;
    let formats = music_formats(&api).await?;
    let profile = read_profile(&value, &formats)?;
    let id = music::insert_music_quality_profile(&api.pool, &profile).await?;
    let location = format!("{}/api/v1/qualityprofile/{id}", api.url_base);
    let Json(created) = lidarr_routes::get_profile(State(api), Path(id)).await?;
    Ok((
        StatusCode::CREATED,
        [(header::LOCATION, location)],
        Json(created),
    )
        .into_response())
}

/// `PUT /api/v1/qualityprofile/{id}`: 202 with the profile.
pub async fn update_profile(
    State(api): State<ApiState>,
    Path(id): Path<i32>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, ApiError> {
    let value: Value = read_body(&headers, &body, "quality profile")?;
    let formats = music_formats(&api).await?;
    let profile = read_profile(&value, &formats)?;
    if !music::update_music_quality_profile(&api.pool, id, &profile).await? {
        return Err(ApiError::NotFound);
    }
    let Json(updated) = lidarr_routes::get_profile(State(api), Path(id)).await?;
    Ok((StatusCode::ACCEPTED, Json(updated)).into_response())
}

/// `DELETE /api/v1/qualityprofile/{id}`: 200; one an artist or a root
/// folder uses is refused with Lidarr's message.
pub async fn delete_profile(
    State(api): State<ApiState>,
    Path(id): Path<i32>,
) -> Result<StatusCode, ApiError> {
    match music::delete_music_quality_profile(&api.pool, id).await {
        Ok(_) => Ok(StatusCode::OK),
        Err(DeleteMusicProfileError::InUse(name)) => {
            Err(ApiError::BadRequest(format!("Profile [{name}] is in use.")))
        }
        Err(DeleteMusicProfileError::Database(error)) => Err(error.into()),
    }
}

/// `GET /api/v1/qualityprofile/schema`: Lidarr's
/// `GetDefaultProfile(string.Empty)`, every quality and none allowed.
pub async fn profile_schema(State(api): State<ApiState>) -> Result<Json<Value>, ApiError> {
    let formats = music_formats(&api).await?;
    let default = music_default_profile("", MusicQuality::UNKNOWN, &[]);
    Ok(Json(profile_resource(
        &MusicQualityProfileRow {
            id: 0,
            name: String::new(),
            upgrade_allowed: false,
            cutoff: default.cutoff,
            min_format_score: 0,
            cutoff_format_score: 0,
            items: default.items,
            format_items: Vec::new(),
        },
        &formats,
    )))
}

// ---- Metadata profiles ----

/// A list of `Profile…ItemResource`s as stored: the kind's id from
/// `field`, kinds `known` doesn't hold left out, in the order sent.
fn read_kinds(value: &Value, field: &str, known: &[AlbumKind]) -> Vec<MetadataItem> {
    value
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|item| {
            let id = i32::try_from(item[field]["id"].as_i64()?).ok()?;
            known
                .iter()
                .any(|kind| kind.id == id)
                .then(|| MetadataItem {
                    id,
                    allowed: item["allowed"].as_bool().unwrap_or(false),
                })
        })
        .collect()
}

/// A metadata profile from a request, checked as Lidarr's
/// `MetadataProfileController` validators.
fn read_metadata_profile(value: &Value) -> Result<MusicMetadataProfileInput, ApiError> {
    let mut secondary = SECONDARY_ALBUM_TYPES.to_vec();
    secondary.push(AUDIOBOOK);
    let profile = MusicMetadataProfileInput {
        name: value["name"].as_str().unwrap_or_default().trim().to_owned(),
        primary_album_types: read_kinds(
            &value["primaryAlbumTypes"],
            "albumType",
            &PRIMARY_ALBUM_TYPES,
        ),
        secondary_album_types: read_kinds(&value["secondaryAlbumTypes"], "albumType", &secondary),
        release_statuses: with_every_status(read_kinds(
            &value["releaseStatuses"],
            "releaseStatus",
            &RELEASE_STATUSES,
        )),
    };
    let mut failures = Vec::new();
    if profile.name == NONE_PROFILE_NAME {
        failures.push(ValidationFailure::rule(
            "Name",
            "NotEqualValidator",
            "'None' is a reserved profile name".to_owned(),
            value["name"].clone(),
        ));
    }
    if profile.name.is_empty() {
        failures.push(ValidationFailure::rule(
            "Name",
            "NotEmptyValidator",
            "'Name' must not be empty.".to_owned(),
            value["name"].clone(),
        ));
    }
    for (property, label, items, message) in [
        (
            "PrimaryAlbumTypes",
            "Primary Album Types",
            &profile.primary_album_types,
            "Must have at least one allowed primary type",
        ),
        (
            "SecondaryAlbumTypes",
            "Secondary Album Types",
            &profile.secondary_album_types,
            "Must have at least one allowed secondary type",
        ),
        (
            "ReleaseStatuses",
            "Release Statuses",
            &profile.release_statuses,
            "Must have at least one allowed release status",
        ),
    ] {
        let sent = value[property[..1].to_lowercase() + &property[1..]].clone();
        if items.is_empty() {
            failures.push(ValidationFailure::rule(
                property,
                "NotEmptyValidator",
                format!("'{label}' must not be empty."),
                sent.clone(),
            ));
        }
        if !items.iter().any(|item| item.allowed) {
            failures.push(ValidationFailure::rule(
                property,
                "PropertyValidator",
                message.to_owned(),
                sent,
            ));
        }
    }
    if failures.is_empty() {
        Ok(profile)
    } else {
        Err(ApiError::Validation(failures))
    }
}

/// A unique name violation as a failure on `Name` (Lidarr's database
/// refuses it without a message of its own).
fn name_taken(error: denkeeper_db::sqlx::Error, name: &str) -> ApiError {
    match &error {
        denkeeper_db::sqlx::Error::Database(database) if database.is_unique_violation() => {
            ApiError::Validation(vec![ValidationFailure::rule(
                "Name",
                "UniqueValidator",
                "'Name' must be unique.".to_owned(),
                json!(name),
            )])
        }
        _ => error.into(),
    }
}

async fn metadata_profile(api: &ApiState, id: i32) -> Result<MusicMetadataProfileRow, ApiError> {
    music::music_metadata_profiles(&api.pool)
        .await?
        .into_iter()
        .find(|row| row.id == id)
        .ok_or(ApiError::NotFound)
}

/// `POST /api/v1/metadataprofile`: 201 with the profile.
pub async fn create_metadata_profile(
    State(api): State<ApiState>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, ApiError> {
    let value: Value = read_body(&headers, &body, "metadata profile")?;
    let profile = read_metadata_profile(&value)?;
    let id = music::insert_music_metadata_profile(&api.pool, &profile)
        .await
        .map_err(|error| name_taken(error, &profile.name))?;
    let location = format!("{}/api/v1/metadataprofile/{id}", api.url_base);
    let created = metadata_profile_resource(&metadata_profile(&api, id).await?);
    Ok((
        StatusCode::CREATED,
        [(header::LOCATION, location)],
        Json(created),
    )
        .into_response())
}

/// `PUT /api/v1/metadataprofile/{id}`: 202 with the profile. The None
/// profile stays as it is (Lidarr's service refuses altering it).
pub async fn update_metadata_profile(
    State(api): State<ApiState>,
    Path(id): Path<i32>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, ApiError> {
    let value: Value = read_body(&headers, &body, "metadata profile")?;
    let profile = read_metadata_profile(&value)?;
    if metadata_profile(&api, id).await?.name == NONE_PROFILE_NAME {
        return Err(ApiError::BadRequest(
            "Not permitted to alter None metadata profile".to_owned(),
        ));
    }
    if !music::update_music_metadata_profile(&api.pool, id, &profile)
        .await
        .map_err(|error| name_taken(error, &profile.name))?
    {
        return Err(ApiError::NotFound);
    }
    let updated = metadata_profile_resource(&metadata_profile(&api, id).await?);
    Ok((StatusCode::ACCEPTED, Json(updated)).into_response())
}

/// `DELETE /api/v1/metadataprofile/{id}`: 200; None, and one an artist
/// or a root folder uses, are refused with Lidarr's message.
pub async fn delete_metadata_profile(
    State(api): State<ApiState>,
    Path(id): Path<i32>,
) -> Result<StatusCode, ApiError> {
    let in_use = |name: &str| ApiError::BadRequest(format!("Metadata profile [{name}] is in use."));
    let Some(row) = music::music_metadata_profiles(&api.pool)
        .await?
        .into_iter()
        .find(|row| row.id == id)
    else {
        return Ok(StatusCode::OK);
    };
    if row.name == NONE_PROFILE_NAME {
        return Err(in_use(&row.name));
    }
    match music::delete_music_metadata_profile(&api.pool, id).await {
        Ok(_) => Ok(StatusCode::OK),
        Err(DeleteMusicProfileError::InUse(name)) => Err(in_use(&name)),
        Err(DeleteMusicProfileError::Database(error)) => Err(error.into()),
    }
}

/// `GET /api/v1/metadataprofile/schema`: every kind by id descending
/// (the lists are in id order),
/// none allowed, as Lidarr's `MetadataProfileSchemaController`.
pub async fn metadata_profile_schema() -> Json<Value> {
    let none = |kinds: &[AlbumKind]| -> Vec<MetadataItem> {
        kinds
            .iter()
            .rev()
            .map(|kind| MetadataItem {
                id: kind.id,
                allowed: false,
            })
            .collect()
    };
    Json(metadata_profile_resource(&MusicMetadataProfileRow {
        id: 0,
        name: String::new(),
        primary_album_types: none(&PRIMARY_ALBUM_TYPES),
        secondary_album_types: none(&SECONDARY_ALBUM_TYPES),
        release_statuses: none(&RELEASE_STATUSES),
    }))
}
