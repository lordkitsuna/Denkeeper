//! Radarr's `/api/v3/blocklist` (`BlocklistController`; D136): paged,
//! filtered by movie and protocol, per movie; delete one or many.

use axum::Json;
use axum::body::Bytes;
use axum::extract::{Path, RawQuery, State};
use axum::http::HeaderMap;
use denkeeper_api::{BlocklistBulkResource, MovieBlocklistResource, PagingResource};
use denkeeper_db::movies::{self, MovieBlocklistFilter, MovieBlocklistRow, MovieBlocklistSort};
use serde_json::{Value, json};

use crate::api::api_error::ApiError;
use crate::api::api_state::ApiState;
use crate::api::movie_history_routes::{RecordedMovies, languages_json};
use crate::api::movie_release_routes::quality_json;
use crate::api::query::Query;
use crate::api::series_edit::read_body;
use crate::movie_search::movie_decision::{Recording, stored_quality};

/// Radarr's sort keys (case ignored); anything else is the date.
fn sort(key: Option<&str>) -> (MovieBlocklistSort, &'static str) {
    let key = key.map(str::trim).unwrap_or_default();
    [
        ("date", MovieBlocklistSort::Date),
        ("indexer", MovieBlocklistSort::Indexer),
        ("languages", MovieBlocklistSort::Languages),
        ("movieMetadata.sortTitle", MovieBlocklistSort::SortTitle),
        ("quality", MovieBlocklistSort::Quality),
        ("sourceTitle", MovieBlocklistSort::SourceTitle),
    ]
    .into_iter()
    .find(|(name, _)| name.eq_ignore_ascii_case(key))
    .map_or((MovieBlocklistSort::Date, "date"), |(name, sort)| {
        (sort, name)
    })
}

/// `DownloadProtocol` names or Radarr's numbers (1, 2).
fn protocols(query: &Query) -> Result<Vec<String>, ApiError> {
    query
        .texts("protocols")
        .into_iter()
        .map(|text| {
            let text = text.trim();
            if text.eq_ignore_ascii_case("usenet") || text == "1" {
                Ok("usenet".to_owned())
            } else if text.eq_ignore_ascii_case("torrent") || text == "2" {
                Ok("torrent".to_owned())
            } else {
                Err(ApiError::BadRequest(format!(
                    "The value '{text}' is not valid for protocols."
                )))
            }
        })
        .collect()
}

/// Newest first by default.
pub async fn list(
    State(api): State<ApiState>,
    RawQuery(raw): RawQuery,
) -> Result<Json<PagingResource<MovieBlocklistResource>>, ApiError> {
    let query = Query::parse(raw.as_deref())?;
    let page = query.int("page")?.unwrap_or(1).max(1);
    let page_size = query.int("pageSize")?.unwrap_or(10).max(1);
    let (sort, sort_key) = sort(query.text("sortKey"));
    let ascending = query
        .text("sortDirection")
        .is_some_and(|direction| direction.trim().eq_ignore_ascii_case("ascending"));
    let filter = MovieBlocklistFilter {
        movie_ids: query.ints("movieIds")?,
        protocols: protocols(&query)?,
    };
    let total = movies::movie_blocklist_count(&api.pool, &filter).await?;
    let rows = movies::movie_blocklist_page(
        &api.pool,
        &filter,
        sort,
        ascending,
        i64::from(page_size),
        i64::from(page - 1) * i64::from(page_size),
    )
    .await?;
    Ok(Json(PagingResource {
        page,
        page_size,
        sort_key: Some(sort_key.to_owned()),
        sort_direction: if ascending { "ascending" } else { "descending" }.to_owned(),
        total_records: i32::try_from(total).unwrap_or(i32::MAX),
        records: resources(&api, rows).await?,
    }))
}

/// One movie's rows, newest first.
pub async fn movie(
    State(api): State<ApiState>,
    RawQuery(raw): RawQuery,
) -> Result<Json<Vec<MovieBlocklistResource>>, ApiError> {
    let query = Query::parse(raw.as_deref())?;
    let movie_id = query.int("movieId")?.unwrap_or(0);
    let rows = movies::movie_blocklist_of(&api.pool, movie_id).await?;
    Ok(Json(resources(&api, rows).await?))
}

/// Radarr's `MapToResource`: the movie always, the formats as the row
/// records the release.
async fn resources(
    api: &ApiState,
    rows: Vec<MovieBlocklistRow>,
) -> Result<Vec<MovieBlocklistResource>, ApiError> {
    let ids: Vec<i32> = rows.iter().map(|row| row.movie_id).collect();
    let movies = RecordedMovies::load(api, &ids).await?;
    let resources = movies.resources(api).await?;
    Ok(rows
        .into_iter()
        .filter_map(|row| {
            let movie = resources.get(&row.movie_id)?.clone();
            let quality = stored_quality(
                row.quality_id,
                row.revision_version,
                row.revision_real,
                row.revision_is_repack,
            );
            let (custom_formats, _) = movies.formats(
                row.movie_id,
                &Recording {
                    title: &row.source_title,
                    quality,
                    languages: &row.languages,
                    size: row.size.unwrap_or(0),
                    indexer_flags: row.indexer_flags,
                    indexer: row.indexer.as_deref(),
                },
            );
            Some(MovieBlocklistResource {
                id: row.id,
                movie_id: row.movie_id,
                languages: languages_json(&row.languages),
                quality: quality_json(&quality),
                custom_formats,
                date: row.date,
                protocol: row.protocol,
                indexer: row.indexer,
                message: row.message,
                source_title: row.source_title,
                movie,
            })
        })
        .collect())
}

/// 200 with no body, also for an unknown id, as Radarr.
pub async fn delete(State(api): State<ApiState>, Path(id): Path<i32>) -> Result<(), ApiError> {
    movies::delete_movie_blocklist(&api.pool, &[id]).await?;
    Ok(())
}

/// 200 with `{}`, as Radarr.
pub async fn bulk_delete(
    State(api): State<ApiState>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Json<Value>, ApiError> {
    let request: BlocklistBulkResource = read_body(&headers, &body, "blocklist items")?;
    movies::delete_movie_blocklist(&api.pool, &request.ids).await?;
    Ok(Json(json!({})))
}
