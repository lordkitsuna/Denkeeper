//! The first `/api/v1` routes, Lidarr's API (D177): system status as
//! Lidarr, the shared command queue and tags (with their artist usage),
//! music root folders with Lidarr's name and add defaults, and Lidarr's
//! quality definitions, quality profiles and metadata profiles (read).

use axum::Json;
use axum::body::Bytes;
use axum::extract::{Path, RawQuery, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use denkeeper_api::ValidationFailure;
use denkeeper_db::library::{self, AddRootFolderError};
use denkeeper_db::music::{
    self, MusicMetadataProfileRow, MusicQualityDefinitionRow, MusicQualityProfileRow,
    MusicRootFolder, MusicRootFolderSettings,
};
use denkeeper_parser::music_quality::MusicQuality;
use denkeeper_profiles::Library;
use denkeeper_profiles::custom_format::CustomFormat;
use denkeeper_profiles::music_profiles::{
    AUDIOBOOK, AlbumKind, MetadataItem, MusicProfileItem, PRIMARY_ALBUM_TYPES, RELEASE_STATUSES,
    SECONDARY_ALBUM_TYPES,
};
use serde_json::{Map, Value, json};

use crate::api::api_error::ApiError;
use crate::api::api_state::ApiState;
use crate::api::query::Query;
use crate::api::series_edit::read_body;
use crate::api::{command_routes, root_folder_routes, system_routes, tag_routes};
use crate::disk::{self, DETAILS_TIMEOUT, FolderDetails};

/// The Lidarr release `/api/v1` answers as (the reference commit's
/// major version), for clients that check it.
const LIDARR_VERSION: &str = "4.0.0.0";

/// A `Location` under `/api/v5/` moved to `/api/v1/`.
fn v1_location(mut response: Response) -> Response {
    let moved = response
        .headers()
        .get(header::LOCATION)
        .and_then(|value| value.to_str().ok())
        .map(|location| location.replacen("/api/v5/", "/api/v1/", 1))
        .and_then(|location| HeaderValue::from_str(&location).ok());
    if let Some(location) = moved {
        response.headers_mut().insert(header::LOCATION, location);
    }
    response
}

/// The shows' status with Lidarr's name and version, and only the
/// fields Lidarr's `SystemResource` has.
pub async fn status(State(api): State<ApiState>) -> Result<Json<Value>, ApiError> {
    let Json(shows) = system_routes::status(State(api)).await?;
    let mut status = serde_json::to_value(shows).unwrap_or(Value::Null);
    status["appName"] = json!("Lidarr");
    status["version"] = json!(LIDARR_VERSION);
    if let Value::Object(fields) = &mut status {
        fields.retain(|name, _| SYSTEM_FIELDS.contains(&name.as_str()));
    }
    Ok(Json(status))
}

/// Lidarr's `SystemResource` properties.
const SYSTEM_FIELDS: [&str; 31] = [
    "appName",
    "instanceName",
    "version",
    "buildTime",
    "isDebug",
    "isProduction",
    "isAdmin",
    "isUserInteractive",
    "startupPath",
    "appData",
    "osName",
    "osVersion",
    "isNetCore",
    "isLinux",
    "isOsx",
    "isWindows",
    "isDocker",
    "mode",
    "branch",
    "databaseType",
    "databaseVersion",
    "authentication",
    "migrationVersion",
    "urlBase",
    "runtimeVersion",
    "runtimeName",
    "startTime",
    "packageVersion",
    "packageAuthor",
    "packageUpdateMechanism",
    "packageUpdateMechanismMessage",
];

/// `POST /api/v1/command`: the shared queue.
pub async fn create_command(
    state: State<ApiState>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, ApiError> {
    Ok(v1_location(
        command_routes::create_in(state, Some("music"), headers, body).await?,
    ))
}

/// `POST /api/v1/tag`: tags are shared by every library.
pub async fn create_tag(
    state: State<ApiState>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, ApiError> {
    Ok(v1_location(tag_routes::create(state, headers, body).await?))
}

/// `DELETE /api/v1/tag/{id}`: 200, as Lidarr; 409 while something uses
/// it.
pub async fn delete_tag(state: State<ApiState>, id: Path<i32>) -> Result<StatusCode, ApiError> {
    tag_routes::delete(state, id).await?;
    Ok(StatusCode::OK)
}

/// Lidarr's `TagDetailsResource` (its release profiles are
/// `restrictionIds`); the music library's other kinds come with it (19g,
/// 19i).
fn tag_details(usage: &library::TagUsage) -> Value {
    json!({
        "id": usage.id, "label": usage.label,
        "delayProfileIds": usage.music_delay_profile_ids,
        "importListIds": usage.music_import_list_ids,
        "notificationIds": [], "restrictionIds": usage.music_release_profile_ids,
        "indexerIds": [], "downloadClientIds": [],
        "autoTagIds": [], "artistIds": usage.artist_ids,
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

/// Lidarr's `RootFolderResource`: no unmapped folders, sizes when known.
fn root_folder_resource(folder: &MusicRootFolder, details: &FolderDetails) -> Value {
    let settings = &folder.settings;
    let mut resource = json!({
        "id": folder.id,
        "name": settings.name,
        "path": folder.path,
        "defaultMetadataProfileId": settings.default_metadata_profile_id,
        "defaultQualityProfileId": settings.default_quality_profile_id,
        "defaultMonitorOption": settings.default_monitor_option,
        "defaultNewItemMonitorOption": settings.default_new_item_monitor_option,
        "defaultTags": settings.default_tags,
        "accessible": details.accessible,
    });
    if let Some(free) = details.free_space {
        resource["freeSpace"] = json!(free);
    }
    if let Some(total) = details.total_space {
        resource["totalSpace"] = json!(total);
    }
    resource
}

async fn details_of(
    api: &ApiState,
    path: &str,
    limit: Option<std::time::Duration>,
) -> FolderDetails {
    let artist_paths = music::artist_paths(&api.pool).await.unwrap_or_default();
    disk::folder_details_within(path.to_owned(), artist_paths, limit).await
}

pub async fn list_root_folders(State(api): State<ApiState>) -> Result<Json<Vec<Value>>, ApiError> {
    let folders = music::music_root_folders(&api.pool).await?;
    let artist_paths = music::artist_paths(&api.pool).await?;
    let mut tasks = Vec::with_capacity(folders.len());
    for folder in &folders {
        tasks.push(tokio::spawn(disk::folder_details_within(
            folder.path.clone(),
            artist_paths.clone(),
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
    let folder = music::music_root_folder(&api.pool, id)
        .await?
        .ok_or(ApiError::NotFound)?;
    let details = details_of(&api, &folder.path, limit).await;
    Ok(Json(root_folder_resource(&folder, &details)))
}

const MONITOR_TYPES: [&str; 8] = [
    "all", "future", "missing", "existing", "latest", "first", "none", "unknown",
];
const NEW_ITEM_MONITOR_TYPES: [&str; 3] = ["all", "none", "new"];

/// The settings of a `RootFolderResource` body, by Lidarr's shared
/// rules: a name, existing default profiles (`ValidId` and the
/// `…ExistsValidator`s). Unknown monitor options are `all`, as the
/// enum's default.
async fn read_settings(api: &ApiState, body: &Value) -> Result<MusicRootFolderSettings, ApiError> {
    let text = |key: &str| body.get(key).and_then(Value::as_str).unwrap_or_default();
    let id = |key: &str| {
        body.get(key)
            .and_then(Value::as_i64)
            .and_then(|id| i32::try_from(id).ok())
            .unwrap_or(0)
    };
    let mut failures = Vec::new();
    let name = text("name").trim().to_owned();
    if name.is_empty() {
        failures.push(ValidationFailure::rule(
            "Name",
            "NotEmptyValidator",
            "'Name' must not be empty.".to_owned(),
            json!(text("name")),
        ));
    }
    let metadata_profile = id("defaultMetadataProfileId");
    let quality_profile = id("defaultQualityProfileId");
    let metadata_profiles = music::music_metadata_profiles(&api.pool).await?;
    let quality_profiles = music::music_quality_profiles(&api.pool).await?;
    for (field, value, known) in [
        (
            "DefaultMetadataProfileId",
            metadata_profile,
            metadata_profiles.iter().any(|p| p.id == metadata_profile),
        ),
        (
            "DefaultQualityProfileId",
            quality_profile,
            quality_profiles.iter().any(|p| p.id == quality_profile),
        ),
    ] {
        if value <= 0 {
            failures.push(ValidationFailure::rule(
                field,
                "GreaterThanValidator",
                format!("'{field}' must be greater than '0'."),
                json!(value),
            ));
        } else if !known {
            let (code, message) = if field == "DefaultMetadataProfileId" {
                (
                    "MetadataProfileExistsValidator",
                    "Metadata profile does not exist",
                )
            } else {
                (
                    "QualityProfileExistsValidator",
                    "Quality Profile does not exist",
                )
            };
            failures.push(ValidationFailure::rule(
                field,
                code,
                message.to_owned(),
                json!(value),
            ));
        }
    }
    if !failures.is_empty() {
        return Err(ApiError::Validation(failures));
    }
    let option = |key: &str, allowed: &[&str]| {
        let value = text(key);
        allowed
            .iter()
            .find(|option| option.eq_ignore_ascii_case(value))
            .map_or("all", |option| option)
            .to_owned()
    };
    let mut tags: Vec<i32> = body
        .get("defaultTags")
        .and_then(Value::as_array)
        .map(|tags| {
            tags.iter()
                .filter_map(Value::as_i64)
                .filter_map(|tag| i32::try_from(tag).ok())
                .collect()
        })
        .unwrap_or_default();
    tags.sort_unstable();
    tags.dedup();
    let known_tags = library::tags(&api.pool).await?;
    tags.retain(|tag| known_tags.iter().any(|known| known.id == *tag));
    Ok(MusicRootFolderSettings {
        name,
        default_metadata_profile_id: metadata_profile,
        default_quality_profile_id: quality_profile,
        default_monitor_option: option("defaultMonitorOption", &MONITOR_TYPES),
        default_new_item_monitor_option: option(
            "defaultNewItemMonitorOption",
            &NEW_ITEM_MONITOR_TYPES,
        ),
        default_tags: tags,
    })
}

fn already_root_folder(path: &str) -> ApiError {
    ApiError::Validation(vec![ValidationFailure::rule(
        "Path",
        "RootFolderValidator",
        format!("Path '{path}' is already configured as a root folder"),
        json!(path),
    )])
}

/// 201 with the folder: the shows' path rules (D17), then Lidarr's
/// settings rules. A path that is a root folder of any library is
/// refused.
pub async fn create_root_folder(
    State(api): State<ApiState>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, ApiError> {
    let request: Value = read_body(&headers, &body, "root folder")?;
    let raw = request
        .get("path")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned();
    let path = root_folder_routes::validate_path(&api, raw).await?;
    let settings = read_settings(&api, &request).await?;
    let folder = match music::insert_music_root_folder(&api.pool, &path, &settings).await {
        Ok(folder) => folder,
        Err(AddRootFolderError::Exists(path)) => return Err(already_root_folder(&path)),
        Err(AddRootFolderError::Database(error)) => return Err(error.into()),
    };
    // Lidarr's `RootFolderService.Add`: the new folder scanned whole,
    // artists of its files added.
    let mut connection = api.pool.acquire().await?;
    crate::music_import::music_disk_scan::queue_rescan(
        &mut connection,
        Some(std::slice::from_ref(&folder.path)),
        crate::music_import::music_disk_scan::FilterFiles::None,
        true,
        None,
    )
    .await?;
    drop(connection);
    let details = details_of(&api, &folder.path, Some(DETAILS_TIMEOUT)).await;
    let location = format!("{}/api/v1/rootfolder/{}", api.url_base, folder.id);
    Ok((
        StatusCode::CREATED,
        [(header::LOCATION, location)],
        Json(root_folder_resource(&folder, &details)),
    )
        .into_response())
}

/// 202 with the folder: the settings change, the path can't (upstream's
/// "Cannot edit root folder path").
pub async fn update_root_folder(
    State(api): State<ApiState>,
    Path(id): Path<i32>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, ApiError> {
    let request: Value = read_body(&headers, &body, "root folder")?;
    let folder = music::music_root_folder(&api.pool, id)
        .await?
        .ok_or(ApiError::NotFound)?;
    if let Some(path) = request.get("path").and_then(Value::as_str)
        && disk::clean_path(path) != folder.path
    {
        return Err(ApiError::BadRequest(
            "Cannot edit root folder path".to_owned(),
        ));
    }
    let settings = read_settings(&api, &request).await?;
    if !music::update_music_root_folder(&api.pool, id, &settings).await? {
        return Err(ApiError::NotFound);
    }
    let folder = MusicRootFolder { settings, ..folder };
    let details = details_of(&api, &folder.path, Some(DETAILS_TIMEOUT)).await;
    Ok((
        StatusCode::ACCEPTED,
        Json(root_folder_resource(&folder, &details)),
    )
        .into_response())
}

/// 200 whether or not it existed, as upstream. Artists are untouched.
pub async fn delete_root_folder(
    State(api): State<ApiState>,
    Path(id): Path<i32>,
) -> Result<StatusCode, ApiError> {
    music::delete_music_root_folder(&api.pool, id).await?;
    Ok(StatusCode::OK)
}

fn quality_value(id: i32) -> Value {
    let quality = MusicQuality::find_by_id(id).unwrap_or(MusicQuality::UNKNOWN);
    serde_json::to_value(quality).unwrap_or(Value::Null)
}

fn definition_resource(row: &MusicQualityDefinitionRow) -> Value {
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
fn item_resource(item: &MusicProfileItem) -> Value {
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

pub(crate) fn profile_resource(row: &MusicQualityProfileRow, formats: &[CustomFormat]) -> Value {
    json!({
        "id": row.id, "name": row.name, "upgradeAllowed": row.upgrade_allowed,
        "cutoff": row.cutoff,
        "items": row.items.iter().map(item_resource).collect::<Vec<_>>(),
        "minFormatScore": row.min_format_score, "cutoffFormatScore": row.cutoff_format_score,
        // Every music format, as upstream lists them; unset scores are 0.
        "formatItems": formats.iter().map(|format| json!({
            "format": format.id,
            "name": format.name,
            "score": row.format_items.iter().find(|(id, _)| *id == format.id).map_or(0, |(_, score)| *score),
        })).collect::<Vec<_>>(),
    })
}

pub async fn list_definitions(State(api): State<ApiState>) -> Result<Json<Vec<Value>>, ApiError> {
    Ok(Json(
        music::music_quality_definitions(&api.pool)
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
    music::music_quality_definitions(&api.pool)
        .await?
        .iter()
        .find(|row| row.id == id)
        .map(|row| Json(definition_resource(row)))
        .ok_or(ApiError::NotFound)
}

pub(crate) async fn music_formats(api: &ApiState) -> Result<Vec<CustomFormat>, ApiError> {
    Ok(denkeeper_db::profiles::formats_in(&api.pool, Library::Music).await?)
}

pub async fn list_profiles(State(api): State<ApiState>) -> Result<Json<Vec<Value>>, ApiError> {
    let formats = music_formats(&api).await?;
    Ok(Json(
        music::music_quality_profiles(&api.pool)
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
    let formats = music_formats(&api).await?;
    music::music_quality_profiles(&api.pool)
        .await?
        .iter()
        .find(|row| row.id == id)
        .map(|row| Json(profile_resource(row, &formats)))
        .ok_or(ApiError::NotFound)
}

/// A metadata profile's items as Lidarr's `Profile…ItemResource`s:
/// `field` holds the kind (`albumType` or `releaseStatus`), items keep
/// the stored order.
fn kind_items(items: &[MetadataItem], kinds: &[AlbumKind], field: &str) -> Vec<Value> {
    items
        .iter()
        .filter_map(|item| {
            let kind = kinds.iter().find(|kind| kind.id == item.id)?;
            let mut resource = Map::new();
            resource.insert("id".to_owned(), json!(0));
            resource.insert(field.to_owned(), json!({"id": kind.id, "name": kind.name}));
            resource.insert("allowed".to_owned(), json!(item.allowed));
            Some(Value::Object(resource))
        })
        .collect()
}

pub(crate) fn metadata_profile_resource(row: &MusicMetadataProfileRow) -> Value {
    let mut secondary: Vec<AlbumKind> = SECONDARY_ALBUM_TYPES.to_vec();
    secondary.push(AUDIOBOOK);
    json!({
        "id": row.id, "name": row.name,
        "primaryAlbumTypes": kind_items(&row.primary_album_types, &PRIMARY_ALBUM_TYPES, "albumType"),
        "secondaryAlbumTypes": kind_items(&row.secondary_album_types, &secondary, "albumType"),
        "releaseStatuses": kind_items(&row.release_statuses, &RELEASE_STATUSES, "releaseStatus"),
    })
}

pub async fn list_metadata_profiles(
    State(api): State<ApiState>,
) -> Result<Json<Vec<Value>>, ApiError> {
    Ok(Json(
        music::music_metadata_profiles(&api.pool)
            .await?
            .iter()
            .map(metadata_profile_resource)
            .collect(),
    ))
}

pub async fn get_metadata_profile(
    State(api): State<ApiState>,
    Path(id): Path<i32>,
) -> Result<Json<Value>, ApiError> {
    music::music_metadata_profiles(&api.pool)
        .await?
        .iter()
        .find(|row| row.id == id)
        .map(|row| Json(metadata_profile_resource(row)))
        .ok_or(ApiError::NotFound)
}
