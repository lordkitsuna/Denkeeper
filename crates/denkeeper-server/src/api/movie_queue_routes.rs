//! Radarr's `/api/v3/queue` reads (`QueueController`, `QueueStatusController`,
//! `QueueDetailsController`; D138): the movie clients' downloads not
//! finished with and the movies' pending releases, the best per movie;
//! removing and grabbing them (`QueueActionController`; D139).

use std::cmp::Ordering;
use std::collections::HashMap;

use axum::Json;
use axum::body::Bytes;
use axum::extract::{Path, RawQuery, State};
use axum::http::{HeaderMap, StatusCode};
use chrono::{DateTime, Utc};
use denkeeper_api::{MovieQueueResource, MovieResource, PagingResource, StatusMessageResource};
use denkeeper_db::downloads::{self, StatusMessage, TrackedDownload};
use denkeeper_db::movies::{self, MovieHistoryRow, MoviePendingRelease};
use denkeeper_db::profiles::DelayProfile;
use denkeeper_db::sqlx::Connection;
use denkeeper_parser::movie_language::MovieLanguage;
use denkeeper_parser::movie_quality_parser::MovieQualityModel;
use denkeeper_parser::movie_title_parser::parse_movie_title;
use denkeeper_profiles::Library;
use denkeeper_profiles::movie_profiles::{as_quality_model, movie_default_definitions};
use serde_json::{Value, json};

use crate::api::api_error::ApiError;
use crate::api::api_state::ApiState;
use crate::api::movie_history_routes::{RecordedMovies, languages_json};
use crate::api::movie_release_routes::quality_json;
use crate::api::query::Query;
use crate::downloads::movie_failed::{FailedMovieDownload, mark_movie_failed, remove_from};
use crate::movie_search::movie_decision::Recording;
use crate::movie_search::movie_languages::{LanguageMovie, release_languages};
use crate::movie_search::movie_process::grab_pending_movie;
use crate::movie_search::movie_release_search::history_flags;
use crate::search::grab::{GrabError, connect};
use crate::search::pending::GrabNowError;
use crate::search::pending::release_from_json;
use crate::upstream_hash::hash_int31;

/// Radarr's sort keys; others fall back to `timeleft`.
const SORT_KEYS: &[&str] = &[
    "added",
    "downloadClient",
    "estimatedCompletionTime",
    "indexer",
    "languages",
    "movies.sortTitle",
    "progress",
    "protocol",
    "quality",
    "size",
    "status",
    "timeleft",
    "title",
    "year",
];

/// One queue item (Radarr's `Queue`), a download or a pending release.
struct Entry {
    id: i32,
    movie_id: Option<i32>,
    title: String,
    size: i64,
    size_left: i64,
    time_left_ms: Option<i64>,
    estimated: Option<DateTime<Utc>>,
    added: Option<DateTime<Utc>>,
    /// `QueueStatus`.
    status: String,
    tracked_status: String,
    tracked_state: String,
    /// `None` for a pending release.
    messages: Option<Vec<StatusMessage>>,
    error_message: Option<String>,
    download_id: Option<String>,
    protocol: String,
    download_client: Option<String>,
    post_import_category: bool,
    indexer: Option<String>,
    output_path: Option<String>,
    quality: MovieQualityModel,
    languages: Vec<i32>,
    /// Radarr's bits, for the custom formats.
    indexer_flags: i32,
    /// A pending release's row.
    pending_id: Option<i32>,
}

impl Entry {
    /// The progress Radarr's tie-break reads.
    fn progress(&self) -> f64 {
        if self.size == 0 {
            0.0
        } else {
            100.0 - (self.size_left as f64 / self.size as f64 * 100.0)
        }
    }
}

/// The queue, downloads first, and the movies they name.
async fn entries(api: &ApiState) -> Result<(Vec<Entry>, RecordedMovies), ApiError> {
    let downloads = downloads::movie_queue_downloads(&api.pool).await?;
    let pending = movies::movie_pending_releases(&api.pool).await?;
    let mut ids: Vec<i32> = downloads.iter().filter_map(|row| row.movie_id).collect();
    ids.extend(pending.iter().map(|release| release.movie_id));
    let recorded = RecordedMovies::load(api, &ids).await?;
    let now = Utc::now();
    // Each download's grab, for its indexer flags, read at once.
    let grabbed: Vec<String> = downloads
        .iter()
        .filter(|row| row.movie_id.is_some_and(|id| recorded.movie(id).is_some()))
        .map(|row| row.view.download_id.clone())
        .collect();
    let grabs: HashMap<String, MovieHistoryRow> =
        movies::movie_grabs_of_downloads(&api.pool, &grabbed)
            .await?
            .into_iter()
            .filter_map(|grab| Some((grab.download_id.clone()?, grab)))
            .collect();
    let mut entries = Vec::with_capacity(downloads.len() + pending.len());
    for row in downloads {
        let movie_id = row.movie_id.filter(|id| recorded.movie(*id).is_some());
        let (quality, languages) = match parse_movie_title(&row.view.title, false) {
            Some(parsed) => {
                let movie = movie_id.and_then(|id| recorded.facts(id));
                let languages = release_languages(
                    &parsed,
                    &row.view.title,
                    &[],
                    &[],
                    movie.map(|movie| LanguageMovie {
                        title: &movie.title,
                        original_language: movie.original_language,
                    }),
                );
                (parsed.quality, languages)
            }
            None => (
                MovieQualityModel::default(),
                vec![MovieLanguage::UNKNOWN.id],
            ),
        };
        let indexer_flags = match movie_id {
            Some(_) => grabs.get(&row.view.download_id).map_or(0, history_flags),
            None => 0,
        };
        let view = row.view;
        entries.push(Entry {
            id: row.id,
            movie_id,
            title: view.title,
            size: view.total_size,
            size_left: view.remaining_size,
            time_left_ms: view.remaining_ms,
            estimated: view
                .remaining_ms
                .and_then(|ms| now.checked_add_signed(chrono::Duration::milliseconds(ms))),
            added: row.added,
            status: view.client_status,
            tracked_status: row.status,
            tracked_state: row.state,
            messages: Some(row.status_messages),
            error_message: view.client_message,
            download_id: Some(view.download_id),
            protocol: row.protocol,
            download_client: Some(row.download_client_name),
            post_import_category: view.has_post_import_category,
            indexer: row.indexer,
            output_path: Some(view.output_path),
            quality,
            languages,
            indexer_flags,
            pending_id: None,
        });
    }
    entries.extend(pending_entries(api, pending, &recorded, now).await?);
    Ok((entries, recorded))
}

/// Radarr's `GetPendingQueue`: the held releases but fallbacks, the best
/// per movie (quality in its profile, then the preferred protocol), each
/// due when its delay is over, at the next RSS sync at the earliest.
async fn pending_entries(
    api: &ApiState,
    pending: Vec<MoviePendingRelease>,
    recorded: &RecordedMovies,
    now: DateTime<Utc>,
) -> Result<Vec<Entry>, ApiError> {
    let held: Vec<MoviePendingRelease> = pending
        .into_iter()
        .filter(|release| release.reason != "fallback")
        .collect();
    if held.is_empty() {
        return Ok(Vec::new());
    }
    let delay_profiles = movies::movie_delay_profiles(&api.pool).await?;
    let indexers = denkeeper_db::indexers::indexers(&api.pool, Library::Movies).await?;
    let clients = downloads::download_clients(&api.pool, Library::Movies).await?;
    let task = denkeeper_db::commands::scheduled_tasks(&api.pool)
        .await?
        .into_iter()
        .find(|task| task.name == "RssSync");
    let interval = chrono::Duration::minutes(i64::from(
        task.as_ref().map_or(15, |task| task.interval_minutes),
    ));
    let next_rss = task
        .and_then(|task| task.last_execution.max(task.last_start))
        .map_or(now, |last| last + interval);
    // (entry, preferred protocol) per movie, the best kept.
    let mut best: Vec<(Entry, bool)> = Vec::new();
    for release in held {
        let Some(movie) = recorded.movie(release.movie_id) else {
            continue;
        };
        let Some(info) = release_from_json(&release.release) else {
            continue;
        };
        let delay_profile = DelayProfile::best_for(&delay_profiles, &movie.tags);
        let protocol = info.protocol.as_str();
        let delay = delay_profile.map_or(0, |profile| profile.delay_for(protocol));
        let preferred = delay_profile.is_some_and(|profile| profile.preferred_protocol == protocol);
        let mut estimated = info.publish_date + chrono::Duration::minutes(i64::from(delay));
        estimated = if estimated < next_rss {
            next_rss
        } else {
            estimated + interval
        };
        let indexer = indexers
            .iter()
            .find(|row| Some(row.id) == release.indexer_id);
        let download_client = indexer
            .and_then(|row| row.definition.download_client_id)
            .and_then(|id| clients.iter().find(|client| client.id == id))
            .map(|client| client.definition.name.clone());
        let (quality, languages) = match parse_movie_title(&release.title, false) {
            Some(parsed) => {
                let languages = release_languages(
                    &parsed,
                    &release.title,
                    &info.movie_languages,
                    &[],
                    recorded.facts(release.movie_id).map(|facts| LanguageMovie {
                        title: &facts.title,
                        original_language: facts.original_language,
                    }),
                );
                (parsed.quality, languages)
            }
            None => (
                MovieQualityModel::default(),
                vec![MovieLanguage::UNKNOWN.id],
            ),
        };
        let entry = Entry {
            id: hash_int31(&format!("pending-{}-movie{}", release.id, release.movie_id)),
            movie_id: Some(release.movie_id),
            title: release.title,
            size: info.size,
            size_left: info.size,
            time_left_ms: Some((estimated - now).num_milliseconds().max(0)),
            estimated: Some(estimated),
            added: Some(release.added),
            status: release.reason,
            tracked_status: "ok".to_owned(),
            tracked_state: "downloading".to_owned(),
            messages: None,
            error_message: None,
            download_id: None,
            protocol: protocol.to_owned(),
            download_client,
            post_import_category: false,
            indexer: indexer.map(|row| row.definition.name.clone()),
            output_path: None,
            quality,
            languages,
            indexer_flags: info.indexer_flags.radarr_bits(),
            pending_id: Some(release.id),
        };
        let profile = recorded.profile(release.movie_id);
        match best
            .iter()
            .position(|(kept, _)| kept.movie_id == entry.movie_id)
        {
            None => best.push((entry, preferred)),
            Some(at) => {
                let better = profile.is_some_and(|profile| {
                    profile
                        .compare_models(
                            &as_quality_model(&entry.quality),
                            &as_quality_model(&best[at].0.quality),
                        )
                        .then(preferred.cmp(&best[at].1))
                        == Ordering::Greater
                });
                if better {
                    best[at] = (entry, preferred);
                }
            }
        }
    }
    Ok(best.into_iter().map(|(entry, _)| entry).collect())
}

fn resources(
    entries: &[&Entry],
    recorded: &RecordedMovies,
    movies: &HashMap<i32, MovieResource>,
) -> Vec<MovieQueueResource> {
    let mut resources = Vec::with_capacity(entries.len());
    for entry in entries {
        let (custom_formats, custom_format_score) = match entry.movie_id {
            Some(id) => recorded.formats(
                id,
                &Recording {
                    title: &entry.title,
                    quality: entry.quality,
                    languages: &entry.languages,
                    size: entry.size,
                    indexer_flags: entry.indexer_flags,
                    indexer: entry.indexer.as_deref(),
                },
            ),
            None => (Vec::<Value>::new(), 0),
        };
        let time_left = entry
            .time_left_ms
            .and_then(|ms| u64::try_from(ms).ok())
            .map(|ms| denkeeper_api::time_span(std::time::Duration::from_millis(ms)));
        resources.push(MovieQueueResource {
            id: entry.id,
            movie_id: entry.movie_id,
            movie: entry.movie_id.and_then(|id| movies.get(&id).cloned()),
            languages: languages_json(&entry.languages),
            quality: quality_json(&entry.quality),
            custom_formats,
            custom_format_score,
            size: entry.size as f64,
            title: entry.title.clone(),
            estimated_completion_time: entry.estimated,
            added: entry.added,
            status: entry.status.clone(),
            tracked_download_status: entry.tracked_status.clone(),
            tracked_download_state: entry.tracked_state.clone(),
            status_messages: entry.messages.as_ref().map(|messages| {
                messages
                    .iter()
                    .map(|message| StatusMessageResource {
                        title: message.title.clone(),
                        messages: message.messages.clone(),
                    })
                    .collect()
            }),
            error_message: entry.error_message.clone(),
            download_id: entry.download_id.clone(),
            protocol: entry.protocol.clone(),
            download_client: entry.download_client.clone(),
            download_client_has_post_import_category: entry.post_import_category,
            indexer: entry.indexer.clone(),
            output_path: entry.output_path.clone(),
            sizeleft: entry.size_left as f64,
            timeleft: time_left,
        });
    }
    resources
}

/// The movies of `entries` as resources, when `includeMovie` asks.
async fn movie_resources(
    api: &ApiState,
    recorded: &RecordedMovies,
    include: bool,
) -> Result<HashMap<i32, MovieResource>, ApiError> {
    if include {
        recorded.resources(api).await
    } else {
        Ok(HashMap::new())
    }
}

/// `GET /api/v3/queue`: paged, filtered and sorted as Radarr.
pub async fn list(
    State(api): State<ApiState>,
    RawQuery(raw): RawQuery,
) -> Result<Json<PagingResource<MovieQueueResource>>, ApiError> {
    let query = Query::parse(raw.as_deref())?;
    let page = query.int("page")?.unwrap_or(1).max(1);
    let page_size = query.int("pageSize")?.unwrap_or(10).max(1);
    let sort_key = query
        .text("sortKey")
        .and_then(|key| {
            SORT_KEYS
                .iter()
                .find(|known| known.eq_ignore_ascii_case(key.trim()))
        })
        .copied()
        .unwrap_or("timeleft");
    let descending = query
        .text("sortDirection")
        .is_some_and(|direction| direction.trim().eq_ignore_ascii_case("descending"));
    let include_unknown = query.bool("includeUnknownMovieItems", false)?;
    let include_movie = query.bool("includeMovie", false)?;
    let movie_ids = query.ints("movieIds")?;
    let protocol = query
        .text("protocol")
        .map(str::trim)
        .filter(|text| !text.is_empty())
        .map(|text| match text {
            "1" => "usenet",
            "2" => "torrent",
            other => other,
        });
    let languages = query.ints("languages")?;
    let qualities = query.ints("quality")?;
    let statuses = query.texts("status");

    let (entries, recorded) = entries(&api).await?;
    let mut selected: Vec<&Entry> = entries
        .iter()
        .filter(|entry| {
            (include_unknown || entry.movie_id.is_some())
                && (movie_ids.is_empty()
                    || entry.movie_id.is_some_and(|id| movie_ids.contains(&id)))
                && protocol.is_none_or(|protocol| protocol.eq_ignore_ascii_case(&entry.protocol))
                && (languages.is_empty() || entry.languages.iter().any(|id| languages.contains(id)))
                && (qualities.is_empty() || qualities.contains(&entry.quality.quality.id))
                && (statuses.is_empty()
                    || statuses
                        .iter()
                        .any(|status| status.eq_ignore_ascii_case(&entry.status)))
        })
        .collect();
    let years: HashMap<i32, (i32, String)> = selected
        .iter()
        .filter_map(|entry| entry.movie_id)
        .filter_map(|id| {
            recorded
                .movie(id)
                .map(|movie| (id, (movie.year, movie.sort_title.clone())))
        })
        .collect();
    selected.sort_by(|a, b| {
        let primary = compare(sort_key, a, b, &years);
        let primary = if descending {
            primary.reverse()
        } else {
            primary
        };
        primary.then_with(|| b.progress().total_cmp(&a.progress()))
    });

    let total = i32::try_from(selected.len()).unwrap_or(i32::MAX);
    let at = |page: i32| {
        let start = usize::try_from((page - 1).saturating_mul(page_size)).unwrap_or(usize::MAX);
        let end = start.saturating_add(usize::try_from(page_size).unwrap_or(usize::MAX));
        selected
            .get(start.min(selected.len())..end.min(selected.len()))
            .unwrap_or_default()
            .to_vec()
    };
    let mut page = page;
    let mut on_page = at(page);
    // Radarr's fallback divides whole numbers before its ceiling.
    if on_page.is_empty() && page > 1 {
        page = (total / page_size).max(1);
        on_page = at(page);
    }
    let movies = movie_resources(&api, &recorded, include_movie).await?;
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
        records: resources(&on_page, &recorded, &movies),
    }))
}

/// Radarr's `GetQueue` orderings; `years` holds each movie's year and sort
/// title.
fn compare(key: &str, a: &Entry, b: &Entry, years: &HashMap<i32, (i32, String)>) -> Ordering {
    let text =
        |a: Option<&str>, b: Option<&str>| a.map(str::to_lowercase).cmp(&b.map(str::to_lowercase));
    let nulls_last = |a: Option<i64>, b: Option<i64>| match (a, b) {
        (Some(a), Some(b)) => a.cmp(&b),
        (Some(_), None) => Ordering::Less,
        (None, Some(_)) => Ordering::Greater,
        (None, None) => Ordering::Equal,
    };
    let movie = |entry: &Entry| entry.movie_id.and_then(|id| years.get(&id));
    match key {
        "timeleft" => nulls_last(a.time_left_ms, b.time_left_ms),
        "estimatedCompletionTime" => nulls_last(
            a.estimated.map(|time| time.timestamp_millis()),
            b.estimated.map(|time| time.timestamp_millis()),
        ),
        "added" => nulls_last(
            a.added.map(|time| time.timestamp_millis()),
            b.added.map(|time| time.timestamp_millis()),
        ),
        "protocol" => protocol_rank(&a.protocol).cmp(&protocol_rank(&b.protocol)),
        "indexer" => text(a.indexer.as_deref(), b.indexer.as_deref()),
        "downloadClient" => text(a.download_client.as_deref(), b.download_client.as_deref()),
        "quality" => default_rank(&a.quality).cmp(&default_rank(&b.quality)),
        "languages" => compare_languages(&a.languages, &b.languages),
        "status" => text(Some(&a.status), Some(&b.status)),
        "movies.sortTitle" => text(
            Some(movie(a).map_or(a.title.as_str(), |(_, title)| title.as_str())),
            Some(movie(b).map_or(b.title.as_str(), |(_, title)| title.as_str())),
        ),
        "title" => a.title.cmp(&b.title),
        "year" => movie(a)
            .map_or(0, |(year, _)| *year)
            .cmp(&movie(b).map_or(0, |(year, _)| *year)),
        "size" => a.size.cmp(&b.size),
        // Radarr's own expression, odd as it is.
        "progress" => {
            let progress = |entry: &Entry| {
                100.0 - (entry.size_left as f64 / (entry.size as f64 * 100.0).max(1.0))
            };
            progress(a).total_cmp(&progress(b))
        }
        _ => Ordering::Equal,
    }
}

/// `DownloadProtocol`'s numbers: usenet 1, torrent 2.
fn protocol_rank(protocol: &str) -> i32 {
    match protocol {
        "usenet" => 1,
        "torrent" => 2,
        _ => 0,
    }
}

/// The quality's place in Radarr's default profile (`GetDefaultProfile`:
/// the definitions by weight), then its revision.
fn default_rank(quality: &MovieQualityModel) -> (i32, i32, i32) {
    let weight = movie_default_definitions()
        .iter()
        .find(|definition| definition.quality == quality.quality)
        .map_or(0, |definition| definition.weight);
    (weight, quality.revision.version, quality.revision.real)
}

/// Radarr's `LanguagesComparer`: none last, fewer first among several, one
/// before several, single ones by name.
fn compare_languages(a: &[i32], b: &[i32]) -> Ordering {
    match (a.len(), b.len()) {
        (0, 0) => Ordering::Equal,
        (0, _) => Ordering::Greater,
        (_, 0) => Ordering::Less,
        (1, 1) => {
            let name = |id: i32| MovieLanguage::by_id(id).map_or("", |language| language.name);
            name(a[0]).cmp(name(b[0]))
        }
        (1, _) => Ordering::Less,
        (_, 1) => Ordering::Greater,
        (x, y) => x.cmp(&y),
    }
}

/// `GET /api/v3/queue/status`: counts for the UI's badge. Pending
/// releases count as known; only downloads give errors and warnings.
pub async fn status(
    State(api): State<ApiState>,
) -> Result<Json<denkeeper_api::QueueStatusResource>, ApiError> {
    let (entries, _) = entries(&api).await?;
    let (downloads, pending): (Vec<&Entry>, Vec<&Entry>) = entries
        .iter()
        .partition(|entry| entry.download_id.is_some());
    let count = |known: Option<bool>| {
        let matching = downloads
            .iter()
            .filter(|entry| known.is_none_or(|known| entry.movie_id.is_some() == known))
            .count();
        i32::try_from(matching).unwrap_or(i32::MAX)
    };
    let pending_count = i32::try_from(pending.len()).unwrap_or(i32::MAX);
    let any = |known: bool, status: &str| {
        downloads
            .iter()
            .any(|entry| entry.movie_id.is_some() == known && entry.tracked_status == status)
    };
    Ok(Json(denkeeper_api::QueueStatusResource {
        id: 0,
        total_count: count(None) + pending_count,
        count: count(Some(true)) + pending_count,
        unknown_count: count(Some(false)),
        errors: any(true, "error"),
        warnings: any(true, "warning"),
        unknown_errors: any(false, "error"),
        unknown_warnings: any(false, "warning"),
    }))
}

/// `GET /api/v3/queue/details`: the whole queue or one movie's part.
pub async fn details(
    State(api): State<ApiState>,
    RawQuery(raw): RawQuery,
) -> Result<Json<Vec<MovieQueueResource>>, ApiError> {
    let query = Query::parse(raw.as_deref())?;
    let movie_id = query.int("movieId")?;
    let include_movie = query.bool("includeMovie", false)?;
    let (entries, recorded) = entries(&api).await?;
    let selected: Vec<&Entry> = entries
        .iter()
        .filter(|entry| movie_id.is_none_or(|id| entry.movie_id == Some(id)))
        .collect();
    let movies = movie_resources(&api, &recorded, include_movie).await?;
    Ok(Json(resources(&selected, &recorded, &movies)))
}

/// What the removal's query asks (Radarr's `RemoveAction` arguments).
#[derive(Debug, Clone, Copy)]
struct Removal {
    remove_from_client: bool,
    blocklist: bool,
    skip_redownload: bool,
    change_category: bool,
}

fn removal(query: &Query) -> Result<Removal, ApiError> {
    Ok(Removal {
        remove_from_client: query.bool("removeFromClient", true)?,
        blocklist: query.bool("blocklist", false)?,
        skip_redownload: query.bool("skipRedownload", false)?,
        change_category: query.bool("changeCategory", false)?,
    })
}

/// A queue id's item: a pending release (Radarr's `FindPendingQueueItem`)
/// or a tracked download; 404 for neither.
enum Found {
    Pending(MoviePendingRelease),
    Tracked(Box<TrackedDownload>),
}

async fn find(api: &ApiState, entries: &[Entry], id: i32) -> Result<Found, ApiError> {
    let entry = entries
        .iter()
        .find(|entry| entry.id == id)
        .ok_or(ApiError::NotFound)?;
    if let Some(pending_id) = entry.pending_id {
        return movies::movie_pending_releases(&api.pool)
            .await?
            .into_iter()
            .find(|release| release.id == pending_id)
            .map(Found::Pending)
            .ok_or(ApiError::NotFound);
    }
    downloads::movie_queue_downloads(&api.pool)
        .await?
        .into_iter()
        .find(|row| row.id == id)
        .map(|row| Found::Tracked(Box::new(row)))
        .ok_or(ApiError::NotFound)
}

/// Radarr's pending `Remove`: blocklisted when asked ("Pending release
/// manually blocklisted"), then the movie's held releases of the same
/// title go (`RemovePendingQueueItems`).
async fn remove_pending(
    api: &ApiState,
    target: &MoviePendingRelease,
    blocklist: bool,
) -> Result<(), ApiError> {
    let parsed = parse_movie_title(&target.title, false);
    if blocklist && let Some(release) = release_from_json(&target.release) {
        let quality = parsed
            .as_ref()
            .map_or_else(MovieQualityModel::default, |parsed| parsed.quality);
        let indexer = match target.indexer_id {
            Some(id) => denkeeper_db::indexers::indexer(&api.pool, Library::Movies, id)
                .await?
                .map(|row| row.definition.name),
            None => None,
        };
        let row = movies::NewMovieBlocklist {
            movie_id: target.movie_id,
            source_title: release.title.clone(),
            quality_id: quality.quality.id,
            revision_version: i16::try_from(quality.revision.version).unwrap_or(1),
            revision_real: i16::try_from(quality.revision.real).unwrap_or(0),
            revision_is_repack: quality.revision.is_repack,
            languages: parsed.as_ref().map_or_else(Vec::new, |parsed| {
                parsed
                    .languages
                    .iter()
                    .map(|language| language.id)
                    .collect()
            }),
            published_date: Some(release.publish_date),
            size: Some(release.size),
            protocol: release.protocol.as_str().to_owned(),
            indexer,
            indexer_flags: 0,
            message: Some("Pending release manually blocklisted".to_owned()),
            torrent_info_hash: release.info_hash.clone(),
        };
        let mut connection = api.pool.acquire().await?;
        row.insert(&mut connection).await?;
    }
    let primary = |title: &str| {
        parse_movie_title(title, false).and_then(|parsed| parsed.movie_titles.first().cloned())
    };
    let wanted = primary(&target.title);
    let ids: Vec<i32> = movies::movie_pending_of(&api.pool, target.movie_id)
        .await?
        .iter()
        .filter(|release| release.id == target.id || primary(&release.title) == wanted)
        .map(|release| release.id)
        .collect();
    movies::delete_movie_pending_releases(&api.pool, &ids).await?;
    Ok(())
}

/// Radarr's tracked `Remove` then `StopTracking`: the client removes the
/// download or changes its category, a blocklist fails it, and with
/// neither it is ignored. The row then leaves the queue: gone from the
/// client, failed or ignored (Radarr reads these back from its download
/// history at the next poll).
async fn remove_tracked(
    api: &ApiState,
    row: &TrackedDownload,
    removal: Removal,
) -> Result<(), ApiError> {
    let client = if removal.remove_from_client || removal.change_category {
        Some(
            downloads::download_client(&api.pool, row.download_client_id)
                .await?
                .ok_or_else(|| {
                    ApiError::BadRequest("The download's client no longer exists".to_owned())
                })?,
        )
    } else {
        None
    };
    if let Some(client) = &client
        && crate::dry_run::instead(
            &api.pool,
            &crate::dry_run::Planned {
                library: Some(Library::Movies),
                kind: if removal.remove_from_client {
                    crate::dry_run::PlannedKind::RemoveDownload
                } else {
                    crate::dry_run::PlannedKind::MarkImported
                },
                subject: &row.view.title,
                source: &client.definition.name,
                target: "",
            },
        )
        .await
    {
        // Planned (D178): the download stays tracked, unblocklisted.
        return Ok(());
    }
    if let Some(client) = &client {
        let done = if removal.remove_from_client {
            remove_from(client, &row.view.download_id).await
        } else {
            match connect(client, Library::Movies) {
                Ok(connection) => connection
                    .mark_imported(&row.view.download_id)
                    .await
                    .map_err(|error| error.to_string()),
                Err(error) => Err(error.to_string()),
            }
        };
        done.map_err(|error| {
            ApiError::Unavailable(format!("{}: {error}", client.definition.name))
        })?;
    }
    if removal.blocklist {
        // Radarr's `MarkAsFailed(trackedDownload)`: nothing without a grab.
        if let Some(grab) = movies::movie_grab_of_download(&api.pool, &row.view.download_id).await?
        {
            mark_movie_failed(
                &api.pool,
                &FailedMovieDownload {
                    event: &grab,
                    tracked: Some(row),
                    failed_row: Some(row.id),
                    message: "Manually marked as failed".to_owned(),
                    skip_redownload: removal.skip_redownload,
                    remove_from_client: !removal.remove_from_client,
                },
            )
            .await?;
        }
    } else if !removal.remove_from_client && !removal.change_category {
        ignore(api, row).await?;
    }
    if client.is_some() {
        downloads::stop_tracking(&api.pool, row.id).await?;
    }
    Ok(())
}

/// Radarr's `IgnoreDownload`: a `downloadIgnored` history row and the row
/// ignored; a download of no known movie is left as it is.
async fn ignore(api: &ApiState, row: &TrackedDownload) -> Result<(), ApiError> {
    let Some(movie_id) = row.movie_id else {
        return Ok(());
    };
    let parsed = parse_movie_title(&row.view.title, false);
    let quality = parsed
        .as_ref()
        .map_or_else(MovieQualityModel::default, |parsed| parsed.quality);
    let recorded = RecordedMovies::load(api, &[movie_id]).await?;
    let languages = match &parsed {
        Some(parsed) => release_languages(
            parsed,
            &row.view.title,
            &[],
            &[],
            recorded.facts(movie_id).map(|facts| LanguageMovie {
                title: &facts.title,
                original_language: facts.original_language,
            }),
        ),
        None => vec![MovieLanguage::UNKNOWN.id],
    };
    let implementation = downloads::download_client(&api.pool, row.download_client_id)
        .await?
        .map(|client| client.definition.implementation);
    let mut data = serde_json::Map::new();
    let mut put = |key: &str, value: Option<String>| {
        if let Some(value) = value {
            data.insert(key.to_owned(), Value::String(value));
        }
    };
    put("downloadClient", implementation);
    put("downloadClientName", Some(row.download_client_name.clone()));
    put("message", Some("Manually ignored".to_owned()));
    put(
        "releaseGroup",
        parsed
            .as_ref()
            .and_then(|parsed| parsed.release_group.clone()),
    );
    put("size", Some(row.view.total_size.to_string()));
    put("indexer", row.indexer.clone());
    let history = movies::NewMovieHistory {
        movie_id,
        event_type: "downloadIgnored",
        quality_id: quality.quality.id,
        revision_version: i16::try_from(quality.revision.version).unwrap_or(1),
        revision_real: i16::try_from(quality.revision.real).unwrap_or(0),
        revision_is_repack: quality.revision.is_repack,
        source_title: row.view.title.clone(),
        download_id: Some(row.view.download_id.clone()),
        languages,
        data: Value::Object(data),
    };
    let mut connection = api.pool.acquire().await?;
    let mut transaction = connection.begin().await?;
    history.insert(&mut transaction).await?;
    downloads::set_tracked_state(&mut *transaction, row.id, "ignored").await?;
    transaction.commit().await?;
    Ok(())
}

/// `DELETE /api/v3/queue/{id}`: 200 once removed; 404 for an unknown id.
pub async fn delete(
    State(api): State<ApiState>,
    Path(id): Path<i32>,
    RawQuery(raw): RawQuery,
) -> Result<StatusCode, ApiError> {
    let query = Query::parse(raw.as_deref())?;
    let removal = removal(&query)?;
    let (entries, _) = entries(&api).await?;
    match find(&api, &entries, id).await? {
        Found::Pending(release) => remove_pending(&api, &release, removal.blocklist).await?,
        Found::Tracked(row) => remove_tracked(&api, &row, removal).await?,
    }
    Ok(StatusCode::OK)
}

#[derive(serde::Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
struct BulkRequest {
    ids: Vec<i32>,
}

/// `DELETE /api/v3/queue/bulk`: every id found first (an unknown one is a
/// 404 before anything is removed, as Radarr's), then the pending
/// releases, then the downloads, each once; 200 with `{}`.
pub async fn bulk_delete(
    State(api): State<ApiState>,
    RawQuery(raw): RawQuery,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Json<Value>, ApiError> {
    let query = Query::parse(raw.as_deref())?;
    let removal = removal(&query)?;
    let request: BulkRequest = crate::api::series_edit::read_body(&headers, &body, "queue items")?;
    let (entries, _) = entries(&api).await?;
    let mut pending: Vec<MoviePendingRelease> = Vec::new();
    let mut tracked: Vec<TrackedDownload> = Vec::new();
    for id in request.ids {
        match find(&api, &entries, id).await? {
            Found::Pending(release) => {
                if !pending.iter().any(|known| known.id == release.id) {
                    pending.push(release);
                }
            }
            Found::Tracked(row) => {
                if !tracked
                    .iter()
                    .any(|known| known.view.download_id == row.view.download_id)
                {
                    tracked.push(*row);
                }
            }
        }
    }
    for release in &pending {
        remove_pending(&api, release, removal.blocklist).await?;
    }
    for row in &tracked {
        remove_tracked(&api, row, removal).await?;
    }
    Ok(Json(json!({})))
}

async fn grab_pending(api: &ApiState, release: &MoviePendingRelease) -> Result<(), ApiError> {
    match grab_pending_movie(&api.pool, release).await {
        Ok(()) => Ok(()),
        Err(GrabNowError::Unavailable(message)) => Err(ApiError::Conflict(message)),
        Err(GrabNowError::Grab(GrabError::Release(message))) => Err(ApiError::Conflict(format!(
            "Getting release from indexer failed: {message}"
        ))),
        Err(GrabNowError::Grab(GrabError::Client(message))) => Err(ApiError::Unavailable(message)),
        Err(GrabNowError::Grab(GrabError::Planned)) => {
            Err(ApiError::Conflict(GrabError::Planned.to_string()))
        }
        Err(GrabNowError::Grab(GrabError::Database(error)) | GrabNowError::Database(error)) => {
            Err(error.into())
        }
    }
}

/// A pending queue item by queue id; 404 for anything else.
async fn pending_item(api: &ApiState, id: i32) -> Result<MoviePendingRelease, ApiError> {
    let (entries, _) = entries(api).await?;
    match find(api, &entries, id).await? {
        Found::Pending(release) => Ok(release),
        Found::Tracked(_) => Err(ApiError::NotFound),
    }
}

/// `POST /api/v3/queue/grab/{id}`: a held release sent to a client now;
/// 200 with `{}`, 404 for an id that isn't a pending release.
pub async fn grab(
    State(api): State<ApiState>,
    Path(id): Path<i32>,
) -> Result<Json<Value>, ApiError> {
    let release = pending_item(&api, id).await?;
    grab_pending(&api, &release).await?;
    Ok(Json(json!({})))
}

/// `POST /api/v3/queue/grab/bulk`: each in turn; the first unknown id
/// answers 404, the ones before it are grabbed, as Radarr's.
pub async fn grab_bulk(
    State(api): State<ApiState>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Json<Value>, ApiError> {
    let request: BulkRequest = crate::api::series_edit::read_body(&headers, &body, "queue items")?;
    for id in request.ids {
        let release = pending_item(&api, id).await?;
        grab_pending(&api, &release).await?;
    }
    Ok(Json(json!({})))
}
