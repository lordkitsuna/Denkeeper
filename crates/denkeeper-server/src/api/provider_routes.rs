//! Provider routes shared by `/api/v5/downloadclient` and `/api/v5/indexer`
//! (upstream's `ProviderControllerBase`). Each kind implements
//! [`ProviderKind`]: its table, its own properties and its implementations.

use std::future::Future;

use axum::Json;
use axum::body::Bytes;
use axum::extract::{Path, RawQuery, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use denkeeper_api::{
    FieldResource, ProviderBulkRequest, ProviderRequest, ProviderResource, ProviderTestAllResult,
    ValidationFailure,
};
use denkeeper_db::SaveProviderError;
use denkeeper_db::sqlx::PgPool;
use denkeeper_provider::{FieldDefinition, SettingsFailure, field_values, read_fields};
use serde_json::{Map, Value, json};

use crate::api::api_error::ApiError;
use crate::api::api_state::ApiState;
use crate::api::query::Query;
use crate::api::series_add::{Failures, text_value};
use crate::api::series_edit::read_body;

/// An implementation's settings validator; empty when valid.
pub(crate) type SettingsValidator =
    Box<dyn Fn(&Map<String, Value>) -> Vec<SettingsFailure> + Send + Sync>;

/// Stored providers with their ids.
pub(crate) type Listed<O> = Vec<(i32, Definition<O>)>;

/// One implementation of a kind, as `schema` lists it.
pub(crate) struct ProviderImplementation {
    pub implementation: &'static str,
    pub implementation_name: &'static str,
    pub config_contract: &'static str,
    pub protocol: &'static str,
    pub fields: Vec<FieldDefinition>,
    pub info_link: String,
    /// Named templates: name and the settings that differ from defaults.
    pub presets: Vec<(&'static str, Map<String, Value>)>,
    pub validate: SettingsValidator,
}

/// A provider's definition: the common part and the kind's own options.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Definition<O> {
    pub name: String,
    pub implementation: String,
    pub config_contract: String,
    pub settings: Map<String, Value>,
    pub tags: Vec<i32>,
    pub options: O,
}

/// One kind of provider.
pub(crate) trait ProviderKind: Send + Sync + 'static {
    /// The kind's own properties (enable flags, priority, ...).
    type Options: Clone + PartialEq + Send + Sync + 'static;

    /// The route's resource name, for `Location` (`downloadclient`).
    const PATH: &'static str;
    /// For messages (`download client`).
    const NOUN: &'static str;
    /// Whether the kind has `PUT`/`DELETE …/bulk` (v5's connections don't).
    const BULK: bool = true;

    fn implementations() -> Vec<ProviderImplementation>;

    /// A new definition's options (schema templates).
    fn default_options(implementation: &ProviderImplementation) -> Self::Options;

    /// The options sent with a definition, with the protocol taken from the
    /// implementation.
    fn options_from_body(
        body: &Value,
        implementation: &ProviderImplementation,
    ) -> Result<Self::Options, ApiError>;

    /// The kind's own rules, added to the common ones.
    fn validate_options(
        api: &ApiState,
        options: &Self::Options,
        failures: &mut Failures,
    ) -> impl Future<Output = Result<(), ApiError>> + Send;

    /// The options as the resource's own properties.
    fn options_json(
        options: &Self::Options,
        implementation: Option<&ProviderImplementation>,
    ) -> Map<String, Value>;

    /// Whether the definition is enabled, which decides validating and
    /// testing on save.
    fn is_enabled(options: &Self::Options) -> bool;

    /// A bulk edit's own properties.
    fn apply_bulk(options: &mut Self::Options, body: &Value) -> Result<(), ApiError>;

    fn list(pool: &PgPool) -> impl Future<Output = Result<Listed<Self::Options>, ApiError>> + Send;

    fn get(
        pool: &PgPool,
        id: i32,
    ) -> impl Future<Output = Result<Option<Definition<Self::Options>>, ApiError>> + Send;

    fn insert(
        pool: &PgPool,
        definition: &Definition<Self::Options>,
    ) -> impl Future<Output = Result<i32, SaveProviderError>> + Send;

    fn update(
        pool: &PgPool,
        id: i32,
        definition: &Definition<Self::Options>,
    ) -> impl Future<Output = Result<bool, SaveProviderError>> + Send;

    fn delete(pool: &PgPool, ids: &[i32]) -> impl Future<Output = Result<(), ApiError>> + Send;

    /// Upstream's `Test()`: what stops the provider from working.
    fn test(
        definition: &Definition<Self::Options>,
    ) -> impl Future<Output = Vec<SettingsFailure>> + Send;

    /// A provider action (`newznabCategories`); upstream answers `null` for
    /// an unknown one.
    fn action(
        name: &str,
        definition: &Definition<Self::Options>,
    ) -> impl Future<Output = Value> + Send;

    /// After a `POST` added a provider or a `PUT` changed one (upstream's
    /// `ProviderAddedEvent` and `ProviderUpdatedEvent`); nothing by default.
    fn saved(_api: &ApiState, _id: i32) -> impl Future<Output = Result<(), ApiError>> + Send {
        async { Ok(()) }
    }
}

/// Upstream's `SkipValidation`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SkipValidation {
    None,
    Warnings,
    All,
}

/// Whether a saved definition is tested first.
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

fn find<K: ProviderKind>(name: &str) -> Option<ProviderImplementation> {
    K::implementations()
        .into_iter()
        .find(|implementation| implementation.implementation.eq_ignore_ascii_case(name))
}

/// Every provider of the kind, by name.
pub async fn list<K: ProviderKind>(
    State(api): State<ApiState>,
) -> Result<Json<Vec<ProviderResource>>, ApiError> {
    let mut resources = Vec::new();
    for (id, definition) in K::list(&api.pool).await? {
        resources.push(resource::<K>(id, &definition));
    }
    resources.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(Json(resources))
}

pub async fn get<K: ProviderKind>(
    State(api): State<ApiState>,
    Path(id): Path<i32>,
) -> Result<Json<ProviderResource>, ApiError> {
    let definition = K::get(&api.pool, id).await?.ok_or(ApiError::NotFound)?;
    Ok(Json(resource::<K>(id, &definition)))
}

/// A template per implementation, with default settings and its presets.
pub async fn schema<K: ProviderKind>() -> Json<Vec<ProviderResource>> {
    let mut templates = Vec::new();
    for implementation in K::implementations() {
        let template = |name: &str, settings: Map<String, Value>| Definition {
            name: name.to_owned(),
            implementation: implementation.implementation.to_owned(),
            config_contract: implementation.config_contract.to_owned(),
            settings,
            tags: Vec::new(),
            options: K::default_options(&implementation),
        };
        let mut resource =
            implementation_resource::<K>(0, &template("", Map::new()), &implementation);
        for (name, settings) in &implementation.presets {
            resource.presets.push(implementation_resource::<K>(
                0,
                &template(name, settings.clone()),
                &implementation,
            ));
        }
        templates.push(resource);
    }
    Json(templates)
}

/// The body read twice: the common part and the kind's own.
fn request<K: ProviderKind>(
    headers: &HeaderMap,
    body: &Bytes,
) -> Result<(ProviderRequest, Value), ApiError> {
    let value: Value = read_body(headers, body, K::NOUN)?;
    let request: ProviderRequest = denkeeper_api::case_insensitive::from_value(value.clone())
        .map_err(|error| ApiError::BadRequest(format!("Invalid {}: {error}", K::NOUN)))?;
    Ok((request, value))
}

/// 201 with the new provider; 400 with `ValidationFailure`s, including the
/// failures of testing an enabled provider unless `skipTesting`.
pub async fn create<K: ProviderKind>(
    State(api): State<ApiState>,
    RawQuery(raw): RawQuery,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, ApiError> {
    let options = options(raw.as_deref())?;
    let (request, body) = request::<K>(&headers, &body)?;
    let definition = definition::<K>(&api, &request, &body, None, Method::Post).await?;
    check::<K>(&definition, &options, Check::WhenEnabled).await?;
    let id = K::insert(&api.pool, &definition)
        .await
        .map_err(|error| save_error(error, &definition.name))?;
    K::saved(&api, id).await?;
    let stored = K::get(&api.pool, id).await?.ok_or(ApiError::NotFound)?;
    let location = format!("{}/api/v5/{}/{id}", api.url_base, K::PATH);
    Ok((
        StatusCode::CREATED,
        [(header::LOCATION, location)],
        Json(resource::<K>(id, &stored)),
    )
        .into_response())
}

/// 202 with the provider. A changed, enabled provider is tested unless
/// `skipTesting`; an unchanged one isn't saved again.
pub async fn update<K: ProviderKind>(
    State(api): State<ApiState>,
    Path(id): Path<i32>,
    RawQuery(raw): RawQuery,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, ApiError> {
    let options = options(raw.as_deref())?;
    let (request, body) = request::<K>(&headers, &body)?;
    let existing = K::get(&api.pool, id).await?.ok_or(ApiError::NotFound)?;
    let definition =
        definition::<K>(&api, &request, &body, Some((id, &existing)), Method::Put).await?;
    if definition != existing {
        check::<K>(&definition, &options, Check::WhenEnabled).await?;
        let updated = K::update(&api.pool, id, &definition)
            .await
            .map_err(|error| save_error(error, &definition.name))?;
        if !updated {
            return Err(ApiError::NotFound);
        }
        K::saved(&api, id).await?;
    }
    let stored = K::get(&api.pool, id).await?.ok_or(ApiError::NotFound)?;
    Ok((StatusCode::ACCEPTED, Json(resource::<K>(id, &stored))).into_response())
}

/// 204 whether or not it existed, as upstream.
pub async fn delete<K: ProviderKind>(
    State(api): State<ApiState>,
    Path(id): Path<i32>,
) -> Result<StatusCode, ApiError> {
    K::delete(&api.pool, &[id]).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// Bulk edit: tags (add, remove or replace) and the kind's own properties.
/// No validation or testing, as upstream.
pub async fn bulk_update<K: ProviderKind>(
    State(api): State<ApiState>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Json<Vec<ProviderResource>>, ApiError> {
    let value: Value = read_body(&headers, &body, K::NOUN)?;
    let request: ProviderBulkRequest =
        denkeeper_api::case_insensitive::from_value(value.clone())
            .map_err(|error| ApiError::BadRequest(format!("Invalid {}: {error}", K::NOUN)))?;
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
    let mut resources = Vec::new();
    for (id, mut definition) in K::list(&api.pool).await? {
        if !request.ids.contains(&id) {
            continue;
        }
        if let Some(tags) = &request.tags {
            apply_tags(&mut definition.tags, tags, apply);
        }
        K::apply_bulk(&mut definition.options, &value)?;
        K::update(&api.pool, id, &definition)
            .await
            .map_err(|error| save_error(error, &definition.name))?;
        resources.push(resource::<K>(id, &definition));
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

pub async fn bulk_delete<K: ProviderKind>(
    State(api): State<ApiState>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<StatusCode, ApiError> {
    let value: Value = read_body(&headers, &body, K::NOUN)?;
    let request: ProviderBulkRequest = denkeeper_api::case_insensitive::from_value(value)
        .map_err(|error| ApiError::BadRequest(format!("Invalid {}: {error}", K::NOUN)))?;
    K::delete(&api.pool, &request.ids).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// 204 when the provider works; 400 with what stops it. Settings are
/// validated even for a disabled provider, as upstream's `forceValidate`.
pub async fn test<K: ProviderKind>(
    State(api): State<ApiState>,
    RawQuery(raw): RawQuery,
    headers: HeaderMap,
    body: Bytes,
) -> Result<StatusCode, ApiError> {
    let options = options(raw.as_deref())?;
    let (request, body) = request::<K>(&headers, &body)?;
    let existing = if request.id > 0 {
        K::get(&api.pool, request.id).await?
    } else {
        None
    };
    let existing = existing.as_ref().map(|definition| (request.id, definition));
    let definition = definition::<K>(&api, &request, &body, existing, Method::Test).await?;
    let options = Options {
        testing: Testing::Test,
        ..options
    };
    check::<K>(&definition, &options, Check::Always).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// Tests every enabled provider with valid settings; 400 when any fails.
pub async fn test_all<K: ProviderKind>(State(api): State<ApiState>) -> Result<Response, ApiError> {
    let mut results = Vec::new();
    for (id, definition) in K::list(&api.pool).await? {
        let Some(implementation) = find::<K>(&definition.implementation) else {
            continue;
        };
        let valid = (implementation.validate)(&definition.settings)
            .iter()
            .all(|failure| failure.is_warning);
        if !K::is_enabled(&definition.options) || !valid {
            continue;
        }
        let failures = K::test(&definition).await;
        let errors = failures.iter().any(|failure| !failure.is_warning);
        results.push(ProviderTestAllResult {
            id,
            is_valid: !errors,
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

/// A provider action on the definition sent (upstream's `RequestAction`).
pub async fn action<K: ProviderKind>(
    State(api): State<ApiState>,
    Path(name): Path<String>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Json<Value>, ApiError> {
    let (request, body) = request::<K>(&headers, &body)?;
    let existing = if request.id > 0 {
        K::get(&api.pool, request.id).await?
    } else {
        None
    };
    let existing = existing.as_ref().map(|definition| (request.id, definition));
    let definition = definition::<K>(&api, &request, &body, existing, Method::Action).await?;
    Ok(Json(K::action(&name, &definition).await))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Method {
    Post,
    Put,
    Test,
    Action,
}

/// The definition a request describes, after the controller's rules (name
/// required and unique, implementation and contract required, fields on
/// create, the kind's own). `existing` supplies secrets sent back masked.
async fn definition<K: ProviderKind>(
    api: &ApiState,
    request: &ProviderRequest,
    body: &Value,
    existing: Option<(i32, &Definition<K::Options>)>,
    method: Method,
) -> Result<Definition<K::Options>, ApiError> {
    let name = request.implementation.as_deref().unwrap_or_default();
    let implementation = find::<K>(name);
    let options = match &implementation {
        Some(implementation) => Some(K::options_from_body(body, implementation)?),
        None => None,
    };
    if matches!(method, Method::Post | Method::Put) {
        let mut failures = Failures::default();
        let given = request.name.as_deref();
        match given.filter(|name| !name.trim().is_empty()) {
            None => failures.empty("Name", "Name", text_value(given)),
            Some(name) => {
                let id = existing.map(|(id, _)| id);
                let taken = K::list(&api.pool).await?.iter().any(|(other, definition)| {
                    definition.name.to_lowercase() == name.to_lowercase() && Some(*other) != id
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
        if let Some(options) = &options {
            K::validate_options(api, options, &mut failures).await?;
        }
        failures.into_result()?;
    }
    let implementation = implementation.ok_or_else(|| {
        ApiError::BadRequest(format!("Unknown {} implementation: {name}", K::NOUN))
    })?;
    let options = options.ok_or_else(|| {
        ApiError::BadRequest(format!("Unknown {} implementation: {name}", K::NOUN))
    })?;
    let mut incoming = Vec::new();
    for field in request.fields.as_deref().unwrap_or_default() {
        incoming.push((field.name.clone(), field.value.clone()));
    }
    let existing_settings = existing
        .map(|(_, definition)| definition)
        .filter(|definition| {
            definition
                .implementation
                .eq_ignore_ascii_case(implementation.implementation)
        })
        .map(|definition| &definition.settings);
    let settings =
        read_fields(&implementation.fields, &incoming, existing_settings).map_err(|failures| {
            ApiError::Validation(failures.iter().map(validation_failure).collect())
        })?;
    let mut tags = request.tags.clone().unwrap_or_default();
    tags.sort_unstable();
    tags.dedup();
    Ok(Definition {
        name: request.name.clone().unwrap_or_default().trim().to_owned(),
        implementation: implementation.implementation.to_owned(),
        config_contract: implementation.config_contract.to_owned(),
        settings,
        tags,
        options,
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Check {
    /// Create and update: only an enabled provider is validated and tested.
    WhenEnabled,
    /// The test route: always.
    Always,
}

/// Upstream's `Validate` then `Test`. Warnings block too, unless
/// `skipValidation=warnings`.
async fn check<K: ProviderKind>(
    definition: &Definition<K::Options>,
    options: &Options,
    when: Check,
) -> Result<(), ApiError> {
    if when == Check::WhenEnabled && !K::is_enabled(&definition.options) {
        return Ok(());
    }
    let blocking = |failures: &[SettingsFailure]| match options.skip_validation {
        SkipValidation::Warnings => failures.iter().any(|failure| !failure.is_warning),
        SkipValidation::None | SkipValidation::All => !failures.is_empty(),
    };
    if options.skip_validation != SkipValidation::All {
        let implementation = find::<K>(&definition.implementation)
            .ok_or_else(|| ApiError::BadRequest(format!("Unknown {} implementation", K::NOUN)))?;
        let failures = (implementation.validate)(&definition.settings);
        if blocking(&failures) {
            return Err(ApiError::Validation(
                failures.iter().map(validation_failure).collect(),
            ));
        }
    }
    if options.testing == Testing::Test {
        let failures = K::test(definition).await;
        if blocking(&failures) {
            return Err(ApiError::Validation(
                failures.iter().map(validation_failure).collect(),
            ));
        }
    }
    Ok(())
}

pub(crate) fn validation_failure(failure: &SettingsFailure) -> ValidationFailure {
    if let Some(detail) = &failure.detailed_description {
        tracing::info!(property = %failure.property_name, message = %failure.message, %detail, "provider check failed");
    }
    let mut converted = ValidationFailure::rule(
        &failure.property_name,
        failure.error_code,
        failure.message.clone(),
        failure.attempted_value.clone(),
    );
    if failure.is_warning {
        converted.severity = denkeeper_api::Severity::Warning;
    }
    converted
}

fn save_error(error: SaveProviderError, name: &str) -> ApiError {
    match error {
        SaveProviderError::NameTaken(_) => ApiError::Validation(vec![ValidationFailure::rule(
            "Name",
            "PredicateValidator",
            "Should be unique".to_owned(),
            json!(name),
        )]),
        SaveProviderError::MissingTags(tags) => {
            ApiError::BadRequest(format!("Tags {tags:?} don't exist"))
        }
        SaveProviderError::Database(error) => error.into(),
    }
}

fn resource<K: ProviderKind>(id: i32, definition: &Definition<K::Options>) -> ProviderResource {
    match find::<K>(&definition.implementation) {
        Some(implementation) => implementation_resource::<K>(id, definition, &implementation),
        // A provider whose implementation this build lacks still lists, with
        // no fields, so it can be deleted.
        None => ProviderResource {
            id,
            name: definition.name.clone(),
            fields: Vec::new(),
            implementation_name: definition.implementation.clone(),
            implementation: definition.implementation.clone(),
            config_contract: definition.config_contract.clone(),
            info_link: String::new(),
            tags: definition.tags.clone(),
            presets: Vec::new(),
            options: K::options_json(&definition.options, None),
        },
    }
}

fn implementation_resource<K: ProviderKind>(
    id: i32,
    definition: &Definition<K::Options>,
    implementation: &ProviderImplementation,
) -> ProviderResource {
    let mut fields = Vec::with_capacity(implementation.fields.len());
    for (order, field) in field_values(&implementation.fields, &definition.settings)
        .iter()
        .enumerate()
    {
        let order = i32::try_from(order).unwrap_or(i32::MAX);
        fields.push(FieldResource::from_value(order, field));
    }
    ProviderResource {
        id,
        name: definition.name.clone(),
        fields,
        implementation_name: implementation.implementation_name.to_owned(),
        implementation: implementation.implementation.to_owned(),
        config_contract: implementation.config_contract.to_owned(),
        info_link: implementation.info_link.clone(),
        tags: definition.tags.clone(),
        presets: Vec::new(),
        options: K::options_json(&definition.options, Some(implementation)),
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
