//! `/api/v5/release` (upstream's `ReleaseController`): interactive search
//! and grabbing.

use axum::Json;
use axum::body::Bytes;
use axum::extract::{RawQuery, State};
use axum::http::HeaderMap;
use chrono::Utc;
use denkeeper_api::{
    DownloadRejectionResource, OverrideReleaseResource, ReleaseDecisionResource,
    ReleaseEpisodeResource, ReleaseGrabResource, ReleaseHistoryResource, ReleaseInfoResource,
    ReleaseParsedInfoResource, ReleaseResource, ValidationFailure,
};
use denkeeper_db::history::{self, HistoryEntry, HistoryFilter};
use denkeeper_db::library::{self, EpisodeFilter, EpisodeView};
use denkeeper_parser::language::Language;
use denkeeper_parser::parsed_episode_info::ParsedEpisodeInfo;
use serde_json::{Value, json};

use crate::api::api_error::ApiError;
use crate::api::api_state::ApiState;
use crate::api::history_routes::season_history;
use crate::api::query::Query;
use crate::api::series_edit::read_body;
use crate::search::grab::{GrabError, GrabRequest, ReleaseSource, grab};
use crate::search::profile_specs::file_quality;
use crate::search::release_comparer::{HistoryRecord, release_grab};
use crate::search::release_search::{
    ReleaseDecision, SearchError, SearchTarget, interactive_search,
};
use crate::search::rss_sync::rss_releases;

/// How recently an episode aired to use the client's recent priority
/// (upstream's `IsRecentEpisode`).
const RECENT_DAYS: i64 = 14;

/// Searches for an episode (`episodeId`) or a season (`seriesId` and
/// `seasonNumber`); without either, upstream's `GetRss`: the feeds judged
/// as RSS, best first, nothing grabbed (D24, D192).
pub async fn search(
    State(api): State<ApiState>,
    RawQuery(raw): RawQuery,
) -> Result<Json<Vec<ReleaseResource>>, ApiError> {
    let query = Query::parse(raw.as_deref())?;
    let episode_id = query.int("episodeId")?;
    let series_id = query.int("seriesId")?;
    let season_number = query.int("seasonNumber")?;
    let target = match (episode_id, series_id, season_number) {
        (Some(id), _, _) => Some(SearchTarget::Episode(id)),
        (None, Some(series_id), Some(season_number)) => Some(SearchTarget::Season {
            series_id,
            season_number,
        }),
        (None, Some(_), None) | (None, None, Some(_)) => {
            return Err(ApiError::BadRequest(
                "seriesId and seasonNumber must be provided together".to_owned(),
            ));
        }
        (None, None, None) => None,
    };
    let decisions = match target {
        Some(target) => match interactive_search(&api.pool, target).await {
            Ok(decisions) => decisions,
            Err(SearchError::Failed(message)) => return Err(ApiError::BadRequest(message)),
            Err(SearchError::Database(error)) => return Err(error.into()),
        },
        None => rss_releases(&api.pool).await?,
    };
    api.releases.store(&decisions).await;

    let mut episode_ids: Vec<i32> = decisions
        .iter()
        .flat_map(|decision| decision.episode_ids.clone())
        .collect();
    episode_ids.sort_unstable();
    episode_ids.dedup();
    let views = if episode_ids.is_empty() {
        Vec::new()
    } else {
        let filter = EpisodeFilter {
            episode_ids: Some(episode_ids),
            ..EpisodeFilter::default()
        };
        library::episode_views(&api.pool, &filter).await?
    };
    // Upstream's `FindByEpisodeId` and `GetBySeason`; none for the feeds.
    let history = match target {
        Some(SearchTarget::Episode(episode_id)) => {
            let filter = HistoryFilter {
                episode_id: Some(episode_id),
                ..HistoryFilter::default()
            };
            history::history(&api.pool, &filter, false, i64::MAX, 0).await?
        }
        Some(SearchTarget::Season {
            series_id,
            season_number,
        }) => season_history(&api.pool, series_id, season_number, Vec::new()).await?,
        None => Vec::new(),
    };
    let records = history_records(&history);
    let mut resources = Vec::with_capacity(decisions.len());
    for (weight, decision) in decisions.iter().enumerate() {
        let mut resource = resource(decision, &views, i32::try_from(weight).unwrap_or(i32::MAX));
        if let Some(grab) = release_grab(&decision.release, &decision.indexer, &records) {
            resource.history = Some(ReleaseHistoryResource {
                grabbed: Some(grab.grabbed),
                failed: grab.failed,
            });
        }
        resources.push(resource);
    }
    Ok(Json(resources))
}

/// The series' history rows as the shared `AddHistory` reads them.
fn history_records(history: &[HistoryEntry]) -> Vec<HistoryRecord<'_>> {
    history
        .iter()
        .map(|row| HistoryRecord {
            event_type: &row.event_type,
            source_title: &row.source_title,
            date: row.date,
            download_id: row.download_id.as_deref(),
            data: &row.data,
        })
        .collect()
}

/// Upstream's `MapDecision`: `releaseWeight` is the place in the
/// prioritized list.
pub(crate) fn resource(
    decision: &ReleaseDecision,
    views: &[EpisodeView],
    weight: i32,
) -> ReleaseResource {
    let release = &decision.release;
    let age = Utc::now() - release.publish_date;
    let mut episodes: Vec<&EpisodeView> = Vec::new();
    for id in &decision.episode_ids {
        if let Some(view) = views.iter().find(|view| view.id == *id) {
            episodes.push(view);
        }
    }
    let mut languages = decision.languages.clone();
    if languages.is_empty() {
        languages.push(Language::UNKNOWN);
    }
    let mut rejections = Vec::with_capacity(decision.rejections.len());
    for rejection in &decision.rejections {
        rejections.push(DownloadRejectionResource {
            message: rejection.message.clone(),
            reason: rejection.reason.to_owned(),
            kind: if rejection.temporary {
                "temporary"
            } else {
                "permanent"
            }
            .to_owned(),
        });
    }
    ReleaseResource {
        id: 0,
        parsed_info: decision
            .parsed
            .as_ref()
            .map(ReleaseParsedInfoResource::from_parsed),
        release: ReleaseInfoResource {
            guid: release.guid.clone(),
            age: i32::try_from(age.num_days()).unwrap_or(i32::MAX),
            age_hours: age.num_seconds() as f64 / 3600.0,
            age_minutes: age.num_seconds() as f64 / 60.0,
            size: release.size,
            indexer_id: decision.indexer_id,
            indexer: decision.indexer.clone(),
            title: release.title.clone(),
            tvdb_id: release.tvdb_id,
            tv_rage_id: release.tvrage_id,
            imdb_id: release.imdb_id.clone(),
            publish_date: release.publish_date,
            comment_url: release.comment_url.clone(),
            download_url: release.download_url.clone(),
            info_url: release.info_url.clone(),
            magnet_url: release.magnet_url.clone(),
            info_hash: release.info_hash.clone(),
            seeders: release.seeders,
            leechers: match (release.peers, release.seeders) {
                (Some(peers), Some(seeders)) => Some(peers - seeders),
                _ => None,
            },
            protocol: release.protocol.as_str().to_owned(),
            indexer_flags: release.indexer_flags.0,
        },
        decision: ReleaseDecisionResource {
            approved: decision.approved(),
            temporarily_rejected: decision.temporarily_rejected(),
            rejected: !decision.approved(),
            rejections,
        },
        history: None,
        quality_weight: decision.quality_weight,
        languages,
        mapped_season_number: episodes.first().map(|episode| episode.season_number),
        mapped_episode_numbers: episodes
            .iter()
            .map(|episode| episode.episode_number)
            .collect(),
        mapped_absolute_episode_numbers: episodes
            .iter()
            .filter_map(|episode| episode.absolute_number)
            .collect(),
        mapped_series_id: decision.series_id,
        mapped_episode_info: episodes
            .iter()
            .map(|episode| ReleaseEpisodeResource {
                id: episode.id,
                season_number: episode.season_number,
                episode_number: episode.episode_number,
                absolute_episode_number: episode.absolute_number,
                title: episode.title.clone(),
            })
            .collect(),
        episode_requested: decision.episode_requested,
        download_allowed: decision.download_allowed,
        release_weight: weight,
        custom_formats: decision
            .custom_formats
            .iter()
            .map(|(id, name)| serde_json::json!({ "id": id, "name": name }))
            .collect(),
        custom_format_score: decision.custom_format_score,
    }
}

/// Grabs a release found by a search in the last 30 minutes. `override`
/// names the series and episodes it holds (D14's declared contents);
/// `searchInfo` helps when matching found none. 200 echoes the request.
pub async fn grab_release(
    State(api): State<ApiState>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Json<ReleaseGrabResource>, ApiError> {
    let request: ReleaseGrabResource = read_body(&headers, &body, "release")?;
    let guid = request
        .guid
        .as_deref()
        .filter(|guid| !guid.trim().is_empty());
    let mut failures = Vec::new();
    if guid.is_none() {
        failures.push(ValidationFailure::not_blank("Guid", json!(request.guid)));
    }
    if request.indexer_id <= 0 {
        failures.push(ValidationFailure::rule(
            "IndexerId",
            "GreaterThanValidator",
            "'Indexer Id' must be greater than '0'.".to_owned(),
            json!(request.indexer_id),
        ));
    }
    if !failures.is_empty() {
        return Err(ApiError::Validation(failures));
    }
    let Some(mut decision) = api
        .releases
        .find(request.indexer_id, guid.unwrap_or_default())
        .await
    else {
        tracing::debug!("release not in the cache; the 30 minutes probably passed");
        return Err(ApiError::Missing(
            "Couldn't find requested release in cache, try searching again".to_owned(),
        ));
    };

    let (series_id, episode_ids, declared) = contents(&api, &request, &decision).await?;
    if let Some(chosen) = &request.override_release {
        apply_override(&mut decision, chosen);
    }
    let filter = EpisodeFilter {
        series_ids: Some(vec![series_id]),
        episode_ids: Some(episode_ids.clone()),
        ..EpisodeFilter::default()
    };
    let views = library::episode_views(&api.pool, &filter).await?;
    if views.len() != episode_ids.len() {
        return Err(ApiError::BadRequest(
            "Episodes must belong to the series".to_owned(),
        ));
    }
    let recent_since = Utc::now() - chrono::Duration::days(RECENT_DAYS);
    let recent = views
        .iter()
        .any(|view| view.air_date_utc.is_some_and(|aired| aired >= recent_since));
    let series_tags = library::series_search_info(&api.pool, series_id)
        .await?
        .map(|series| series.tags)
        .unwrap_or_default();
    let grab_request = GrabRequest {
        decision,
        series_id,
        episode_ids,
        declared,
        download_client_id: request
            .override_release
            .as_ref()
            .and_then(|release| release.download_client_id),
        series_tags,
        recent,
        source: ReleaseSource::InteractiveSearch,
        version_id: None,
    };
    match grab(&api.pool, &grab_request).await {
        Ok(_) => Ok(Json(request)),
        Err(GrabError::Release(message) | GrabError::Gone(message)) => Err(ApiError::Conflict(
            format!("Getting release from indexer failed: {message}"),
        )),
        Err(GrabError::Client(message)) => Err(ApiError::Unavailable(message)),
        Err(GrabError::Planned) => Err(ApiError::Conflict(GrabError::Planned.to_string())),
        Err(GrabError::Database(error)) => Err(error.into()),
    }
}

/// Upstream's override (`ReleaseController.DownloadRelease`): the user's
/// quality in place of the parsed one and their languages in place of the
/// release's, each where given; a quality of no known id keeps the parsed
/// one, and languages of no known id are left out. A title that didn't
/// parse gets a bare reading to hold the quality, as upstream's decision
/// always has one (`DownloadDecisionMaker`).
fn apply_override(decision: &mut ReleaseDecision, chosen: &OverrideReleaseResource) {
    if let Some(quality) = chosen.quality.as_ref().and_then(file_quality) {
        let title = &decision.release.title;
        decision
            .parsed
            .get_or_insert_with(|| ParsedEpisodeInfo::new(title))
            .quality = quality;
    }
    if let Some(languages) = chosen.languages.as_ref().and_then(Value::as_array) {
        decision.languages = languages
            .iter()
            .filter_map(|language| language["id"].as_i64())
            .filter_map(|id| Language::by_id(i32::try_from(id).ok()?))
            .collect();
    }
}

/// The series and episodes the grab is for: declared by the user, matched
/// by the search, or taken from where the search started, in upstream's
/// order.
async fn contents(
    api: &ApiState,
    request: &ReleaseGrabResource,
    decision: &ReleaseDecision,
) -> Result<(i32, Vec<i32>, bool), ApiError> {
    if let Some(declared) = &request.override_release {
        let series_id = declared
            .series_id
            .ok_or_else(|| ApiError::BadRequest("override.seriesId must be provided".to_owned()))?;
        let episode_ids = declared
            .episode_ids
            .clone()
            .filter(|ids| !ids.is_empty())
            .ok_or_else(|| {
                ApiError::BadRequest("override.episodeIds must be provided".to_owned())
            })?;
        return Ok((series_id, episode_ids, true));
    }
    let search_episode = request
        .search_info
        .as_ref()
        .and_then(|info| info.episode_id);
    let Some(series_id) = decision
        .series_id
        .filter(|_| decision.download_allowed || !decision.episode_ids.is_empty())
    else {
        if let Some(episode_id) = search_episode {
            let filter = EpisodeFilter {
                episode_ids: Some(vec![episode_id]),
                ..EpisodeFilter::default()
            };
            if let Some(view) = library::episode_views(&api.pool, &filter).await?.first() {
                return Ok((view.series_id, vec![view.id], false));
            }
        }
        return Err(ApiError::Missing(
            "Unable to find matching series and episodes, will need to be manually provided"
                .to_owned(),
        ));
    };
    if !decision.episode_ids.is_empty() {
        return Ok((series_id, decision.episode_ids.clone(), false));
    }
    if let Some(episode_id) = search_episode {
        return Ok((series_id, vec![episode_id], false));
    }
    Err(ApiError::Missing(
        "Unable to parse episodes in the release, will need to be manually provided".to_owned(),
    ))
}
