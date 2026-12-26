//! `/api/v5/blocklist` (upstream's `BlocklistController`; D26): paged,
//! filtered by series and protocol; delete one or many.

use std::collections::HashMap;

use axum::Json;
use axum::body::Bytes;
use axum::extract::{Path, RawQuery, State};
use axum::http::{HeaderMap, StatusCode};
use denkeeper_api::{BlocklistBulkResource, BlocklistResource, PagingResource};
use denkeeper_db::blocklist::{self, BlocklistFilter, BlocklistSort};

use crate::api::api_error::ApiError;
use crate::api::api_state::ApiState;
use crate::api::query::{self, Query, SortDirection};
use crate::api::series_edit::read_body;
use crate::api::series_routes::series_resources;

/// Upstream's sort keys (case ignored); anything else sorts by date.
fn sort(key: Option<&str>) -> (BlocklistSort, &'static str) {
    query::pick_sort(
        key,
        [
            ("date", BlocklistSort::Date),
            ("indexer", BlocklistSort::Indexer),
            ("quality", BlocklistSort::Quality),
            ("series.sortTitle", BlocklistSort::SeriesSortTitle),
            ("sourceTitle", BlocklistSort::SourceTitle),
        ],
        (BlocklistSort::Date, "date"),
    )
}

/// Newest first by default.
pub async fn list(
    State(api): State<ApiState>,
    RawQuery(raw): RawQuery,
) -> Result<Json<PagingResource<BlocklistResource>>, ApiError> {
    let query = Query::parse(raw.as_deref())?;
    let paging = query.paging()?;
    let (sort, sort_key) = sort(query.text("sortKey"));
    let direction = query.sort_direction(SortDirection::Descending);
    let filter = BlocklistFilter {
        series_ids: query.ints("seriesIds")?,
        protocols: query.protocols("protocols")?,
    };
    let total = blocklist::blocklist_count(&api.pool, &filter).await?;
    let rows = blocklist::blocklist_page(
        &api.pool,
        &filter,
        sort,
        direction.is_ascending(),
        paging.limit(),
        paging.offset(),
    )
    .await?;
    let mut ids: Vec<i32> = rows.iter().map(|row| row.series_id).collect();
    ids.sort_unstable();
    ids.dedup();
    let series: HashMap<i32, _> = if ids.is_empty() {
        HashMap::new()
    } else {
        series_resources(&api.pool, Some(&ids))
            .await?
            .into_iter()
            .map(|resource| (resource.id, resource))
            .collect()
    };
    let records: Vec<BlocklistResource> = rows
        .into_iter()
        .filter_map(|row| {
            Some(BlocklistResource {
                series: series.get(&row.series_id)?.clone(),
                id: row.id,
                series_id: row.series_id,
                episode_ids: row.episode_ids,
                source_title: row.source_title,
                languages: row.languages,
                quality: row.quality,
                custom_formats: Vec::new(),
                date: row.date,
                protocol: row.protocol,
                indexer: row.indexer,
                message: row.message,
                source: row.source,
            })
        })
        .collect();
    Ok(Json(paging.resource(sort_key, direction, total, records)))
}

/// 204, also for an unknown id, as upstream.
pub async fn delete(
    State(api): State<ApiState>,
    Path(id): Path<i32>,
) -> Result<StatusCode, ApiError> {
    blocklist::delete_blocklist(&api.pool, &[id]).await?;
    Ok(StatusCode::NO_CONTENT)
}

pub async fn bulk_delete(
    State(api): State<ApiState>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<StatusCode, ApiError> {
    let request: BlocklistBulkResource = read_body(&headers, &body, "blocklist items")?;
    blocklist::delete_blocklist(&api.pool, &request.ids).await?;
    Ok(StatusCode::NO_CONTENT)
}
