//! `/api/v5/wanted/missing` and `/api/v5/wanted/cutoff`: upstream's
//! `Sonarr.Api.V5/Wanted` controllers (`EpisodeRepository.EpisodesWithoutFiles`,
//! `EpisodeCutoffService`).

use std::collections::HashMap;

use axum::Json;
use axum::extract::{Path, RawQuery, State};
use chrono::{DateTime, TimeDelta, Utc};
use sonarr_api::{EpisodeResource, PagingResource};
use sonarr_db::library::{self, EpisodeFilter, WantedCandidate};
use sonarr_profiles::QualityProfile;

use crate::api::api_error::ApiError;
use crate::api::api_state::ApiState;
use crate::api::query::Query;
use crate::api::series_resources;
use crate::search::profile_specs;

/// Upstream's allowed sort keys (`quality` only for cutoff unmet).
const MISSING_SORT_KEYS: &[&str] = &[
    "episodes.airDateUtc",
    "episodes.lastSearchTime",
    "series.sortTitle",
];
const CUTOFF_SORT_KEYS: &[&str] = &[
    "episodes.airDateUtc",
    "episodes.lastSearchTime",
    "series.sortTitle",
    "quality",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum List {
    Missing,
    Cutoff,
}

/// The query both lists share.
struct WantedQuery {
    page: i32,
    page_size: i32,
    sort_key: &'static str,
    descending: bool,
    monitored: bool,
    include_specials: bool,
    series_ids: Vec<i32>,
    quality_profile_ids: Vec<i32>,
    series_types: Vec<String>,
    qualities: Vec<i32>,
    include_series: bool,
}

impl WantedQuery {
    fn parse(raw: Option<&str>, list: List) -> Result<Self, ApiError> {
        let query = Query::parse(raw)?;
        let keys = match list {
            List::Missing => MISSING_SORT_KEYS,
            List::Cutoff => CUTOFF_SORT_KEYS,
        };
        let sort_key = query
            .text("sortKey")
            .and_then(|key| {
                keys.iter()
                    .find(|known| known.eq_ignore_ascii_case(key.trim()))
            })
            .copied()
            .unwrap_or("episodes.airDateUtc");
        Ok(Self {
            page: query.int("page")?.unwrap_or(1).max(1),
            page_size: query.int("pageSize")?.unwrap_or(10).max(1),
            sort_key,
            descending: query
                .text("sortDirection")
                .is_some_and(|direction| direction.trim().eq_ignore_ascii_case("descending")),
            monitored: query.bool("monitored", true)?,
            // Upstream's cutoff list never includes specials.
            include_specials: list == List::Missing && query.bool("includeSpecials", true)?,
            series_ids: query.ints("seriesIds")?,
            quality_profile_ids: query.ints("qualityProfileIds")?,
            series_types: query
                .texts("seriesType")
                .into_iter()
                .map(|kind| kind.trim().to_ascii_lowercase())
                .collect(),
            qualities: query.ints("quality")?,
            include_series: query
                .texts("includeSubresources")
                .iter()
                .any(|name| name.trim().eq_ignore_ascii_case("series")),
        })
    }

    /// Upstream's filters other than missing/cutoff themselves.
    fn keeps(&self, candidate: &WantedCandidate) -> bool {
        let monitored = candidate.episode_monitored && candidate.series_monitored;
        monitored == self.monitored
            && (self.include_specials || candidate.season_number >= 1)
            && (self.series_ids.is_empty() || self.series_ids.contains(&candidate.series_id))
            && (self.quality_profile_ids.is_empty()
                || self
                    .quality_profile_ids
                    .contains(&candidate.quality_profile_id))
            && (self.series_types.is_empty()
                || self
                    .series_types
                    .iter()
                    .any(|kind| kind.eq_ignore_ascii_case(&candidate.series_type)))
    }
}

/// Upstream's `AirDateUtc + Series.Runtime <= now`: over by now.
fn has_aired(candidate: &WantedCandidate, now: DateTime<Utc>) -> bool {
    candidate
        .aired_at()
        .is_some_and(|aired| aired + TimeDelta::minutes(i64::from(candidate.series_runtime)) <= now)
}

/// The file's quality id when it's below its profile's cutoff (upstream's
/// `QualitiesBelowCutoff`: quality only, custom formats aside).
fn below_cutoff(
    candidate: &WantedCandidate,
    profiles: &HashMap<i32, QualityProfile>,
) -> Option<i32> {
    let profile = profiles.get(&candidate.quality_profile_id)?;
    let quality = profile_specs::file_quality(candidate.file_quality.as_ref()?)?;
    profile
        .quality_cutoff_not_met(&quality, None)
        .then_some(quality.quality.id)
}

async fn page(
    api: &ApiState,
    list: List,
    query: WantedQuery,
) -> Result<PagingResource<EpisodeResource>, ApiError> {
    let now = Utc::now();
    let candidates = library::wanted_candidates(&api.pool, list == List::Cutoff).await?;
    let profiles: HashMap<i32, QualityProfile> = sonarr_db::profiles::quality_profiles(&api.pool)
        .await?
        .into_iter()
        .map(|profile| (profile.id, profile))
        .collect();
    // (candidate, quality rank for the `quality` sort)
    let mut chosen: Vec<(&WantedCandidate, usize)> = Vec::new();
    for candidate in &candidates {
        if !query.keeps(candidate) {
            continue;
        }
        match list {
            List::Missing if has_aired(candidate, now) => chosen.push((candidate, 0)),
            List::Missing => {}
            List::Cutoff => {
                let Some(quality) = below_cutoff(candidate, &profiles) else {
                    continue;
                };
                if !query.qualities.is_empty() && !query.qualities.contains(&quality) {
                    continue;
                }
                let rank = profiles
                    .get(&candidate.quality_profile_id)
                    .map_or(0, |profile| profile.index_of(quality, false).index);
                chosen.push((candidate, rank));
            }
        }
    }
    chosen.sort_by(|(a, rank_a), (b, rank_b)| {
        let order = match query.sort_key {
            "episodes.lastSearchTime" => a.last_search_time.cmp(&b.last_search_time),
            "series.sortTitle" => a
                .series_sort_title
                .cmp(&b.series_sort_title)
                .then(a.aired_at().cmp(&b.aired_at())),
            "quality" => rank_a.cmp(rank_b),
            _ => a.aired_at().cmp(&b.aired_at()),
        }
        .then(a.episode_id.cmp(&b.episode_id));
        if query.descending {
            order.reverse()
        } else {
            order
        }
    });
    let total = chosen.len();
    let skip =
        usize::try_from((query.page - 1).saturating_mul(query.page_size)).unwrap_or(usize::MAX);
    let take = usize::try_from(query.page_size).unwrap_or(usize::MAX);
    let ids: Vec<i32> = chosen
        .iter()
        .skip(skip)
        .take(take)
        .map(|(candidate, _)| candidate.episode_id)
        .collect();
    let records = resources(api, &ids, query.include_series).await?;
    Ok(PagingResource {
        page: query.page,
        page_size: query.page_size,
        sort_key: Some(query.sort_key.to_owned()),
        sort_direction: if query.descending {
            "descending"
        } else {
            "ascending"
        }
        .to_owned(),
        total_records: i32::try_from(total).unwrap_or(i32::MAX),
        records,
    })
}

/// The episodes in `ids`' order, with their series when asked.
pub(crate) async fn resources(
    api: &ApiState,
    ids: &[i32],
    include_series: bool,
) -> Result<Vec<EpisodeResource>, ApiError> {
    if ids.is_empty() {
        return Ok(Vec::new());
    }
    let filter = EpisodeFilter {
        episode_ids: Some(ids.to_vec()),
        ..EpisodeFilter::default()
    };
    let views = library::episode_views(&api.pool, &filter).await?;
    let mut by_id: HashMap<i32, EpisodeResource> = views
        .iter()
        .map(|view| (view.id, EpisodeResource::from_view(view)))
        .collect();
    if include_series {
        let mut series_ids: Vec<i32> = by_id.values().map(|episode| episode.series_id).collect();
        series_ids.sort_unstable();
        series_ids.dedup();
        let series: HashMap<i32, _> = series_resources(&api.pool, Some(&series_ids))
            .await?
            .into_iter()
            .map(|series| (series.id, series))
            .collect();
        for episode in by_id.values_mut() {
            episode.series = series.get(&episode.series_id).cloned().map(Box::new);
        }
    }
    Ok(ids.iter().filter_map(|id| by_id.remove(id)).collect())
}

pub async fn missing(
    State(api): State<ApiState>,
    RawQuery(raw): RawQuery,
) -> Result<Json<PagingResource<EpisodeResource>>, ApiError> {
    let query = WantedQuery::parse(raw.as_deref(), List::Missing)?;
    Ok(Json(page(&api, List::Missing, query).await?))
}

pub async fn cutoff(
    State(api): State<ApiState>,
    RawQuery(raw): RawQuery,
) -> Result<Json<PagingResource<EpisodeResource>>, ApiError> {
    let query = WantedQuery::parse(raw.as_deref(), List::Cutoff)?;
    Ok(Json(page(&api, List::Cutoff, query).await?))
}

/// `GET /api/v5/wanted/{missing,cutoff}/{id}`: upstream returns the episode
/// whether or not it is in the list.
pub async fn episode(
    State(api): State<ApiState>,
    Path(id): Path<i32>,
) -> Result<Json<EpisodeResource>, ApiError> {
    resources(&api, &[id], false)
        .await?
        .pop()
        .map(Json)
        .ok_or(ApiError::NotFound)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn candidate(aired: &str, runtime: i32) -> WantedCandidate {
        WantedCandidate {
            episode_id: 1,
            series_id: 1,
            season_number: 1,
            air_date: None,
            air_date_utc: Some(aired.parse().unwrap()),
            series_runtime: runtime,
            last_search_time: None,
            episode_monitored: true,
            series_monitored: true,
            series_sort_title: "t".to_owned(),
            quality_profile_id: 1,
            series_type: "standard".to_owned(),
            episode_file_id: None,
            file_quality: None,
        }
    }

    #[test]
    fn an_episode_is_missing_once_it_has_finished_airing() {
        let now: DateTime<Utc> = "2026-01-01T20:30:00Z".parse().unwrap();
        assert!(has_aired(&candidate("2026-01-01T20:00:00Z", 30), now));
        assert!(
            !has_aired(&candidate("2026-01-01T20:01:00Z", 30), now),
            "still on air"
        );
    }
}
