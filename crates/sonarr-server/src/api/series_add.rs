//! `POST /api/v5/series` and `DELETE /api/v5/series/{id}` (upstream's
//! `SeriesController.AddSeries`/`DeleteSeries`, `AddSeriesService`,
//! `AddSeriesValidator`; D18).
//!
//! Adding writes the series, its first metadata and the user's choices, and
//! queues its refresh, in one transaction. The refresh applies the choices
//! once the episodes exist (`library::apply_pending_add`).

use axum::Json;
use axum::body::Bytes;
use axum::extract::{Path, RawQuery, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use serde_json::{Value, json};
use sonarr_api::{
    SeriesRequest, ValidationFailure, parse_monitor, parse_new_item_monitor, parse_series_type,
};
use sonarr_db::commands::{self, Priority, Trigger};
use sonarr_db::library::{
    self, ExternalProvider, MetadataProvider, MonitorType, NewSeries, PendingAdd, SeasonChoice,
    SeriesChoices, SeriesType,
};
use sonarr_db::profiles;
use sonarr_metadata::tmdb::models::TvDetails;
use sonarr_metadata::tmdb::{TmdbClient, TmdbError};

use crate::api::api_error::ApiError;
use crate::api::api_state::ApiState;
use crate::api::command_routes::is_json;
use crate::api::query::Query;
use crate::api::series_routes::series_resources;
use crate::disk;
use crate::naming;
use crate::naming_inputs;

const ALREADY_ADDED: &str = "This series has already been added";

/// Validation failures gathered across properties, first failure per
/// property, as FluentValidation with `CascadeMode.Stop` reports them.
#[derive(Default)]
pub(crate) struct Failures(Vec<ValidationFailure>);

impl Failures {
    pub(crate) fn add(&mut self, property: &str, code: &str, message: String, attempted: Value) {
        if !self
            .0
            .iter()
            .any(|failure| failure.property_name == property)
        {
            self.0
                .push(ValidationFailure::rule(property, code, message, attempted));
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

/// 201 with the new series; 400 with `ValidationFailure`s; 503 without TMDB.
pub async fn create(
    State(api): State<ApiState>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, ApiError> {
    if !is_json(&headers) {
        return Err(ApiError::UnsupportedMediaType);
    }
    let body = serde_json::from_slice::<Value>(&body)
        .map_err(|error| ApiError::BadRequest(format!("Invalid JSON: {error}")))?;
    let request: SeriesRequest = sonarr_api::case_insensitive::from_value(body)
        .map_err(|error| ApiError::BadRequest(format!("Invalid series: {error}")))?;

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
        None => (MonitorType::Skip, sonarr_api::AddOptionsRequest::default()),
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

    validate_request(&api, &request).await?;
    let Some(tmdb) = &api.tmdb else {
        return Err(ApiError::Unavailable(
            "Adding a series needs TMDB: set [metadata] tmdb_api_key or SONARR_RS_TMDB_API_KEY"
                .to_owned(),
        ));
    };
    let details = resolve(tmdb, &request).await?;
    let tmdb_id = details.id.to_string();
    if library::series_by_external_id(&api.pool, ExternalProvider::Tmdb, &tmdb_id)
        .await?
        .is_some()
    {
        let mut failures = Failures::default();
        failures.add(
            "TmdbId",
            "SeriesExistsValidator",
            ALREADY_ADDED.to_owned(),
            json!(details.id),
        );
        failures.into_result()?;
    }

    let metadata = sonarr_metadata::metadata_from_details(&details);
    let path = match request
        .path
        .as_deref()
        .filter(|path| !path.trim().is_empty())
    {
        Some(path) => disk::clean_path(path),
        None => {
            let root = disk::clean_path(request.root_folder_path.as_deref().unwrap_or_default());
            let series = naming_inputs::new_series(
                &metadata.title,
                metadata.year,
                series_type,
                request.tvdb_id.into(),
                details.id,
            );
            let folder = naming_inputs::series_folder(&api.pool, &series).await?;
            if root == "/" {
                format!("/{folder}")
            } else {
                format!("{root}/{folder}")
            }
        }
    };
    validate_final_path(&api, &path).await?;

    let mut transaction = api.pool.begin().await?;
    let series_id = library::insert_series(
        &mut transaction,
        &NewSeries {
            title: metadata.title.clone(),
            sort_title: metadata.sort_title.clone(),
            clean_title: metadata.clean_title.clone(),
            title_slug: sonarr_metadata::title_slug(&metadata.title),
            path: path.clone(),
            metadata_provider: MetadataProvider::Tmdb,
            series_type,
            quality_profile_id: request.quality_profile_id,
            // Upstream: monitoring "none" leaves the series unmonitored.
            monitored: request.monitored && monitor != MonitorType::None,
            season_folder: request.season_folder,
        },
    )
    .await?;
    match library::set_series_external_id(
        &mut transaction,
        series_id,
        ExternalProvider::Tmdb,
        &tmdb_id,
    )
    .await
    {
        Ok(()) => {}
        // Another add of the same series won the race.
        Err(error)
            if error
                .as_database_error()
                .is_some_and(|db| db.is_unique_violation()) =>
        {
            let mut failures = Failures::default();
            failures.add(
                "TmdbId",
                "SeriesExistsValidator",
                ALREADY_ADDED.to_owned(),
                json!(details.id),
            );
            failures.into_result()?;
        }
        Err(error) => return Err(error.into()),
    }
    library::update_series_metadata(&mut transaction, series_id, &metadata).await?;
    library::set_series_choices(
        &mut transaction,
        series_id,
        &SeriesChoices {
            monitor_new_items: monitor_new_items.to_owned(),
            use_scene_numbering: request.use_scene_numbering,
            tags: request.tags.clone(),
        },
    )
    .await?;
    library::set_pending_add(
        &mut transaction,
        series_id,
        &PendingAdd {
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
    )
    .await?;
    // Upstream's SeriesAddedHandler: refresh the new series.
    let refresh = api
        .registry
        .new_command(
            "RefreshSeries",
            json!({"seriesIds": [series_id], "isNewSeries": true}),
            Priority::Normal,
            Trigger::Unspecified,
        )
        .map_err(|unknown| ApiError::BadRequest(format!("Unknown command: {}", unknown.0)))?;
    commands::push_in(&mut transaction, &refresh).await?;
    transaction.commit().await?;
    tracing::info!(series_id, title = %metadata.title, %path, "series added");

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
    let missing = library::missing_tags(&api.pool, &request.tags).await?;
    if !missing.is_empty() {
        let list: Vec<String> = missing.iter().map(ToString::to_string).collect();
        failures.add(
            "Tags",
            "TagExistsValidator",
            format!("Tag {} does not exist", list.join(", ")),
            json!(request.tags),
        );
    }
    failures.into_result()
}

/// Upstream's path rules for a series path, first failure only.
pub(crate) fn path_failure(
    raw: &str,
    roots: &[library::RootFolder],
    series_paths: &[String],
) -> Option<(&'static str, String)> {
    if !disk::is_valid_path(raw) {
        return Some(("PathValidator", format!("Invalid Path: '{raw}'")));
    }
    let path = disk::clean_path(raw);
    if roots.iter().any(|folder| folder.path == path) {
        return Some((
            "RootFolderValidator",
            format!("Path '{path}' is already configured as a root folder"),
        ));
    }
    if series_paths.contains(&path) {
        return Some((
            "SeriesPathValidator",
            format!("Path '{path}' is already configured for another series"),
        ));
    }
    if series_paths
        .iter()
        .any(|existing| disk::is_parent_path(&path, existing))
    {
        return Some((
            "SeriesAncestorValidator",
            format!("Path '{path}' is an ancestor of an existing series"),
        ));
    }
    if let Some((relation, folder)) = disk::system_folder(&path) {
        return Some((
            "SystemFolderValidator",
            format!("Path '{path}' is {relation} system folder {folder}"),
        ));
    }
    None
}

/// Upstream's `AddSeriesValidator`, on the path the series will get.
async fn validate_final_path(api: &ApiState, path: &str) -> Result<(), ApiError> {
    let roots = library::root_folders(&api.pool).await?;
    let series_paths: Vec<String> = library::series_paths(&api.pool)
        .await?
        .iter()
        .map(|path| disk::clean_path(path))
        .collect();
    let mut failures = Failures::default();
    if let Some((code, message)) = path_failure(path, &roots, &series_paths) {
        failures.add("Path", code, message, Value::String(path.to_owned()));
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
/// `deleteFiles=true` is refused until the disk layer can delete files, rather
/// than ignored. `addImportListExclusion=true` excludes the series from
/// import lists (D46).
pub async fn delete(
    State(api): State<ApiState>,
    Path(id): Path<i32>,
    RawQuery(raw): RawQuery,
) -> Result<StatusCode, ApiError> {
    let query = Query::parse(raw.as_deref())?;
    if query
        .text("deleteFiles")
        .is_some_and(|text| text.trim().eq_ignore_ascii_case("true"))
    {
        return Err(ApiError::BadRequest(
            "Deleting series files isn't supported yet: delete without deleteFiles and remove the folder yourself"
                .to_owned(),
        ));
    }
    let exclude = query.bool("addImportListExclusion", false)?;
    // The notice is taken before the series goes, and queued with the
    // delete in one transaction.
    let mut transaction = api.pool.begin().await?;
    let notice = crate::notifications::notice_builder::series_notice(
        &mut transaction,
        sonarr_notifications::Event::SeriesDelete,
        id,
        &[],
    )
    .await?;
    if exclude {
        sonarr_db::import_lists::exclude_series(&mut transaction, id).await?;
    }
    if !library::delete_series_in(&mut transaction, id).await? {
        return Err(ApiError::NotFound);
    }
    crate::notifications::notice_builder::queue(&mut transaction, &notice).await?;
    transaction.commit().await?;
    tracing::info!(series_id = id, "series deleted");
    Ok(StatusCode::NO_CONTENT)
}
