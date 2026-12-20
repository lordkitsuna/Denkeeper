//! Radarr's `/api/v3/queue` reads (`QueueController`, `QueueStatusController`,
//! `QueueDetailsController`; D138): the movie clients' downloads not
//! finished with and the movies' pending releases, the best per movie.

use std::cmp::Ordering;
use std::collections::HashMap;

use axum::Json;
use axum::extract::{RawQuery, State};
use chrono::{DateTime, Utc};
use denkeeper_api::{MovieQueueResource, MovieResource, PagingResource, StatusMessageResource};
use denkeeper_db::downloads::{self, StatusMessage};
use denkeeper_db::movies::{self, MoviePendingRelease};
use denkeeper_db::profiles::DelayProfile;
use denkeeper_parser::movie_language::MovieLanguage;
use denkeeper_parser::movie_quality_parser::MovieQualityModel;
use denkeeper_parser::movie_title_parser::parse_movie_title;
use denkeeper_profiles::Library;
use denkeeper_profiles::movie_profiles::{as_quality_model, movie_default_definitions};
use serde_json::Value;

use crate::api::api_error::ApiError;
use crate::api::api_state::ApiState;
use crate::api::movie_history_routes::{RecordedMovies, languages_json};
use crate::api::movie_release_routes::quality_json;
use crate::api::query::Query;
use crate::movie_search::movie_decision::Recording;
use crate::movie_search::movie_languages::{LanguageMovie, release_languages};
use crate::movie_search::movie_release_search::history_flags;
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
            Some(_) => movies::movie_grab_of_download(&api.pool, &row.view.download_id)
                .await?
                .map_or(0, |grab| history_flags(&grab)),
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
