//! `/api/v5/release` (upstream's `ReleaseController`): interactive search
//! and grabbing.

use axum::Json;
use axum::extract::{RawQuery, State};
use chrono::Utc;
use sonarr_api::{
    DownloadRejectionResource, ReleaseDecisionResource, ReleaseEpisodeResource,
    ReleaseInfoResource, ReleaseParsedInfoResource, ReleaseResource,
};
use sonarr_db::library::{self, EpisodeFilter, EpisodeView};
use sonarr_parser::language::Language;

use crate::api::api_error::ApiError;
use crate::api::api_state::ApiState;
use crate::api::query::Query;
use crate::search::release_search::{
    ReleaseDecision, SearchError, SearchTarget, interactive_search, quality_rank,
};

/// Searches for an episode (`episodeId`) or a season (`seriesId` and
/// `seasonNumber`). The RSS listing without either comes with RSS sync
/// (7d); until then it is a 400.
pub async fn search(
    State(api): State<ApiState>,
    RawQuery(raw): RawQuery,
) -> Result<Json<Vec<ReleaseResource>>, ApiError> {
    let query = Query::parse(raw.as_deref())?;
    let episode_id = query.int("episodeId")?;
    let series_id = query.int("seriesId")?;
    let season_number = query.int("seasonNumber")?;
    let target = match (episode_id, series_id, season_number) {
        (Some(id), _, _) => SearchTarget::Episode(id),
        (None, Some(series_id), Some(season_number)) => SearchTarget::Season {
            series_id,
            season_number,
        },
        (None, Some(_), None) | (None, None, Some(_)) => {
            return Err(ApiError::BadRequest(
                "seriesId and seasonNumber must be provided together".to_owned(),
            ));
        }
        (None, None, None) => {
            return Err(ApiError::BadRequest(
                "Listing the RSS feeds isn't supported yet: search with episodeId, or seriesId and seasonNumber"
                    .to_owned(),
            ));
        }
    };
    let decisions = match interactive_search(&api.pool, target).await {
        Ok(decisions) => decisions,
        Err(SearchError::Failed(message)) => return Err(ApiError::BadRequest(message)),
        Err(SearchError::Database(error)) => return Err(error.into()),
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
    let mut resources = Vec::with_capacity(decisions.len());
    for (weight, decision) in decisions.iter().enumerate() {
        resources.push(resource(
            decision,
            &views,
            i32::try_from(weight).unwrap_or(i32::MAX),
        ));
    }
    Ok(Json(resources))
}

/// Upstream's `MapDecision`: `releaseWeight` is the place in the
/// prioritized list.
fn resource(decision: &ReleaseDecision, views: &[EpisodeView], weight: i32) -> ReleaseResource {
    let release = &decision.release;
    let age = Utc::now() - release.publish_date;
    let mut episodes: Vec<&EpisodeView> = Vec::new();
    for id in &decision.episode_ids {
        if let Some(view) = views.iter().find(|view| view.id == *id) {
            episodes.push(view);
        }
    }
    let mut languages = decision
        .parsed
        .as_ref()
        .map(|parsed| parsed.languages.clone())
        .unwrap_or_default();
    let unknown = languages
        .iter()
        .all(|language| *language == Language::UNKNOWN);
    if unknown && !release.languages.is_empty() {
        languages.clone_from(&release.languages);
    }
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
        quality_weight: quality_rank(decision),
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
        custom_formats: Vec::new(),
        custom_format_score: 0,
    }
}
