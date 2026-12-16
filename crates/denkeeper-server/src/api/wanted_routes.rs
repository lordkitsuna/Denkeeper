//! `/api/v5/wanted/missing` and `/api/v5/wanted/cutoff`: upstream's
//! `Sonarr.Api.V5/Wanted` controllers (`EpisodeRepository.EpisodesWithoutFiles`,
//! `EpisodeCutoffService`).

use std::collections::HashMap;

use axum::Json;
use axum::extract::{Path, RawQuery, State};
use chrono::Utc;
use denkeeper_api::{EpisodeResource, PagingResource};
use denkeeper_db::library::{
    self, CutoffQualities, EpisodeFilter, WantedFilter, WantedOrder, WantedSort,
};
use denkeeper_parser::quality::{Quality, QualityModel};
use denkeeper_profiles::QualityProfile;

use crate::api::api_error::ApiError;
use crate::api::api_state::ApiState;
use crate::api::query::Query;
use crate::api::series_resources;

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
    include_images: bool,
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
            include_series: query.includes("series"),
            include_images: query.includes("images"),
        })
    }

    fn filter(&self) -> WantedFilter {
        WantedFilter {
            monitored: self.monitored,
            include_specials: self.include_specials,
            series_ids: self.series_ids.clone(),
            quality_profile_ids: self.quality_profile_ids.clone(),
            series_types: self.series_types.clone(),
            qualities: self.qualities.clone(),
        }
    }

    fn order(&self) -> WantedOrder {
        let page_size = i64::from(self.page_size);
        WantedOrder {
            sort: match self.sort_key {
                "episodes.lastSearchTime" => WantedSort::LastSearchTime,
                "series.sortTitle" => WantedSort::SeriesSortTitle,
                "quality" => WantedSort::Quality,
                _ => WantedSort::AiredAt,
            },
            descending: self.descending,
            limit: page_size,
            offset: (i64::from(self.page) - 1).saturating_mul(page_size),
        }
    }
}

/// Every `(profile, quality)` pair whose file would be below the profile's
/// cutoff (upstream's `QualitiesBelowCutoff`: quality only, custom formats
/// aside), with the quality's rank in the profile for the `quality` sort.
pub(crate) fn cutoff_qualities(profiles: &[QualityProfile]) -> CutoffQualities {
    let mut below = CutoffQualities::default();
    for profile in profiles {
        for quality in Quality::ALL {
            if profile.quality_cutoff_not_met(&QualityModel::new(quality), None) {
                let rank = profile.index_of(quality.id, false).index;
                below.profile_ids.push(profile.id);
                below.quality_ids.push(quality.id);
                below.ranks.push(i32::try_from(rank).unwrap_or(i32::MAX));
            }
        }
    }
    below
}

async fn page(
    api: &ApiState,
    list: List,
    query: WantedQuery,
) -> Result<PagingResource<EpisodeResource>, ApiError> {
    let filter = query.filter();
    let order = query.order();
    let below = match list {
        List::Missing => CutoffQualities::default(),
        List::Cutoff => {
            cutoff_qualities(&denkeeper_db::profiles::quality_profiles(&api.pool).await?)
        }
    };
    let found = match list {
        List::Missing => library::missing_page(&api.pool, &filter, order, Utc::now()).await?,
        List::Cutoff => library::cutoff_page(&api.pool, &filter, &below, order).await?,
    };
    let records = resources(
        api,
        &found.episode_ids,
        query.include_series,
        query.include_images,
    )
    .await?;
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
        total_records: i32::try_from(found.total).unwrap_or(i32::MAX),
        records,
    })
}

/// The episodes in `ids`' order, with their series when asked.
pub(crate) async fn resources(
    api: &ApiState,
    ids: &[i32],
    include_series: bool,
    include_images: bool,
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
        .map(|view| {
            let resource = if include_images {
                EpisodeResource::with_images(view)
            } else {
                EpisodeResource::from_view(view)
            };
            (view.id, resource)
        })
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
/// whether or not it is in the list, with its images.
pub async fn episode(
    State(api): State<ApiState>,
    Path(id): Path<i32>,
) -> Result<Json<EpisodeResource>, ApiError> {
    resources(&api, &[id], false, true)
        .await?
        .pop()
        .map(Json)
        .ok_or(ApiError::NotFound)
}

#[cfg(test)]
mod tests {
    use super::*;
    use denkeeper_profiles::default_profiles;

    #[test]
    fn qualities_below_the_cutoff_carry_their_rank() {
        let mut profile = default_profiles()
            .into_iter()
            .find(|profile| profile.name == "HD - 720p/1080p")
            .unwrap();
        profile.id = 7;
        let below = cutoff_qualities(std::slice::from_ref(&profile));
        let rank = |quality: Quality| {
            below
                .quality_ids
                .iter()
                .position(|id| *id == quality.id)
                .map(|at| below.ranks[at])
        };
        assert_eq!(
            rank(Quality::SDTV),
            Some(i32::try_from(profile.index_of(Quality::SDTV.id, false).index).unwrap()),
            "SDTV is below an HDTV-720p cutoff, at its place in the profile"
        );
        assert_eq!(rank(Quality::HDTV_720P), None, "the cutoff itself is met");
        assert_eq!(rank(Quality::BLURAY_1080P), None, "above the cutoff is met");
        assert!(below.profile_ids.iter().all(|id| *id == 7), "one profile");
    }
}
