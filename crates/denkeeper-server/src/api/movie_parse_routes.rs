//! Radarr's `GET /api/v3/parse` (`Radarr.Api.V3/Parse/ParseController`):
//! parses a release title, finds the library movie it names (D128), and
//! scores its custom formats by that movie's profile.

use axum::Json;
use axum::extract::{RawQuery, State};
use denkeeper_db::movies;
use denkeeper_db::profiles;
use denkeeper_matching::find_movie::{MovieMatch, find_movie};
use denkeeper_parser::movie_title_parser::parse_movie_title;
use denkeeper_parser::parsed_movie_info::ParsedMovieInfo;
use denkeeper_profiles::Library;
use denkeeper_profiles::custom_format::{FormatInput, matching_formats};
use serde_json::{Value, json};

use crate::api::api_error::ApiError;
use crate::api::api_state::ApiState;
use crate::api::movie_history_routes::languages_json;
use crate::api::movie_release_routes::quality_json;
use crate::api::movie_routes::movie_resource;
use crate::api::query::Query;
use crate::movie_search::movie_languages::{LanguageMovie, release_languages};
use crate::movie_search::movie_release_search::load_movie;
use crate::search::series_judge::formats_of;

/// Radarr's `ParsedMovieInfo` as JSON (`movieTitle` is the primary title).
fn parsed_json(parsed: &ParsedMovieInfo) -> Value {
    let ids: Vec<i32> = parsed
        .languages
        .iter()
        .map(|language| language.id)
        .collect();
    let primary = parsed.movie_titles.first();
    let mut value = json!({
        "movieTitles": parsed.movie_titles,
        "originalTitle": parsed.original_title,
        "releaseTitle": parsed.release_title,
        "simpleReleaseTitle": parsed.simple_release_title,
        "quality": quality_json(&parsed.quality),
        "languages": languages_json(&ids),
        "releaseHash": parsed.release_hash,
        "edition": parsed.edition,
        "year": parsed.year,
        "imdbId": parsed.imdb_id,
        "tmdbId": parsed.tmdb_id,
    });
    let extra = [
        ("releaseGroup", parsed.release_group.as_ref()),
        ("hardcodedSubs", parsed.hardcoded_subs.as_ref()),
        ("movieTitle", primary),
        ("primaryMovieTitle", primary),
    ];
    for (key, text) in extra {
        if let Some(text) = text {
            value[key] = json!(text);
        }
    }
    value
}

/// Radarr's `Parse`: a blank title answers with the title alone, as does
/// one that doesn't parse. Otherwise the parsed title; the movie found by
/// title (no ids, no search); the languages as Radarr's aggregation gives
/// them; the custom formats (`{id, name}`, size 0) and their score by the
/// movie's profile, 0 without a movie.
pub async fn parse(
    State(api): State<ApiState>,
    RawQuery(raw): RawQuery,
) -> Result<Json<Value>, ApiError> {
    let query = Query::parse(raw.as_deref())?;
    let title = query.text("title").map(str::to_owned);
    let unparsed = || {
        let mut value = json!({"id": 0});
        if let Some(title) = &title {
            value["title"] = json!(title);
        }
        Json(value)
    };
    let Some(text) = title.as_deref().filter(|title| !title.trim().is_empty()) else {
        return Ok(unparsed());
    };
    let Some(parsed) = parse_movie_title(text, false) else {
        return Ok(unparsed());
    };
    let identities = movies::movie_identities(&api.pool).await?;
    let found = match find_movie(&identities, &parsed, "", 0, None) {
        MovieMatch::Found { movie_id, .. } => load_movie(&api.pool, movie_id).await?,
        MovieMatch::Ambiguous { .. } | MovieMatch::NotFound => None,
    };
    let (languages, formats, score, movie) = match &found {
        Some(loaded) => {
            let facts = &loaded.judge.movie;
            let languages = release_languages(
                &parsed,
                text,
                &[],
                &[],
                Some(LanguageMovie {
                    title: &facts.title,
                    original_language: facts.original_language,
                }),
            );
            let input = FormatInput::from_movie(
                &parsed,
                0,
                &languages,
                Some(facts.year),
                Some(facts.original_language),
            );
            let (formats, score) = formats_of(&loaded.judge.profile, &loaded.judge.formats, &input);
            let movie = movie_resource(&api, loaded.row.id).await?;
            (languages, formats, score, Some(movie))
        }
        None => {
            let languages = release_languages(&parsed, text, &[], &[], None);
            let all = profiles::formats_in(&api.pool, Library::Movies).await?;
            let input = FormatInput::from_movie(&parsed, 0, &languages, None, None);
            let formats = matching_formats(&all, &input)
                .into_iter()
                .map(|format| (format.id, format.name.clone()))
                .collect();
            (languages, formats, 0, None)
        }
    };
    let mut value = json!({
        "id": 0,
        "title": text,
        "parsedMovieInfo": parsed_json(&parsed),
        "languages": languages_json(&languages),
        "customFormats": formats
            .iter()
            .map(|(id, name)| json!({"id": id, "name": name}))
            .collect::<Vec<_>>(),
        "customFormatScore": score,
    });
    if let Some(movie) = movie {
        value["movie"] = serde_json::to_value(movie).unwrap_or(Value::Null);
    }
    Ok(Json(value))
}
