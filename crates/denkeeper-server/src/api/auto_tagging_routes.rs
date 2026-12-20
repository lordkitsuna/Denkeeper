//! `/api/v5/autotagging` (upstream's v5 `AutoTaggingController`; D122).

use axum::Json;
use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use denkeeper_api::{
    AutoTaggingRequest, AutoTaggingResource, AutoTaggingSpecificationSchema, FieldResource,
    SelectOptionResource, ValidationFailure,
};
use denkeeper_db::library::{self, AutoTagRow, NewAutoTag, SaveAutoTagError};
use serde_json::{Map, Value, json};

use crate::api::api_error::ApiError;
use crate::api::api_state::ApiState;
use crate::api::series_edit::read_body;
use crate::auto_tagging::rules::{IMPLEMENTATIONS, StoredCondition, fields_of};

/// One condition in upstream's schema shape.
fn schema_of(condition: &StoredCondition) -> AutoTaggingSpecificationSchema {
    let implementation_name = IMPLEMENTATIONS
        .iter()
        .find(|(implementation, _)| *implementation == condition.implementation)
        .map_or("", |(_, name)| name);
    let fields = fields_of(&condition.implementation)
        .into_iter()
        .map(|shape| FieldResource {
            order: shape.order,
            name: shape.name.to_owned(),
            label: shape.label.to_owned(),
            unit: None,
            help_text: None,
            help_text_warning: None,
            help_link: None,
            value: condition
                .fields
                .get(shape.name)
                .cloned()
                .unwrap_or(shape.default),
            kind: shape.kind.to_owned(),
            advanced: false,
            select_options: (!shape.options.is_empty()).then(|| {
                shape
                    .options
                    .iter()
                    .map(|(value, name, order)| SelectOptionResource {
                        value: *value,
                        name: name.clone(),
                        order: *order,
                        hint: None,
                        divider_after: None,
                    })
                    .collect()
            }),
            select_options_provider_action: None,
            section: None,
            privacy: "normal".to_owned(),
            placeholder: None,
            is_float: false,
        })
        .collect();
    AutoTaggingSpecificationSchema {
        name: condition.name.clone(),
        implementation: condition.implementation.clone(),
        implementation_name: implementation_name.to_owned(),
        negate: condition.negate,
        required: condition.required,
        fields,
    }
}

fn resource(row: &AutoTagRow) -> AutoTaggingResource {
    let conditions: Vec<StoredCondition> =
        serde_json::from_value(row.specifications.clone()).unwrap_or_default();
    AutoTaggingResource {
        id: row.id,
        name: row.name.clone(),
        remove_tags_automatically: row.remove_tags_automatically,
        tags: row.tags.clone(),
        specifications: conditions.iter().map(schema_of).collect(),
    }
}

/// Every rule, by id.
pub async fn list(State(api): State<ApiState>) -> Result<Json<Vec<AutoTaggingResource>>, ApiError> {
    Ok(Json(
        library::auto_tags(&api.pool)
            .await?
            .iter()
            .map(resource)
            .collect(),
    ))
}

pub async fn get(
    State(api): State<ApiState>,
    Path(id): Path<i32>,
) -> Result<Json<AutoTaggingResource>, ApiError> {
    library::auto_tag(&api.pool, id)
        .await?
        .map(|row| Json(resource(&row)))
        .ok_or(ApiError::NotFound)
}

/// Every condition, empty, as upstream's `GetTemplates`.
pub async fn schema() -> Json<Vec<AutoTaggingSpecificationSchema>> {
    Json(
        IMPLEMENTATIONS
            .iter()
            .map(|(implementation, _)| {
                schema_of(&StoredCondition {
                    implementation: (*implementation).to_owned(),
                    ..StoredCondition::default()
                })
            })
            .collect(),
    )
}

fn failure(
    property: &str,
    code: &str,
    message: impl Into<String>,
    attempted: Value,
) -> ValidationFailure {
    ValidationFailure::rule(property, code, message.into(), attempted)
}

/// A checked rule: its name, tags and conditions as stored.
struct ValidRule {
    name: String,
    tags: Vec<i32>,
    specifications: Value,
}

/// Upstream's shared validators, then each condition's.
async fn valid_rule(
    api: &ApiState,
    request: &AutoTaggingRequest,
    id: i32,
) -> Result<ValidRule, ApiError> {
    let name = request.name.clone().unwrap_or_default();
    let mut failures = Vec::new();
    if name.trim().is_empty() {
        failures.push(failure(
            "Name",
            "NotEmptyValidator",
            "'Name' must not be empty.",
            json!(request.name),
        ));
    } else if library::auto_tags(&api.pool)
        .await?
        .iter()
        .any(|row| row.name == name && row.id != id)
    {
        failures.push(failure(
            "Name",
            "PredicateValidator",
            "Must be unique.",
            json!(name),
        ));
    }
    let tags = request.tags.clone().unwrap_or_default();
    if tags.is_empty() {
        failures.push(failure(
            "Tags",
            "NotEmptyValidator",
            "'Tags' must not be empty.",
            json!(request.tags),
        ));
    }
    let inputs = request.specifications.clone().unwrap_or_default();
    if inputs.is_empty() {
        failures.push(failure(
            "",
            "",
            "Must contain at least one Condition",
            Value::Null,
        ));
    }
    if inputs.iter().any(|input| {
        input
            .name
            .as_deref()
            .is_none_or(|name| name.trim().is_empty())
    }) {
        failures.push(failure(
            "",
            "",
            "Condition name(s) cannot be empty or consist of only spaces",
            Value::Null,
        ));
    }
    if !failures.is_empty() {
        return Err(ApiError::Validation(failures));
    }
    let mut conditions = Vec::with_capacity(inputs.len());
    for input in &inputs {
        let condition = StoredCondition {
            name: input.name.clone().unwrap_or_default(),
            implementation: input.implementation.clone(),
            negate: input.negate,
            required: input.required,
            fields: input
                .fields
                .iter()
                .map(|field| (field.name.clone(), field.value.clone()))
                .collect::<Map<_, _>>(),
        };
        let found = condition.failures();
        if !found.is_empty() {
            return Err(ApiError::Validation(
                found
                    .into_iter()
                    .map(|(property, message)| failure(property, "", message, Value::Null))
                    .collect(),
            ));
        }
        conditions.push(condition.normalized());
    }
    Ok(ValidRule {
        name,
        tags,
        specifications: serde_json::to_value(conditions).unwrap_or(Value::Null),
    })
}

fn save_error(error: SaveAutoTagError, rule: &ValidRule) -> ApiError {
    match error {
        SaveAutoTagError::NameTaken => ApiError::Validation(vec![failure(
            "Name",
            "PredicateValidator",
            "Must be unique.",
            json!(rule.name),
        )]),
        SaveAutoTagError::UnknownTag => ApiError::Validation(vec![failure(
            "Tags",
            "",
            "Tags must exist.",
            json!(rule.tags),
        )]),
        SaveAutoTagError::Database(error) => error.into(),
    }
}

fn new_rule<'a>(rule: &'a ValidRule, request: &AutoTaggingRequest) -> NewAutoTag<'a> {
    NewAutoTag {
        name: &rule.name,
        remove_tags_automatically: request.remove_tags_automatically,
        tags: &rule.tags,
        specifications: &rule.specifications,
    }
}

/// 201 with the rule and its `Location`.
pub async fn create(
    State(api): State<ApiState>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, ApiError> {
    let request: AutoTaggingRequest = read_body(&headers, &body, "auto tagging")?;
    let rule = valid_rule(&api, &request, 0).await?;
    let id = library::insert_auto_tag(&api.pool, new_rule(&rule, &request))
        .await
        .map_err(|error| save_error(error, &rule))?;
    let stored = library::auto_tag(&api.pool, id)
        .await?
        .ok_or(ApiError::NotFound)?;
    let location = format!("{}/api/v5/autotagging/{id}", api.url_base);
    Ok((
        StatusCode::CREATED,
        [(header::LOCATION, location)],
        Json(resource(&stored)),
    )
        .into_response())
}

/// 202 with the rule; the route's id names it.
pub async fn update(
    State(api): State<ApiState>,
    Path(id): Path<i32>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, ApiError> {
    let request: AutoTaggingRequest = read_body(&headers, &body, "auto tagging")?;
    let rule = valid_rule(&api, &request, id).await?;
    if !library::update_auto_tag(&api.pool, id, new_rule(&rule, &request))
        .await
        .map_err(|error| save_error(error, &rule))?
    {
        return Err(ApiError::NotFound);
    }
    let stored = library::auto_tag(&api.pool, id)
        .await?
        .ok_or(ApiError::NotFound)?;
    Ok((StatusCode::ACCEPTED, Json(resource(&stored))).into_response())
}

/// 204, also for an unknown id.
pub async fn delete(
    State(api): State<ApiState>,
    Path(id): Path<i32>,
) -> Result<StatusCode, ApiError> {
    library::delete_auto_tag(&api.pool, id).await?;
    Ok(StatusCode::NO_CONTENT)
}
