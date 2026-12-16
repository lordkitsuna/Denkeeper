//! `/api/v5/customformat` (upstream's `CustomFormatController`; D27).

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
use denkeeper_profiles::custom_format::{
    Condition, CustomFormat, IMPLEMENTATIONS, PRESETS, Pattern, Specification, StoredSpecification,
    fields_of,
};
use serde_json::{Map, Value, json};

use crate::api::api_error::ApiError;
use crate::api::api_state::ApiState;
use crate::api::series_edit::read_body;

const INFO_LINK: &str = "https://wiki.servarr.com/sonarr/settings#custom-formats-2";

/// One condition in upstream's schema shape; `stored` holds its values (an
/// empty schema entry has none).
fn schema_of(stored: &StoredSpecification) -> CustomFormatSpecificationSchema {
    let implementation_name = IMPLEMENTATIONS
        .iter()
        .find(|(implementation, _)| *implementation == stored.implementation)
        .map_or("", |(_, name)| name);
    let fields = fields_of(&stored.implementation)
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
                        })
                        .collect()
                }),
                select_options_provider_action: None,
                privacy: "normal".to_owned(),
                placeholder: None,
                is_float: shape.kind == "number",
            }
        })
        .collect();
    CustomFormatSpecificationSchema {
        name: stored.name.clone(),
        implementation: stored.implementation.clone(),
        implementation_name: implementation_name.to_owned(),
        info_link: INFO_LINK.to_owned(),
        negate: stored.negate,
        required: stored.required,
        fields,
        presets: None,
    }
}

fn resource(format: &CustomFormat) -> CustomFormatResource {
    CustomFormatResource {
        id: format.id,
        name: format.name.clone(),
        include_custom_format_when_renaming: format.include_when_renaming,
        specifications: format
            .specifications
            .iter()
            .map(|specification| schema_of(&StoredSpecification::from(specification)))
            .collect(),
    }
}

pub async fn list(
    State(api): State<ApiState>,
) -> Result<Json<Vec<CustomFormatResource>>, ApiError> {
    let formats = profiles::custom_formats(&api.pool).await?;
    Ok(Json(formats.iter().map(resource).collect()))
}

pub async fn get(
    State(api): State<ApiState>,
    Path(id): Path<i32>,
) -> Result<Json<CustomFormatResource>, ApiError> {
    let format = profiles::custom_format(&api.pool, id)
        .await?
        .ok_or(ApiError::NotFound)?;
    Ok(Json(resource(&format)))
}

/// Upstream's schema: each implementation empty, with presets (the built-in
/// title patterns, then every condition of the existing formats).
pub async fn schema(
    State(api): State<ApiState>,
) -> Result<Json<Vec<CustomFormatSpecificationSchema>>, ApiError> {
    let formats = profiles::custom_formats(&api.pool).await?;
    let mut presets: Vec<StoredSpecification> = PRESETS
        .iter()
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
        IMPLEMENTATIONS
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
                            .map(schema_of)
                            .collect(),
                    ),
                    ..schema_of(&empty)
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
fn valid_format(request: &CustomFormatRequest, id: i32) -> Result<CustomFormat, ApiError> {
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
        let specification = stored.to_specification().map_err(|message| {
            let property = if !IMPLEMENTATIONS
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

/// 201 with the format and its `Location`.
pub async fn create(
    State(api): State<ApiState>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, ApiError> {
    let request: CustomFormatRequest = read_body(&headers, &body, "custom format")?;
    let format = valid_format(&request, 0)?;
    let id = profiles::insert_custom_format(&api.pool, &format)
        .await
        .map_err(|error| save_error(error, &format.name))?;
    let stored = profiles::custom_format(&api.pool, id)
        .await?
        .ok_or(ApiError::NotFound)?;
    let location = format!("{}/api/v5/customformat/{id}", api.url_base);
    Ok((
        StatusCode::CREATED,
        [(header::LOCATION, location)],
        Json(resource(&stored)),
    )
        .into_response())
}

/// 202 with the format; the route's id names it.
pub async fn update(
    State(api): State<ApiState>,
    Path(id): Path<i32>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, ApiError> {
    let request: CustomFormatRequest = read_body(&headers, &body, "custom format")?;
    let format = valid_format(&request, id)?;
    if !profiles::update_custom_format(&api.pool, &format)
        .await
        .map_err(|error| save_error(error, &format.name))?
    {
        return Err(ApiError::NotFound);
    }
    let stored = profiles::custom_format(&api.pool, id)
        .await?
        .ok_or(ApiError::NotFound)?;
    Ok((StatusCode::ACCEPTED, Json(resource(&stored))).into_response())
}

/// 204, also for an unknown id.
pub async fn delete(
    State(api): State<ApiState>,
    Path(id): Path<i32>,
) -> Result<StatusCode, ApiError> {
    profiles::delete_custom_formats(&api.pool, &[id]).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// Sets `includeCustomFormatWhenRenaming` on the formats; 200 with them.
pub async fn bulk_update(
    State(api): State<ApiState>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Json<Vec<CustomFormatResource>>, ApiError> {
    let request: CustomFormatBulkResource = read_body(&headers, &body, "custom formats")?;
    if request.ids.is_empty() {
        return Err(ApiError::BadRequest("ids must be provided".to_owned()));
    }
    if let Some(include) = request.include_custom_format_when_renaming {
        profiles::set_include_when_renaming(&api.pool, &request.ids, include).await?;
    }
    let formats = profiles::custom_formats(&api.pool).await?;
    Ok(Json(
        request
            .ids
            .iter()
            .filter_map(|id| formats.iter().find(|format| format.id == *id))
            .map(resource)
            .collect(),
    ))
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
