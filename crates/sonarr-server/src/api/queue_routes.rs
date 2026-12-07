//! `/api/v5/queue` (upstream's `QueueController`, `QueueStatusController`,
//! `QueueDetailsController`): the tracked downloads still in a client and
//! not finished with (D8).

use std::cmp::Ordering;
use std::collections::HashMap;
use std::time::Duration;

use axum::Json;
use axum::body::Bytes;
use axum::extract::{Path, RawQuery, State};
use axum::http::{HeaderMap, StatusCode};
use chrono::Utc;
use sonarr_api::{
    EpisodeResource, PagingResource, QueueResource, QueueSeasonResource, QueueStatusResource,
    SeriesResource, StatusMessageResource, time_span,
};
use sonarr_db::downloads::{self, TrackedDownload};
use sonarr_db::history;
use sonarr_db::library::{self, EpisodeFilter, EpisodeView};
use sonarr_download::{DownloadClient, RemoveData};
use sonarr_parser::language::Language;
use sonarr_parser::quality::QualityModel;
use sonarr_parser::release_group_parser::remove_file_extension;
use sonarr_parser::title_parser::parse_title;

use crate::api::api_error::ApiError;
use crate::api::api_state::ApiState;
use crate::api::query::Query;
use crate::api::series_routes::series_resources;
use crate::downloads::failed::{FailedDownload, mark_failed};

/// The sort keys upstream accepts; others fall back to `timeleft`.
const SORT_KEYS: &[&str] = &[
    "added",
    "downloadClient",
    "episode",
    "episode.airDateUtc",
    "episode.title",
    "episodes.airDateUtc",
    "episodes.title",
    "estimatedCompletionTime",
    "indexer",
    "language",
    "languages",
    "progress",
    "protocol",
    "quality",
    "series.sortTitle",
    "size",
    "status",
    "timeleft",
    "title",
];

/// One queue entry with what its resource and the sorts need.
struct Entry {
    row: TrackedDownload,
    quality: QualityModel,
    languages: Vec<Language>,
    full_season: bool,
    episodes: Vec<EpisodeView>,
    series_sort_title: Option<String>,
}

impl Entry {
    fn time_left(&self) -> Option<Duration> {
        self.row
            .view
            .remaining_ms
            .and_then(|ms| u64::try_from(ms).ok())
            .map(Duration::from_millis)
    }

    /// Percent done; 0 for an empty download.
    fn progress(&self) -> f64 {
        let size = self.row.view.total_size as f64;
        if size <= 0.0 {
            0.0
        } else {
            100.0 - (self.row.view.remaining_size as f64 / size * 100.0)
        }
    }
}

/// The queue with everything its resources need, in no particular order.
async fn entries(api: &ApiState) -> Result<Vec<Entry>, ApiError> {
    let rows = downloads::queue_downloads(&api.pool).await?;
    let mut episode_ids = Vec::new();
    let mut series_ids = Vec::new();
    for row in &rows {
        episode_ids.extend_from_slice(&row.episode_ids);
        series_ids.extend(row.series_id);
    }
    let views = if episode_ids.is_empty() {
        Vec::new()
    } else {
        let filter = EpisodeFilter {
            episode_ids: Some(episode_ids),
            ..EpisodeFilter::default()
        };
        library::episode_views(&api.pool, &filter).await?
    };
    let series = if series_ids.is_empty() {
        Vec::new()
    } else {
        library::series_views(&api.pool, Some(&series_ids)).await?
    };
    let mut entries = Vec::with_capacity(rows.len());
    for row in rows {
        let parsed = parse_title(&row.view.title);
        let (quality, languages, full_season) = match &parsed {
            Some(parsed) => (parsed.quality, parsed.languages.clone(), parsed.full_season),
            None => (QualityModel::default(), vec![Language::UNKNOWN], false),
        };
        let mut episodes = Vec::new();
        for id in &row.episode_ids {
            if let Some(view) = views.iter().find(|view| view.id == *id) {
                episodes.push(view.clone());
            }
        }
        let series_sort_title = row.series_id.and_then(|id| {
            series
                .iter()
                .find(|series| series.id == id)
                .map(|series| series.sort_title.clone())
        });
        entries.push(Entry {
            row,
            quality,
            languages,
            full_season,
            episodes,
            series_sort_title,
        });
    }
    Ok(entries)
}

/// Which related resources to embed (`includeSubresources`).
#[derive(Debug, Clone, Copy, Default)]
struct Include {
    series: bool,
    episodes: bool,
}

fn include(query: &Query) -> Result<Include, ApiError> {
    let mut include = Include::default();
    for text in query.texts("includeSubresources") {
        if text.eq_ignore_ascii_case("series") {
            include.series = true;
        } else if text.eq_ignore_ascii_case("episodes") {
            include.episodes = true;
        } else {
            return Err(ApiError::BadRequest(format!(
                "The value '{text}' is not valid for includeSubresources."
            )));
        }
    }
    Ok(include)
}

async fn resources(
    api: &ApiState,
    entries: &[&Entry],
    include: Include,
) -> Result<Vec<QueueResource>, ApiError> {
    let series: HashMap<i32, SeriesResource> = if include.series {
        let mut ids: Vec<i32> = entries
            .iter()
            .filter_map(|entry| entry.row.series_id)
            .collect();
        ids.sort_unstable();
        ids.dedup();
        let mut map = HashMap::new();
        if !ids.is_empty() {
            for resource in series_resources(&api.pool, Some(&ids)).await? {
                map.insert(resource.id, resource);
            }
        }
        map
    } else {
        HashMap::new()
    };
    let mut series_ids: Vec<i32> = entries
        .iter()
        .filter_map(|entry| entry.row.series_id)
        .collect();
    series_ids.sort_unstable();
    series_ids.dedup();
    let scores = crate::api::format_scores::FormatScores::load(&api.pool, &series_ids).await?;
    let now = Utc::now();
    let mut resources = Vec::with_capacity(entries.len());
    for entry in entries {
        let row = &entry.row;
        let mut seasons: Vec<QueueSeasonResource> = Vec::new();
        for episode in &entry.episodes {
            let has_file = i32::from(episode.episode_file_id.is_some());
            match seasons
                .iter_mut()
                .find(|season| season.season_number == episode.season_number)
            {
                Some(season) => {
                    season.episode_count += 1;
                    season.episodes_with_files_count += has_file;
                }
                None => seasons.push(QueueSeasonResource {
                    season_number: episode.season_number,
                    episode_count: 1,
                    episodes_with_files_count: has_file,
                }),
            }
        }
        seasons.sort_by_key(|season| season.season_number);
        let time_left = entry.time_left();
        let mut messages = Vec::with_capacity(row.status_messages.len());
        for message in &row.status_messages {
            messages.push(StatusMessageResource {
                title: message.title.clone(),
                messages: message.messages.clone(),
            });
        }
        let (custom_formats, custom_format_score) = scores.of(
            row.series_id,
            row.matched_title.as_deref().unwrap_or(&row.view.title),
            None,
            row.view.total_size,
        );
        resources.push(QueueResource {
            id: row.id,
            series_id: row.series_id,
            episode_ids: entry.episodes.iter().map(|episode| episode.id).collect(),
            seasons,
            series: row.series_id.and_then(|id| series.get(&id).cloned()),
            episodes: include.episodes.then(|| {
                entry
                    .episodes
                    .iter()
                    .map(EpisodeResource::from_view)
                    .collect()
            }),
            languages: entry.languages.clone(),
            quality: entry.quality,
            custom_formats: custom_formats.clone(),
            custom_format_score,
            size: row.view.total_size as f64,
            title: remove_file_extension(&row.view.title),
            size_left: row.view.remaining_size as f64,
            time_left: time_left.map(time_span),
            estimated_completion_time: time_left
                .and_then(|left| chrono::Duration::from_std(left).ok())
                .and_then(|left| now.checked_add_signed(left)),
            added: row.added,
            status: row.view.client_status.clone(),
            tracked_download_status: row.status.clone(),
            tracked_download_state: row.state.clone(),
            status_messages: messages,
            error_message: row.view.client_message.clone(),
            download_id: row.view.download_id.clone(),
            protocol: row.protocol.clone(),
            download_client: row.download_client_name.clone(),
            download_client_has_post_import_category: row.view.has_post_import_category,
            indexer: row.indexer.clone(),
            output_path: row.view.output_path.clone(),
            episodes_with_files_count: entry
                .episodes
                .iter()
                .filter(|episode| episode.episode_file_id.is_some())
                .count()
                .try_into()
                .unwrap_or(i32::MAX),
            is_full_season: entry.full_season,
        });
    }
    Ok(resources)
}

/// The paged queue, filtered and sorted as upstream.
pub async fn list(
    State(api): State<ApiState>,
    RawQuery(raw): RawQuery,
) -> Result<Json<PagingResource<QueueResource>>, ApiError> {
    let query = Query::parse(raw.as_deref())?;
    let page = query.int("page")?.unwrap_or(1).max(1);
    let page_size = query.int("pageSize")?.unwrap_or(10).max(1);
    let sort_key = query
        .text("sortKey")
        .and_then(|key| {
            SORT_KEYS
                .iter()
                .find(|known| known.eq_ignore_ascii_case(key))
        })
        .copied()
        .unwrap_or("timeleft");
    let descending = query
        .text("sortDirection")
        .is_some_and(|direction| direction.trim().eq_ignore_ascii_case("descending"));
    let include_unknown = query.bool("includeUnknownSeriesItems", true)?;
    let series_ids = query.ints("seriesIds")?;
    let protocol = query
        .text("protocol")
        .map(str::trim)
        .filter(|text| !text.is_empty());
    let languages = query.ints("languages")?;
    let qualities = query.ints("quality")?;
    let statuses = query.texts("status");
    let include = include(&query)?;

    let entries = entries(&api).await?;
    let mut selected: Vec<&Entry> = Vec::new();
    for entry in &entries {
        let row = &entry.row;
        let keep = (include_unknown || row.series_id.is_some())
            && (series_ids.is_empty() || row.series_id.is_some_and(|id| series_ids.contains(&id)))
            && protocol.is_none_or(|protocol| protocol.eq_ignore_ascii_case(&row.protocol))
            && (languages.is_empty()
                || entry
                    .languages
                    .iter()
                    .any(|language| languages.contains(&language.id)))
            && (qualities.is_empty() || qualities.contains(&entry.quality.quality.id))
            && (statuses.is_empty()
                || statuses
                    .iter()
                    .any(|status| status.eq_ignore_ascii_case(&row.view.client_status)));
        if keep {
            selected.push(entry);
        }
    }
    selected.sort_by(|a, b| {
        let primary = compare(sort_key, a, b);
        let primary = if descending {
            primary.reverse()
        } else {
            primary
        };
        // Then furthest along first, as upstream.
        primary.then_with(|| b.progress().total_cmp(&a.progress()))
    });

    let total = i32::try_from(selected.len()).unwrap_or(i32::MAX);
    let mut page = page;
    let pages = (total + page_size - 1) / page_size;
    if page > 1 && page > pages {
        page = pages.max(1);
    }
    let start = usize::try_from((page - 1) * page_size).unwrap_or(usize::MAX);
    let end = start.saturating_add(usize::try_from(page_size).unwrap_or(usize::MAX));
    let on_page: Vec<&Entry> = selected
        .get(start.min(selected.len())..end.min(selected.len()))
        .unwrap_or_default()
        .to_vec();
    let records = resources(&api, &on_page, include).await?;
    Ok(Json(PagingResource {
        page,
        page_size,
        sort_key: Some(sort_key.to_owned()),
        sort_direction: if descending {
            "descending"
        } else {
            "ascending"
        }
        .to_owned(),
        total_records: total,
        records,
    }))
}

fn compare(key: &str, a: &Entry, b: &Entry) -> Ordering {
    let text =
        |a: Option<&str>, b: Option<&str>| a.map(str::to_lowercase).cmp(&b.map(str::to_lowercase));
    match key {
        "estimatedCompletionTime" | "timeleft" => match (a.time_left(), b.time_left()) {
            (Some(a), Some(b)) => a.cmp(&b),
            (Some(_), None) => Ordering::Less,
            (None, Some(_)) => Ordering::Greater,
            (None, None) => Ordering::Equal,
        },
        "added" => a.row.added.cmp(&b.row.added),
        "protocol" => a.row.protocol.cmp(&b.row.protocol),
        "indexer" => text(a.row.indexer.as_deref(), b.row.indexer.as_deref()),
        "downloadClient" => text(
            Some(&a.row.download_client_name),
            Some(&b.row.download_client_name),
        ),
        "quality" => a.quality.cmp(&b.quality),
        "language" | "languages" => text(
            a.languages.first().map(|language| language.name),
            b.languages.first().map(|language| language.name),
        ),
        "status" => a.row.view.client_status.cmp(&b.row.view.client_status),
        "series.sortTitle" => text(
            Some(a.series_sort_title.as_deref().unwrap_or(&a.row.view.title)),
            Some(b.series_sort_title.as_deref().unwrap_or(&b.row.view.title)),
        ),
        "title" => a.row.view.title.cmp(&b.row.view.title),
        "episode" | "episode.airDateUtc" | "episodes.airDateUtc" => a
            .episodes
            .first()
            .and_then(|episode| episode.air_date_utc)
            .cmp(&b.episodes.first().and_then(|episode| episode.air_date_utc)),
        "episode.title" | "episodes.title" => text(
            a.episodes
                .first()
                .and_then(|episode| episode.title.as_deref()),
            b.episodes
                .first()
                .and_then(|episode| episode.title.as_deref()),
        ),
        "size" => a.row.view.total_size.cmp(&b.row.view.total_size),
        "progress" => a.progress().total_cmp(&b.progress()),
        _ => Ordering::Equal,
    }
}

/// Counts for the UI's badge, as upstream's `QueueStatusResource`.
pub async fn status(State(api): State<ApiState>) -> Result<Json<QueueStatusResource>, ApiError> {
    let rows = downloads::queue_downloads(&api.pool).await?;
    let known = |row: &&TrackedDownload| row.series_id.is_some();
    let unknown = |row: &&TrackedDownload| row.series_id.is_none();
    let count = |filter: &dyn Fn(&&TrackedDownload) -> bool| {
        i32::try_from(rows.iter().filter(filter).count()).unwrap_or(i32::MAX)
    };
    let any = |filter: &dyn Fn(&&TrackedDownload) -> bool, status: &str| {
        rows.iter().filter(filter).any(|row| row.status == status)
    };
    Ok(Json(QueueStatusResource {
        id: 0,
        total_count: count(&|_| true),
        count: count(&known),
        unknown_count: count(&unknown),
        errors: any(&known, "error"),
        warnings: any(&known, "warning"),
        unknown_errors: any(&unknown, "error"),
        unknown_warnings: any(&unknown, "warning"),
    }))
}

/// The whole queue, or a series' or some episodes' part of it.
pub async fn details(
    State(api): State<ApiState>,
    RawQuery(raw): RawQuery,
) -> Result<Json<Vec<QueueResource>>, ApiError> {
    let query = Query::parse(raw.as_deref())?;
    let series_id = query.int("seriesId")?;
    let episode_ids = query.ints("episodeIds")?;
    let include = include(&query)?;
    let entries = entries(&api).await?;
    let mut selected: Vec<&Entry> = Vec::new();
    for entry in &entries {
        let keep = match series_id {
            Some(id) => entry.row.series_id == Some(id),
            None if !episode_ids.is_empty() => entry
                .row
                .episode_ids
                .iter()
                .any(|id| episode_ids.contains(id)),
            None => true,
        };
        if keep {
            selected.push(entry);
        }
    }
    selected.sort_by(|a, b| compare("timeleft", a, b));
    Ok(Json(resources(&api, &selected, include).await?))
}

/// How a removed download leaves (`removalMethod`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Removal {
    RemoveFromClient,
    ChangeCategory,
    Ignore,
}

/// What a removal asks for: how the download leaves, whether it is
/// blocklisted (and replaced), and the message for the blocklist.
#[derive(Debug, Clone)]
struct RemovalRequest {
    removal: Removal,
    blocklist: Blocklist,
    message: Option<String>,
    source: Option<String>,
}

/// `blocklistMethod`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Blocklist {
    No,
    AndSearch,
    Only,
}

fn removal(query: &Query, headers: &HeaderMap) -> Result<RemovalRequest, ApiError> {
    let removal = match query.text("removalMethod").map(str::trim) {
        None | Some("") => {
            return Err(ApiError::BadRequest(
                "removalMethod must be provided".to_owned(),
            ));
        }
        Some(text) if text.eq_ignore_ascii_case("removeFromClient") => Removal::RemoveFromClient,
        Some(text) if text.eq_ignore_ascii_case("changeCategory") => Removal::ChangeCategory,
        Some(text) if text.eq_ignore_ascii_case("ignore") => Removal::Ignore,
        Some(text) => {
            return Err(ApiError::BadRequest(format!(
                "The value '{text}' is not valid for removalMethod."
            )));
        }
    };
    let blocklist = match query.text("blocklistMethod").map(str::trim) {
        None | Some("") => {
            return Err(ApiError::BadRequest(
                "blocklistMethod must be provided".to_owned(),
            ));
        }
        Some(text) if text.eq_ignore_ascii_case("doNotBlocklist") => Blocklist::No,
        Some(text) if text.eq_ignore_ascii_case("blocklistAndSearch") => Blocklist::AndSearch,
        Some(text) if text.eq_ignore_ascii_case("blocklistOnly") => Blocklist::Only,
        Some(text) => {
            return Err(ApiError::BadRequest(format!(
                "The value '{text}' is not valid for blocklistMethod."
            )));
        }
    };
    Ok(RemovalRequest {
        removal,
        blocklist,
        message: query
            .text("message")
            .map(str::trim)
            .filter(|message| !message.is_empty())
            .map(str::to_owned),
        source: request_source(headers),
    })
}

/// Upstream's `GetSource`: `X-Sonarr-Client`, else the user agent's product.
pub fn request_source(headers: &HeaderMap) -> Option<String> {
    let header = |name: &str| {
        headers
            .get(name)
            .and_then(|value| value.to_str().ok())
            .map(str::trim)
            .filter(|value| !value.is_empty())
    };
    header("X-Sonarr-Client")
        .or_else(|| header("User-Agent").and_then(|agent| agent.split(['/', ' ']).next()))
        .map(str::to_owned)
}

/// 204; 404 when the id isn't in the queue.
pub async fn delete(
    State(api): State<ApiState>,
    Path(id): Path<i32>,
    RawQuery(raw): RawQuery,
    headers: HeaderMap,
) -> Result<StatusCode, ApiError> {
    let query = Query::parse(raw.as_deref())?;
    let removal = removal(&query, &headers)?;
    let in_queue = downloads::queue_downloads(&api.pool).await?;
    let row = in_queue
        .iter()
        .find(|row| row.id == id)
        .ok_or(ApiError::NotFound)?;
    remove(&api, row, &removal).await?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(serde::Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
struct BulkRequest {
    ids: Vec<i32>,
}

/// 204; ids not in the queue are skipped, as upstream.
pub async fn bulk_delete(
    State(api): State<ApiState>,
    RawQuery(raw): RawQuery,
    headers: HeaderMap,
    body: Bytes,
) -> Result<StatusCode, ApiError> {
    let query = Query::parse(raw.as_deref())?;
    let removal = removal(&query, &headers)?;
    let request: BulkRequest = crate::api::series_edit::read_body(&headers, &body, "queue items")?;
    let in_queue = downloads::queue_downloads(&api.pool).await?;
    for row in in_queue.iter().filter(|row| request.ids.contains(&row.id)) {
        remove(&api, row, &removal).await?;
    }
    Ok(StatusCode::NO_CONTENT)
}

/// Upstream's `Remove` then `StopTracking`: the client acts first, then
/// the download is failed when a blocklist method asks (D26), then the row
/// leaves the queue (gone, ignored, or failed).
async fn remove(
    api: &ApiState,
    row: &TrackedDownload,
    request: &RemovalRequest,
) -> Result<(), ApiError> {
    let blocklist = request.blocklist != Blocklist::No;
    let grabbed = if blocklist {
        let grabbed = history::grabbed_history(&api.pool, &row.view.download_id).await?;
        if grabbed.is_empty() {
            return Err(ApiError::BadRequest(
                "Unable to mark download as failed, no grabbed history available".to_owned(),
            ));
        }
        grabbed
    } else {
        Vec::new()
    };
    if request.removal == Removal::ChangeCategory && !row.view.has_post_import_category {
        return Err(ApiError::BadRequest(format!(
            "Queue item with ID {} does not support category changing.",
            row.view.download_id
        )));
    }
    if request.removal != Removal::Ignore {
        let client_row = downloads::download_client(&api.pool, row.download_client_id)
            .await?
            .ok_or_else(|| {
                ApiError::BadRequest("The download's client no longer exists".to_owned())
            })?;
        let definition = &client_row.definition;
        let client = DownloadClient::new(
            &definition.implementation,
            &definition.settings,
            definition.remove_completed_downloads,
        )
        .map_err(|error| ApiError::BadRequest(error.to_string()))?;
        let done = match request.removal {
            Removal::RemoveFromClient => {
                client
                    .remove(&row.view.download_id, RemoveData::Delete)
                    .await
            }
            Removal::ChangeCategory => client.mark_imported(&row.view.download_id).await,
            Removal::Ignore => Ok(()),
        };
        done.map_err(|error| ApiError::Unavailable(format!("{}: {error}", definition.name)))?;
    }
    if blocklist {
        mark_failed(
            &api.pool,
            &FailedDownload {
                grabbed: &grabbed,
                tracked: Some(row),
                message: request
                    .message
                    .clone()
                    .unwrap_or_else(|| "Manually marked as failed".to_owned()),
                source: request.source.clone(),
                skip_redownload: request.blocklist == Blocklist::Only,
                remove_from_client: false,
            },
        )
        .await?;
    } else if request.removal == Removal::Ignore {
        downloads::set_tracked_state(&api.pool, row.id, "ignored").await?;
        return Ok(());
    }
    if request.removal != Removal::Ignore {
        downloads::stop_tracking(&api.pool, row.id).await?;
    }
    Ok(())
}
