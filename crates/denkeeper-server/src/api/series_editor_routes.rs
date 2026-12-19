//! `/api/v5/series/editor` (upstream's v5 `SeriesEditorController`; D52):
//! bulk edit and bulk delete of series.

use std::path::Path as FilePath;

use axum::Json;
use axum::body::Bytes;
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use denkeeper_api::{SeriesResource, ValidationFailure, parse_new_item_monitor, parse_series_type};
use denkeeper_db::library::{self, SeriesEdit};
use denkeeper_db::profiles;
use denkeeper_db::sqlx::Connection;
use serde::Deserialize;
use serde_json::json;

use crate::api::api_error::ApiError;
use crate::api::api_state::ApiState;
use crate::api::series_add::delete_series;
use crate::api::series_edit::{queue_move_series, read_body};
use crate::api::series_routes::series_resources;
use crate::disk;
use crate::naming_inputs;

/// Upstream's `SeriesEditorResource`; anything `None` stays as it is.
/// `language` is accepted and ignored: series here have no language of
/// their own.
#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct SeriesEditorRequest {
    series_ids: Vec<i32>,
    monitored: Option<bool>,
    monitor_new_items: Option<String>,
    quality_profile_id: Option<i32>,
    series_type: Option<String>,
    season_folder: Option<bool>,
    root_folder_path: Option<String>,
    tags: Option<Vec<i32>>,
    apply_tags: Option<String>,
    move_files: bool,
    delete_files: bool,
    add_import_list_exclusion: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ApplyTags {
    Add,
    Remove,
    Replace,
}

fn apply_tags(text: Option<&str>) -> Result<ApplyTags, ApiError> {
    match text.map(str::trim) {
        None | Some("") => Ok(ApplyTags::Add),
        Some(text) if text.eq_ignore_ascii_case("add") => Ok(ApplyTags::Add),
        Some(text) if text.eq_ignore_ascii_case("remove") => Ok(ApplyTags::Remove),
        Some(text) if text.eq_ignore_ascii_case("replace") => Ok(ApplyTags::Replace),
        Some(text) => Err(ApiError::BadRequest(format!("Invalid applyTags: {text}"))),
    }
}

/// Upstream's `SeriesEditorValidator` over what the request changes: the
/// root folder (a valid path of a root folder), the quality profile and
/// the tags (which upstream doesn't check; a missing tag would fail the
/// foreign key).
async fn failures(
    api: &ApiState,
    request: &SeriesEditorRequest,
) -> Result<Vec<ValidationFailure>, ApiError> {
    let mut failures = Vec::new();
    if let Some(root) = request
        .root_folder_path
        .as_deref()
        .filter(|root| !root.trim().is_empty())
    {
        if !disk::is_valid_path(root) {
            failures.push(ValidationFailure::rule(
                "RootFolderPath",
                "PathValidator",
                format!("Invalid Path: '{root}'"),
                json!(root),
            ));
        } else {
            let clean = disk::clean_path(root);
            let roots = library::root_folders(&api.pool).await?;
            if !roots.iter().any(|folder| folder.path == clean) {
                failures.push(ValidationFailure::rule(
                    "RootFolderPath",
                    "RootFolderExistsValidator",
                    format!("Root folder '{root}' does not exist"),
                    json!(root),
                ));
            }
        }
    }
    if let Some(profile) = request.quality_profile_id {
        if profile <= 0 {
            failures.push(ValidationFailure::rule(
                "QualityProfileId",
                "GreaterThanValidator",
                "'Quality Profile Id' must be greater than '0'.".to_owned(),
                json!(profile),
            ));
        } else if !profiles::quality_profile_exists(&api.pool, profile).await? {
            failures.push(ValidationFailure::rule(
                "QualityProfileId",
                "QualityProfileExistsValidator",
                "Quality Profile does not exist".to_owned(),
                json!(profile),
            ));
        }
    }
    if let Some(tags) = &request.tags {
        let missing = library::missing_tags(&api.pool, tags).await?;
        if !missing.is_empty() {
            let list: Vec<String> = missing.iter().map(ToString::to_string).collect();
            failures.push(ValidationFailure::rule(
                "Tags",
                "TagExistsValidator",
                format!("Tag {} does not exist", list.join(", ")),
                json!(tags),
            ));
        }
    }
    Ok(failures)
}

/// `PUT`: 200 with the series changed. Everything is checked first, then
/// applied in one transaction. A new root folder moves the series' folder
/// under it: the path only (the folder name kept), or with `moveFiles` a
/// queued `MoveSeries` per series to the folder the naming settings give
/// (upstream queues one `BulkMoveSeries`); a series already being moved
/// keeps its path, as upstream.
pub async fn update(
    State(api): State<ApiState>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Json<Vec<SeriesResource>>, ApiError> {
    let request: SeriesEditorRequest = read_body(&headers, &body, "series editor")?;
    let apply = apply_tags(request.apply_tags.as_deref())?;
    let series_type = match request.series_type.as_deref() {
        None => None,
        Some(text) => Some(
            parse_series_type(text)
                .ok_or_else(|| ApiError::BadRequest(format!("Invalid seriesType: {text}")))?,
        ),
    };
    let monitor_new_items = match request.monitor_new_items.as_deref() {
        None => None,
        Some(text) => Some(
            parse_new_item_monitor(text)
                .ok_or_else(|| ApiError::BadRequest(format!("Invalid monitorNewItems: {text}")))?,
        ),
    };
    let failures = failures(&api, &request).await?;
    if !failures.is_empty() {
        return Err(ApiError::Validation(failures));
    }
    let root = request
        .root_folder_path
        .as_deref()
        .filter(|root| !root.trim().is_empty())
        .map(disk::clean_path);
    let views = library::series_views(&api.pool, Some(&request.series_ids)).await?;
    let mut connection = api.pool.acquire().await?;
    let mut transaction = connection.begin().await?;
    for view in &views {
        let (stored_path, pending) = library::series_path_for_move(&mut transaction, view.id)
            .await?
            .ok_or(ApiError::NotFound)?;
        let mut path = stored_path.clone();
        let mut destination = None;
        if let Some(root) = &root {
            if pending.is_some() {
                tracing::warn!(
                    series_id = view.id,
                    "series is already being moved; path not changed"
                );
            } else if request.move_files {
                let Some(info) = library::series_search_info(&api.pool, view.id).await? else {
                    continue;
                };
                let folder =
                    naming_inputs::series_folder(&api.pool, &naming_inputs::naming_series(&info))
                        .await?;
                destination = Some(disk::clean_path(
                    &FilePath::new(root).join(folder).to_string_lossy(),
                ));
            } else {
                let folder = FilePath::new(&stored_path)
                    .file_name()
                    .map(|name| name.to_string_lossy().into_owned())
                    .unwrap_or_default();
                path = disk::clean_path(&FilePath::new(root).join(folder).to_string_lossy());
            }
        }
        library::update_series(
            &mut transaction,
            view.id,
            &SeriesEdit {
                path,
                quality_profile_id: request
                    .quality_profile_id
                    .unwrap_or(view.quality_profile_id),
                season_folder: request.season_folder.unwrap_or(view.season_folder),
                monitored: request.monitored.unwrap_or(view.monitored),
                monitor_new_items: monitor_new_items
                    .map_or_else(|| view.monitor_new_items.clone(), str::to_owned),
                series_type: series_type.unwrap_or(view.series_type),
            },
        )
        .await?;
        if let Some(tags) = &request.tags {
            let mut new: Vec<i32> = match apply {
                ApplyTags::Add => view.tags.iter().chain(tags).copied().collect(),
                ApplyTags::Remove => view
                    .tags
                    .iter()
                    .copied()
                    .filter(|tag| !tags.contains(tag))
                    .collect(),
                ApplyTags::Replace => tags.clone(),
            };
            new.sort_unstable();
            new.dedup();
            library::set_series_tags(&mut transaction, view.id, &new).await?;
        }
        if let Some(destination) = destination
            && destination != disk::clean_path(&stored_path)
        {
            queue_move_series(&api, &mut transaction, view.id, &stored_path, &destination).await?;
        }
    }
    transaction.commit().await?;
    drop(connection);
    let ids: Vec<i32> = views.iter().map(|view| view.id).collect();
    tracing::info!(count = ids.len(), "series edited in bulk");
    // Upstream's bulk `UpdateSeries` applies the auto tagging rules (D122).
    crate::auto_tagging::apply::apply_auto_tags(&api.pool, &ids).await?;
    Ok(Json(series_resources(&api.pool, Some(&ids)).await?))
}

/// `DELETE`: 204; each series as `DELETE /api/v5/series/{id}` with the
/// request's `deleteFiles` and `addImportListExclusion`; unknown ids are
/// skipped.
pub async fn delete(
    State(api): State<ApiState>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<StatusCode, ApiError> {
    let request: SeriesEditorRequest = read_body(&headers, &body, "series editor")?;
    for id in &request.series_ids {
        delete_series(
            &api,
            *id,
            request.delete_files,
            request.add_import_list_exclusion,
        )
        .await?;
    }
    Ok(StatusCode::NO_CONTENT)
}
