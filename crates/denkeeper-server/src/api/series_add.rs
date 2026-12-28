//! `POST /api/v5/series`, `POST /api/v5/series/import` and
//! `DELETE /api/v5/series/{id}` (upstream's `SeriesController.AddSeries`/
//! `DeleteSeries`, `SeriesImportController`, `AddSeriesService`,
//! `AddSeriesValidator`; D18, D65).
//!
//! Adding writes the series, its first metadata and the user's choices, and
//! queues its refresh, in one transaction. The refresh's command applies
//! the choices once the episodes exist and the folder is scanned
//! (`library::apply_pending_add`).

use axum::Json;
use axum::body::Bytes;
use axum::extract::{Path, RawQuery, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use denkeeper_api::{
    SeriesRequest, ValidationFailure, parse_monitor, parse_new_item_monitor, parse_series_type,
};
use denkeeper_db::commands::Trigger;
use denkeeper_db::library::{
    self, ExternalProvider, MonitorType, PendingAdd, SeasonChoice, SeriesType,
};
use denkeeper_db::profiles;
use denkeeper_metadata::tmdb::models::TvDetails;
use denkeeper_metadata::tmdb::{TmdbClient, TmdbError};
use serde_json::{Value, json};

use crate::api::api_error::ApiError;
use crate::api::api_state::ApiState;
use crate::api::command_routes::is_json;
use crate::api::editor_common;
use crate::api::query::Query;
use crate::api::series_routes::series_resources;
use crate::disk;
use crate::naming;
use crate::naming_inputs;
pub(crate) use crate::series_adding::path_failure;
use crate::series_adding::{self, AddChoices, AddError, ResolvedSeries};

const ALREADY_ADDED: &str = "This series has already been added";

/// Validation failures gathered across properties, first failure per
/// property, as FluentValidation with `CascadeMode.Stop` reports them.
#[derive(Default)]
pub(crate) struct Failures(Vec<ValidationFailure>);

impl Failures {
    pub(crate) fn add(&mut self, property: &str, code: &str, message: String, attempted: Value) {
        self.push(ValidationFailure::rule(property, code, message, attempted));
    }

    /// `failure`, unless its property has one already.
    pub(crate) fn push(&mut self, failure: ValidationFailure) {
        if !self
            .0
            .iter()
            .any(|known| known.property_name == failure.property_name)
        {
            self.0.push(failure);
        }
    }

    pub(crate) fn empty(&mut self, property: &str, display: &str, attempted: Value) {
        self.add(
            property,
            "NotEmptyValidator",
            format!("'{display}' must not be empty."),
            attempted,
        );
    }

    pub(crate) fn into_result(self) -> Result<(), ApiError> {
        if self.0.is_empty() {
            Ok(())
        } else {
            Err(ApiError::Validation(self.0))
        }
    }
}

pub(crate) fn blank(text: Option<&str>) -> bool {
    text.is_none_or(|text| text.trim().is_empty())
}

pub(crate) fn text_value(text: Option<&str>) -> Value {
    text.map_or(Value::Null, |text| Value::String(text.to_owned()))
}

/// A request checked and resolved against TMDB, ready to add.
struct Prepared {
    details: TvDetails,
    choices: AddChoices,
}

/// Reads, validates and resolves one series to add (upstream's
/// `AddSeriesService.AddSkyhookData` and `SetPropertiesAndValidate`).
async fn prepare(api: &ApiState, request: &SeriesRequest) -> Result<Prepared, ApiError> {
    let series_type = match request.series_type.as_deref() {
        None => SeriesType::Standard,
        Some(text) => parse_series_type(text)
            .ok_or_else(|| ApiError::BadRequest(format!("Invalid seriesType: {text}")))?,
    };
    let monitor_new_items = match request.monitor_new_items.as_deref() {
        None => "all",
        Some(text) => parse_new_item_monitor(text)
            .ok_or_else(|| ApiError::BadRequest(format!("Invalid monitorNewItems: {text}")))?,
    };
    // No addOptions: episodes follow the seasons' flags (upstream applies
    // nothing then). addOptions without `monitor`: upstream's older rules.
    let (monitor, options) = match &request.add_options {
        None => (
            MonitorType::Skip,
            denkeeper_api::AddOptionsRequest::default(),
        ),
        Some(options) => {
            let monitor = match options.monitor.as_deref() {
                None => MonitorType::Unknown,
                Some(text) => parse_monitor(text).ok_or_else(|| {
                    ApiError::BadRequest(format!("Invalid addOptions.monitor: {text}"))
                })?,
            };
            (monitor, options.clone())
        }
    };

    validate_request(api, request).await?;
    let Some(tmdb) = &api.tmdb else {
        return Err(ApiError::Unavailable(
            "Adding a series needs TMDB: set [metadata] tmdb_api_key or DENKEEPER_TMDB_API_KEY"
                .to_owned(),
        ));
    };
    let details = resolve(tmdb, request).await?;
    let tmdb_id = details.id.to_string();
    if library::series_by_external_id(&api.pool, ExternalProvider::Tmdb, &tmdb_id)
        .await?
        .is_some()
    {
        return Err(exists(details.id));
    }

    let choices = AddChoices {
        path: request.path.clone().unwrap_or_default(),
        root_folder_path: request.root_folder_path.clone().unwrap_or_default(),
        tvdb_id: request.tvdb_id.into(),
        series_type,
        quality_profile_id: request.quality_profile_id,
        // Upstream: monitoring "none" leaves the series unmonitored.
        monitored: request.monitored && monitor != MonitorType::None,
        season_folder: request.season_folder,
        monitor_new_items: monitor_new_items.to_owned(),
        use_scene_numbering: request.use_scene_numbering,
        tags: request.tags.clone(),
        pending: PendingAdd {
            monitor,
            ignore_episodes_with_files: options.ignore_episodes_with_files,
            ignore_episodes_without_files: options.ignore_episodes_without_files,
            search_for_missing_episodes: options.search_for_missing_episodes,
            search_for_cutoff_unmet_episodes: options.search_for_cutoff_unmet_episodes,
            seasons: request
                .seasons
                .iter()
                .map(|season| SeasonChoice {
                    season_number: season.season_number,
                    monitored: season.monitored,
                })
                .collect(),
            season_type: request
                .season_type
                .clone()
                .unwrap_or_default()
                .trim()
                .to_owned(),
        },
        trigger: Trigger::Unspecified,
    };
    Ok(Prepared { details, choices })
}

fn exists(tmdb_id: i64) -> ApiError {
    ApiError::Validation(vec![ValidationFailure::rule(
        "TmdbId",
        "SeriesExistsValidator",
        ALREADY_ADDED.to_owned(),
        json!(tmdb_id),
    )])
}

/// Adds a prepared series; its id.
async fn add_prepared(api: &ApiState, prepared: &Prepared) -> Result<i32, ApiError> {
    series_adding::add_series(&api.pool, &prepared.details, &prepared.choices)
        .await
        .map(|added| added.series_id)
        .map_err(|error| add_error(error, prepared.details.id))
}

/// An [`AddError`] as the API answers it.
fn add_error(error: AddError, tmdb_id: i64) -> ApiError {
    match error {
        AddError::Exists => exists(tmdb_id),
        AddError::Path(code, message, path) => path_refused(code, message, path),
        AddError::Database(error) => error.into(),
    }
}

fn path_refused(code: &str, message: String, path: String) -> ApiError {
    ApiError::Validation(vec![ValidationFailure::rule(
        "Path",
        code,
        message,
        Value::String(path),
    )])
}

fn read_request<T: serde::de::DeserializeOwned>(
    headers: &HeaderMap,
    body: &Bytes,
) -> Result<T, ApiError> {
    if !is_json(headers) {
        return Err(ApiError::UnsupportedMediaType);
    }
    let body = serde_json::from_slice::<Value>(body)
        .map_err(|error| ApiError::BadRequest(format!("Invalid JSON: {error}")))?;
    denkeeper_api::case_insensitive::from_value(body)
        .map_err(|error| ApiError::BadRequest(format!("Invalid series: {error}")))
}

/// 201 with the new series; 400 with `ValidationFailure`s; 503 without TMDB.
pub async fn create(
    State(api): State<ApiState>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, ApiError> {
    let request: SeriesRequest = read_request(&headers, &body)?;
    let prepared = prepare(&api, &request).await?;
    let series_id = add_prepared(&api, &prepared).await?;
    let resource = series_resources(&api.pool, Some(&[series_id]))
        .await?
        .into_iter()
        .next()
        .ok_or(ApiError::NotFound)?;
    let location = format!("{}/api/v5/series/{series_id}", api.url_base);
    Ok((
        StatusCode::CREATED,
        [(header::LOCATION, location)],
        Json(resource),
    )
        .into_response())
}

/// `POST /api/v5/series/import` (upstream's `SeriesImportController`,
/// D65): series already on disk, each with its folder as `path`. Every
/// series is checked and resolved, its path decided, before any is
/// added, so one that can't be added (upstream's `ignoreErrors = false`)
/// adds none; the same TMDB series or path twice is refused too. Then all
/// are stored in one transaction (upstream's `InsertMany`): a failure
/// there adds none either. 200 with the added series.
pub async fn import(
    State(api): State<ApiState>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Json<Vec<denkeeper_api::SeriesResource>>, ApiError> {
    let requests: Vec<SeriesRequest> = read_request(&headers, &body)?;
    let mut prepared: Vec<Prepared> = Vec::with_capacity(requests.len());
    for request in &requests {
        let next = prepare(&api, request).await?;
        if prepared
            .iter()
            .any(|earlier| earlier.details.id == next.details.id)
        {
            return Err(exists(next.details.id));
        }
        if !next.choices.path.trim().is_empty()
            && prepared.iter().any(|earlier| {
                disk::clean_path(&earlier.choices.path) == disk::clean_path(&next.choices.path)
            })
        {
            return Err(ApiError::Validation(vec![ValidationFailure::rule(
                "Path",
                "SeriesPathValidator",
                format!(
                    "Path '{}' is already configured for another series",
                    next.choices.path
                ),
                Value::String(next.choices.path),
            )]));
        }
        prepared.push(next);
    }
    let mut resolved: Vec<ResolvedSeries> = Vec::with_capacity(prepared.len());
    for series in &prepared {
        let next = series_adding::resolve_series(&api.pool, &series.details, &series.choices)
            .await
            .map_err(|error| add_error(error, series.details.id))?;
        // Paths built from root folders, checked against each other as the
        // library's are.
        let earlier: Vec<String> = resolved.iter().map(|other| other.path.clone()).collect();
        if let Some((code, message)) = path_failure(&next.path, &[], &earlier) {
            return Err(path_refused(code, message, next.path));
        }
        resolved.push(next);
    }
    if resolved.is_empty() {
        return Ok(Json(Vec::new()));
    }
    let mut transaction = api.pool.begin().await?;
    let mut added = Vec::with_capacity(resolved.len());
    for (series, ready) in prepared.iter().zip(&resolved) {
        let stored = series_adding::store_series(&mut transaction, ready, &series.choices)
            .await
            .map_err(|error| add_error(error, series.details.id))?;
        added.push(stored);
    }
    transaction.commit().await?;
    for series in &added {
        series_adding::log_added(series);
    }
    let ids: Vec<i32> = added.iter().map(|series| series.series_id).collect();
    let mut resources = series_resources(&api.pool, Some(&ids)).await?;
    resources.sort_by_key(|resource| ids.iter().position(|id| *id == resource.id));
    Ok(Json(resources))
}

/// The request's own rules (upstream's shared and POST validators).
async fn validate_request(api: &ApiState, request: &SeriesRequest) -> Result<(), ApiError> {
    let mut failures = Failures::default();
    let path = request.path.as_deref();
    let root = request.root_folder_path.as_deref();
    let roots = library::root_folders(&api.pool).await?;
    let series_paths: Vec<String> = library::series_paths(&api.pool)
        .await?
        .iter()
        .map(|path| disk::clean_path(path))
        .collect();

    if !blank(path) {
        if let Some((code, message)) = path_failure(path.unwrap_or_default(), &roots, &series_paths)
        {
            failures.add("Path", code, message, text_value(path));
        }
    } else if blank(root) {
        failures.empty("Path", "Path", text_value(path));
    }
    if blank(path) {
        if blank(root) {
            failures.empty("RootFolderPath", "Root Folder Path", text_value(root));
        } else {
            let raw = root.unwrap_or_default();
            let clean = disk::clean_path(raw);
            if !disk::is_valid_path(raw) {
                failures.add(
                    "RootFolderPath",
                    "PathValidator",
                    format!("Invalid Path: '{raw}'"),
                    text_value(root),
                );
            } else if !roots.iter().any(|folder| folder.path == clean) {
                failures.add(
                    "RootFolderPath",
                    "RootFolderExistsValidator",
                    format!("Root folder '{raw}' does not exist"),
                    text_value(root),
                );
            } else if let Some(title) = request
                .title
                .as_deref()
                .filter(|title| !title.trim().is_empty())
            {
                let series_type = request
                    .series_type
                    .as_deref()
                    .and_then(parse_series_type)
                    .unwrap_or(SeriesType::Standard);
                let series = naming_inputs::new_series(
                    title,
                    (request.year > 0).then_some(request.year),
                    series_type,
                    request.tvdb_id.into(),
                    request.tmdb_id.into(),
                );
                let series_folder = naming_inputs::series_folder(&api.pool, &series).await?;
                let root_name = clean.rsplit('/').next().unwrap_or_default();
                if naming::root_folder_is_series_folder(root_name, &series_folder) {
                    failures.add(
                        "RootFolderPath",
                        "SeriesFolderAsRootFolderValidator",
                        format!(
                            "Root folder path '{raw}' contains series folder '{series_folder}'"
                        ),
                        text_value(root),
                    );
                }
            }
        }
    }
    if request.quality_profile_id <= 0 {
        failures.add(
            "QualityProfileId",
            "GreaterThanValidator",
            "'Quality Profile Id' must be greater than '0'.".to_owned(),
            json!(request.quality_profile_id),
        );
    } else if !profiles::quality_profile_exists(&api.pool, request.quality_profile_id).await? {
        failures.add(
            "QualityProfileId",
            "QualityProfileExistsValidator",
            "Quality Profile does not exist".to_owned(),
            json!(request.quality_profile_id),
        );
    }
    if blank(request.season_type.as_deref()) {
        failures.empty(
            "SeasonType",
            "Season Type",
            text_value(request.season_type.as_deref()),
        );
    }
    if blank(request.title.as_deref()) {
        failures.empty("Title", "Title", text_value(request.title.as_deref()));
    }
    // Upstream needs a TVDB id; a TMDB id does as well here (D18).
    if request.tvdb_id <= 0 && request.tmdb_id <= 0 {
        failures.add(
            "TvdbId",
            "GreaterThanValidator",
            "'Tvdb Id' must be greater than '0'.".to_owned(),
            json!(request.tvdb_id),
        );
    }
    for (property, provider, id) in [
        ("TvdbId", ExternalProvider::Tvdb, request.tvdb_id),
        ("TmdbId", ExternalProvider::Tmdb, request.tmdb_id),
    ] {
        if id > 0
            && library::series_by_external_id(&api.pool, provider, &id.to_string())
                .await?
                .is_some()
        {
            failures.add(
                property,
                "SeriesExistsValidator",
                ALREADY_ADDED.to_owned(),
                json!(id),
            );
        }
    }
    if let Some(failure) = editor_common::tags_failure(&api.pool, &request.tags).await? {
        failures.push(failure);
    }
    failures.into_result()
}

/// TMDB's details for the requested series: by TMDB id, else the TVDB id
/// through `/find`.
async fn resolve(tmdb: &TmdbClient, request: &SeriesRequest) -> Result<TvDetails, ApiError> {
    let path = request
        .path
        .as_deref()
        .or(request.root_folder_path.as_deref())
        .unwrap_or_default();
    let not_found = |property: &str, id: i32| {
        ApiError::Validation(vec![ValidationFailure::rule(
            property,
            "SeriesNotFound",
            format!("A series with this ID was not found. Path: {path}"),
            json!(id),
        )])
    };
    let unavailable = |error: TmdbError| {
        tracing::warn!(%error, "TMDB failed while adding a series");
        ApiError::Unavailable(format!("TMDB lookup failed: {error}"))
    };
    let (tmdb_id, property, asked) = if request.tmdb_id > 0 {
        (i64::from(request.tmdb_id), "TmdbId", request.tmdb_id)
    } else {
        let found = match tmdb.find(&request.tvdb_id.to_string(), "tvdb_id").await {
            Ok(found) => found.tv_results,
            Err(TmdbError::NotFound(_)) => Vec::new(),
            Err(error) => return Err(unavailable(error)),
        };
        let first = found
            .first()
            .ok_or_else(|| not_found("TvdbId", request.tvdb_id))?;
        (first.id, "TvdbId", request.tvdb_id)
    };
    match tmdb.tv_details(tmdb_id).await {
        Ok(details) => Ok(details),
        Err(TmdbError::NotFound(_)) => Err(not_found(property, asked)),
        Err(error) => Err(unavailable(error)),
    }
}

/// 204; 404 for an unknown series (upstream fails with a 500 there).
/// `deleteFiles=true` deletes the series folder once the delete is
/// committed, in the background, as upstream's `SeriesDeletedEvent`
/// handler (D49). `addImportListExclusion=true` excludes the series from
/// import lists (D46).
pub async fn delete(
    State(api): State<ApiState>,
    Path(id): Path<i32>,
    RawQuery(raw): RawQuery,
) -> Result<StatusCode, ApiError> {
    let query = Query::parse(raw.as_deref())?;
    let delete_files = query.bool("deleteFiles", false)?;
    let exclude = query.bool("addImportListExclusion", false)?;
    if !delete_series(&api, id, delete_files, exclude).await? {
        return Err(ApiError::NotFound);
    }
    Ok(StatusCode::NO_CONTENT)
}

/// Deletes one series as `DELETE /api/v5/series/{id}` does, also for the
/// series editor; `false` when there is no such series.
///
/// # Errors
/// The database's.
pub(crate) async fn delete_series(
    api: &ApiState,
    id: i32,
    delete_files: bool,
    exclude: bool,
) -> Result<bool, ApiError> {
    // The notice is taken before the series goes, and queued with the
    // delete in one transaction.
    let mut transaction = api.pool.begin().await?;
    let path = library::series_path_for_move(&mut transaction, id)
        .await?
        .map(|(path, _)| path);
    let mut notice = crate::notifications::notice_builder::series_notice(
        &mut transaction,
        denkeeper_notifications::Event::SeriesDelete,
        id,
        &[],
    )
    .await?;
    // Sonarr's `SeriesDeleteMessage.DeletedFiles`.
    notice.deleted_files = delete_files;
    if exclude {
        denkeeper_db::import_lists::exclude_series(&mut transaction, id).await?;
    }
    // Its downloads, removed from the client after (D188).
    crate::downloads::cleanup::queue_deleted_downloads(&mut transaction, "series", id).await?;
    if !library::delete_series(&mut *transaction, id).await? {
        return Ok(false);
    }
    crate::notifications::notice_builder::queue(&mut transaction, &notice).await?;
    transaction.commit().await?;
    tracing::info!(series_id = id, delete_files, "series deleted");
    // Its covers go with it (D67).
    let covers = api.folders.covers().to_path_buf();
    crate::blocking::run("remove series covers", move || {
        crate::media_cover::remove_covers(&covers, id);
    })
    .await;
    if delete_files && let Some(path) = path {
        let pool = api.pool.clone();
        tokio::spawn(async move {
            crate::import::series_folder::delete_series_folder(
                &pool,
                denkeeper_profiles::Library::Series,
                path,
            )
            .await;
        });
    }
    Ok(true)
}
