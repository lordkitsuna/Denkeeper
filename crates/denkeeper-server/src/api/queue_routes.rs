//! `/api/v5/queue` (upstream's `QueueController`, `QueueStatusController`,
//! `QueueDetailsController`): the tracked downloads still in a client and
//! not finished with (D8), and the pending releases (D38).

use std::cmp::Ordering;
use std::collections::HashMap;
use std::time::Duration;

use axum::Json;
use axum::body::Bytes;
use axum::extract::{Path, RawQuery, State};
use axum::http::{HeaderMap, StatusCode};
use chrono::Utc;
use denkeeper_api::{
    EpisodeResource, PagingResource, QueueResource, QueueSeasonResource, QueueStatusResource,
    SeriesResource, StatusMessageResource, time_span,
};
use denkeeper_db::downloads::{self, TrackedDownload, TrackedState};
use denkeeper_db::history::{self, HistoryEventType};
use denkeeper_db::library::{self, EpisodeFilter, EpisodeView};
use denkeeper_parser::language::Language;
use denkeeper_parser::quality::QualityModel;
use denkeeper_parser::release_group_parser::remove_file_extension;
use denkeeper_parser::title_parser::parse_title;

use crate::api::api_error::ApiError;
use crate::api::api_state::ApiState;
use crate::api::query::{Query, SortDirection};
use crate::api::queue_common::{self, BulkRequest, ClientStep, RssSchedule, UnbuiltClient};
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
    /// Set for a pending release: its row and when it may go.
    pending: Option<PendingItem>,
}

struct PendingItem {
    id: i32,
    estimated: chrono::DateTime<Utc>,
}

/// A pending release's queue id (upstream hashes `pending-{id}` into 31
/// bits; FNV-1a here: the id only has to be stable and unlike a download's).
#[must_use]
fn pending_queue_id(pending_id: i32) -> i32 {
    let mut hash: u32 = 0x811c_9dc5;
    for byte in format!("pending-{pending_id}").bytes() {
        hash ^= u32::from(byte);
        hash = hash.wrapping_mul(0x0100_0193);
    }
    i32::try_from(hash & 0x7fff_ffff).unwrap_or(i32::MAX)
}

/// Upstream's `GetPendingQueue`: the held releases but fallbacks, the best
/// per group of episodes (quality, then the preferred protocol), each as
/// a queue row that waits until its delay is over and the next RSS sync.
async fn pending_rows(api: &ApiState) -> Result<Vec<(TrackedDownload, PendingItem)>, ApiError> {
    let held: Vec<downloads::PendingRelease> = downloads::pending_releases(&api.pool)
        .await?
        .into_iter()
        .filter(|pending| pending.reason != "fallback" && !pending.episode_ids.is_empty())
        .collect();
    if held.is_empty() {
        return Ok(Vec::new());
    }
    let now = Utc::now();
    let delay_profiles = denkeeper_db::profiles::delay_profiles(&api.pool).await?;
    let indexers =
        denkeeper_db::indexers::indexers(&api.pool, denkeeper_profiles::Library::Series).await?;
    let clients =
        downloads::download_clients(&api.pool, denkeeper_profiles::Library::Series).await?;
    let rss = RssSchedule::read(&api.pool, now).await?;
    let mut infos: HashMap<
        i32,
        Option<(
            library::SeriesSearchInfo,
            denkeeper_profiles::QualityProfile,
        )>,
    > = HashMap::new();
    let mut rows: Vec<(TrackedDownload, PendingItem, QualityModel, bool)> = Vec::new();
    for pending in held {
        if let std::collections::hash_map::Entry::Vacant(entry) = infos.entry(pending.series_id) {
            let info = library::series_search_info(&api.pool, pending.series_id).await?;
            let loaded = match info {
                Some(info) => {
                    denkeeper_db::profiles::quality_profile(&api.pool, info.quality_profile_id)
                        .await?
                        .map(|profile| (info, profile))
                }
                None => None,
            };
            entry.insert(loaded);
        }
        let Some(Some((info, _))) = infos.get(&pending.series_id) else {
            continue;
        };
        let Some(release) = crate::search::pending::release_from_json(&pending.release) else {
            continue;
        };
        let profile = denkeeper_db::profiles::DelayProfile::best_for(&delay_profiles, &info.tags);
        let protocol = release.protocol.as_str();
        let delay = profile.map_or(0, |profile| profile.delay_for(protocol));
        let preferred = profile.is_some_and(|profile| profile.preferred_protocol == protocol);
        let estimated = rss.due(release.publish_date, delay);
        let remaining_ms = (estimated - now).num_milliseconds().max(0);
        let indexer = indexers
            .iter()
            .find(|row| Some(row.id) == pending.indexer_id);
        let client_name = indexer
            .and_then(|row| row.definition.download_client_id)
            .and_then(|id| clients.iter().find(|client| client.id == id))
            .map(|client| client.definition.name.clone())
            .unwrap_or_default();
        let quality = parse_title(&pending.title)
            .map(|parsed| parsed.quality)
            .unwrap_or_default();
        let row = TrackedDownload {
            id: pending_queue_id(pending.id),
            download_client_id: 0,
            download_client_name: client_name,
            protocol: release.protocol,
            view: downloads::ClientView {
                download_id: String::new(),
                title: pending.title.clone(),
                category: None,
                output_path: String::new(),
                total_size: release.size,
                remaining_size: release.size,
                remaining_ms: Some(remaining_ms),
                seed_ratio: None,
                client_status: pending.reason.clone(),
                client_message: None,
                can_be_removed: false,
                can_move_files: false,
                has_post_import_category: false,
            },
            // Not shown: a pending release has no tracked state.
            state: TrackedState::Downloading,
            status: String::new(),
            status_messages: Vec::new(),
            series_id: Some(pending.series_id),
            episode_ids: pending.episode_ids.clone(),
            movie_id: None,
            artist_id: None,
            album_ids: Vec::new(),
            matched_title: None,
            match_ambiguous: false,
            added: Some(pending.added),
            indexer: indexer.map(|row| row.definition.name.clone()),
            first_seen: pending.added,
            last_seen: pending.added,
            gone_at: None,
        };
        rows.push((
            row,
            PendingItem {
                id: pending.id,
                estimated,
            },
            quality,
            preferred,
        ));
    }
    // The best per series and episode group.
    let mut best: Vec<(TrackedDownload, PendingItem, QualityModel, bool)> = Vec::new();
    for candidate in rows {
        let profile = infos
            .get(&candidate.0.series_id.unwrap_or_default())
            .and_then(Option::as_ref)
            .map(|(_, profile)| profile);
        let same = best.iter().position(|kept| {
            kept.0.series_id == candidate.0.series_id && {
                let mut a = kept.0.episode_ids.clone();
                let mut b = candidate.0.episode_ids.clone();
                a.sort_unstable();
                b.sort_unstable();
                a == b
            }
        });
        match same {
            None => best.push(candidate),
            Some(at) => {
                let better = profile.is_some_and(|profile| {
                    profile
                        .compare_models(&candidate.2, &best[at].2)
                        .then(candidate.3.cmp(&best[at].3))
                        == Ordering::Greater
                });
                if better {
                    best[at] = candidate;
                }
            }
        }
    }
    Ok(best
        .into_iter()
        .map(|(row, item, _, _)| (row, item))
        .collect())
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
    let mut rows: Vec<(TrackedDownload, Option<PendingItem>)> = downloads::queue_listing(&api.pool)
        .await?
        .into_iter()
        .map(|row| (row, None))
        .collect();
    rows.extend(
        pending_rows(api)
            .await?
            .into_iter()
            .map(|(row, item)| (row, Some(item))),
    );
    let mut episode_ids = Vec::new();
    let mut series_ids = Vec::new();
    for (row, _) in &rows {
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
    for (row, pending) in rows {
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
            pending,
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
        let pending = entry.pending.is_some();
        let tracked = |value: &String| (!pending).then(|| value.clone());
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
            row.indexer.as_deref(),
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
            custom_formats,
            custom_format_score,
            size: row.view.total_size as f64,
            title: remove_file_extension(&row.view.title),
            size_left: row.view.remaining_size as f64,
            time_left: time_left.map(time_span),
            estimated_completion_time: match &entry.pending {
                Some(item) => Some(item.estimated),
                None => time_left
                    .and_then(|left| chrono::Duration::from_std(left).ok())
                    .and_then(|left| now.checked_add_signed(left)),
            },
            added: row.added,
            status: row.view.client_status.clone(),
            tracked_download_status: tracked(&row.status),
            tracked_download_state: (!pending).then(|| row.state.api_str().to_owned()),
            status_messages: messages,
            error_message: row.view.client_message.clone(),
            download_id: tracked(&row.view.download_id),
            protocol: row.protocol.as_str().to_owned(),
            download_client: Some(row.download_client_name.clone()).filter(|name| !name.is_empty()),
            download_client_has_post_import_category: row.view.has_post_import_category,
            indexer: row.indexer.clone(),
            output_path: tracked(&row.view.output_path),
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
    let mut paging = query.paging()?;
    let sort_key = query
        .text("sortKey")
        .and_then(|key| {
            SORT_KEYS
                .iter()
                .find(|known| known.eq_ignore_ascii_case(key))
        })
        .copied()
        .unwrap_or("timeleft");
    let direction = query.sort_direction(SortDirection::Ascending);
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
            && protocol.is_none_or(|protocol| protocol.eq_ignore_ascii_case(row.protocol.as_str()))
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
        let primary = if direction.is_ascending() {
            primary
        } else {
            primary.reverse()
        };
        // Then furthest along first, as upstream.
        primary.then_with(|| b.progress().total_cmp(&a.progress()))
    });

    let total = i32::try_from(selected.len()).unwrap_or(i32::MAX);
    let pages = total / paging.page_size + i32::from(total % paging.page_size != 0);
    if paging.page > 1 && paging.page > pages {
        paging.page = pages.max(1);
    }
    let on_page: Vec<&Entry> = paging.slice(&selected);
    let records = resources(&api, &on_page, include).await?;
    Ok(Json(paging.resource(sort_key, direction, total, records)))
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
        "protocol" => a.row.protocol.as_str().cmp(b.row.protocol.as_str()),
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
    let mut rows = downloads::queue_listing(&api.pool).await?;
    // Upstream counts pending releases too (D38).
    rows.extend(pending_rows(&api).await?.into_iter().map(|(row, _)| row));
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
    let pending = pending_rows(&api).await?;
    if let Some((_, item)) = pending.iter().find(|(row, _)| row.id == id) {
        remove_pending(&api, item.id, &removal).await?;
        return Ok(StatusCode::NO_CONTENT);
    }
    let in_queue = downloads::queue_listing(&api.pool).await?;
    let row = in_queue
        .iter()
        .find(|row| row.id == id)
        .ok_or(ApiError::NotFound)?;
    remove(&api, row, &removal).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// Upstream's pending `Remove`: blocklisted when asked, then every held
/// release of the series for the same season and episode numbers goes
/// ([`pending_numbers`]: by absolute numbers or air date when a title
/// has neither, and only itself when it names nothing).
async fn remove_pending(
    api: &ApiState,
    pending_id: i32,
    request: &RemovalRequest,
) -> Result<(), ApiError> {
    let held = downloads::pending_releases(&api.pool).await?;
    let Some(target) = held.iter().find(|pending| pending.id == pending_id) else {
        return Ok(());
    };
    if request.blocklist != Blocklist::No
        && let Some(release) = crate::search::pending::release_from_json(&target.release)
    {
        let parsed = parse_title(&release.title);
        let blocked = denkeeper_db::blocklist::NewBlocklist {
            series_id: target.series_id,
            episode_ids: target.episode_ids.clone(),
            source_title: release.title.clone(),
            quality: serde_json::json!(
                parsed
                    .as_ref()
                    .map(|parsed| parsed.quality)
                    .unwrap_or_default()
            ),
            languages: serde_json::json!(
                parsed
                    .as_ref()
                    .map(|parsed| parsed.languages.clone())
                    .filter(|languages| !languages.is_empty())
                    .unwrap_or_else(|| vec![Language::UNKNOWN])
            ),
            published_date: Some(release.publish_date),
            size: Some(release.size),
            protocol: release.protocol.as_str().to_owned(),
            indexer: denkeeper_db::indexers::indexers(
                &api.pool,
                denkeeper_profiles::Library::Series,
            )
            .await?
            .into_iter()
            .find(|row| Some(row.id) == target.indexer_id)
            .map(|row| row.definition.name),
            indexer_flags: release.indexer_flags.0,
            release_type: parsed
                .as_ref()
                .map(|parsed| parsed.release_type().as_str().to_owned()),
            message: Some(
                request
                    .message
                    .clone()
                    .unwrap_or_else(|| "Pending release manually blocklisted".to_owned()),
            ),
            source: request.source.clone(),
            torrent_info_hash: release.info_hash.clone(),
        };
        let mut connection = api.pool.acquire().await?;
        blocked.insert(&mut connection).await?;
    }
    let wanted = pending_numbers(&target.title);
    let ids: Vec<i32> = held
        .iter()
        .filter(|pending| pending.series_id == target.series_id)
        .filter(|pending| {
            pending.id == target.id
                || wanted
                    .as_ref()
                    .is_some_and(|wanted| pending_numbers(&pending.title).as_ref() == Some(wanted))
        })
        .map(|pending| pending.id)
        .collect();
    downloads::delete_pending_releases(&api.pool, &ids).await?;
    Ok(())
}

/// What a held release is for, as [`remove_pending`] matches others to
/// it.
#[derive(Debug, PartialEq, Eq)]
enum PendingNumbers {
    /// Upstream's `RemovePendingQueueItems` match: the same season and
    /// episode numbers (a season pack's episodes empty).
    Episodes(Vec<i32>, Vec<i32>),
    /// Neither, so not upstream's empty lists that would match every such
    /// release of the series: an anime release's absolute numbers.
    Absolute(Vec<i32>),
    /// A daily release's air date.
    AirDate(String),
}

/// [`PendingNumbers`] of `title`; `None` for a title that parses to none
/// of them, which matches no other release.
fn pending_numbers(title: &str) -> Option<PendingNumbers> {
    let parsed = parse_title(title)?;
    // A daily title parses to season 0 with no episodes, so its air date
    // comes before a season pack's empty episode list.
    if !parsed.episode_numbers.is_empty() {
        Some(PendingNumbers::Episodes(
            parsed.season_numbers,
            parsed.episode_numbers,
        ))
    } else if let Some(air_date) = parsed.air_date {
        Some(PendingNumbers::AirDate(air_date))
    } else if !parsed.absolute_episode_numbers.is_empty() {
        Some(PendingNumbers::Absolute(parsed.absolute_episode_numbers))
    } else if !parsed.season_numbers.is_empty() {
        Some(PendingNumbers::Episodes(parsed.season_numbers, Vec::new()))
    } else {
        None
    }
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
    let request = BulkRequest::read(&headers, &body)?;
    let pending = pending_rows(&api).await?;
    for (_, item) in pending
        .iter()
        .filter(|(row, _)| request.ids.contains(&row.id))
    {
        remove_pending(&api, item.id, &removal).await?;
    }
    let in_queue = downloads::queue_listing(&api.pool).await?;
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
    // `ignore` reaches no client.
    let client_removal = queue_common::Removal {
        remove_from_client: request.removal == Removal::RemoveFromClient,
        blocklist,
        skip_redownload: request.blocklist == Blocklist::Only,
        change_category: request.removal == Removal::ChangeCategory,
    };
    let step = queue_common::client_step(
        &api.pool,
        row,
        client_removal,
        denkeeper_profiles::Library::Series,
        UnbuiltClient::BadRequest,
    )
    .await?;
    if step == ClientStep::Planned {
        // Planned (D178): the download stays tracked, unblocklisted.
        return Ok(());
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
                // Sonarr's `DownloadFailedEvent` handler removes it (when
                // the client allows) unless the queue already did.
                remove_from_client: request.removal != Removal::RemoveFromClient,
            },
        )
        .await?;
    } else if request.removal == Removal::Ignore {
        ignore(api, row).await?;
        return Ok(());
    }
    if step == ClientStep::Done {
        downloads::stop_tracking(&api.pool, row.id).await?;
    }
    Ok(())
}

/// Sonarr's `IgnoreDownload`: a `downloadIgnored` history row per
/// episode (`HistoryService.Handle(DownloadIgnoredEvent)`) and the row
/// ignored, in one transaction. A download of no known series has no
/// history to write and is only ignored.
async fn ignore(api: &ApiState, row: &TrackedDownload) -> Result<(), ApiError> {
    let mut ignored = None;
    if let Some(series_id) = row.series_id
        && !row.episode_ids.is_empty()
    {
        let parsed = parse_title(&row.view.title);
        let quality = parsed
            .as_ref()
            .map(|parsed| parsed.quality)
            .unwrap_or_default();
        let languages = parsed
            .as_ref()
            .map(|parsed| parsed.languages.clone())
            .filter(|languages| !languages.is_empty())
            .unwrap_or_else(|| vec![Language::UNKNOWN]);
        let implementation = downloads::download_client(&api.pool, row.download_client_id)
            .await?
            .map(|client| client.definition.implementation);
        let data = queue_common::ignored_data(
            row,
            implementation,
            Some(row.download_client_name.clone()),
            parsed
                .as_ref()
                .and_then(|parsed| parsed.release_group.clone()),
            parsed
                .as_ref()
                .map(|parsed| parsed.release_type().as_str().to_owned()),
        );
        ignored = Some(history::NewHistory {
            series_id,
            episode_ids: row.episode_ids.clone(),
            source_title: row.view.title.clone(),
            quality: serde_json::json!(quality),
            languages: serde_json::json!(languages),
            event_type: HistoryEventType::DownloadIgnored,
            download_id: Some(row.view.download_id.clone()),
            data,
        });
    }
    let mut transaction = api.pool.begin().await?;
    if let Some(history) = &ignored {
        history.insert(&mut transaction).await?;
    }
    downloads::set_tracked_state(&mut *transaction, row.id, TrackedState::Ignored).await?;
    transaction.commit().await?;
    Ok(())
}

/// The held release behind a queue id (upstream's `FindPendingQueueItem`).
async fn pending_by_queue_id(
    api: &ApiState,
    id: i32,
) -> Result<Option<downloads::PendingRelease>, ApiError> {
    Ok(downloads::pending_releases(&api.pool)
        .await?
        .into_iter()
        .find(|pending| pending_queue_id(pending.id) == id))
}

async fn grab_held(api: &ApiState, pending: &downloads::PendingRelease) -> Result<(), ApiError> {
    crate::search::pending::grab_now(&api.pool, pending)
        .await
        .map_err(queue_common::grab_failure)
}

/// `POST /api/v5/queue/grab/{id}`: 204 once a release held by a delay
/// profile (a pending queue item) is sent to a client now; 404 for any
/// other id (D51).
pub async fn grab(
    State(api): State<ApiState>,
    Path(id): Path<i32>,
) -> Result<StatusCode, ApiError> {
    let pending = pending_by_queue_id(&api, id)
        .await?
        .ok_or(ApiError::NotFound)?;
    grab_held(&api, &pending).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// `POST /api/v5/queue/grab/bulk`: each in turn; the first unknown id
/// answers 404, the ones before it are grabbed, as upstream.
pub async fn grab_bulk(
    State(api): State<ApiState>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<StatusCode, ApiError> {
    let request = BulkRequest::read(&headers, &body)?;
    for id in request.ids {
        let pending = pending_by_queue_id(&api, id)
            .await?
            .ok_or(ApiError::NotFound)?;
        grab_held(&api, &pending).await?;
    }
    Ok(StatusCode::NO_CONTENT)
}
