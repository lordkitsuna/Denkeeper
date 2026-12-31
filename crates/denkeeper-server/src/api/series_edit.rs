//! `PUT /api/v5/series/{id}`, `PUT /api/v5/series/{id}/season` and the episode
//! monitoring PUTs (upstream's `SeriesController.UpdateSeries`,
//! `UpdateSeasonMonitored`, `EpisodeController`; D19).

use axum::Json;
use axum::body::Bytes;
use axum::extract::{Path, RawQuery, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use denkeeper_api::{
    EpisodeResource, EpisodesMonitoredRequest, MonitoredRequest, SeasonRequest, SeasonResource,
    SeriesRequest, parse_new_item_monitor, parse_series_type,
};
use denkeeper_db::commands::command_names;
use denkeeper_db::commands::{self, Priority, Trigger};
use denkeeper_db::library::{self, EpisodeFilter, SeasonEdit, SeriesEdit};
use denkeeper_db::profiles;
use serde_json::json;

use crate::api::api_error::ApiError;
use crate::api::api_state::ApiState;
use crate::api::body::read_body;
use crate::api::editor_common;
use crate::api::query::Query;
use crate::api::series_add::{Failures, blank, path_failure, text_value};
use crate::api::series_routes::series_resources;
use crate::disk;

/// Denkeeper's own field in the series PUT (D246): whether the Episode
/// Numbering sent was picked by the user. Clients that leave it out pick
/// one by changing `seasonType`.
#[derive(Debug, Default, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct OwnFields {
    numbering_chosen: Option<bool>,
}

/// 202 with the updated series. Everything changes in one transaction; a
/// season whose flag changes carries it to its episodes.
pub async fn update(
    State(api): State<ApiState>,
    Path(id): Path<i32>,
    RawQuery(raw): RawQuery,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, ApiError> {
    let request: SeriesRequest = read_body(&headers, &body, "series")?;
    let own: OwnFields = read_body(&headers, &body, "series")?;
    let query = Query::parse(raw.as_deref())?;
    let move_files = query
        .text("moveFiles")
        .is_some_and(|text| text.trim().eq_ignore_ascii_case("true"));
    let current = series_resources(&api.pool, Some(&[id]))
        .await?
        .into_iter()
        .next()
        .ok_or(ApiError::NotFound)?;
    let current_path = current.path.clone().unwrap_or_default();

    // A field the body leaves out keeps its stored value (the owner's
    // choice over upstream's reset to the default, D233): a client with
    // an older model (Ombi on v3) must not change what it doesn't know.
    let series_type_text = request
        .series_type
        .as_deref()
        .unwrap_or(current.series_type);
    let series_type = parse_series_type(series_type_text)
        .ok_or_else(|| ApiError::BadRequest(format!("Invalid seriesType: {series_type_text}")))?;
    let monitor_new_items_text = request
        .monitor_new_items
        .as_deref()
        .unwrap_or(&current.monitor_new_items);
    let monitor_new_items = parse_new_item_monitor(monitor_new_items_text).ok_or_else(|| {
        ApiError::BadRequest(format!("Invalid monitorNewItems: {monitor_new_items_text}"))
    })?;

    let mut transaction = api.pool.begin().await?;
    let mut failures = Failures::default();
    let path = request.path.as_deref();
    if blank(path) {
        failures.empty("Path", "Path", text_value(path));
    } else {
        let roots = library::root_folders(&api.pool).await?;
        let others: Vec<String> = library::series_paths(&api.pool)
            .await?
            .iter()
            .map(|path| disk::clean_path(path))
            .filter(|path| *path != disk::clean_path(&current_path))
            .collect();
        if let Some((code, message)) = path_failure(path.unwrap_or_default(), &roots, &others) {
            failures.add("Path", code, message, text_value(path));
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
    let season_type = request
        .season_type
        .as_deref()
        .or(current.season_type.as_deref())
        .map(str::trim)
        .unwrap_or_default();
    if season_type.is_empty() {
        failures.empty(
            "SeasonType",
            "Season Type",
            text_value(request.season_type.as_deref()),
        );
    } else {
        let kinds = library::ordering_kinds(&mut transaction, id).await?;
        // Before the first refresh a series has no orderings yet; the add
        // choices decide then.
        if !kinds.is_empty() && !kinds.iter().any(|kind| kind == season_type) {
            failures.add(
                "SeasonType",
                "SeasonTypeExistsValidator",
                format!(
                    "This series has no '{season_type}' season type; it has: {}",
                    kinds.join(", ")
                ),
                text_value(Some(season_type)),
            );
        }
    }
    if let Some(failure) = editor_common::tags_failure(&api.pool, &request.tags).await? {
        failures.push(failure);
    }
    failures.into_result()?;

    let new_path = disk::clean_path(path.unwrap_or_default());
    // Upstream's `UpdateSeries(series, sourcePath, destinationPath,
    // moveFiles)`: a move keeps the old path, records the new one as
    // pending and queues `MoveSeries`, which sets the path when the folder
    // has moved (D49). While a move runs, the path isn't changed.
    let (stored_path, pending) = library::series_path_for_move(&mut transaction, id)
        .await?
        .ok_or(ApiError::NotFound)?;
    let changed = new_path != disk::clean_path(&stored_path);
    let mut queue_move = false;
    let saved_path = if pending.is_some() && changed {
        tracing::warn!(
            series_id = id,
            "series is already being moved; path not changed"
        );
        stored_path.clone()
    } else if move_files && changed {
        queue_move = true;
        stored_path.clone()
    } else {
        new_path.clone()
    };
    library::update_series(
        &mut transaction,
        id,
        &SeriesEdit {
            path: saved_path,
            quality_profile_id: request.quality_profile_id,
            season_folder: request.season_folder,
            monitored: request.monitored,
            monitor_new_items: monitor_new_items.to_owned(),
            series_type,
        },
    )
    .await?;
    library::set_series_tags(&mut transaction, id, &request.tags).await?;
    // Seasons as the client saw them, so before any season-type switch.
    for season in &request.seasons {
        library::set_season_monitored(&mut transaction, id, season.season_number, season.monitored)
            .await?;
    }
    let renumbered = current
        .season_type
        .as_deref()
        .is_some_and(|kind| kind != season_type);
    if !season_type.is_empty() {
        library::display_ordering_kind(&mut transaction, id, season_type).await?;
    }
    // A client changing `seasonType` picks it; the Edit page says so
    // itself, the aired order included (D246).
    let was_chosen = library::numbering_chosen(&mut transaction, id).await?;
    let chosen = own.numbering_chosen.unwrap_or(was_chosen || renumbered);
    if chosen != was_chosen {
        library::set_numbering_chosen(&mut transaction, id, chosen).await?;
    }
    // A new numbering reads the stored files' names anew: a scan moves
    // the ones an earlier numbering linked (D243), and links the ones a
    // numbering just picked settles (D246).
    if renumbered || (chosen && !was_chosen) {
        let command = api
            .registry
            .new_command(
                command_names::RESCAN_SERIES,
                json!({"seriesId": id}),
                Priority::Normal,
                Trigger::Manual,
            )
            .map_err(|unknown| ApiError::Internal(format!("Unknown command: {}", unknown.0)))?;
        commands::push_in(&mut transaction, &command).await?;
    }
    if queue_move {
        queue_move_series(&api, &mut transaction, id, &stored_path, &new_path).await?;
    }
    transaction.commit().await?;
    tracing::info!(series_id = id, "series updated");
    // Upstream's `UpdateSeries` applies the auto tagging rules (D122).
    crate::auto_tagging::apply::apply_auto_tags(&api.pool, &[id]).await?;

    let resource = series_resources(&api.pool, Some(&[id]))
        .await?
        .into_iter()
        .next()
        .ok_or(ApiError::NotFound)?;
    Ok((StatusCode::ACCEPTED, Json(resource)).into_response())
}

/// 200 with the season; 404 for an unknown series or a season the display
/// ordering doesn't have.
pub async fn update_season(
    State(api): State<ApiState>,
    Path(id): Path<i32>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Json<SeasonResource>, ApiError> {
    let request: SeasonRequest = read_body(&headers, &body, "season")?;
    let mut transaction = api.pool.begin().await?;
    let edit = library::set_season_monitored(
        &mut transaction,
        id,
        request.season_number,
        request.monitored,
    )
    .await?;
    if edit == SeasonEdit::NoSuchSeason {
        return Err(ApiError::NotFound);
    }
    transaction.commit().await?;
    let season = library::season_views(&api.pool, Some(&[id]))
        .await?
        .into_iter()
        .find(|season| season.season_number == request.season_number)
        .ok_or(ApiError::NotFound)?;
    // Upstream answers without statistics here.
    Ok(Json(SeasonResource {
        season_number: season.season_number,
        monitored: season.monitored,
        title: season.title,
        statistics: None,
        images: None,
    }))
}

/// 200 with the episode; 404 when there is none (upstream fails with a 500).
pub async fn update_episode(
    State(api): State<ApiState>,
    Path(id): Path<i32>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Json<EpisodeResource>, ApiError> {
    let request: MonitoredRequest = read_body(&headers, &body, "episode")?;
    if library::set_episodes_monitored(&api.pool, &[id], request.monitored).await? == 0 {
        return Err(ApiError::NotFound);
    }
    let filter = EpisodeFilter {
        episode_ids: Some(vec![id]),
        ..EpisodeFilter::default()
    };
    library::episode_views(&api.pool, &filter)
        .await?
        .first()
        .map(|view| Json(EpisodeResource::from_view(view)))
        .ok_or(ApiError::NotFound)
}

/// 200 with the listed episodes the display orderings number. Unknown ids
/// are skipped. Of `includeSubresources`, upstream's
/// `SetEpisodesMonitored` reads only `images`.
pub async fn update_episodes(
    State(api): State<ApiState>,
    RawQuery(raw): RawQuery,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Json<Vec<EpisodeResource>>, ApiError> {
    let include_images = Query::parse(raw.as_deref())?.includes("images");
    let request: EpisodesMonitoredRequest = read_body(&headers, &body, "episodes")?;
    library::set_episodes_monitored(&api.pool, &request.episode_ids, request.monitored).await?;
    if request.episode_ids.is_empty() {
        return Ok(Json(Vec::new()));
    }
    let filter = EpisodeFilter {
        episode_ids: Some(request.episode_ids),
        ..EpisodeFilter::default()
    };
    let views = library::episode_views(&api.pool, &filter).await?;
    let resource = if include_images {
        EpisodeResource::with_images
    } else {
        EpisodeResource::from_view
    };
    Ok(Json(views.iter().map(resource).collect()))
}

/// Records the move as pending and queues `MoveSeries` in the caller's
/// transaction (D49); shared with the series editor.
///
/// # Errors
/// The database's, or `MoveSeries` not being registered.
pub(crate) async fn queue_move_series(
    api: &ApiState,
    transaction: &mut denkeeper_db::sqlx::PgConnection,
    id: i32,
    source: &str,
    destination: &str,
) -> Result<(), ApiError> {
    library::set_series_pending_path(transaction, id, destination).await?;
    let command = api
        .registry
        .new_command(
            command_names::MOVE_SERIES,
            json!({"seriesId": id, "sourcePath": source, "destinationPath": destination}),
            Priority::Normal,
            Trigger::Manual,
        )
        .map_err(|unknown| ApiError::Internal(format!("Unknown command: {}", unknown.0)))?;
    commands::push_in(transaction, &command).await?;
    Ok(())
}
