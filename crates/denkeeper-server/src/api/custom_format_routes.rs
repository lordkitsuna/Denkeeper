//! `/api/v5/customformat` (upstream's `CustomFormatController`; D27), and
//! Radarr's `/api/v3/customformat` for the movie formats (D104).

use axum::Json;
use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use denkeeper_api::{
    CustomFormatBulkResource, CustomFormatRequest, CustomFormatResource,
    CustomFormatSpecificationSchema, FieldResource, SelectOptionResource, ValidationFailure,
};
use denkeeper_db::profiles::{self, SaveFormatError};
use denkeeper_profiles::Library::{self, Movies, Music, Series};
use denkeeper_profiles::custom_format::{
    Condition, CustomFormat, MUSIC_PRESET, PRESETS, Pattern, Specification, StoredSpecification,
    fields_of, movie_fields_of, music_fields_of,
};
use serde_json::{Map, Value, json};

use crate::api::api_error::ApiError;
use crate::api::api_state::ApiState;
use crate::api::series_edit::read_body;

const INFO_LINK: &str = "https://wiki.servarr.com/sonarr/settings#custom-formats-2";
const MOVIE_INFO_LINK: &str = "https://wiki.servarr.com/radarr/settings#custom-formats-2";
const MUSIC_INFO_LINK: &str = "https://wiki.servarr.com/lidarr/settings#custom-formats-2";

fn api_path(library: Library) -> &'static str {
    match library {
        Series => "/api/v5",
        Movies => "/api/v3",
        Music => "/api/v1",
    }
}

/// One condition in upstream's schema shape; `stored` holds its values (an
/// empty schema entry has none).
fn schema_of(stored: &StoredSpecification, library: Library) -> CustomFormatSpecificationSchema {
    let implementation_name = library
        .implementations()
        .iter()
        .find(|(implementation, _)| *implementation == stored.implementation)
        .map_or("", |(_, name)| name);
    let shapes = match library {
        Series => fields_of(&stored.implementation),
        Movies => movie_fields_of(&stored.implementation),
        // Lidarr's four kinds are the shows', with its own flags (D177).
        Music => music_fields_of(&stored.implementation),
    };
    let fields = shapes
        .into_iter()
        .zip(0..)
        .map(|(shape, order)| {
            let release_type = stored.implementation == "ReleaseTypeSpecification";
            // Upstream's `LanguageFieldConverter` options carry no order.
            let converter = stored.implementation == "LanguageSpecification";
            let default = match shape.kind {
                "textbox" => Value::Null,
                "checkbox" => json!(false),
                _ => json!(0),
            };
            FieldResource {
                order,
                name: shape.name.to_owned(),
                label: shape.label.to_owned(),
                unit: shape.unit.map(str::to_owned),
                help_text: shape.help_text.map(str::to_owned),
                help_text_warning: None,
                help_link: None,
                value: stored.fields.get(shape.name).cloned().unwrap_or(default),
                kind: shape.kind.to_owned(),
                advanced: false,
                select_options: (!shape.options.is_empty()).then(|| {
                    shape
                        .options
                        .iter()
                        .map(|(value, name)| SelectOptionResource {
                            value: *value,
                            name: name.clone(),
                            // Upstream: enum members with a label order 0
                            // and hint their value; the rest order by value.
                            order: if release_type || converter { 0 } else { *value },
                            hint: (release_type && *value > 0).then(|| format!("({value})")),
                            divider_after: None,
                        })
                        .collect()
                }),
                select_options_provider_action: None,
                section: None,
                privacy: "normal".to_owned(),
                placeholder: None,
                // Size's limits are doubles; Year's are ints (Radarr).
                is_float: shape.kind == "number" && stored.implementation != "YearSpecification",
            }
        })
        .collect();
    CustomFormatSpecificationSchema {
        name: stored.name.clone(),
        implementation: stored.implementation.clone(),
        implementation_name: implementation_name.to_owned(),
        info_link: match library {
            Series => INFO_LINK,
            Movies => MOVIE_INFO_LINK,
            Music => MUSIC_INFO_LINK,
        }
        .to_owned(),
        negate: stored.negate,
        required: stored.required,
        fields,
        presets: None,
    }
}

fn resource(format: &CustomFormat, library: Library) -> CustomFormatResource {
    CustomFormatResource {
        id: format.id,
        name: format.name.clone(),
        include_custom_format_when_renaming: format.include_when_renaming,
        specifications: format
            .specifications
            .iter()
            .map(|specification| schema_of(&StoredSpecification::from(specification), library))
            .collect(),
    }
}

async fn list_in(
    api: &ApiState,
    library: Library,
) -> Result<Json<Vec<CustomFormatResource>>, ApiError> {
    let formats = profiles::formats_in(&api.pool, library).await?;
    Ok(Json(
        formats
            .iter()
            .map(|format| resource(format, library))
            .collect(),
    ))
}

pub async fn list(
    State(api): State<ApiState>,
) -> Result<Json<Vec<CustomFormatResource>>, ApiError> {
    list_in(&api, Series).await
}

pub async fn list_movie(
    State(api): State<ApiState>,
) -> Result<Json<Vec<CustomFormatResource>>, ApiError> {
    list_in(&api, Movies).await
}

async fn get_in(
    api: &ApiState,
    library: Library,
    id: i32,
) -> Result<Json<CustomFormatResource>, ApiError> {
    let format = profiles::format_in(&api.pool, library, id)
        .await?
        .ok_or(ApiError::NotFound)?;
    Ok(Json(resource(&format, library)))
}

pub async fn get(
    State(api): State<ApiState>,
    Path(id): Path<i32>,
) -> Result<Json<CustomFormatResource>, ApiError> {
    get_in(&api, Series, id).await
}

pub async fn get_movie(
    State(api): State<ApiState>,
    Path(id): Path<i32>,
) -> Result<Json<CustomFormatResource>, ApiError> {
    get_in(&api, Movies, id).await
}

/// Upstream's schema: each implementation empty, with presets (the built-in
/// title patterns, then every condition of the existing formats).
pub async fn schema(
    State(api): State<ApiState>,
) -> Result<Json<Vec<CustomFormatSpecificationSchema>>, ApiError> {
    schema_in(&api, Series).await
}

pub async fn schema_movie(
    State(api): State<ApiState>,
) -> Result<Json<Vec<CustomFormatSpecificationSchema>>, ApiError> {
    schema_in(&api, Movies).await
}

async fn schema_in(
    api: &ApiState,
    library: Library,
) -> Result<Json<Vec<CustomFormatSpecificationSchema>>, ApiError> {
    let formats = profiles::formats_in(&api.pool, library).await?;
    let mut presets: Vec<StoredSpecification> = PRESETS
        .iter()
        .filter(|(name, _)| library != Music || *name == MUSIC_PRESET)
        .filter_map(|(name, pattern)| {
            Some(StoredSpecification::from(&Specification {
                name: (*name).to_owned(),
                negate: false,
                required: false,
                condition: Condition::ReleaseTitle(Pattern::new(pattern).ok()?),
            }))
        })
        .collect();
    for format in &formats {
        for specification in &format.specifications {
            let mut stored = StoredSpecification::from(specification);
            stored.name = format!("{}: {}", format.name, stored.name);
            presets.push(stored);
        }
    }
    Ok(Json(
        library
            .implementations()
            .iter()
            .map(|(implementation, _)| {
                let empty = StoredSpecification {
                    name: String::new(),
                    implementation: (*implementation).to_owned(),
                    negate: false,
                    required: false,
                    fields: Map::new(),
                };
                CustomFormatSpecificationSchema {
                    presets: Some(
                        presets
                            .iter()
                            .filter(|preset| preset.implementation == *implementation)
                            .map(|preset| schema_of(preset, library))
                            .collect(),
                    ),
                    ..schema_of(&empty, library)
                }
            })
            .collect(),
    ))
}

fn failure(property: &str, code: &str, message: &str, attempted: Value) -> ApiError {
    ApiError::Validation(vec![ValidationFailure::rule(
        property,
        code,
        message.to_owned(),
        attempted,
    )])
}

/// The request as a format, checked by upstream's validators.
fn valid_format(
    request: &CustomFormatRequest,
    id: i32,
    library: Library,
) -> Result<CustomFormat, ApiError> {
    let name = request.name.clone().unwrap_or_default();
    if name.trim().is_empty() {
        return Err(failure(
            "Name",
            "NotEmptyValidator",
            "'Name' must not be empty.",
            request.name.clone().map_or(Value::Null, Value::String),
        ));
    }
    let inputs = request.specifications.clone().unwrap_or_default();
    if inputs.is_empty() {
        return Err(ApiError::Validation(vec![
            ValidationFailure::rule(
                "Specifications",
                "NotEmptyValidator",
                "'Specifications' must not be empty.".to_owned(),
                json!([]),
            ),
            ValidationFailure::rule(
                "",
                "",
                "Must contain at least one Condition".to_owned(),
                Value::Null,
            ),
        ]));
    }
    if inputs.iter().any(|input| {
        input
            .name
            .as_deref()
            .is_none_or(|name| name.trim().is_empty())
    }) {
        return Err(failure(
            "",
            "",
            "Condition name(s) cannot be empty or consist of only spaces",
            Value::Null,
        ));
    }
    let mut specifications = Vec::new();
    for input in &inputs {
        let stored = StoredSpecification {
            name: input.name.clone().unwrap_or_default(),
            implementation: input.implementation.clone(),
            negate: input.negate,
            required: input.required,
            fields: input
                .fields
                .iter()
                .map(|field| (field.name.clone(), field.value.clone()))
                .collect(),
        };
        let specification = stored.to_specification_in(library).map_err(|message| {
            let property = if !library
                .implementations()
                .iter()
                .any(|(implementation, _)| *implementation == stored.implementation)
            {
                "Implementation"
            } else if message.starts_with("'Min'") {
                "Min"
            } else if message.starts_with("'Max'") {
                "Max"
            } else {
                "Value"
            };
            failure(property, "", &message, Value::Null)
        })?;
        specifications.push(specification);
    }
    Ok(CustomFormat {
        id,
        name,
        include_when_renaming: request.include_custom_format_when_renaming.unwrap_or(false),
        specifications,
    })
}

fn save_error(error: SaveFormatError, name: &str) -> ApiError {
    match error {
        SaveFormatError::NameTaken => {
            failure("Name", "PredicateValidator", "Must be unique.", json!(name))
        }
        SaveFormatError::Database(error) => error.into(),
    }
}

async fn create_in(
    api: &ApiState,
    library: Library,
    headers: &HeaderMap,
    body: &Bytes,
) -> Result<Response, ApiError> {
    let request: CustomFormatRequest = read_body(headers, body, "custom format")?;
    let format = valid_format(&request, 0, library)?;
    let id = profiles::insert_format_in(&api.pool, library, &format)
        .await
        .map_err(|error| save_error(error, &format.name))?;
    let stored = profiles::format_in(&api.pool, library, id)
        .await?
        .ok_or(ApiError::NotFound)?;
    let location = format!("{}{}/customformat/{id}", api.url_base, api_path(library));
    Ok((
        StatusCode::CREATED,
        [(header::LOCATION, location)],
        Json(resource(&stored, library)),
    )
        .into_response())
}

/// 201 with the format and its `Location`.
pub async fn create(
    State(api): State<ApiState>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, ApiError> {
    create_in(&api, Series, &headers, &body).await
}

pub async fn create_movie(
    State(api): State<ApiState>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, ApiError> {
    create_in(&api, Movies, &headers, &body).await
}

async fn update_in(
    api: &ApiState,
    library: Library,
    id: i32,
    headers: &HeaderMap,
    body: &Bytes,
) -> Result<Response, ApiError> {
    let request: CustomFormatRequest = read_body(headers, body, "custom format")?;
    let format = valid_format(&request, id, library)?;
    if !profiles::update_format_in(&api.pool, library, &format)
        .await
        .map_err(|error| save_error(error, &format.name))?
    {
        return Err(ApiError::NotFound);
    }
    let stored = profiles::format_in(&api.pool, library, id)
        .await?
        .ok_or(ApiError::NotFound)?;
    Ok((StatusCode::ACCEPTED, Json(resource(&stored, library))).into_response())
}

/// 202 with the format; the route's id names it.
pub async fn update(
    State(api): State<ApiState>,
    Path(id): Path<i32>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, ApiError> {
    update_in(&api, Series, id, &headers, &body).await
}

pub async fn update_movie(
    State(api): State<ApiState>,
    Path(id): Path<i32>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, ApiError> {
    update_in(&api, Movies, id, &headers, &body).await
}

/// 204, also for an unknown id.
pub async fn delete(
    State(api): State<ApiState>,
    Path(id): Path<i32>,
) -> Result<StatusCode, ApiError> {
    profiles::delete_custom_formats(&api.pool, &[id]).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// 200 as Radarr, also for an unknown id.
pub async fn delete_movie(
    State(api): State<ApiState>,
    Path(id): Path<i32>,
) -> Result<StatusCode, ApiError> {
    profiles::delete_formats_in(&api.pool, Movies, &[id]).await?;
    Ok(StatusCode::OK)
}

async fn bulk_update_in(
    api: &ApiState,
    library: Library,
    headers: &HeaderMap,
    body: &Bytes,
) -> Result<Json<Vec<CustomFormatResource>>, ApiError> {
    let request: CustomFormatBulkResource = read_body(headers, body, "custom formats")?;
    if request.ids.is_empty() {
        return Err(ApiError::BadRequest("ids must be provided".to_owned()));
    }
    if let Some(include) = request.include_custom_format_when_renaming {
        profiles::set_include_when_renaming_in(&api.pool, library, &request.ids, include).await?;
    }
    let formats = profiles::formats_in(&api.pool, library).await?;
    Ok(Json(
        request
            .ids
            .iter()
            .filter_map(|id| formats.iter().find(|format| format.id == *id))
            .map(|format| resource(format, library))
            .collect(),
    ))
}

/// Sets `includeCustomFormatWhenRenaming` on the formats; 200 with them.
pub async fn bulk_update(
    State(api): State<ApiState>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Json<Vec<CustomFormatResource>>, ApiError> {
    bulk_update_in(&api, Series, &headers, &body).await
}

pub async fn bulk_update_movie(
    State(api): State<ApiState>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Json<Vec<CustomFormatResource>>, ApiError> {
    bulk_update_in(&api, Movies, &headers, &body).await
}

pub async fn bulk_delete(
    State(api): State<ApiState>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<StatusCode, ApiError> {
    let request: CustomFormatBulkResource = read_body(&headers, &body, "custom formats")?;
    profiles::delete_custom_formats(&api.pool, &request.ids).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// 200 as Radarr.
pub async fn bulk_delete_movie(
    State(api): State<ApiState>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<StatusCode, ApiError> {
    let request: CustomFormatBulkResource = read_body(&headers, &body, "custom formats")?;
    profiles::delete_formats_in(&api.pool, Movies, &request.ids).await?;
    Ok(StatusCode::OK)
}

// ---- Lidarr's `/api/v1/customformat` (D177) ----

pub async fn list_music(
    State(api): State<ApiState>,
) -> Result<Json<Vec<CustomFormatResource>>, ApiError> {
    list_in(&api, Music).await
}

pub async fn get_music(
    State(api): State<ApiState>,
    Path(id): Path<i32>,
) -> Result<Json<CustomFormatResource>, ApiError> {
    get_in(&api, Music, id).await
}

/// Lidarr's schema: its four kinds, with its one preset and the
/// conditions of the music formats.
pub async fn schema_music(
    State(api): State<ApiState>,
) -> Result<Json<Vec<CustomFormatSpecificationSchema>>, ApiError> {
    schema_in(&api, Music).await
}

pub async fn create_music(
    State(api): State<ApiState>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, ApiError> {
    create_in(&api, Music, &headers, &body).await
}

pub async fn update_music(
    State(api): State<ApiState>,
    Path(id): Path<i32>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, ApiError> {
    update_in(&api, Music, id, &headers, &body).await
}

/// 200 as Lidarr, also for an unknown id; the profiles' scores for it go
/// with it.
pub async fn delete_music(
    State(api): State<ApiState>,
    Path(id): Path<i32>,
) -> Result<StatusCode, ApiError> {
    profiles::delete_formats_in(&api.pool, Music, &[id]).await?;
    Ok(StatusCode::OK)
}

/// 202 with the formats, as Lidarr's bulk `Update`.
pub async fn bulk_update_music(
    State(api): State<ApiState>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, ApiError> {
    let Json(formats) = bulk_update_in(&api, Music, &headers, &body).await?;
    Ok((StatusCode::ACCEPTED, Json(formats)).into_response())
}

/// 200 with `{}`, as Lidarr's `DeleteFormats`.
pub async fn bulk_delete_music(
    State(api): State<ApiState>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Json<Value>, ApiError> {
    let request: CustomFormatBulkResource = read_body(&headers, &body, "custom formats")?;
    profiles::delete_formats_in(&api.pool, Music, &request.ids).await?;
    Ok(Json(json!({})))
}
