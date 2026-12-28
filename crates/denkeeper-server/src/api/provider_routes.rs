//! Provider routes shared by `/api/v5/downloadclient`, `/api/v5/indexer`
//! and the other provider kinds (upstream's `ProviderControllerBase`), and
//! by Radarr's under `/api/v3` (its `ProviderControllerBase`; D129). Each
//! kind implements [`ProviderKind`]: its table, its own properties and its
//! implementations.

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
use denkeeper_db::sqlx::{PgConnection, PgPool};
use denkeeper_profiles::Library;
use denkeeper_provider::{FieldDefinition, SettingsFailure, field_values, read_fields};
use serde_json::{Map, Value, json};

use crate::api::api_error::ApiError;
use crate::api::api_state::ApiState;
use crate::api::body::read_body;
use crate::api::query::Query;
use crate::api::series_add::{Failures, text_value};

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

/// Which API serves a kind: Sonarr's v5, Radarr's v3 or Lidarr's v1,
/// whose controllers differ in the query options, the answer to `DELETE`
/// and bulk `PUT`, and select options' `dividerAfter` (Radarr's only).
/// Lidarr's controller is Radarr's but for the bulk `PUT`'s 202 (D177).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ProviderApi {
    V5,
    V3,
    V1,
}

impl ProviderApi {
    fn prefix(self) -> &'static str {
        match self {
            Self::V5 => "/api/v5",
            Self::V3 => "/api/v3",
            Self::V1 => "/api/v1",
        }
    }

    /// Radarr's and Lidarr's options: `forceSave` and `forceTest`, the
    /// body's id on `PUT`, `{}` for `DELETE`.
    fn forced(self) -> bool {
        matches!(self, Self::V3 | Self::V1)
    }
}

/// A provider kind's library as a const generic parameter (an enum can't
/// be one): the shows', the movies' or the music's.
pub(crate) const LIB_SHOWS: u8 = 0;
pub(crate) const LIB_MOVIES: u8 = 1;
pub(crate) const LIB_MUSIC: u8 = 2;

/// The library a `LIB_*` value names.
pub(crate) const fn library_of(kind: u8) -> Library {
    match kind {
        LIB_SHOWS => Library::Series,
        LIB_MOVIES => Library::Movies,
        _ => Library::Music,
    }
}

/// The API a library's providers are served by.
pub(crate) const fn api_of(kind: u8) -> ProviderApi {
    match kind {
        LIB_SHOWS => ProviderApi::V5,
        LIB_MOVIES => ProviderApi::V3,
        _ => ProviderApi::V1,
    }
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
    const API: ProviderApi = ProviderApi::V5;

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

    /// Replaces a definition; `false` if there is none with `id`. Runs in a
    /// savepoint of the caller's transaction, if it holds one.
    fn update(
        connection: &mut PgConnection,
        id: i32,
        definition: &Definition<Self::Options>,
    ) -> impl Future<Output = Result<bool, SaveProviderError>> + Send;

    fn delete(pool: &PgPool, ids: &[i32]) -> impl Future<Output = Result<(), ApiError>> + Send;

    /// Upstream's `Test()`: what stops the provider from working.
    fn test(
        api: &ApiState,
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

    /// Whether a copy linked to `id` in another library (D129–D131), which
    /// a save of `id` brings its shared fields to, is enabled; `false` for
    /// kinds without links.
    fn linked_enabled(
        _pool: &PgPool,
        _id: i32,
    ) -> impl Future<Output = Result<bool, ApiError>> + Send {
        async { Ok(false) }
    }
}

/// Which failures stop a save or a test (upstream's `SkipValidation` in
/// v5, `includeWarnings` in Radarr's v3).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Blocking {
    /// Errors and warnings.
    Any,
    /// Errors only.
    Errors,
}

impl Blocking {
    /// The failures that stop it, if any: all of them, or the errors.
    fn blocked(self, failures: &[SettingsFailure]) -> Option<Vec<SettingsFailure>> {
        let blocking: Vec<SettingsFailure> = match self {
            Self::Any => failures.to_vec(),
            Self::Errors => failures
                .iter()
                .filter(|failure| !failure.is_warning)
                .cloned()
                .collect(),
        };
        let stops = match self {
            Self::Any => !failures.is_empty(),
            Self::Errors => !blocking.is_empty(),
        };
        stops.then_some(blocking)
    }
}

/// What a save or a test checks: `None` skips the step.
struct Options {
    validation: Option<Blocking>,
    testing: Option<Blocking>,
}

/// The request's options. v5: `skipTesting` and `skipValidation` (`all`
/// skips validating, and a test then can't fail, so it isn't run). v3:
/// `forceSave` lets warnings through and, on `PUT`, skips the test;
/// `forceTest` lets the settings' warnings through.
fn options(raw: Option<&str>, api: ProviderApi, method: Method) -> Result<Options, ApiError> {
    let query = Query::parse(raw)?;
    if api.forced() {
        let forced = |name: &str| -> Result<Blocking, ApiError> {
            Ok(if query.bool(name, false)? {
                Blocking::Errors
            } else {
                Blocking::Any
            })
        };
        return Ok(match method {
            Method::Test => Options {
                validation: Some(forced("forceTest")?),
                testing: Some(Blocking::Any),
            },
            Method::Put => {
                let validation = forced("forceSave")?;
                Options {
                    validation: Some(validation),
                    testing: (validation == Blocking::Any).then_some(Blocking::Any),
                }
            }
            Method::Post | Method::Action => {
                let validation = forced("forceSave")?;
                Options {
                    validation: Some(validation),
                    testing: Some(validation),
                }
            }
        });
    }
    let skip_testing = method != Method::Test && query.bool("skipTesting", false)?;
    let blocking = match query.text("skipValidation").map(str::trim) {
        None | Some("") => Some(Blocking::Any),
        Some(text) if text.eq_ignore_ascii_case("none") => Some(Blocking::Any),
        Some(text) if text.eq_ignore_ascii_case("warnings") => Some(Blocking::Errors),
        Some(text) if text.eq_ignore_ascii_case("all") => None,
        Some(text) => {
            return Err(ApiError::BadRequest(format!(
                "The value '{text}' is not valid for skipValidation."
            )));
        }
    };
    Ok(Options {
        validation: blocking,
        testing: if skip_testing { None } else { blocking },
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
    let options = options(raw.as_deref(), K::API, Method::Post)?;
    let (request, body) = request::<K>(&headers, &body)?;
    let definition = definition::<K>(&api, &request, &body, None, Method::Post).await?;
    check::<K>(&api, &definition, &options, Check::WhenEnabled).await?;
    let id = K::insert(&api.pool, &definition)
        .await
        .map_err(|error| save_error(error, &definition.name))?;
    K::saved(&api, id).await?;
    let stored = K::get(&api.pool, id).await?.ok_or(ApiError::NotFound)?;
    let location = format!("{}{}/{}/{id}", api.url_base, K::API.prefix(), K::PATH);
    Ok((
        StatusCode::CREATED,
        [(header::LOCATION, location)],
        Json(resource::<K>(id, &stored)),
    )
        .into_response())
}

/// 202 with the provider. A changed, enabled provider is tested unless
/// `skipTesting` (a disabled one as its linked copies need:
/// [`update_check`]); an unchanged one isn't saved again. v3 and v1 fall back to the
/// body's id when the path's is unknown, as Radarr.
pub async fn update<K: ProviderKind>(
    State(api): State<ApiState>,
    Path(id): Path<i32>,
    RawQuery(raw): RawQuery,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, ApiError> {
    let options = options(raw.as_deref(), K::API, Method::Put)?;
    let (request, body) = request::<K>(&headers, &body)?;
    let (id, existing) = match K::get(&api.pool, id).await? {
        Some(existing) => (id, existing),
        None if K::API.forced() && request.id > 0 => (
            request.id,
            K::get(&api.pool, request.id)
                .await?
                .ok_or(ApiError::NotFound)?,
        ),
        None => return Err(ApiError::NotFound),
    };
    let definition =
        definition::<K>(&api, &request, &body, Some((id, &existing)), Method::Put).await?;
    if definition != existing {
        let when = update_check::<K>(&api.pool, id, &definition, &existing).await?;
        check::<K>(&api, &definition, &options, when).await?;
        let mut connection = api.pool.acquire().await?;
        let updated = K::update(&mut connection, id, &definition)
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

/// 204 whether or not it existed, as upstream; Radarr's v3 and Lidarr's v1 answer 200
/// with `{}`.
pub async fn delete<K: ProviderKind>(
    State(api): State<ApiState>,
    Path(id): Path<i32>,
) -> Result<Response, ApiError> {
    K::delete(&api.pool, &[id]).await?;
    Ok(deleted::<K>())
}

fn deleted<K: ProviderKind>() -> Response {
    if K::API.forced() {
        (StatusCode::OK, Json(json!({}))).into_response()
    } else {
        StatusCode::NO_CONTENT.into_response()
    }
}

/// Bulk edit: tags (add, remove or replace) and the kind's own properties.
/// No validation or testing, as upstream. All or nothing, as upstream's
/// `UpdateMany`: every edit is worked out first (an unknown id is a 404, where
/// upstream's `Get(ids)` throws), then all are saved in one transaction, so a
/// failing save leaves every provider as it was. 200 with the providers; 202
/// on Lidarr's v1.
pub async fn bulk_update<K: ProviderKind>(
    State(api): State<ApiState>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, ApiError> {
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
    let mut edited = Vec::new();
    for (id, mut definition) in K::list(&api.pool).await? {
        if !request.ids.contains(&id) {
            continue;
        }
        if let Some(tags) = &request.tags {
            apply_tags(&mut definition.tags, tags, apply);
        }
        K::apply_bulk(&mut definition.options, &value)?;
        edited.push((id, definition));
    }
    if request
        .ids
        .iter()
        .any(|id| !edited.iter().any(|(known, _)| known == id))
    {
        return Err(ApiError::NotFound);
    }
    let mut transaction = api.pool.begin().await?;
    for (id, definition) in &edited {
        let updated = K::update(&mut transaction, *id, definition)
            .await
            .map_err(|error| save_error(error, &definition.name))?;
        if !updated {
            return Err(ApiError::NotFound);
        }
    }
    transaction.commit().await?;
    // Upstream's `ProviderFactory.Update(definitions)` publishes a
    // `ProviderUpdatedEvent` per provider, as the single `PUT` does.
    for (id, _) in &edited {
        K::saved(&api, *id).await?;
    }
    let resources: Vec<ProviderResource> = edited
        .iter()
        .map(|(id, definition)| resource::<K>(*id, definition))
        .collect();
    let status = if K::API == ProviderApi::V1 {
        StatusCode::ACCEPTED
    } else {
        StatusCode::OK
    };
    Ok((status, Json(resources)).into_response())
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
) -> Result<Response, ApiError> {
    let value: Value = read_body(&headers, &body, K::NOUN)?;
    let request: ProviderBulkRequest = denkeeper_api::case_insensitive::from_value(value)
        .map_err(|error| ApiError::BadRequest(format!("Invalid {}: {error}", K::NOUN)))?;
    K::delete(&api.pool, &request.ids).await?;
    Ok(deleted::<K>())
}

/// 204 when the provider works; 400 with what stops it. Settings are
/// validated even for a disabled provider, as upstream's `forceValidate`.
pub async fn test<K: ProviderKind>(
    State(api): State<ApiState>,
    RawQuery(raw): RawQuery,
    headers: HeaderMap,
    body: Bytes,
) -> Result<StatusCode, ApiError> {
    let options = options(raw.as_deref(), K::API, Method::Test)?;
    let (request, body) = request::<K>(&headers, &body)?;
    let existing = if request.id > 0 {
        K::get(&api.pool, request.id).await?
    } else {
        None
    };
    let existing = existing.as_ref().map(|definition| (request.id, definition));
    let definition = definition::<K>(&api, &request, &body, existing, Method::Test).await?;
    check::<K>(&api, &definition, &options, Check::Always).await?;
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
        let failures = K::test(&api, &definition).await;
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
    /// The settings are validated, not tested: a disabled copy's update
    /// that brings its shared fields to an enabled linked copy.
    Settings,
}

/// What a `PUT` checks. A copy saved disabled still brings its shared
/// fields to its linked copies (D129–D131): while one of those is enabled,
/// the settings are validated (a partial `fields` body would otherwise
/// write defaults, such as no URL or API key, into it unchecked) but not
/// tested, so a broken provider can still be turned off. A changed
/// implementation leaves the link, so nothing spreads.
async fn update_check<K: ProviderKind>(
    pool: &PgPool,
    id: i32,
    definition: &Definition<K::Options>,
    existing: &Definition<K::Options>,
) -> Result<Check, ApiError> {
    let spreads_to_enabled = !K::is_enabled(&definition.options)
        && definition.implementation == existing.implementation
        && K::linked_enabled(pool, id).await?;
    Ok(if spreads_to_enabled {
        Check::Settings
    } else {
        Check::WhenEnabled
    })
}

/// Upstream's `Validate` then `Test`, each stopping on what the options
/// let block.
async fn check<K: ProviderKind>(
    api: &ApiState,
    definition: &Definition<K::Options>,
    options: &Options,
    when: Check,
) -> Result<(), ApiError> {
    if when == Check::WhenEnabled && !K::is_enabled(&definition.options) {
        return Ok(());
    }
    let refuse = |failures: Vec<SettingsFailure>| {
        ApiError::Validation(failures.iter().map(validation_failure).collect())
    };
    if let Some(blocking) = options.validation {
        let implementation = find::<K>(&definition.implementation)
            .ok_or_else(|| ApiError::BadRequest(format!("Unknown {} implementation", K::NOUN)))?;
        if let Some(failures) = blocking.blocked(&(implementation.validate)(&definition.settings)) {
            return Err(refuse(failures));
        }
    }
    if when != Check::Settings
        && let Some(blocking) = options.testing
        && let Some(failures) = blocking.blocked(&K::test(api, definition).await)
    {
        return Err(refuse(failures));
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
        let resource = FieldResource::from_value(order, field);
        fields.push(match K::API {
            ProviderApi::V5 | ProviderApi::V1 => resource,
            ProviderApi::V3 => resource.with_dividers(field),
        });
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
