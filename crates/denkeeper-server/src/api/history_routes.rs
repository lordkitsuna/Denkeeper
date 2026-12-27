//! `/api/v5/history` (upstream's `HistoryController`): paged, since a date,
//! per series, per season and per episode.

use std::collections::{HashMap, HashSet};

use axum::Json;
use axum::extract::{RawQuery, State};
use chrono::DateTime;
use chrono::Utc;
use denkeeper_api::{
    EpisodeResource, HistoryResource, PagingResource, SeriesResource, history_event_type,
};
use denkeeper_db::history::{
    self, HistoryEntry, HistoryEventType, HistoryFilter, HistorySort, QualityRanks,
};
use denkeeper_db::library::{self, EpisodeFilter};
use denkeeper_db::profiles;
use denkeeper_db::sqlx::PgPool;
use denkeeper_parser::quality::Quality;
use denkeeper_profiles::QualityProfile;

use crate::api::api_error::ApiError;
use crate::api::api_state::ApiState;
use crate::api::format_scores::FormatScores;
use crate::api::query::{self, Query, SortDirection};
use crate::api::series_routes::series_resources;

/// Which related resources to embed (`includeSubresources`).
#[derive(Debug, Clone, Copy, Default)]
struct Include {
    series: bool,
    episode: bool,
}

fn include(query: &Query) -> Result<Include, ApiError> {
    let mut include = Include::default();
    for text in query.texts("includeSubresources") {
        if text.eq_ignore_ascii_case("series") {
            include.series = true;
        } else if text.eq_ignore_ascii_case("episode") {
            include.episode = true;
        } else {
            return Err(ApiError::BadRequest(format!(
                "The value '{text}' is not valid for includeSubresources."
            )));
        }
    }
    Ok(include)
}

/// An event type given by name, as `since` and `series` take it.
fn event_name(query: &Query) -> Result<Option<HistoryEventType>, ApiError> {
    let Some(text) = query
        .text("eventType")
        .map(str::trim)
        .filter(|text| !text.is_empty())
    else {
        return Ok(None);
    };
    for value in 1..=7 {
        if let Some(event) = history_event_type(value)
            && event.as_str().eq_ignore_ascii_case(text)
        {
            return Ok(Some(event));
        }
    }
    Err(ApiError::BadRequest(format!(
        "The value '{text}' is not valid for eventType."
    )))
}

/// Upstream's sort keys for the paged history.
#[derive(Debug, Clone, Copy)]
enum SortKey {
    Date,
    SeriesSortTitle,
    Quality,
}

/// Upstream's `QualityProfileRankService.ComputeRanks`: each quality's
/// entry place in its profile as a share of the last place, in
/// millionths (a group's qualities share their entry's; a lone entry's is
/// the whole).
fn quality_ranks(profiles: &[QualityProfile]) -> QualityRanks {
    const WHOLE: usize = 1_000_000;
    let mut ranks = QualityRanks::default();
    for profile in profiles {
        let count = profile.items.len();
        let last = count.saturating_sub(1).max(1);
        for (index, item) in profile.items.iter().enumerate() {
            let share = if count == 1 {
                WHOLE
            } else {
                index * WHOLE / last
            };
            let rank = i32::try_from(share).unwrap_or(i32::MAX);
            let qualities: Vec<Quality> = match item.quality {
                Some(quality) => vec![quality],
                None => item
                    .items
                    .iter()
                    .filter_map(|member| member.quality)
                    .collect(),
            };
            for quality in qualities {
                ranks.profile_ids.push(profile.id);
                ranks.quality_ids.push(quality.id);
                ranks.ranks.push(rank);
            }
        }
    }
    ranks
}

/// The paged history (upstream's `GetHistory`), newest first by default:
/// by event types, episode, download, series, languages and qualities;
/// sorted by `date`, `series.sortTitle` or `quality` (the quality's rank
/// in the series' profile).
pub async fn list(
    State(api): State<ApiState>,
    RawQuery(raw): RawQuery,
) -> Result<Json<PagingResource<HistoryResource>>, ApiError> {
    let query = Query::parse(raw.as_deref())?;
    let paging = query.paging()?;
    let (key, sort_key) = query::pick_sort(
        query.text("sortKey"),
        [
            ("date", SortKey::Date),
            ("series.sortTitle", SortKey::SeriesSortTitle),
            ("quality", SortKey::Quality),
        ],
        (SortKey::Date, "date"),
    );
    let sort = match key {
        SortKey::Date => HistorySort::Date,
        SortKey::SeriesSortTitle => HistorySort::SeriesSortTitle,
        SortKey::Quality => {
            HistorySort::Quality(quality_ranks(&profiles::quality_profiles(&api.pool).await?))
        }
    };
    let direction = query.sort_direction(SortDirection::Descending);
    let mut event_types = Vec::new();
    for value in query.ints("eventType")? {
        if let Some(event) = history_event_type(value) {
            event_types.push(event);
        }
    }
    let filter = HistoryFilter {
        event_types,
        episode_id: query.int("episodeId")?,
        download_id: query.text("downloadId").map(str::to_owned),
        series_ids: query.ints("seriesIds")?,
        languages: query.ints("languages")?,
        qualities: query.ints("quality")?,
    };
    let include = include(&query)?;
    let total = history::history_count(&api.pool, &filter).await?;
    let rows = history::history_sorted(
        &api.pool,
        &filter,
        &sort,
        direction.is_ascending(),
        paging.limit(),
        paging.offset(),
    )
    .await?;
    Ok(Json(paging.resource(
        sort_key,
        direction,
        total,
        resources(&api, rows, include).await?,
    )))
}

/// Everything since `date`, oldest first.
pub async fn since(
    State(api): State<ApiState>,
    RawQuery(raw): RawQuery,
) -> Result<Json<Vec<HistoryResource>>, ApiError> {
    let query = Query::parse(raw.as_deref())?;
    let date = query
        .text("date")
        .ok_or_else(|| ApiError::BadRequest("date is missing".to_owned()))?;
    let date: DateTime<Utc> = DateTime::parse_from_rfc3339(date.trim())
        .map(|date| date.with_timezone(&Utc))
        .map_err(|_| ApiError::BadRequest(format!("The value '{date}' is not valid for date.")))?;
    let event = event_name(&query)?;
    let include = include(&query)?;
    let rows = history::history_since(&api.pool, date, event).await?;
    Ok(Json(resources(&api, rows, include).await?))
}

/// One series' history, newest first.
pub async fn series(
    State(api): State<ApiState>,
    RawQuery(raw): RawQuery,
) -> Result<Json<Vec<HistoryResource>>, ApiError> {
    let query = Query::parse(raw.as_deref())?;
    let series_id = query
        .int("seriesId")?
        .ok_or_else(|| ApiError::BadRequest("seriesId is missing".to_owned()))?;
    let filter = HistoryFilter {
        event_types: event_name(&query)?.into_iter().collect(),
        series_ids: vec![series_id],
        ..HistoryFilter::default()
    };
    let include = include(&query)?;
    let rows = history::history(&api.pool, &filter, false, i64::MAX, 0).await?;
    Ok(Json(resources(&api, rows, include).await?))
}

/// One season's history, newest first (upstream's `GetSeasonHistory`);
/// 404 when the series doesn't exist (upstream's `GetSeries`). Without
/// `seasonNumber` it is season 0, as upstream binds a missing number.
pub async fn season(
    State(api): State<ApiState>,
    RawQuery(raw): RawQuery,
) -> Result<Json<Vec<HistoryResource>>, ApiError> {
    let query = Query::parse(raw.as_deref())?;
    let series_id = query.int("seriesId")?.unwrap_or(0);
    let season_number = query.int("seasonNumber")?.unwrap_or(0);
    let event_types = event_name(&query)?.into_iter().collect();
    let include = include(&query)?;
    if library::series_quality_profiles(&api.pool, &[series_id])
        .await?
        .is_empty()
    {
        return Err(ApiError::NotFound);
    }
    let rows = season_history(&api.pool, series_id, season_number, event_types).await?;
    Ok(Json(resources(&api, rows, include).await?))
}

/// One episode's history, newest first; 404 when the episode doesn't
/// exist (upstream's `GetEpisode`).
pub async fn episode(
    State(api): State<ApiState>,
    RawQuery(raw): RawQuery,
) -> Result<Json<Vec<HistoryResource>>, ApiError> {
    let query = Query::parse(raw.as_deref())?;
    let episode_id = query.int("episodeId")?.unwrap_or(0);
    let filter = EpisodeFilter {
        episode_ids: Some(vec![episode_id]),
        ..EpisodeFilter::default()
    };
    if library::episode_views(&api.pool, &filter).await?.is_empty() {
        return Err(ApiError::NotFound);
    }
    let filter = HistoryFilter {
        event_types: event_name(&query)?.into_iter().collect(),
        episode_id: Some(episode_id),
        ..HistoryFilter::default()
    };
    let include = include(&query)?;
    let rows = history::history(&api.pool, &filter, false, i64::MAX, 0).await?;
    Ok(Json(resources(&api, rows, include).await?))
}

/// Upstream's `GetBySeason`: the series' rows of the season's episodes
/// (by the display ordering's season), newest first; `event_types` empty
/// for every type.
///
/// # Errors
/// The database's.
pub(crate) async fn season_history(
    pool: &PgPool,
    series_id: i32,
    season_number: i32,
    event_types: Vec<HistoryEventType>,
) -> Result<Vec<HistoryEntry>, denkeeper_db::sqlx::Error> {
    let filter = EpisodeFilter {
        series_ids: Some(vec![series_id]),
        season_number: Some(season_number),
        ..EpisodeFilter::default()
    };
    let episodes: HashSet<i32> = library::episode_views(pool, &filter)
        .await?
        .iter()
        .map(|episode| episode.id)
        .collect();
    if episodes.is_empty() {
        return Ok(Vec::new());
    }
    let filter = HistoryFilter {
        event_types,
        series_ids: vec![series_id],
        ..HistoryFilter::default()
    };
    let mut rows = history::history(pool, &filter, false, i64::MAX, 0).await?;
    rows.retain(|row| episodes.contains(&row.episode_id));
    Ok(rows)
}

async fn resources(
    api: &ApiState,
    rows: Vec<HistoryEntry>,
    include: Include,
) -> Result<Vec<HistoryResource>, ApiError> {
    let mut series: HashMap<i32, SeriesResource> = HashMap::new();
    if include.series {
        let mut ids: Vec<i32> = rows.iter().map(|row| row.series_id).collect();
        ids.sort_unstable();
        ids.dedup();
        if !ids.is_empty() {
            for resource in series_resources(&api.pool, Some(&ids)).await? {
                series.insert(resource.id, resource);
            }
        }
    }
    let mut episodes: HashMap<i32, EpisodeResource> = HashMap::new();
    if include.episode {
        let mut ids: Vec<i32> = rows.iter().map(|row| row.episode_id).collect();
        ids.sort_unstable();
        ids.dedup();
        if !ids.is_empty() {
            let filter = EpisodeFilter {
                episode_ids: Some(ids),
                ..EpisodeFilter::default()
            };
            for view in library::episode_views(&api.pool, &filter).await? {
                episodes.insert(view.id, EpisodeResource::from_view(&view));
            }
        }
    }
    let mut series_ids: Vec<i32> = rows.iter().map(|row| row.series_id).collect();
    series_ids.sort_unstable();
    series_ids.dedup();
    let scores = FormatScores::load_with_profiles(&api.pool, &series_ids).await?;
    let mut resources = Vec::with_capacity(rows.len());
    for row in rows {
        let text = |key: &str| row.data.get(key).and_then(serde_json::Value::as_str);
        let (custom_formats, custom_format_score) = scores.of(
            Some(row.series_id),
            &row.source_title,
            text("releaseGroup"),
            text("size").and_then(|size| size.parse().ok()).unwrap_or(0),
            text("indexer"),
        );
        // Upstream's `MapToResource`: the series' profile judges the
        // recorded quality.
        let quality_cutoff_not_met = scores.quality_cutoff_not_met(row.series_id, &row.quality);
        resources.push(HistoryResource {
            id: row.id,
            episode_id: row.episode_id,
            series_id: row.series_id,
            source_title: row.source_title,
            languages: row.languages,
            quality: row.quality,
            custom_formats,
            custom_format_score,
            quality_cutoff_not_met,
            date: row.date,
            download_id: row.download_id,
            event_type: row.event_type.as_str().to_owned(),
            data: row.data,
            episode: episodes.get(&row.episode_id).cloned(),
            series: series.get(&row.series_id).cloned(),
        });
    }
    Ok(resources)
}

/// `POST /api/v5/history/failed/{id}` (upstream's `MarkAsFailed`): the
/// download behind a history row fails, with its grabbed history; a grab
/// without a download id fails only its own episode.
pub async fn mark_failed(
    State(api): State<ApiState>,
    axum::extract::Path(id): axum::extract::Path<i32>,
    headers: axum::http::HeaderMap,
) -> Result<axum::http::StatusCode, ApiError> {
    let entry = history::history_entry(&api.pool, id)
        .await?
        .ok_or(ApiError::NotFound)?;
    let grabbed = match entry
        .download_id
        .as_deref()
        .filter(|id| !id.trim().is_empty())
    {
        None if entry.event_type == HistoryEventType::Grabbed => vec![entry],
        None => {
            return Err(ApiError::BadRequest(
                "Unable to mark download as failed, history item was not grabbed and has no download ID"
                    .to_owned(),
            ));
        }
        Some(download_id) => {
            let mut grabbed = Vec::new();
            if entry.event_type == HistoryEventType::Grabbed {
                grabbed.push(entry.clone());
            }
            for row in history::grabbed_history(&api.pool, download_id).await? {
                if !grabbed
                    .iter()
                    .any(|known: &HistoryEntry| known.id == row.id)
                {
                    grabbed.push(row);
                }
            }
            if grabbed.is_empty() {
                return Err(ApiError::BadRequest(
                    "Unable to mark download as failed, no grabbed history available".to_owned(),
                ));
            }
            grabbed
        }
    };
    // The download may still be in the queue: it leaves it as failed, but
    // stays in the client, as upstream.
    let tracked = match grabbed[0].download_id.as_deref() {
        Some(download_id) => denkeeper_db::downloads::queue_downloads(&api.pool)
            .await?
            .into_iter()
            .find(|row| row.view.download_id.eq_ignore_ascii_case(download_id)),
        None => None,
    };
    crate::downloads::failed::mark_failed(
        &api.pool,
        &crate::downloads::failed::FailedDownload {
            grabbed: &grabbed,
            tracked: tracked.as_ref(),
            message: "Manually marked as failed".to_owned(),
            source: crate::api::queue_routes::request_source(&headers),
            skip_redownload: false,
            remove_from_client: false,
        },
    )
    .await?;
    Ok(axum::http::StatusCode::NO_CONTENT)
}
