//! `/api/v5/downloadclient` (upstream's `ProviderControllerBase` with
//! `DownloadClientController`).

use axum::Json;
use axum::body::Bytes;
use axum::extract::{Path, RawQuery, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use serde_json::{Map, Value, json};
use sonarr_api::{
    DownloadClientBulkRequest, DownloadClientRequest, DownloadClientResource, FieldResource,
    ProviderTestAllResult, ValidationFailure,
};
use sonarr_db::downloads::{
    self, DownloadClientDefinition, DownloadClientRow, SaveDownloadClientError,
};
use sonarr_download::{DownloadClient, Implementation, find_implementation, implementations};
use sonarr_provider::{SettingsFailure, field_values, read_fields};

use crate::api::api_error::ApiError;
use crate::api::api_state::ApiState;
use crate::api::query::Query;
use crate::api::series_add::{Failures, text_value};
use crate::api::series_edit::read_body;

/// Upstream's `SkipValidation`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SkipValidation {
    None,
    Warnings,
    All,
}

/// Whether a saved definition is tested against the client first.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Testing {
    Test,
    Skip,
}

struct Options {
    testing: Testing,
    skip_validation: SkipValidation,
}

fn options(raw: Option<&str>) -> Result<Options, ApiError> {
    let query = Query::parse(raw)?;
    let testing = if query.bool("skipTesting", false)? {
        Testing::Skip
    } else {
        Testing::Test
    };
    let skip_validation = match query.text("skipValidation").map(str::trim) {
        None | Some("") => SkipValidation::None,
        Some(text) if text.eq_ignore_ascii_case("none") => SkipValidation::None,
        Some(text) if text.eq_ignore_ascii_case("warnings") => SkipValidation::Warnings,
        Some(text) if text.eq_ignore_ascii_case("all") => SkipValidation::All,
        Some(text) => {
            return Err(ApiError::BadRequest(format!(
                "The value '{text}' is not valid for skipValidation."
            )));
        }
    };
    Ok(Options {
        testing,
        skip_validation,
    })
}

/// Every client, by name.
pub async fn list(
    State(api): State<ApiState>,
) -> Result<Json<Vec<DownloadClientResource>>, ApiError> {
    let mut resources = Vec::new();
    for row in downloads::download_clients(&api.pool).await? {
        resources.push(resource(&row));
    }
    resources.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(Json(resources))
}

pub async fn get(
    State(api): State<ApiState>,
    Path(id): Path<i32>,
) -> Result<Json<DownloadClientResource>, ApiError> {
    let row = downloads::download_client(&api.pool, id)
        .await?
        .ok_or(ApiError::NotFound)?;
    Ok(Json(resource(&row)))
}

/// A template per implementation, with default settings.
pub async fn schema() -> Json<Vec<DownloadClientResource>> {
    let mut templates = Vec::new();
    for implementation in implementations() {
        let definition = DownloadClientDefinition {
            name: String::new(),
            implementation: implementation.implementation.to_owned(),
            config_contract: implementation.config_contract.to_owned(),
            settings: Map::new(),
            enable: false,
            protocol: implementation.protocol.as_str().to_owned(),
            priority: 1,
            remove_completed_downloads: true,
            remove_failed_downloads: true,
            tags: Vec::new(),
        };
        templates.push(definition_resource(0, &definition, implementation));
    }
    Json(templates)
}

/// 201 with the new client; 400 with `ValidationFailure`s, including the
/// failures of testing an enabled client unless `skipTesting`.
pub async fn create(
    State(api): State<ApiState>,
    RawQuery(raw): RawQuery,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, ApiError> {
    let options = options(raw.as_deref())?;
    let request: DownloadClientRequest = read_body(&headers, &body, "download client")?;
    validate_request(&api, &request, None, Method::Post).await?;
    let definition = definition(&request, None)?;
    check(&definition, &options, Check::WhenEnabled).await?;
    let id = match downloads::insert_download_client(&api.pool, &definition).await {
        Ok(id) => id,
        Err(error) => return Err(save_error(error, &definition)),
    };
    let row = downloads::download_client(&api.pool, id)
        .await?
        .ok_or(ApiError::NotFound)?;
    let location = format!("{}/api/v5/downloadclient/{id}", api.url_base);
    Ok((
        StatusCode::CREATED,
        [(header::LOCATION, location)],
        Json(resource(&row)),
    )
        .into_response())
}

/// 202 with the client. A changed, enabled client is tested unless
/// `skipTesting`; an unchanged one isn't saved again.
pub async fn update(
    State(api): State<ApiState>,
    Path(id): Path<i32>,
    RawQuery(raw): RawQuery,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, ApiError> {
    let options = options(raw.as_deref())?;
    let request: DownloadClientRequest = read_body(&headers, &body, "download client")?;
    let existing = downloads::download_client(&api.pool, id)
        .await?
        .ok_or(ApiError::NotFound)?;
    validate_request(&api, &request, Some(id), Method::Put).await?;
    let definition = definition(&request, Some(&existing.definition))?;
    if definition != existing.definition {
        check(&definition, &options, Check::WhenEnabled).await?;
        match downloads::update_download_client(&api.pool, id, &definition).await {
            Ok(true) => {}
            Ok(false) => return Err(ApiError::NotFound),
            Err(error) => return Err(save_error(error, &definition)),
        }
    }
    let row = downloads::download_client(&api.pool, id)
        .await?
        .ok_or(ApiError::NotFound)?;
    Ok((StatusCode::ACCEPTED, Json(resource(&row))).into_response())
}

/// 204 whether or not it existed, as upstream. Its tracked downloads go
/// with it.
pub async fn delete(
    State(api): State<ApiState>,
    Path(id): Path<i32>,
) -> Result<StatusCode, ApiError> {
    downloads::delete_download_clients(&api.pool, &[id]).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// Bulk edit: tags (add, remove or replace), enable, priority and the
/// removal flags. No validation or testing, as upstream.
pub async fn bulk_update(
    State(api): State<ApiState>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Json<Vec<DownloadClientResource>>, ApiError> {
    let request: DownloadClientBulkRequest = read_body(&headers, &body, "download clients")?;
    if request.ids.is_empty() {
        return Err(ApiError::BadRequest("ids must be provided".to_owned()));
    }
    let apply = match request.apply_tags.as_deref().map(str::trim) {
        None | Some("") => ApplyTags::Add,
        Some(text) if text.eq_ignore_ascii_case("add") => ApplyTags::Add,
        Some(text) if text.eq_ignore_ascii_case("remove") => ApplyTags::Remove,
        Some(text) if text.eq_ignore_ascii_case("replace") => ApplyTags::Replace,
        Some(text) => return Err(ApiError::BadRequest(format!("Invalid applyTags: {text}"))),
    };
    let mut updated = Vec::new();
    for row in downloads::download_clients(&api.pool).await? {
        if !request.ids.contains(&row.id) {
            continue;
        }
        let mut definition = row.definition.clone();
        if let Some(tags) = &request.tags {
            apply_tags(&mut definition.tags, tags, apply);
        }
        definition.enable = request.enable.unwrap_or(definition.enable);
        definition.priority = request.priority.unwrap_or(definition.priority);
        definition.remove_completed_downloads = request
            .remove_completed_downloads
            .unwrap_or(definition.remove_completed_downloads);
        definition.remove_failed_downloads = request
            .remove_failed_downloads
            .unwrap_or(definition.remove_failed_downloads);
        match downloads::update_download_client(&api.pool, row.id, &definition).await {
            Ok(_) => {}
            Err(SaveDownloadClientError::MissingTags(tags)) => {
                return Err(ApiError::BadRequest(format!("Tags {tags:?} don't exist")));
            }
            Err(error) => return Err(save_error(error, &definition)),
        }
        updated.push(row.id);
    }
    let mut resources = Vec::new();
    for row in downloads::download_clients(&api.pool).await? {
        if updated.contains(&row.id) {
            resources.push(resource(&row));
        }
    }
    Ok(Json(resources))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ApplyTags {
    Add,
    Remove,
    Replace,
}

fn apply_tags(current: &mut Vec<i32>, tags: &[i32], apply: ApplyTags) {
    match apply {
        ApplyTags::Add => current.extend_from_slice(tags),
        ApplyTags::Remove => current.retain(|tag| !tags.contains(tag)),
        ApplyTags::Replace => *current = tags.to_vec(),
    }
    current.sort_unstable();
    current.dedup();
}

pub async fn bulk_delete(
    State(api): State<ApiState>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<StatusCode, ApiError> {
    let request: DownloadClientBulkRequest = read_body(&headers, &body, "download clients")?;
    downloads::delete_download_clients(&api.pool, &request.ids).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// 204 when the client works; 400 with what stops it. Settings are
/// validated even for a disabled client, as upstream's `forceValidate`.
pub async fn test(
    State(api): State<ApiState>,
    RawQuery(raw): RawQuery,
    headers: HeaderMap,
    body: Bytes,
) -> Result<StatusCode, ApiError> {
    let options = options(raw.as_deref())?;
    let request: DownloadClientRequest = read_body(&headers, &body, "download client")?;
    let existing = if request.id > 0 {
        downloads::download_client(&api.pool, request.id).await?
    } else {
        None
    };
    let definition = definition(&request, existing.as_ref().map(|row| &row.definition))?;
    let options = Options {
        testing: Testing::Test,
        ..options
    };
    check(&definition, &options, Check::Always).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// Tests every enabled client with valid settings; 400 when any fails.
pub async fn test_all(State(api): State<ApiState>) -> Result<Response, ApiError> {
    let mut results = Vec::new();
    for row in downloads::download_clients(&api.pool).await? {
        let definition = &row.definition;
        let Some(implementation) = find_implementation(&definition.implementation) else {
            continue;
        };
        if !definition.enable || !implementation.validate(&definition.settings).is_empty() {
            continue;
        }
        let failures = connection_failures(definition).await;
        results.push(ProviderTestAllResult {
            id: row.id,
            is_valid: failures.is_empty(),
            validation_failures: failures.iter().map(validation_failure).collect(),
        });
    }
    let status = if results.iter().all(|result| result.is_valid) {
        StatusCode::OK
    } else {
        StatusCode::BAD_REQUEST
    };
    Ok((status, Json(results)).into_response())
}

/// Provider actions: Transmission has none, so upstream answers `null`.
pub async fn action(Path(_name): Path<String>) -> Json<Value> {
    Json(Value::Null)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Method {
    Post,
    Put,
}

/// The controller's own rules: name required and unique, implementation and
/// contract required, fields on create, priority 1 to 50.
async fn validate_request(
    api: &ApiState,
    request: &DownloadClientRequest,
    id: Option<i32>,
    method: Method,
) -> Result<(), ApiError> {
    let mut failures = Failures::default();
    let name = request.name.as_deref();
    match name.filter(|name| !name.trim().is_empty()) {
        None => failures.empty("Name", "Name", text_value(name)),
        Some(name) => {
            let taken = downloads::download_clients(&api.pool)
                .await?
                .iter()
                .any(|row| {
                    row.definition.name.to_lowercase() == name.to_lowercase() && Some(row.id) != id
                });
            if taken {
                failures.add(
                    "Name",
                    "PredicateValidator",
                    "Should be unique".to_owned(),
                    json!(name),
                );
            }
        }
    }
    if request
        .implementation
        .as_deref()
        .is_none_or(|text| text.trim().is_empty())
    {
        failures.empty(
            "Implementation",
            "Implementation",
            text_value(request.implementation.as_deref()),
        );
    }
    if request
        .config_contract
        .as_deref()
        .is_none_or(|text| text.trim().is_empty())
    {
        failures.empty(
            "ConfigContract",
            "Config Contract",
            text_value(request.config_contract.as_deref()),
        );
    }
    if method == Method::Post && request.fields.is_none() {
        failures.add(
            "Fields",
            "NotNullValidator",
            "'Fields' must not be empty.".to_owned(),
            Value::Null,
        );
    }
    if !(1..=50).contains(&request.priority) {
        failures.add(
            "Priority",
            "InclusiveBetweenValidator",
            format!(
                "'Priority' must be between 1 and 50. You entered {}.",
                request.priority
            ),
            json!(request.priority),
        );
    }
    failures.into_result()
}

/// The definition a request describes. `existing` supplies secrets sent
/// back masked.
fn definition(
    request: &DownloadClientRequest,
    existing: Option<&DownloadClientDefinition>,
) -> Result<DownloadClientDefinition, ApiError> {
    let name = request.implementation.as_deref().unwrap_or_default();
    let implementation = find_implementation(name).ok_or_else(|| {
        ApiError::BadRequest(format!("Unknown download client implementation: {name}"))
    })?;
    let mut incoming = Vec::new();
    for field in request.fields.as_deref().unwrap_or_default() {
        incoming.push((field.name.clone(), field.value.clone()));
    }
    let existing_settings = existing
        .filter(|existing| {
            existing
                .implementation
                .eq_ignore_ascii_case(implementation.implementation)
        })
        .map(|existing| &existing.settings);
    let settings = read_fields(&implementation.fields(), &incoming, existing_settings).map_err(
        |failures| ApiError::Validation(failures.iter().map(validation_failure).collect()),
    )?;
    let mut tags = request.tags.clone().unwrap_or_default();
    tags.sort_unstable();
    tags.dedup();
    Ok(DownloadClientDefinition {
        name: request.name.clone().unwrap_or_default().trim().to_owned(),
        implementation: implementation.implementation.to_owned(),
        config_contract: implementation.config_contract.to_owned(),
        settings,
        enable: request.enable,
        protocol: implementation.protocol.as_str().to_owned(),
        priority: request.priority,
        remove_completed_downloads: request.remove_completed_downloads,
        remove_failed_downloads: request.remove_failed_downloads,
        tags,
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Check {
    /// Create and update: only an enabled client is validated and tested.
    WhenEnabled,
    /// The test route: always.
    Always,
}

/// Upstream's `Validate` then `Test`: the settings validator's failures,
/// then the client's own.
async fn check(
    definition: &DownloadClientDefinition,
    options: &Options,
    when: Check,
) -> Result<(), ApiError> {
    if when == Check::WhenEnabled && !definition.enable {
        return Ok(());
    }
    if options.skip_validation != SkipValidation::All {
        let implementation = find_implementation(&definition.implementation).ok_or_else(|| {
            ApiError::BadRequest("Unknown download client implementation".to_owned())
        })?;
        let failures = implementation.validate(&definition.settings);
        if !failures.is_empty() {
            return Err(ApiError::Validation(
                failures.iter().map(validation_failure).collect(),
            ));
        }
    }
    if options.testing == Testing::Test {
        let failures = connection_failures(definition).await;
        if !failures.is_empty() {
            return Err(ApiError::Validation(
                failures.iter().map(validation_failure).collect(),
            ));
        }
    }
    Ok(())
}

/// The client's `Test()`; a definition that can't even build a client is a
/// failure too.
async fn connection_failures(definition: &DownloadClientDefinition) -> Vec<SettingsFailure> {
    match DownloadClient::new(
        &definition.implementation,
        &definition.settings,
        definition.remove_completed_downloads,
    ) {
        Ok(client) => client.test().await,
        Err(error) => vec![SettingsFailure::new(
            "",
            format!("Unknown exception: {error}"),
            Value::Null,
            "PredicateValidator",
        )],
    }
}

fn validation_failure(failure: &SettingsFailure) -> ValidationFailure {
    if let Some(detail) = &failure.detailed_description {
        tracing::info!(property = %failure.property_name, message = %failure.message, %detail, "download client check failed");
    }
    ValidationFailure::rule(
        &failure.property_name,
        failure.error_code,
        failure.message.clone(),
        failure.attempted_value.clone(),
    )
}

fn save_error(error: SaveDownloadClientError, definition: &DownloadClientDefinition) -> ApiError {
    match error {
        SaveDownloadClientError::NameTaken(_) => {
            ApiError::Validation(vec![ValidationFailure::rule(
                "Name",
                "PredicateValidator",
                "Should be unique".to_owned(),
                json!(definition.name),
            )])
        }
        SaveDownloadClientError::MissingTags(tags) => {
            ApiError::BadRequest(format!("Tags {tags:?} don't exist"))
        }
        SaveDownloadClientError::Database(error) => error.into(),
    }
}

fn resource(row: &DownloadClientRow) -> DownloadClientResource {
    match find_implementation(&row.definition.implementation) {
        Some(implementation) => definition_resource(row.id, &row.definition, implementation),
        // A client whose implementation this build lacks still lists, with
        // no fields, so it can be deleted.
        None => DownloadClientResource {
            id: row.id,
            name: row.definition.name.clone(),
            fields: Vec::new(),
            implementation_name: row.definition.implementation.clone(),
            implementation: row.definition.implementation.clone(),
            config_contract: row.definition.config_contract.clone(),
            info_link: String::new(),
            tags: row.definition.tags.clone(),
            presets: Vec::new(),
            enable: row.definition.enable,
            protocol: row.definition.protocol.clone(),
            priority: row.definition.priority,
            remove_completed_downloads: row.definition.remove_completed_downloads,
            remove_failed_downloads: row.definition.remove_failed_downloads,
        },
    }
}

fn definition_resource(
    id: i32,
    definition: &DownloadClientDefinition,
    implementation: &Implementation,
) -> DownloadClientResource {
    let fields = implementation.fields();
    let mut resources = Vec::with_capacity(fields.len());
    for (order, field) in field_values(&fields, &definition.settings)
        .iter()
        .enumerate()
    {
        let order = i32::try_from(order).unwrap_or(i32::MAX);
        resources.push(FieldResource::from_value(order, field));
    }
    DownloadClientResource {
        id,
        name: definition.name.clone(),
        fields: resources,
        implementation_name: implementation.implementation_name.to_owned(),
        implementation: implementation.implementation.to_owned(),
        config_contract: implementation.config_contract.to_owned(),
        info_link: implementation.info_link(),
        tags: definition.tags.clone(),
        presets: Vec::new(),
        enable: definition.enable,
        protocol: definition.protocol.clone(),
        priority: definition.priority,
        remove_completed_downloads: definition.remove_completed_downloads,
        remove_failed_downloads: definition.remove_failed_downloads,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bulk_tags_apply_as_upstream() {
        let mut tags = vec![1, 2];
        apply_tags(&mut tags, &[3, 2], ApplyTags::Add);
        assert_eq!(tags, [1, 2, 3], "add");
        apply_tags(&mut tags, &[1], ApplyTags::Remove);
        assert_eq!(tags, [2, 3], "remove");
        apply_tags(&mut tags, &[9], ApplyTags::Replace);
        assert_eq!(tags, [9], "replace");
    }
}
