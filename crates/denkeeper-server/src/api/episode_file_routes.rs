//! `/api/v5/episodefile` (upstream's v5 `EpisodeFileController`; D50): list,
//! get, edit and delete episode files, one or in bulk. Deleting a file
//! removes it from disk (upstream's `MediaFileDeletionService
//! .DeleteEpisodeFile`) with `episodeFileDeleted` history and the
//! `EpisodeFileDelete` connection event.

use std::collections::HashMap;
use std::collections::hash_map::Entry;
use std::path::Path as FilePath;

use axum::Json;
use axum::body::Bytes;
use axum::extract::{Path, RawQuery, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use denkeeper_api::{
    EpisodeFileListResource, EpisodeFileRequest, EpisodeFileResource, ValidationFailure,
};
use denkeeper_db::history::{HistoryEventType, NewHistory};
use denkeeper_db::library::{self, EpisodeFileEdit, EpisodeFileRow, SeriesView, StoredFile};
use denkeeper_db::profiles;
use denkeeper_db::sqlx::{Connection, PgPool};
use denkeeper_notifications::Event;
use denkeeper_parser::language::Language;
use denkeeper_parser::title_parser::is_scene_title;
use denkeeper_profiles::QualityProfile;
use denkeeper_profiles::custom_format::CustomFormat;
use serde_json::{Map, Value, json};

use crate::api::api_error::ApiError;
use crate::api::api_state::ApiState;
use crate::api::body::read_body;
use crate::api::query::Query;
use crate::import::episode_version_files::root_folder_problem;
use crate::notifications::notice_builder;
use crate::search::languages::original_language;
use crate::search::profile_specs::file_quality;
use crate::search::series_judge::file_formats;

/// What a series brings to its files' resources.
struct SeriesContext {
    view: SeriesView,
    profile: Option<QualityProfile>,
    original: Language,
}

/// Builds resources for files of several series, loading each series once.
struct Resources {
    formats: Vec<CustomFormat>,
    series: HashMap<i32, Option<SeriesContext>>,
}

impl Resources {
    async fn load(pool: &PgPool) -> Result<Self, ApiError> {
        Ok(Self {
            formats: profiles::custom_formats(pool).await?,
            series: HashMap::new(),
        })
    }

    async fn of(
        &mut self,
        pool: &PgPool,
        row: &EpisodeFileRow,
    ) -> Result<EpisodeFileResource, ApiError> {
        if let Entry::Vacant(slot) = self.series.entry(row.series_id) {
            let context = match library::series_views(pool, Some(&[row.series_id]))
                .await?
                .into_iter()
                .next()
            {
                Some(view) => Some(SeriesContext {
                    profile: profiles::quality_profile(pool, view.quality_profile_id).await?,
                    original: original_language(view.original_language.as_deref()),
                    view,
                }),
                None => None,
            };
            slot.insert(context);
        }
        let context = self.series.get(&row.series_id).and_then(Option::as_ref);
        let quality = file_quality(&row.quality);
        let (custom_formats, custom_format_score, cutoff_not_met) = match context
            .and_then(|context| context.profile.as_ref().map(|profile| (context, profile)))
        {
            Some((context, profile)) => {
                let (matched, score) = file_formats(
                    profile,
                    &self.formats,
                    &row.as_quality(),
                    quality.as_ref(),
                    context.original,
                );
                let below = quality
                    .as_ref()
                    .is_some_and(|quality| profile.quality_cutoff_not_met(quality, None));
                (
                    matched
                        .into_iter()
                        .map(|(id, name)| json!({"id": id, "name": name}))
                        .collect(),
                    score,
                    below,
                )
            }
            None => (Vec::new(), 0, false),
        };
        let series_path = context
            .map(|context| context.view.path.clone())
            .unwrap_or_default();
        Ok(EpisodeFileResource {
            id: row.id,
            series_id: row.series_id,
            season_number: row.season_number,
            relative_path: row.relative_path.clone(),
            path: FilePath::new(&series_path)
                .join(&row.relative_path)
                .to_string_lossy()
                .into_owned(),
            size: row.size,
            date_added: row.date_added,
            scene_name: row.scene_name.clone(),
            release_group: row.release_group.clone(),
            languages: row.languages.clone(),
            quality: row.quality.clone(),
            custom_formats,
            custom_format_score,
            indexer_flags: row.indexer_flags,
            release_type: row.release_type.clone(),
            media_info: None,
            quality_cutoff_not_met: cutoff_not_met,
        })
    }

    async fn all(
        &mut self,
        pool: &PgPool,
        rows: &[EpisodeFileRow],
    ) -> Result<Vec<EpisodeFileResource>, ApiError> {
        let mut resources = Vec::with_capacity(rows.len());
        for row in rows {
            resources.push(self.of(pool, row).await?);
        }
        Ok(resources)
    }
}

/// `seriesId` or `episodeFileIds` (400 when neither); an unknown series
/// answers 404, as upstream's `GetSeries` throwing.
pub async fn list(
    State(api): State<ApiState>,
    RawQuery(raw): RawQuery,
) -> Result<Json<Vec<EpisodeFileResource>>, ApiError> {
    let query = Query::parse(raw.as_deref())?;
    let series_id = query.int("seriesId")?;
    let ids = query.ints("episodeFileIds")?;
    let rows = match series_id {
        Some(id) => {
            if library::series_views(&api.pool, Some(&[id]))
                .await?
                .is_empty()
            {
                return Err(ApiError::NotFound);
            }
            library::episode_file_rows(&api.pool, Some(id), None).await?
        }
        None if !ids.is_empty() => library::episode_file_rows(&api.pool, None, Some(&ids)).await?,
        None => {
            return Err(ApiError::BadRequest(
                "seriesId or episodeFileIds must be provided".to_owned(),
            ));
        }
    };
    let mut resources = Resources::load(&api.pool).await?;
    Ok(Json(resources.all(&api.pool, &rows).await?))
}

async fn one(pool: &PgPool, id: i32) -> Result<EpisodeFileRow, ApiError> {
    library::episode_file_rows(pool, None, Some(&[id]))
        .await?
        .into_iter()
        .next()
        .ok_or(ApiError::NotFound)
}

pub async fn get(
    State(api): State<ApiState>,
    Path(id): Path<i32>,
) -> Result<Json<EpisodeFileResource>, ApiError> {
    let row = one(&api.pool, id).await?;
    let mut resources = Resources::load(&api.pool).await?;
    Ok(Json(resources.of(&api.pool, &row).await?))
}

/// Upstream's `ReleaseType` names.
const RELEASE_TYPES: [&str; 5] = [
    "unknown",
    "singleEpisode",
    "multiEpisode",
    "seasonPack",
    "multiSeasonPack",
];

/// A sent `QualityModel` (`{quality: {id}, revision}`) as stored: the
/// known quality's whole model. Anything else (an unknown id, a bare
/// `Quality`) is refused rather than stored unreadable: upstream's
/// `Quality.FindById` throws for an unknown id, and a stored quality that
/// maps to none reads as no file to the judges.
fn quality_of(sent: &Value) -> Result<Value, ApiError> {
    match file_quality(sent).filter(|_| sent["quality"].is_object()) {
        Some(model) => Ok(json!(model)),
        None => Err(ApiError::Validation(vec![ValidationFailure::rule(
            "Quality",
            "PredicateValidator",
            "'Quality' must be a known quality.".to_owned(),
            sent.clone(),
        )])),
    }
}

/// Sent languages (`[{id, name}]`) as stored, nulls and upstream's
/// `Language.Original` left out; an unknown id is refused, as upstream's
/// `Language.FindById` would.
fn languages_of(sent: &[Value]) -> Result<Value, ApiError> {
    let mut languages = Vec::with_capacity(sent.len());
    for value in sent.iter().filter(|value| !value.is_null()) {
        let language = value["id"]
            .as_i64()
            .and_then(|id| i32::try_from(id).ok())
            .and_then(Language::by_id)
            .ok_or_else(|| {
                ApiError::Validation(vec![ValidationFailure::rule(
                    "Languages",
                    "PredicateValidator",
                    "'Languages' must be known languages.".to_owned(),
                    value.clone(),
                )])
            })?;
        if language != Language::ORIGINAL {
            languages.push(json!(language));
        }
    }
    Ok(Value::Array(languages))
}

/// Upstream's rules: a scene name only when it is one
/// (`SceneChecker.IsSceneTitle`); the `Original` language never stored.
/// `bulk` allows what only the bulk `PUT` changes (languages, flags,
/// release type).
fn edit_of(request: &EpisodeFileRequest, bulk: bool) -> Result<EpisodeFileEdit, ApiError> {
    let release_type = match request.release_type.as_deref().filter(|_| bulk) {
        Some(sent) => Some(
            RELEASE_TYPES
                .into_iter()
                .find(|name| name.eq_ignore_ascii_case(sent.trim()))
                .ok_or_else(|| ApiError::BadRequest(format!("Invalid releaseType: {sent}")))?
                .to_owned(),
        ),
        None => None,
    };
    let languages = request
        .languages
        .as_deref()
        .filter(|_| bulk)
        .map(languages_of)
        .transpose()?;
    Ok(EpisodeFileEdit {
        quality: request
            .quality
            .as_ref()
            .filter(|quality| !quality.is_null())
            .map(quality_of)
            .transpose()?,
        scene_name: request
            .scene_name
            .clone()
            .filter(|name| is_scene_title(name)),
        release_group: request.release_group.clone(),
        languages,
        indexer_flags: request.indexer_flags.filter(|_| bulk),
        release_type,
    })
}

/// 202 with the file: its quality, scene name and release group, as
/// upstream's `SetQuality`.
pub async fn update(
    State(api): State<ApiState>,
    Path(id): Path<i32>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, ApiError> {
    let request: EpisodeFileRequest = read_body(&headers, &body, "episode file")?;
    let edit = edit_of(&request, false)?;
    let mut connection = api.pool.acquire().await?;
    if !library::update_episode_file(&mut connection, id, &edit).await? {
        return Err(ApiError::NotFound);
    }
    drop(connection);
    let row = one(&api.pool, id).await?;
    let mut resources = Resources::load(&api.pool).await?;
    Ok((
        StatusCode::ACCEPTED,
        Json(resources.of(&api.pool, &row).await?),
    )
        .into_response())
}

/// 200 with the files as saved; unknown ids are skipped, as upstream.
pub async fn update_bulk(
    State(api): State<ApiState>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Json<Vec<EpisodeFileResource>>, ApiError> {
    let requests: Vec<EpisodeFileRequest> = read_body(&headers, &body, "episode files")?;
    let mut edits = Vec::with_capacity(requests.len());
    for request in &requests {
        edits.push((request.id, edit_of(request, true)?));
    }
    let mut connection = api.pool.acquire().await?;
    let mut transaction = connection.begin().await?;
    let mut saved = Vec::new();
    for (id, edit) in &edits {
        if library::update_episode_file(&mut transaction, *id, edit).await? {
            saved.push(*id);
        }
    }
    transaction.commit().await?;
    drop(connection);
    let rows = library::episode_file_rows(&api.pool, None, Some(&saved)).await?;
    let mut resources = Resources::load(&api.pool).await?;
    Ok(Json(resources.all(&api.pool, &rows).await?))
}

/// 204; 404 for an unknown file, 409 when the series' root folder is
/// missing or empty (upstream's guard against an unmounted disk).
pub async fn delete(
    State(api): State<ApiState>,
    Path(id): Path<i32>,
) -> Result<StatusCode, ApiError> {
    let row = one(&api.pool, id).await?;
    delete_files(&api.pool, &[row]).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// 204; unknown ids are skipped.
pub async fn delete_bulk(
    State(api): State<ApiState>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<StatusCode, ApiError> {
    let request: EpisodeFileListResource = read_body(&headers, &body, "episode files")?;
    let rows = library::episode_file_rows(&api.pool, None, Some(&request.episode_file_ids)).await?;
    delete_files(&api.pool, &rows).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// Upstream's `DeleteEpisodeFile` for each file: the root folder must be
/// there and not empty; the file goes from disk when it is there (to the
/// recycle bin when the settings name one, else permanently; D54), then
/// from the database either way, with history and the connection event
/// (reason `Manual`).
async fn delete_files(pool: &PgPool, rows: &[EpisodeFileRow]) -> Result<(), ApiError> {
    // Waits for an import, rename or move in progress, which may be
    // replacing this very file (D181; the audit's J4).
    let _disk = denkeeper_db::commands::DISK_ACCESS.lock().await;
    // Read again under the lock (D262): an import may have replaced the
    // file meanwhile, its row gone and a new one at the same path, which
    // must not be recycled as the old.
    let ids: Vec<i32> = rows.iter().map(|row| row.id).collect();
    let rows = &library::episode_file_rows(pool, None, Some(&ids)).await?;
    let media = crate::media_settings::media_management(pool).await?;
    let mut series: HashMap<i32, SeriesView> = HashMap::new();
    for row in rows {
        if let Entry::Vacant(slot) = series.entry(row.series_id) {
            let Some(view) = library::series_views(pool, Some(&[row.series_id]))
                .await?
                .into_iter()
                .next()
            else {
                continue;
            };
            let root = view.root_folder_path();
            let checked = root.clone();
            let problem = tokio::task::spawn_blocking(move || root_folder_problem(&checked))
                .await
                .map_err(|error| ApiError::Internal(error.to_string()))?;
            if let Some(problem) = problem {
                tracing::warn!(root = %root, problem, "not deleting episode files");
                return Err(ApiError::Conflict(format!(
                    "Series' root folder ({root}) {problem}."
                )));
            }
            slot.insert(view);
        }
    }
    for row in rows {
        let Some(view) = series.get(&row.series_id) else {
            continue;
        };
        let full = FilePath::new(&view.path).join(&row.relative_path);
        if crate::dry_run::active() {
            // Planned (D178): the file and its row stay.
            crate::dry_run::plan_paths(
                pool,
                denkeeper_profiles::Library::Series,
                crate::dry_run::PlannedKind::DeleteFile,
                &view.title,
                &full,
                FilePath::new(&media.recycle_bin),
            )
            .await;
            continue;
        }
        let target = full.clone();
        let bin = media.recycle_bin.clone();
        let subfolder =
            crate::import::recycle_bin::subfolder(FilePath::new(&view.path), &row.relative_path);
        let removed = tokio::task::spawn_blocking(move || {
            if target.is_file() {
                crate::import::recycle_bin::recycle_file(&bin, &target, &subfolder).map(|()| true)
            } else {
                Ok(false)
            }
        })
        .await
        .map_err(|error| ApiError::Internal(error.to_string()))?;
        match removed {
            Ok(true) => tracing::info!(path = %full.display(), "episode file deleted"),
            Ok(false) => {}
            Err(error) => {
                tracing::error!(path = %full.display(), %error, "unable to delete episode file");
                return Err(ApiError::Internal(format!(
                    "Unable to delete episode file: {error}"
                )));
            }
        }
        // Its extras go with it (D69); their rows go with its row.
        let extras = library::episode_files_extras(pool, &[row.id]).await?;
        if !extras.is_empty() {
            let (bin, folder) = (
                media.recycle_bin.clone(),
                FilePath::new(&view.path).to_path_buf(),
            );
            crate::blocking::run("recycle episode extras", move || {
                crate::import::extra_files::recycle_extras(&bin, &folder, &extras);
            })
            .await;
        }
        forget(pool, view, row).await?;
        // Upstream's `AutoUnmonitorPreviouslyDownloadedEpisodes` (D54).
        if media.auto_unmonitor_previously_downloaded_episodes {
            library::set_episodes_monitored(pool, &row.episode_ids, false).await?;
        }
        // Upstream's `MediaFileDeletionService` on `EpisodeFileDeletedEvent`:
        // folders left empty go, the series folder too (D93).
        if media.delete_empty_folders {
            let folder = FilePath::new(&view.path).to_path_buf();
            crate::blocking::run("remove empty series folder", move || {
                crate::import::file_attributes::remove_empty_series_folder(&folder);
            })
            .await;
        }
    }
    Ok(())
}

/// The file's record goes, with upstream's `episodeFileDeleted` history
/// per episode and the `EpisodeFileDelete` notice, in one transaction.
async fn forget(pool: &PgPool, view: &SeriesView, row: &EpisodeFileRow) -> Result<(), ApiError> {
    let mut connection = pool.acquire().await?;
    let mut transaction = connection.begin().await?;
    if library::delete_episode_files(&mut *transaction, &[row.id]).await? == 0 {
        return Ok(());
    }
    let path = FilePath::new(&view.path).join(&row.relative_path);
    if !row.episode_ids.is_empty() {
        let mut data = Map::new();
        data.insert("reason".to_owned(), json!("Manual"));
        if let Some(group) = &row.release_group {
            data.insert("releaseGroup".to_owned(), json!(group));
        }
        data.insert("size".to_owned(), json!(row.size.to_string()));
        data.insert(
            "indexerFlags".to_owned(),
            json!(row.indexer_flags.to_string()),
        );
        data.insert("releaseType".to_owned(), json!(row.release_type));
        NewHistory {
            series_id: row.series_id,
            episode_ids: row.episode_ids.clone(),
            source_title: path.to_string_lossy().into_owned(),
            quality: row.quality.clone(),
            languages: row.languages.clone(),
            event_type: HistoryEventType::EpisodeFileDeleted,
            download_id: None,
            data: Value::Object(data),
        }
        .insert(&mut transaction)
        .await?;
        let mut notice = notice_builder::series_notice(
            &mut transaction,
            Event::EpisodeFileDelete,
            row.series_id,
            &row.episode_ids,
        )
        .await?;
        let stored = StoredFile {
            id: row.id,
            relative_path: row.relative_path.clone(),
            size: row.size,
            release_group: row.release_group.clone(),
            quality: row.quality.clone(),
            episode_ids: row.episode_ids.clone(),
        };
        notice.file = Some(notice_builder::stored_notice_file(
            FilePath::new(&view.path),
            &stored,
        ));
        notice.delete_reason = Some("Manual".to_owned());
        notice_builder::queue(&mut transaction, &notice).await?;
    }
    transaction.commit().await?;
    Ok(())
}
