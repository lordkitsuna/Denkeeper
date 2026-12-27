//! `/api/v5/series` reads and `/api/v5/series/lookup` (upstream's
//! `Sonarr.Api.V5/Series/SeriesController.cs`, `SeriesLookupController.cs`).

use axum::Json;
use axum::extract::{Path, RawQuery, State};
use chrono::Utc;
use denkeeper_api::SeriesResource;
use denkeeper_db::library::{self, ExternalProvider, SeriesType};
use denkeeper_db::sqlx::PgPool;
use denkeeper_parser::language::Language;
use serde_json::{Value, json};

use crate::api::api_error::ApiError;
use crate::api::api_state::ApiState;
use crate::api::query::Query;
use crate::naming_inputs;
use denkeeper_organizer::file_name_builder;

/// Every series, or with `tvdbId` the one with that TVDB id (an empty list when
/// none has it). `includeSubresources=seasonImages` adds each season's
/// poster (D90).
pub async fn list(
    State(api): State<ApiState>,
    RawQuery(raw): RawQuery,
) -> Result<Json<Vec<SeriesResource>>, ApiError> {
    let query = Query::parse(raw.as_deref())?;
    let tvdb_id = query.int("tvdbId")?;
    let mut resources =
        series_resources_with(&api.pool, None, query.includes("seasonImages")).await?;
    if let Some(tvdb_id) = tvdb_id {
        resources.retain(|series| series.tvdb_id == tvdb_id);
    }
    Ok(Json(with_local_covers(&api, resources).await?))
}

/// Upstream's `ConvertToLocalUrls` on the series the controller returns:
/// each stored cover's local address (D67).
async fn with_local_covers(
    api: &ApiState,
    mut resources: Vec<SeriesResource>,
) -> Result<Vec<SeriesResource>, ApiError> {
    let url_base = api.url_base.clone();
    tokio::task::spawn_blocking(move || {
        let root = crate::media_cover::root_folder();
        for resource in &mut resources {
            crate::media_cover::add_local_urls(&mut resource.images, &url_base, &root, resource.id);
        }
        resources
    })
    .await
    .map_err(|error| ApiError::Internal(format!("cover check failed: {error}")))
}

pub async fn get(
    State(api): State<ApiState>,
    Path(id): Path<i32>,
    RawQuery(raw): RawQuery,
) -> Result<Json<SeriesResource>, ApiError> {
    let query = Query::parse(raw.as_deref())?;
    let resources =
        series_resources_with(&api.pool, Some(&[id]), query.includes("seasonImages")).await?;
    with_local_covers(&api, resources)
        .await?
        .into_iter()
        .next()
        .map(Json)
        .ok_or(ApiError::NotFound)
}

/// `GET /api/v5/series/{id}/folder`: the folder the naming settings give
/// the series (upstream's `SeriesFolderController.GetFolder`), 404 for an
/// unknown series.
///
/// Upstream names the folder from the series' translation into `language`
/// when it has one, else from its title. Series keep no translations or
/// language of their own here (D52), and the stored title is TMDB's
/// English one, so the folder always comes from the title. The language
/// is the one asked for when upstream knows it (upstream's answer for a
/// series without that translation), else English, the title's.
pub async fn folder(
    State(api): State<ApiState>,
    Path(id): Path<i32>,
    RawQuery(raw): RawQuery,
) -> Result<Json<Value>, ApiError> {
    let query = Query::parse(raw.as_deref())?;
    let language = query
        .int("language")?
        .and_then(Language::by_id)
        .unwrap_or(Language::ENGLISH);
    let info = library::series_search_info(&api.pool, id)
        .await?
        .ok_or(ApiError::NotFound)?;
    let folder =
        naming_inputs::series_folder(&api.pool, &naming_inputs::naming_series(&info)).await?;
    Ok(Json(json!({"language": language, "folder": folder})))
}

/// TMDB candidates for `term`; series already in the library come back as
/// their library resource, as upstream. `language` is accepted and ignored
/// (D16).
pub async fn lookup(
    State(api): State<ApiState>,
    RawQuery(raw): RawQuery,
) -> Result<Json<Vec<SeriesResource>>, ApiError> {
    let query = Query::parse(raw.as_deref())?;
    let term = query.text("term").unwrap_or("");
    let Some(tmdb) = &api.tmdb else {
        return Err(ApiError::Unavailable(
            "Series lookup needs TMDB: set [metadata] tmdb_api_key or DENKEEPER_TMDB_API_KEY"
                .to_owned(),
        ));
    };
    let candidates = denkeeper_metadata::lookup_series(tmdb, term)
        .await
        .map_err(|error| {
            tracing::warn!(%error, "series lookup failed at TMDB");
            ApiError::Unavailable(format!("TMDB lookup failed: {error}"))
        })?;
    let mut in_library = Vec::with_capacity(candidates.len());
    for candidate in &candidates {
        let id = library::series_by_external_id(
            &api.pool,
            ExternalProvider::Tmdb,
            &candidate.tmdb_id.to_string(),
        )
        .await?;
        in_library.push(id);
    }
    let library_ids: Vec<i32> = in_library.iter().flatten().copied().collect();
    let mut library_resources = if library_ids.is_empty() {
        Vec::new()
    } else {
        series_resources(&api.pool, Some(&library_ids)).await?
    };
    let naming = denkeeper_db::naming_settings::naming_config(&api.pool).await?;
    let mut resources = Vec::with_capacity(candidates.len());
    for (candidate, id) in candidates.iter().zip(in_library) {
        let known = id.and_then(|id| {
            let index = library_resources
                .iter()
                .position(|series| series.id == id)?;
            Some(library_resources.swap_remove(index))
        });
        resources.push(known.unwrap_or_else(|| {
            let mut resource = SeriesResource::from_candidate(
                candidate.tmdb_id,
                &candidate.title_slug,
                &candidate.metadata,
            );
            // The folder it would get, as upstream's lookup shows it.
            resource.folder = Some(file_name_builder::series_folder(
                &naming,
                &naming_inputs::new_series(
                    &candidate.metadata.title,
                    candidate.metadata.year,
                    SeriesType::Standard,
                    0,
                    candidate.tmdb_id,
                ),
            ));
            resource
        }));
    }
    Ok(Json(resources))
}

/// Library series as resources: four queries however many series.
pub async fn series_resources(
    pool: &PgPool,
    ids: Option<&[i32]>,
) -> Result<Vec<SeriesResource>, ApiError> {
    series_resources_with(pool, ids, false).await
}

/// [`series_resources`], with each season's images when
/// `include_season_images` (upstream's `SeriesSubresource.SeasonImages`).
pub async fn series_resources_with(
    pool: &PgPool,
    ids: Option<&[i32]>,
    include_season_images: bool,
) -> Result<Vec<SeriesResource>, ApiError> {
    let today = Utc::now().date_naive();
    let views = library::series_views(pool, ids).await?;
    let seasons = library::season_views(pool, ids).await?;
    let statistics = library::season_statistics(pool, ids, today).await?;
    let season_types = library::season_type_views(pool, ids).await?;
    // Each list comes ordered by series id; hand every series its own rows
    // (filtering the whole lists per series was quadratic: 300 ms for 3,000
    // series, D34).
    Ok(views
        .iter()
        .map(|view| {
            let own_seasons = rows_of(&seasons, view.id, |row| row.series_id);
            let mut resource = SeriesResource::from_views(
                view,
                own_seasons,
                rows_of(&statistics, view.id, |row| row.series_id),
                rows_of(&season_types, view.id, |row| row.series_id),
            );
            if include_season_images {
                for season in &mut resource.seasons {
                    season.images = own_seasons
                        .iter()
                        .find(|row| row.season_number == season.season_number)
                        .map(|row| row.images.clone());
                }
            }
            resource
        })
        .collect())
}

/// The rows of `rows` (ordered by series id) that belong to `id`.
fn rows_of<T>(rows: &[T], id: i32, series_id: impl Fn(&T) -> i32) -> &[T] {
    let start = rows.partition_point(|row| series_id(row) < id);
    let end = start + rows[start..].partition_point(|row| series_id(row) == id);
    &rows[start..end]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rows_of_takes_one_series_from_an_ordered_list() {
        let rows = [(1, 'a'), (2, 'b'), (2, 'c'), (4, 'd')];
        let series = |row: &(i32, char)| row.0;
        assert_eq!(rows_of(&rows, 2, series), [(2, 'b'), (2, 'c')]);
        assert_eq!(rows_of(&rows, 3, series), []);
        assert_eq!(rows_of(&rows, 4, series), [(4, 'd')]);
        assert_eq!(rows_of(&rows, 9, series), []);
    }
}
