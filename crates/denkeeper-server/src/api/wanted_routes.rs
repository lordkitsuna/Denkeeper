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

use crate::api::api_error::ApiError;
use crate::api::api_state::ApiState;
use crate::api::query::{self, Paging, Query, SortDirection};
use crate::api::series_resources;
use crate::search::cutoff_unmet::cutoff_qualities;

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
    paging: Paging,
    sort_key: &'static str,
    direction: SortDirection,
    monitored: bool,
    include_specials: bool,
    series_ids: Vec<i32>,
    quality_profile_ids: Vec<i32>,
    series_types: Vec<String>,
    qualities: Vec<i32>,
    series_tags: Vec<i32>,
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
        let sort_key = query::pick_key(query.text("sortKey"), keys, "episodes.airDateUtc");
        Ok(Self {
            paging: query.paging()?,
            sort_key,
            direction: query.sort_direction(SortDirection::Ascending),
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
            series_tags: query.ints("seriesTags")?,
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
            series_tags: self.series_tags.clone(),
        }
    }

    fn order(&self) -> WantedOrder {
        let page_size = i64::from(self.paging.page_size);
        WantedOrder {
            sort: match self.sort_key {
                "episodes.lastSearchTime" => WantedSort::LastSearchTime,
                "series.sortTitle" => WantedSort::SeriesSortTitle,
                "quality" => WantedSort::Quality,
                _ => WantedSort::AiredAt,
            },
            descending: self.direction == SortDirection::Descending,
            limit: page_size,
            offset: (i64::from(self.paging.page) - 1).saturating_mul(page_size),
        }
    }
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
    Ok(query
        .paging
        .resource(query.sort_key, query.direction, found.total, records))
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
