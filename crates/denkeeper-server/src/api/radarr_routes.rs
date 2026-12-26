//! The rest of the first `/api/v3` routes (D98, D101): system status as
//! Radarr, movie root folders, tags with their movie usage, and movie
//! quality definitions and profiles (D103). Commands and
//! the tag routes are the shows' own handlers: their resources are the
//! same in both APIs.

use axum::Json;
use axum::body::Bytes;
use axum::extract::{Path, RawQuery, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use denkeeper_api::{RootFolderRequest, UnmappedFolder, ValidationFailure};
use denkeeper_db::library::{self, AddRootFolderError, RootFolder};
use denkeeper_db::movies::{self, MovieQualityDefinitionRow, MovieQualityProfileRow};
use denkeeper_parser::movie_quality::MovieQuality;
use denkeeper_profiles::Library;
use denkeeper_profiles::custom_format::CustomFormat;
use denkeeper_profiles::movie_profiles::MovieProfileItem;
use serde_json::{Map, Value, json};

use crate::api::api_error::ApiError;
use crate::api::api_state::ApiState;
use crate::api::query::Query;
use crate::api::series_edit::read_body;
use crate::api::{command_routes, root_folder_routes, system_routes, tag_routes};
use crate::disk::{self, DETAILS_TIMEOUT, FolderDetails};

/// The Radarr release Denkeeper's `/api/v3` answers as (the reference
/// commit's version), for clients that check it.
const RADARR_VERSION: &str = "7.1.2.0";

/// A `Location` under `/api/v5/` moved to `/api/v3/`.
fn v3_location(mut response: Response) -> Response {
    let moved = response
        .headers()
        .get(header::LOCATION)
        .and_then(|value| value.to_str().ok())
        .map(|location| location.replacen("/api/v5/", "/api/v3/", 1))
        .and_then(|location| HeaderValue::from_str(&location).ok());
    if let Some(location) = moved {
        response.headers_mut().insert(header::LOCATION, location);
    }
    response
}

/// The shows' status with Radarr's name and version, and its
/// `isContainerized`.
pub async fn status(State(api): State<ApiState>) -> Result<Json<Value>, ApiError> {
    let Json(shows) = system_routes::status(State(api)).await?;
    let mut status = serde_json::to_value(shows).unwrap_or(Value::Null);
    status["appName"] = json!("Radarr");
    status["version"] = json!(RADARR_VERSION);
    let docker = status["isDocker"].clone();
    status["isContainerized"] = docker;
    Ok(Json(status))
}

/// `POST /api/v3/command`: the shared queue.
pub async fn create_command(
    state: State<ApiState>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, ApiError> {
    Ok(v3_location(
        command_routes::create_in(state, Some("movies"), headers, body).await?,
    ))
}

/// `POST /api/v3/tag`: tags are shared by both libraries.
pub async fn create_tag(
    state: State<ApiState>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, ApiError> {
    Ok(v3_location(tag_routes::create(state, headers, body).await?))
}

/// `DELETE /api/v3/tag/{id}`: 200, as Radarr; 409 while something uses it.
pub async fn delete_tag(state: State<ApiState>, id: Path<i32>) -> Result<StatusCode, ApiError> {
    tag_routes::delete(state, id).await?;
    Ok(StatusCode::OK)
}

fn tag_details(usage: &library::TagUsage) -> Value {
    // The other kinds come with the movie library's own (17f, 17i).
    json!({
        "id": usage.id, "label": usage.label,
        "delayProfileIds": usage.movie_delay_profile_ids,
        "importListIds": usage.movie_import_list_ids,
        "notificationIds": [], "releaseProfileIds": usage.movie_release_profile_ids,
        "indexerIds": [],
        "downloadClientIds": [], "autoTagIds": [], "movieIds": usage.movie_ids,
    })
}

pub async fn list_tag_details(State(api): State<ApiState>) -> Result<Json<Vec<Value>>, ApiError> {
    Ok(Json(
        library::tag_usage(&api.pool)
            .await?
            .iter()
            .map(tag_details)
            .collect(),
    ))
}

pub async fn get_tag_details(
    State(api): State<ApiState>,
    Path(id): Path<i32>,
) -> Result<Json<Value>, ApiError> {
    library::tag_usage(&api.pool)
        .await?
        .iter()
        .find(|usage| usage.id == id)
        .map(|usage| Json(tag_details(usage)))
        .ok_or(ApiError::NotFound)
}

/// Radarr's `RootFolderResource`: the shows' without `isEmpty` and
/// `totalSpace`.
fn root_folder_resource(folder: &RootFolder, details: &FolderDetails) -> Value {
    let mut resource = json!({
        "id": folder.id,
        "path": folder.path,
        "accessible": details.accessible,
        "unmappedFolders": details
            .unmapped
            .iter()
            .map(|name| UnmappedFolder::in_root(&folder.path, name))
            .collect::<Vec<_>>(),
    });
    if let Some(free) = details.free_space {
        resource["freeSpace"] = json!(free);
    }
    resource
}

pub async fn list_root_folders(State(api): State<ApiState>) -> Result<Json<Vec<Value>>, ApiError> {
    let folders = library::movie_root_folders(&api.pool).await?;
    let movie_paths = library::movie_paths(&api.pool).await?;
    let mut tasks = Vec::with_capacity(folders.len());
    for folder in &folders {
        tasks.push(tokio::spawn(disk::folder_details_within(
            folder.path.clone(),
            movie_paths.clone(),
            Some(DETAILS_TIMEOUT),
        )));
    }
    let mut resources = Vec::with_capacity(folders.len());
    for (folder, task) in folders.iter().zip(tasks) {
        let details = task.await.unwrap_or_default();
        resources.push(root_folder_resource(folder, &details));
    }
    Ok(Json(resources))
}

pub async fn get_root_folder(
    State(api): State<ApiState>,
    Path(id): Path<i32>,
    RawQuery(raw): RawQuery,
) -> Result<Json<Value>, ApiError> {
    let query = Query::parse(raw.as_deref())?;
    let limit = match query.text("timeout").map(str::trim) {
        Some(text) if text.eq_ignore_ascii_case("false") => None,
        _ => Some(DETAILS_TIMEOUT),
    };
    let folder = library::movie_root_folder(&api.pool, id)
        .await?
        .ok_or(ApiError::NotFound)?;
    let movie_paths = library::movie_paths(&api.pool).await?;
    let details = disk::folder_details_within(folder.path.clone(), movie_paths, limit).await;
    Ok(Json(root_folder_resource(&folder, &details)))
}

/// 201 with the folder; the shows' path rules (D17). A path that is a
/// root folder of either library is refused.
pub async fn create_root_folder(
    State(api): State<ApiState>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, ApiError> {
    let request: RootFolderRequest = read_body(&headers, &body, "root folder")?;
    let path = root_folder_routes::validate_path(&api, request.path.unwrap_or_default()).await?;
    let folder = match library::insert_movie_root_folder(&api.pool, &path).await {
        Ok(folder) => folder,
        Err(AddRootFolderError::Exists(path)) => {
            return Err(ApiError::Validation(vec![ValidationFailure::rule(
                "Path",
                "RootFolderValidator",
                format!("Path '{path}' is already configured as a root folder"),
                json!(path),
            )]));
        }
        Err(AddRootFolderError::Database(error)) => return Err(error.into()),
    };
    let movie_paths = library::movie_paths(&api.pool).await?;
    let details =
        disk::folder_details_within(folder.path.clone(), movie_paths, Some(DETAILS_TIMEOUT)).await;
    let location = format!("{}/api/v3/rootfolder/{}", api.url_base, folder.id);
    Ok((
        StatusCode::CREATED,
        [(header::LOCATION, location)],
        Json(root_folder_resource(&folder, &details)),
    )
        .into_response())
}

/// 200 whether or not it existed, as upstream. Movies are untouched.
pub async fn delete_root_folder(
    State(api): State<ApiState>,
    Path(id): Path<i32>,
) -> Result<StatusCode, ApiError> {
    library::delete_movie_root_folder(&api.pool, id).await?;
    Ok(StatusCode::OK)
}

fn quality_value(id: i32) -> Value {
    let quality = MovieQuality::find_by_id(id).unwrap_or(MovieQuality::UNKNOWN);
    serde_json::to_value(quality).unwrap_or(Value::Null)
}

fn definition_resource(row: &MovieQualityDefinitionRow) -> Value {
    let mut resource = Map::new();
    resource.insert("id".to_owned(), json!(row.id));
    resource.insert("quality".to_owned(), quality_value(row.quality));
    resource.insert("title".to_owned(), json!(row.title));
    resource.insert("weight".to_owned(), json!(row.weight));
    for (name, size) in [
        ("minSize", row.min_size),
        ("maxSize", row.max_size),
        ("preferredSize", row.preferred_size),
    ] {
        if let Some(size) = size {
            resource.insert(name.to_owned(), json!(size));
        }
    }
    Value::Object(resource)
}

/// An item as `QualityProfileQualityItemResource`; nulls left out, as
/// upstream's serializer does.
fn item_resource(item: &MovieProfileItem) -> Value {
    let mut resource = Map::new();
    resource.insert("id".to_owned(), json!(item.id));
    if let Some(name) = &item.name {
        resource.insert("name".to_owned(), json!(name));
    }
    if let Some(quality) = item.quality {
        resource.insert("quality".to_owned(), quality_value(quality));
    }
    resource.insert(
        "items".to_owned(),
        Value::Array(item.items.iter().map(item_resource).collect()),
    );
    resource.insert("allowed".to_owned(), json!(item.allowed));
    Value::Object(resource)
}

/// The movie custom formats, by id.
async fn movie_formats(api: &ApiState) -> Result<Vec<CustomFormat>, ApiError> {
    Ok(denkeeper_db::profiles::formats_in(&api.pool, Library::Movies).await?)
}

fn profile_resource(row: &MovieQualityProfileRow, formats: &[CustomFormat]) -> Value {
    let language = if row.language == -2 {
        json!({"id": -2, "name": "Original"})
    } else {
        let language = denkeeper_parser::language::Language::by_id(row.language)
            .unwrap_or(denkeeper_parser::language::Language::UNKNOWN);
        json!({"id": language.id, "name": language.name})
    };
    json!({
        "id": row.id, "name": row.name, "upgradeAllowed": row.upgrade_allowed,
        "cutoff": row.cutoff,
        "items": row.items.iter().map(item_resource).collect::<Vec<_>>(),
        "minFormatScore": row.min_format_score, "cutoffFormatScore": row.cutoff_format_score,
        "minUpgradeFormatScore": row.min_upgrade_format_score,
        // Every movie format, as upstream lists them; unset scores are 0.
        "formatItems": formats.iter().map(|format| json!({
            "format": format.id,
            "name": format.name,
            "score": row.format_items.iter().find(|(id, _)| *id == format.id).map_or(0, |(_, score)| *score),
        })).collect::<Vec<_>>(),
        "language": language,
    })
}

pub async fn list_definitions(State(api): State<ApiState>) -> Result<Json<Vec<Value>>, ApiError> {
    Ok(Json(
        movies::movie_quality_definitions(&api.pool)
            .await?
            .iter()
            .map(definition_resource)
            .collect(),
    ))
}

pub async fn get_definition(
    State(api): State<ApiState>,
    Path(id): Path<i32>,
) -> Result<Json<Value>, ApiError> {
    movies::movie_quality_definitions(&api.pool)
        .await?
        .iter()
        .find(|row| row.id == id)
        .map(|row| Json(definition_resource(row)))
        .ok_or(ApiError::NotFound)
}

pub async fn list_profiles(State(api): State<ApiState>) -> Result<Json<Vec<Value>>, ApiError> {
    let formats = movie_formats(&api).await?;
    Ok(Json(
        movies::movie_quality_profiles(&api.pool)
            .await?
            .iter()
            .map(|row| profile_resource(row, &formats))
            .collect(),
    ))
}

pub async fn get_profile(
    State(api): State<ApiState>,
    Path(id): Path<i32>,
) -> Result<Json<Value>, ApiError> {
    let formats = movie_formats(&api).await?;
    movies::movie_quality_profiles(&api.pool)
        .await?
        .iter()
        .find(|row| row.id == id)
        .map(|row| Json(profile_resource(row, &formats)))
        .ok_or(ApiError::NotFound)
}

/// Radarr's `QualityDefinitionLimits`, MB per minute.
const SIZE_MIN: f64 = 0.0;
const SIZE_MAX: f64 = 2000.0;

pub async fn definition_limits() -> Json<Value> {
    Json(json!({"min": 0, "max": 2000}))
}

/// A definition's user fields from a request, checked as upstream's
/// `QualityDefinitionResourceValidator`; the quality and weight stay.
fn read_definition(
    value: &Value,
    failures: &mut Vec<ValidationFailure>,
) -> Option<movies::MovieQualityDefinitionInput> {
    let id = i32::try_from(value["id"].as_i64()?).ok()?;
    let size = |key: &str| value[key].as_f64();
    let (min, preferred, max) = (size("minSize"), size("preferredSize"), size("maxSize"));
    let mut check = |property: &str, value: Option<f64>, low: f64, high: f64| {
        let Some(size) = value else { return };
        let label = match property {
            "MinSize" => "Min Size",
            "PreferredSize" => "Preferred Size",
            _ => "Max Size",
        };
        if size < low {
            failures.push(ValidationFailure::rule(
                property,
                "GreaterThanOrEqualTo",
                format!("'{label}' must be greater than or equal to '{low}'."),
                json!(size),
            ));
        } else if size > high {
            failures.push(ValidationFailure::rule(
                property,
                "LessThanOrEqualTo",
                format!("'{label}' must be less than or equal to '{high}'."),
                json!(size),
            ));
        }
    };
    check("MinSize", min, SIZE_MIN, preferred.unwrap_or(SIZE_MAX));
    check(
        "PreferredSize",
        preferred,
        min.unwrap_or(SIZE_MIN),
        max.unwrap_or(SIZE_MAX),
    );
    check("MaxSize", max, preferred.unwrap_or(SIZE_MIN), SIZE_MAX);
    Some(movies::MovieQualityDefinitionInput {
        id,
        title: value["title"]
            .as_str()
            .unwrap_or_default()
            .trim()
            .to_owned(),
        min_size: min,
        max_size: max,
        preferred_size: preferred,
    })
}

/// `PUT /api/v3/qualitydefinition/{id}`: 202 with the definition.
pub async fn update_definition(
    State(api): State<ApiState>,
    Path(id): Path<i32>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, ApiError> {
    let mut value: Value = read_body(&headers, &body, "quality definition")?;
    value["id"] = json!(id);
    let mut failures = Vec::new();
    let input = read_definition(&value, &mut failures)
        .ok_or_else(|| ApiError::BadRequest("Invalid quality definition".to_owned()))?;
    if !failures.is_empty() {
        return Err(ApiError::Validation(failures));
    }
    let current = movies::movie_quality_definitions(&api.pool).await?;
    let Some(existing) = current.iter().find(|row| row.id == id) else {
        return Err(ApiError::NotFound);
    };
    let input = movies::MovieQualityDefinitionInput {
        title: if input.title.is_empty() {
            existing.title.clone()
        } else {
            input.title
        },
        ..input
    };
    movies::update_movie_quality_definitions(&api.pool, std::slice::from_ref(&input)).await?;
    let Json(updated) = get_definition(State(api), Path(id)).await?;
    Ok((StatusCode::ACCEPTED, Json(updated)).into_response())
}

/// `PUT /api/v3/qualitydefinition/update`: every definition sent, then
/// all of them.
pub async fn update_definitions(
    State(api): State<ApiState>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Json<Vec<Value>>, ApiError> {
    let values: Vec<Value> = read_body(&headers, &body, "quality definitions")?;
    let current = movies::movie_quality_definitions(&api.pool).await?;
    let mut failures = Vec::new();
    let mut inputs = Vec::with_capacity(values.len());
    for value in &values {
        if let Some(input) = read_definition(value, &mut failures) {
            let title = if input.title.is_empty() {
                current
                    .iter()
                    .find(|row| row.id == input.id)
                    .map(|row| row.title.clone())
                    .unwrap_or_default()
            } else {
                input.title.clone()
            };
            if !title.is_empty() {
                inputs.push(movies::MovieQualityDefinitionInput { title, ..input });
            }
        }
    }
    if !failures.is_empty() {
        return Err(ApiError::Validation(failures));
    }
    movies::update_movie_quality_definitions(&api.pool, &inputs).await?;
    list_definitions(State(api)).await
}

/// An item of a `QualityProfileResource` as stored: a quality by its id,
/// or a group with its members.
pub(crate) fn read_item(value: &Value) -> MovieProfileItem {
    MovieProfileItem {
        id: value["id"]
            .as_i64()
            .and_then(|id| i32::try_from(id).ok())
            .unwrap_or(0),
        name: value["name"]
            .as_str()
            .map(str::to_owned)
            .filter(|name| !name.is_empty()),
        quality: value["quality"]["id"]
            .as_i64()
            .and_then(|id| i32::try_from(id).ok()),
        items: value["items"]
            .as_array()
            .map(|items| items.iter().map(read_item).collect())
            .unwrap_or_default(),
        allowed: value["allowed"].as_bool().unwrap_or(false),
    }
}

pub(crate) fn int(value: &Value, key: &str, default: i32) -> i32 {
    value[key]
        .as_i64()
        .and_then(|number| i32::try_from(number).ok())
        .unwrap_or(default)
}

/// A profile from a request, checked as upstream's
/// `QualityProfileController` validators.
fn read_profile(
    value: &Value,
    formats: &[CustomFormat],
) -> Result<movies::MovieQualityProfileInput, ApiError> {
    let format_items: Vec<(i32, i32)> = value["formatItems"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|item| (int(item, "format", 0), int(item, "score", 0)))
        .collect();
    let items: Vec<MovieProfileItem> = value["items"]
        .as_array()
        .map(|items| items.iter().map(read_item).collect())
        .unwrap_or_default();
    let profile = movies::MovieQualityProfileInput {
        name: value["name"].as_str().unwrap_or_default().trim().to_owned(),
        upgrade_allowed: value["upgradeAllowed"].as_bool().unwrap_or(false),
        cutoff: int(value, "cutoff", 0),
        min_format_score: int(value, "minFormatScore", 0),
        cutoff_format_score: int(value, "cutoffFormatScore", 0),
        min_upgrade_format_score: int(value, "minUpgradeFormatScore", 1),
        language: value["language"]["id"]
            .as_i64()
            .and_then(|id| i32::try_from(id).ok())
            .unwrap_or(-2),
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
    if profile.min_upgrade_format_score < 1 {
        failures.push(ValidationFailure::rule(
            "MinUpgradeFormatScore",
            "GreaterThanOrEqualValidator",
            "'Min Upgrade Format Score' must be greater than or equal to '1'.".to_owned(),
            json!(profile.min_upgrade_format_score),
        ));
    }
    for (property, message) in
        denkeeper_profiles::movie_profiles::validate_movie_profile(&profile.items, profile.cutoff)
    {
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
    // Upstream: every movie format, and no other, with a score.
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
        let positive: i32 = format_items
            .iter()
            .map(|(_, score)| *score)
            .filter(|score| *score > 0)
            .sum();
        let highest = format_items
            .iter()
            .map(|(_, score)| *score)
            .max()
            .unwrap_or(0);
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

/// `POST /api/v3/qualityprofile`: 201 with the profile.
pub async fn create_profile(
    State(api): State<ApiState>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, ApiError> {
    let value: Value = read_body(&headers, &body, "quality profile")?;
    let formats = movie_formats(&api).await?;
    let profile = read_profile(&value, &formats)?;
    let id = movies::insert_movie_quality_profile(&api.pool, &profile).await?;
    let location = format!("{}/api/v3/qualityprofile/{id}", api.url_base);
    let Json(created) = get_profile(State(api), Path(id)).await?;
    Ok((
        StatusCode::CREATED,
        [(header::LOCATION, location)],
        Json(created),
    )
        .into_response())
}

/// `PUT /api/v3/qualityprofile/{id}`: 202 with the profile.
pub async fn update_profile(
    State(api): State<ApiState>,
    Path(id): Path<i32>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, ApiError> {
    let value: Value = read_body(&headers, &body, "quality profile")?;
    let formats = movie_formats(&api).await?;
    let profile = read_profile(&value, &formats)?;
    if !movies::update_movie_quality_profile(&api.pool, id, &profile).await? {
        return Err(ApiError::NotFound);
    }
    let Json(updated) = get_profile(State(api), Path(id)).await?;
    Ok((StatusCode::ACCEPTED, Json(updated)).into_response())
}

/// `DELETE /api/v3/qualityprofile/{id}`: 200; a profile a movie uses is
/// refused with upstream's message.
pub async fn delete_profile(
    State(api): State<ApiState>,
    Path(id): Path<i32>,
) -> Result<StatusCode, ApiError> {
    match movies::delete_movie_quality_profile(&api.pool, id).await {
        Ok(_) => Ok(StatusCode::OK),
        Err(error @ movies::DeleteMovieProfileError::InUse(_)) => {
            Err(ApiError::BadRequest(error.to_string()))
        }
        Err(movies::DeleteMovieProfileError::Database(error)) => Err(error.into()),
    }
}

/// `GET /api/v3/qualityprofile/schema`: upstream's
/// `GetDefaultProfile(string.Empty)`, every quality and none allowed.
pub async fn profile_schema(State(api): State<ApiState>) -> Result<Json<Value>, ApiError> {
    let formats = movie_formats(&api).await?;
    let default =
        denkeeper_profiles::movie_profiles::movie_default_profile("", MovieQuality::UNKNOWN, &[]);
    Ok(Json(profile_resource(
        &MovieQualityProfileRow {
            id: 0,
            name: String::new(),
            upgrade_allowed: false,
            cutoff: default.cutoff,
            min_format_score: 0,
            cutoff_format_score: 0,
            min_upgrade_format_score: 1,
            language: -2,
            items: default.items,
            format_items: Vec::new(),
        },
        &formats,
    )))
}
