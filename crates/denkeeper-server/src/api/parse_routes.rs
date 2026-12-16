//! `GET /api/v5/parse` (upstream's `Sonarr.Api.V5/Parse/ParseController.cs`):
//! parses a title or path, finds the series and its episodes (D21), and
//! scores the release's custom formats by the series' profile (D27).

use axum::Json;
use axum::extract::{RawQuery, State};
use denkeeper_api::{EpisodeResource, ParseResource, ParsedEpisodeInfoResource};
use denkeeper_db::library::{self, EpisodeFilter};
use denkeeper_db::profiles;
use denkeeper_db::sqlx::PgPool;
use denkeeper_matching::episode_match::match_episodes;
use denkeeper_matching::find_series::{IndexerIds, SeriesMatch, find_series};
use denkeeper_parser::language::Language;
use denkeeper_parser::parsed_episode_info::ParsedEpisodeInfo;
use denkeeper_parser::title_parser::{parse_path, parse_season_title, parse_title};
use denkeeper_profiles::custom_format::{FormatInput, matching_formats};
use serde_json::{Value, json};

use crate::api::api_error::ApiError;
use crate::api::api_state::ApiState;
use crate::api::query::Query;
use crate::api::series_routes::series_resources;
use crate::search::languages::{original_language, release_languages};

/// What scoring reads: the release's languages (upstream's aggregation,
/// with the series' original language when there is a series), its custom
/// formats (`{id, name}`, as upstream's `ToResource(false)`) and their score
/// by the series' quality profile (0 without a series). The size is 0, as
/// upstream's `ParseCustomFormat(remoteEpisode, 0)`.
async fn formats(
    pool: &PgPool,
    parsed: &ParsedEpisodeInfo,
    series_id: Option<i32>,
    episode_titles: &[&str],
) -> Result<(Vec<Language>, Vec<Value>, i32), ApiError> {
    let info = match series_id {
        Some(id) => library::series_search_info(pool, id).await?,
        None => None,
    };
    let original = info
        .as_ref()
        .map(|info| original_language(info.original_language.as_deref()));
    let languages = match original {
        Some(original) => release_languages(parsed, &[], original, episode_titles),
        None => parsed.languages.clone(),
    };
    let all = profiles::custom_formats(pool).await?;
    let mut input = FormatInput::from_parsed(parsed, 0);
    input.languages = &languages;
    input.original_language = original;
    let matched = matching_formats(&all, &input);
    let ids: Vec<i32> = matched.iter().map(|format| format.id).collect();
    let score = match &info {
        Some(info) => profiles::quality_profile(pool, info.quality_profile_id)
            .await?
            .map_or(0, |profile| profile.format_score(&ids)),
        None => 0,
    };
    let resources = matched
        .iter()
        .map(|format| json!({"id": format.id, "name": format.name}))
        .collect();
    Ok((languages, resources, score))
}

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
    let series_id = match found {
        SeriesMatch::Found { series_id, .. } => Some(series_id),
        _ => None,
    };
    let titles: Vec<&str> = episodes
        .iter()
        .filter_map(|episode| episode.title.as_deref())
        .collect();
    let (languages, custom_formats, custom_format_score) =
        formats(&api.pool, &parsed, series_id, &titles).await?;

    Ok(Json(ParseResource {
        id: 0,
        title,
        languages: Some(languages),
        parsed_episode_info: Some(ParsedEpisodeInfoResource::from_parsed(&parsed)),
        series,
        episodes: Some(episodes),
        custom_formats: Some(custom_formats),
        custom_format_score,
    }))
}
