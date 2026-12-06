//! `GET /api/v5/parse` (upstream's `Sonarr.Api.V5/Parse/ParseController.cs`):
//! parses a title or path, finds the series and its episodes (D21).

use axum::Json;
use axum::extract::{RawQuery, State};
use sonarr_api::{EpisodeResource, ParseResource, ParsedEpisodeInfoResource};
use sonarr_db::library::{self, EpisodeFilter};
use sonarr_matching::episode_match::match_episodes;
use sonarr_matching::find_series::{IndexerIds, SeriesMatch, find_series};
use sonarr_parser::title_parser::{parse_path, parse_season_title, parse_title};

use crate::api::api_error::ApiError;
use crate::api::api_state::ApiState;
use crate::api::query::Query;
use crate::api::series_routes::series_resources;

/// Upstream's order: the path when given, else the title, else the title as
/// a season title. Unparsable titles answer with the title alone.
pub async fn parse(
    State(api): State<ApiState>,
    RawQuery(raw): RawQuery,
) -> Result<Json<ParseResource>, ApiError> {
    let query = Query::parse(raw.as_deref())?;
    let title = query.text("title").map(str::to_owned);
    let path = query.text("path").filter(|path| !path.trim().is_empty());
    let Some(title_text) = title.as_deref().filter(|title| !title.trim().is_empty()) else {
        return Ok(Json(ParseResource::unparsed(title)));
    };
    let parsed = match path {
        Some(path) => parse_path(path),
        None => parse_title(title_text).or_else(|| parse_season_title(title_text)),
    };
    let Some(parsed) = parsed else {
        return Ok(Json(ParseResource::unparsed(title)));
    };

    let identities = library::series_identities(&api.pool).await?;
    let found = find_series(&identities, &parsed, &IndexerIds::default(), None);
    let mut series = None;
    let mut episodes = Vec::new();
    if let SeriesMatch::Found { series_id, by } = found {
        if let Some(series_library) = library::series_library(&api.pool, series_id).await? {
            let matched = match_episodes(&series_library, &parsed);
            tracing::debug!(
                series_id,
                ?by,
                decided_by = ?matched.decided_by,
                ordering_id = ?matched.ordering_id,
                ambiguous = matched.is_ambiguous(),
                "release matched"
            );
            let ids = matched.episode_ids();
            if !ids.is_empty() {
                let filter = EpisodeFilter {
                    episode_ids: Some(ids.clone()),
                    ..EpisodeFilter::default()
                };
                let views = library::episode_views(&api.pool, &filter).await?;
                // In the release's order, not the display order.
                for id in &ids {
                    if let Some(view) = views.iter().find(|view| view.id == *id) {
                        episodes.push(EpisodeResource::from_view(view));
                    }
                }
            }
        }
        series = series_resources(&api.pool, Some(&[series_id]))
            .await?
            .into_iter()
            .next();
    } else if let SeriesMatch::Ambiguous { series_ids } = &found {
        tracing::debug!(?series_ids, title = %parsed.series_title, "release matches several series");
    }

    Ok(Json(ParseResource {
        id: 0,
        title,
        languages: Some(parsed.languages.clone()),
        parsed_episode_info: Some(ParsedEpisodeInfoResource::from_parsed(&parsed)),
        series,
        episodes: Some(episodes),
        custom_formats: Some(Vec::new()),
        custom_format_score: 0,
    }))
}
