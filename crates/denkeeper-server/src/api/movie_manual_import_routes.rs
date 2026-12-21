//! Radarr's `/api/v3/manualimport` (its `ManualImportController`; D151):
//! listing a folder's, a download's or a movie's files with their import
//! decisions, and judging items again with what the user chose. Importing
//! them is the `ManualImport` command's.

use std::collections::HashMap;
use std::path::Path;

use axum::Json;
use axum::body::Bytes;
use axum::extract::{RawQuery, State};
use axum::http::HeaderMap;
use denkeeper_api::{
    MovieImportRejectionResource, MovieManualImportReprocessResource, MovieManualImportResource,
    MovieResource,
};
use denkeeper_db::downloads;
use denkeeper_db::movies;
use denkeeper_parser::movie_language::MovieLanguage;
use denkeeper_parser::movie_quality::MovieQuality;
use denkeeper_parser::movie_quality_parser::MovieQualityModel;
use denkeeper_profiles::movie_profiles::movie_default_definitions;
use serde_json::{Value, json};

use crate::api::api_error::ApiError;
use crate::api::api_state::ApiState;
use crate::api::movie_history_routes::languages_json;
use crate::api::movie_release_routes::{overridden_quality, quality_json};
use crate::api::query::Query;
use crate::api::series_edit::read_body;
use crate::import::movie_manual_import::{MovieManualImport, MovieManualItem, Reprocess};
use crate::upstream_hash::hash_int31;

/// The files to choose from: a movie's (`movieId` without `downloadId`),
/// a download's (`downloadId`), or a folder's. 404 for a movie that
/// doesn't exist, as Radarr's `GetMovie` throws.
pub async fn list(
    State(api): State<ApiState>,
    RawQuery(raw): RawQuery,
) -> Result<Json<Vec<MovieManualImportResource>>, ApiError> {
    let query = Query::parse(raw.as_deref())?;
    let movie_id = query.int("movieId")?;
    let filter_existing = query.bool("filterExistingFiles", true)?;
    let download_id = query
        .text("downloadId")
        .filter(|id| !id.trim().is_empty())
        .map(str::to_owned);
    let mut manual = MovieManualImport::load(&api.pool).await?;
    let items = match (movie_id, &download_id) {
        (Some(movie_id), None) => manual
            .list_movie(movie_id)
            .await?
            .ok_or(ApiError::NotFound)?,
        (_, Some(download_id)) => {
            match downloads::tracked_download_by_download_id(
                &api.pool,
                denkeeper_profiles::Library::Movies,
                download_id,
            )
            .await?
            {
                Some(tracked) if !tracked.view.output_path.is_empty() => {
                    let path = tracked.view.output_path.clone();
                    manual
                        .list_path(Path::new(&path), Some(&tracked), movie_id, filter_existing)
                        .await?
                }
                _ => Vec::new(),
            }
        }
        (None, None) => match query
            .text("folder")
            .filter(|folder| !folder.trim().is_empty())
        {
            Some(folder) => {
                manual
                    .list_path(Path::new(folder), None, None, filter_existing)
                    .await?
            }
            None => Vec::new(),
        },
    };
    let movies = movie_resources(&api, items.iter().filter_map(|item| item.movie_id)).await?;
    Ok(Json(
        items
            .into_iter()
            .map(|item| {
                let mut resource = resource_of(item, &movies);
                resource.quality_weight = quality_weight(&resource.quality);
                resource
            })
            .collect(),
    ))
}

/// Each item judged again; 400 for none, 404 for a movie that doesn't
/// exist. A quality, languages or group the user left unknown take what
/// was read.
pub async fn reprocess(
    State(api): State<ApiState>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Json<Vec<MovieManualImportReprocessResource>>, ApiError> {
    let mut requests: Vec<MovieManualImportReprocessResource> =
        read_body(&headers, &body, "items")?;
    if requests.is_empty() {
        return Err(ApiError::BadRequest("items must be provided".to_owned()));
    }
    let mut manual = MovieManualImport::load(&api.pool).await?;
    let mut items = Vec::with_capacity(requests.len());
    for request in &requests {
        let path = request.path.clone().unwrap_or_default();
        if path.trim().is_empty() {
            return Err(ApiError::BadRequest("path must be provided".to_owned()));
        }
        let reprocess = Reprocess {
            path,
            movie_id: request.movie_id,
            quality: request.quality.as_ref().map(|given| {
                let mut quality = MovieQualityModel::default();
                overridden_quality(&mut quality, given);
                quality
            }),
            languages: request.languages.as_ref().map(|languages| {
                languages
                    .iter()
                    .filter_map(|language| language.get("id")?.as_i64())
                    .filter_map(|id| i32::try_from(id).ok())
                    .collect()
            }),
            release_group: request.release_group.clone(),
            download_id: request.download_id.clone(),
            indexer_flags: request.indexer_flags,
        };
        let item = manual
            .reprocess(&reprocess)
            .await?
            .ok_or(ApiError::NotFound)?;
        items.push(item);
    }
    let movies = movie_resources(&api, items.iter().filter_map(|item| item.movie_id)).await?;
    for (request, item) in requests.iter_mut().zip(items) {
        request.movie = item.movie_id.and_then(|id| movies.get(&id).cloned());
        request.indexer_flags = item.indexer_flags;
        request.rejections = rejections(&item.rejections);
        request.custom_formats = formats(&item.custom_formats);
        request.custom_format_score = item.custom_format_score;
        let unknown_languages = request.languages.as_ref().is_none_or(|languages| {
            languages.len() <= 1
                && languages.first().is_none_or(|language| {
                    language["id"].as_i64() == Some(i64::from(MovieLanguage::UNKNOWN.id))
                })
        });
        if unknown_languages && !item.languages.is_empty() {
            request.languages = Some(languages_json(&item.languages));
        }
        let unknown_quality = request.quality.as_ref().is_none_or(|quality| {
            quality["quality"]["id"].as_i64() == Some(i64::from(MovieQuality::UNKNOWN.id))
        });
        if unknown_quality {
            request.quality = Some(quality_json(&item.quality));
        }
        if request
            .release_group
            .as_deref()
            .is_none_or(|group| group.trim().is_empty())
        {
            request.release_group = item.release_group;
        }
    }
    Ok(Json(requests))
}

/// The movies' resources by id.
async fn movie_resources(
    api: &ApiState,
    ids: impl Iterator<Item = i32>,
) -> Result<HashMap<i32, MovieResource>, ApiError> {
    let mut ids: Vec<i32> = ids.collect();
    ids.sort_unstable();
    ids.dedup();
    if ids.is_empty() {
        return Ok(HashMap::new());
    }
    let rows: Vec<_> = movies::movies(&api.pool)
        .await?
        .into_iter()
        .filter(|row| ids.contains(&row.id))
        .collect();
    Ok(crate::api::movie_routes::resources(api, &rows)
        .await?
        .into_iter()
        .map(|resource| (resource.id, resource))
        .collect())
}

/// Radarr's `AddQualityWeight`: the default definition's weight, plus ten
/// per `REAL` and the revision's version.
fn quality_weight(quality: &Value) -> i32 {
    let id = quality["quality"]["id"].as_i64().unwrap_or(0);
    let weight = movie_default_definitions()
        .iter()
        .find(|definition| i64::from(definition.quality.id) == id)
        .map_or(0, |definition| definition.weight);
    let revision = |field: &str| {
        quality["revision"][field]
            .as_i64()
            .and_then(|number| i32::try_from(number).ok())
            .unwrap_or(0)
    };
    weight + revision("real") * 10 + revision("version")
}

fn rejections(messages: &[String]) -> Vec<MovieImportRejectionResource> {
    messages
        .iter()
        .map(|reason| MovieImportRejectionResource {
            reason: reason.clone(),
            kind: "permanent",
        })
        .collect()
}

fn formats(formats: &[(i32, String)]) -> Vec<Value> {
    formats
        .iter()
        .map(|(id, name)| json!({ "id": id, "name": name }))
        .collect()
}

fn resource_of(
    item: MovieManualItem,
    movies: &HashMap<i32, MovieResource>,
) -> MovieManualImportResource {
    let path = item.path.to_string_lossy().into_owned();
    let name = item
        .path
        .file_stem()
        .map(|stem| stem.to_string_lossy().into_owned())
        .unwrap_or_default();
    MovieManualImportResource {
        id: hash_int31(&path),
        name,
        relative_path: item.relative_path,
        folder_name: item.folder_name,
        size: item.size,
        movie: item.movie_id.and_then(|id| movies.get(&id).cloned()),
        movie_file_id: item.movie_file_id,
        release_group: item.release_group,
        quality: quality_json(&item.quality),
        languages: languages_json(&item.languages),
        quality_weight: 0,
        download_id: item.download_id,
        custom_formats: formats(&item.custom_formats),
        custom_format_score: item.custom_format_score,
        indexer_flags: item.indexer_flags,
        rejections: rejections(&item.rejections),
        path,
    }
}
