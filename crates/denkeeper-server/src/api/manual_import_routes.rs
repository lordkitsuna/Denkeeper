//! `/api/v5/manualimport` (upstream's v5 `ManualImportController`; D62):
//! listing a folder's, a download's or a series' files with their import
//! decisions, and judging items again with what the user chose. Importing
//! them is the `ManualImport` command's.

use std::collections::HashMap;
use std::path::Path;

use axum::Json;
use axum::body::Bytes;
use axum::extract::{RawQuery, State};
use axum::http::HeaderMap;
use denkeeper_api::{
    EpisodeResource, ImportRejectionResource, ManualImportReprocessRequest, ManualImportResource,
    SeriesResource,
};
use denkeeper_db::downloads;
use denkeeper_db::library::{self, EpisodeFilter};
use denkeeper_parser::language::Language;
use denkeeper_profiles::quality_definition::default_definitions;
use serde_json::{Value, json};

use crate::api::api_error::ApiError;
use crate::api::api_state::ApiState;
use crate::api::body::read_body;
use crate::api::query::Query;
use crate::api::series_routes::series_resources;
use crate::import::import_decision::rejection_reason;
use crate::import::manual_import::{ManualImport, ManualItem, Reprocess, release_type_static};
use crate::search::profile_specs::file_quality;
use crate::upstream_hash::hash_int31;

/// The files to choose from: a series' (`seriesId` alone), each
/// download's (`downloadIds`), or a folder's.
pub async fn list(
    State(api): State<ApiState>,
    RawQuery(raw): RawQuery,
) -> Result<Json<Vec<ManualImportResource>>, ApiError> {
    let query = Query::parse(raw.as_deref())?;
    let series_id = query.int("seriesId")?;
    let season_number = query.int("seasonNumber")?;
    let filter_existing = query.bool("filterExistingFiles", true)?;
    let mut download_ids: Vec<&str> = query.texts("downloadIds");
    download_ids.dedup();
    let mut manual = ManualImport::load(&api.pool).await?;
    let items = if let (Some(series_id), true) = (series_id, download_ids.is_empty()) {
        manual.list_series(series_id, season_number).await?
    } else if !download_ids.is_empty() {
        let mut items = Vec::new();
        let mut seen = Vec::new();
        for download_id in download_ids {
            if seen.contains(&download_id) {
                continue;
            }
            seen.push(download_id);
            let Some(tracked) = downloads::tracked_download_by_download_id(
                &api.pool,
                denkeeper_profiles::Library::Series,
                download_id,
            )
            .await?
            else {
                continue;
            };
            let path = tracked.view.output_path.clone();
            if path.is_empty() {
                continue;
            }
            items.extend(
                manual
                    .list_path(Path::new(&path), Some(&tracked), series_id, filter_existing)
                    .await?,
            );
        }
        items
    } else {
        match query
            .text("folder")
            .filter(|folder| !folder.trim().is_empty())
        {
            Some(folder) => {
                manual
                    .list_path(Path::new(folder), None, series_id, filter_existing)
                    .await?
            }
            None => Vec::new(),
        }
    };
    let mut resources = resources(&api, items).await?;
    for resource in &mut resources {
        resource.quality_weight = quality_weight(&resource.quality);
    }
    Ok(Json(resources))
}

/// Each item judged again; 400 for none.
pub async fn reprocess(
    State(api): State<ApiState>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Json<Vec<ManualImportResource>>, ApiError> {
    let requests: Vec<ManualImportReprocessRequest> = read_body(&headers, &body, "items")?;
    if requests.is_empty() {
        return Err(ApiError::BadRequest("items must be provided".to_owned()));
    }
    let mut manual = ManualImport::load(&api.pool).await?;
    let mut items = Vec::with_capacity(requests.len());
    for request in requests {
        let path = request.path.clone().unwrap_or_default();
        if path.trim().is_empty() {
            return Err(ApiError::BadRequest("path must be provided".to_owned()));
        }
        let reprocess = Reprocess {
            path,
            relative_path: request.relative_path,
            series_id: request.series_id,
            season_number: request.season_number,
            episode_ids: request.episode_ids.unwrap_or_default(),
            quality: request.quality.as_ref().and_then(file_quality),
            languages: request.languages.map(|languages| {
                languages
                    .iter()
                    .filter_map(|language| language.get("id")?.as_i64())
                    .filter_map(|id| Language::by_id(i32::try_from(id).ok()?))
                    .collect()
            }),
            release_group: request.release_group,
            download_id: request.download_id,
            indexer_flags: request.indexer_flags,
            release_type: release_type_static(request.release_type.as_deref().unwrap_or("")),
            version_id: request.version_id.filter(|id| *id > 0),
        };
        // Upstream's `GetSeries` throws for a series that doesn't exist.
        let item = manual
            .reprocess(&reprocess)
            .await?
            .ok_or(ApiError::NotFound)?;
        items.push(item);
    }
    Ok(Json(resources(&api, items).await?))
}

/// Upstream's `AddQualityWeight`: the default definition's weight, plus
/// ten per `REAL` and the revision's version.
fn quality_weight(quality: &Value) -> i32 {
    let Some(model) = file_quality(quality) else {
        return 0;
    };
    let weight = default_definitions()
        .iter()
        .find(|definition| definition.quality == model.quality)
        .map_or(0, |definition| definition.weight);
    weight + model.revision.real * 10 + model.revision.version
}

/// The items with their series, episodes and formats.
async fn resources(
    api: &ApiState,
    items: Vec<ManualItem>,
) -> Result<Vec<ManualImportResource>, ApiError> {
    let mut series_ids: Vec<i32> = items.iter().filter_map(|item| item.series_id).collect();
    series_ids.sort_unstable();
    series_ids.dedup();
    let series: HashMap<i32, SeriesResource> = if series_ids.is_empty() {
        HashMap::new()
    } else {
        series_resources(&api.pool, Some(&series_ids))
            .await?
            .into_iter()
            .map(|resource| (resource.id, resource))
            .collect()
    };
    let mut episode_ids: Vec<i32> = items
        .iter()
        .flat_map(|item| item.episode_ids.iter().copied())
        .collect();
    episode_ids.sort_unstable();
    episode_ids.dedup();
    let episodes: HashMap<i32, EpisodeResource> = if episode_ids.is_empty() {
        HashMap::new()
    } else {
        let filter = EpisodeFilter {
            episode_ids: Some(episode_ids),
            ..EpisodeFilter::default()
        };
        library::episode_views(&api.pool, &filter)
            .await?
            .iter()
            .map(|view| (view.id, EpisodeResource::from_view(view)))
            .collect()
    };
    Ok(items
        .into_iter()
        .map(|item| resource_of(item, &series, &episodes))
        .collect())
}

fn resource_of(
    item: ManualItem,
    series: &HashMap<i32, SeriesResource>,
    episodes: &HashMap<i32, EpisodeResource>,
) -> ManualImportResource {
    let path = item.path.to_string_lossy().into_owned();
    let name = item
        .path
        .file_stem()
        .map(|stem| stem.to_string_lossy().into_owned())
        .unwrap_or_default();
    ManualImportResource {
        id: hash_int31(&path),
        name,
        relative_path: item.relative_path,
        folder_name: item.folder_name,
        size: item.size,
        series: item.series_id.and_then(|id| series.get(&id).cloned()),
        season_number: item.season_number,
        episodes: item
            .episode_ids
            .iter()
            .filter_map(|id| episodes.get(id).cloned())
            .collect(),
        episode_file_id: item.episode_file_id,
        release_group: item.release_group,
        quality: json!(item.quality),
        languages: json!(item.languages),
        quality_weight: 0,
        download_id: item.download_id,
        custom_formats: item
            .custom_formats
            .iter()
            .map(|(id, name)| json!({ "id": id, "name": name }))
            .collect(),
        custom_format_score: item.custom_format_score,
        indexer_flags: item.indexer_flags,
        release_type: item.release_type,
        rejections: item
            .rejections
            .into_iter()
            .map(|message| {
                let (reason, temporary) = rejection_reason(&message);
                ImportRejectionResource {
                    reason,
                    message,
                    kind: if temporary { "temporary" } else { "permanent" },
                }
            })
            .collect(),
        path,
    }
}
