//! Radarr's `/api/v3/importlist/movie` (`ImportListMoviesController`;
//! D162): discover, the movies the enabled lists name (with TMDB's
//! trending and popular movies when asked), and adding movies from it.

use std::collections::HashSet;

use axum::Json;
use axum::body::Bytes;
use axum::extract::{RawQuery, State};
use axum::http::HeaderMap;
use chrono::Utc;
use denkeeper_api::{ImportListMoviesResource, MovieRequest, MovieResource};
use denkeeper_db::commands::command_names;
use denkeeper_db::commands::{Priority, Trigger};
use denkeeper_db::movies;
use denkeeper_metadata::{DiscoverSource, MovieCandidate};
use serde_json::Value;

use crate::api::api_error::ApiError;
use crate::api::api_state::ApiState;
use crate::api::body::read_body;
use crate::api::movie_routes::{candidate_resource, profile_exists, resources, tmdb};
use crate::api::query::Query;
use crate::movie_adding::{self, MovieAddChoices, MovieFolder};

/// `GET /api/v3/importlist/movie`: Radarr's `GetDiscoverMovies`. TMDB's
/// trending (`includeTrending`) and popular (`includePopular`) movies
/// first, then the enabled lists' movies, once per TMDB id with every
/// list naming it. Recommendations come from Radarr's own metadata
/// server: `includeRecommendations` adds none here.
pub async fn list(
    State(api): State<ApiState>,
    RawQuery(raw): RawQuery,
) -> Result<Json<Vec<ImportListMoviesResource>>, ApiError> {
    let query = Query::parse(raw.as_deref())?;
    let naming = movies::movie_naming_config(&api.pool).await?;
    let now = Utc::now();
    let shown = |candidate: &MovieCandidate| {
        ImportListMoviesResource::from_movie(candidate_resource(candidate, &naming, now))
    };
    let mut found: Vec<ImportListMoviesResource> = Vec::new();
    for (name, source) in [
        ("includeTrending", DiscoverSource::Trending),
        ("includePopular", DiscoverSource::Popular),
    ] {
        if !query.bool(name, false)? {
            continue;
        }
        let candidates = denkeeper_metadata::discover_movies(tmdb(&api)?, source)
            .await
            .map_err(|error| ApiError::Unavailable(format!("TMDB failed: {error}")))?;
        for candidate in &candidates {
            let mut resource = shown(candidate);
            resource.is_trending = source == DiscoverSource::Trending;
            resource.is_popular = source == DiscoverSource::Popular;
            found.push(resource);
        }
    }
    let enabled: Vec<i32> = movies::movie_import_lists(&api.pool)
        .await?
        .iter()
        .filter(|list| list.definition.enabled)
        .map(|list| list.id)
        .collect();
    let items = movies::movie_list_items(&api.pool, Some(&enabled)).await?;
    let ids: Vec<i32> = items
        .iter()
        .map(|item| item.tmdb_id)
        .filter(|id| *id > 0)
        .collect();
    let details = movies::movie_list_metadata(&api.pool, &ids).await?;
    for item in items.iter().filter(|item| item.tmdb_id > 0) {
        let Some(stored) = details
            .iter()
            .find(|stored| stored.metadata.tmdb_id == item.tmdb_id)
        else {
            continue;
        };
        let candidate = MovieCandidate {
            title_slug: denkeeper_metadata::movie_title_slug(
                &stored.metadata.title,
                stored.metadata.tmdb_id,
            ),
            metadata: stored.metadata.clone(),
        };
        let mut resource = shown(&candidate);
        resource.lists = vec![item.import_list_id];
        found.push(resource);
    }
    let existing: HashSet<i32> = movies::movies(&api.pool)
        .await?
        .iter()
        .map(|movie| movie.tmdb_id)
        .collect();
    let excluded: HashSet<i32> = movies::movie_exclusions(&api.pool)
        .await?
        .iter()
        .map(|exclusion| exclusion.tmdb_id)
        .collect();
    // Radarr's `GroupBy(TmdbId)`: the first's fields, every list, any flag.
    let mut grouped: Vec<ImportListMoviesResource> = Vec::new();
    for resource in found {
        match grouped
            .iter_mut()
            .find(|known| known.tmdb_id == resource.tmdb_id)
        {
            Some(known) => {
                for list in resource.lists {
                    if !known.lists.contains(&list) {
                        known.lists.push(list);
                    }
                }
                known.is_trending |= resource.is_trending;
                known.is_popular |= resource.is_popular;
            }
            None => grouped.push(resource),
        }
    }
    for resource in &mut grouped {
        resource.lists.sort_unstable();
        resource.is_existing = existing.contains(&resource.tmdb_id);
        resource.is_excluded = excluded.contains(&resource.tmdb_id);
    }
    Ok(Json(grouped))
}

/// `POST /api/v3/importlist/movie`: Radarr's `AddMovies(movies, true)`.
/// Each movie is added as `POST /api/v3/movie` adds it; one that can't be
/// (in the library, unknown to TMDB, an unknown profile, a bad folder) is
/// skipped and logged. 200 with the movies added.
pub async fn add(
    State(api): State<ApiState>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Json<Vec<MovieResource>>, ApiError> {
    let requests: Vec<MovieRequest> = read_body(&headers, &body, "movies")?;
    let client = tmdb(&api)?;
    let mut added = Vec::new();
    for request in requests {
        let tmdb_id = request.tmdb_id.unwrap_or(0);
        let profile = request.quality_profile_id.unwrap_or(0);
        let minimum = request
            .minimum_availability
            .as_deref()
            .map_or(Some("released"), denkeeper_api::parse_minimum_availability);
        let folder = match (request.path.as_deref(), request.root_folder_path.as_deref()) {
            (Some(path), _) if !path.trim().is_empty() => Some(MovieFolder::Path(path.to_owned())),
            (_, Some(root)) if !root.trim().is_empty() => Some(MovieFolder::Root(root.to_owned())),
            _ => None,
        };
        let (Some(minimum), Some(folder)) = (minimum, folder) else {
            tracing::warn!(
                tmdb_id,
                "discover movie not added: no folder or availability"
            );
            continue;
        };
        if tmdb_id <= 0 || !profile_exists(&api, profile).await? {
            tracing::warn!(
                tmdb_id,
                profile,
                "discover movie not added: no TMDB id or profile"
            );
            continue;
        }
        let choices = MovieAddChoices {
            folder,
            monitored: request.monitored.unwrap_or(true),
            minimum_availability: minimum.to_owned(),
            quality_profile_id: profile,
            tags: request.tags.clone().unwrap_or_default(),
            add_options: request
                .add_options
                .as_ref()
                .map(|options| serde_json::to_value(options).unwrap_or(Value::Null)),
        };
        let refresh = api
            .registry
            .new_command(
                command_names::REFRESH_MOVIE,
                Value::Null,
                Priority::Normal,
                Trigger::Unspecified,
            )
            .map_err(|unknown| ApiError::Internal(format!("Unknown command: {}", unknown.0)))?;
        match movie_adding::add_movie(&api.pool, client, tmdb_id, &choices, refresh).await {
            Ok((id, _)) => {
                if let Some(row) = movies::movie(&api.pool, id).await? {
                    added.push(row);
                }
            }
            Err(error) => tracing::warn!(tmdb_id, %error, "discover movie not added"),
        }
    }
    Ok(Json(resources(&api, &added).await?))
}
