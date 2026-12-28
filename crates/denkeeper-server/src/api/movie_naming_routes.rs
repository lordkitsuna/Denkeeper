//! Radarr's `/api/v3/config/naming` (its `NamingConfigController`; D141):
//! the movie naming settings and their examples.

use axum::Json;
use axum::body::Bytes;
use axum::extract::{Path, RawQuery, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use denkeeper_api::{MovieNamingConfigResource, MovieNamingExampleResource, ValidationFailure};
use denkeeper_db::movies;
use denkeeper_organizer::ColonReplacement;
use denkeeper_organizer::movie_file_name_builder::{
    self as builder, MovieNamingConfig, deprecated_folder_tokens, is_valid_movie_folder_format,
    is_valid_movie_format,
};
use serde_json::{Value, json};

use crate::api::api_error::ApiError;
use crate::api::api_state::ApiState;
use crate::api::body::{laid_over, read_body};
use crate::api::query::Query;

/// The settings' one id.
const NAMING_ID: i32 = 1;

/// Radarr's `ColonReplacementFormat` names, by number.
const COLON_NAMES: [&str; 5] = ["delete", "dash", "spaceDash", "spaceDashSpace", "smart"];

fn resource(config: &MovieNamingConfig) -> MovieNamingConfigResource {
    let colon = usize::try_from(config.colon_replacement.number()).unwrap_or(4);
    MovieNamingConfigResource {
        id: NAMING_ID,
        rename_movies: config.rename_movies,
        replace_illegal_characters: config.replace_illegal_characters,
        colon_replacement_format: json!(COLON_NAMES.get(colon).copied().unwrap_or("smart")),
        standard_movie_format: Some(config.standard_movie_format.clone()),
        movie_folder_format: Some(config.movie_folder_format.clone()),
    }
}

/// The colon replacement from a name (any case) or a number; nothing is
/// `delete`, .NET's default. `None` for anything else.
fn colon_of(value: &Value) -> Option<ColonReplacement> {
    let number = match value {
        Value::Null => 0,
        Value::Number(number) => number.as_i64()?,
        Value::String(text) => match text.trim().parse::<i64>() {
            Ok(number) => number,
            Err(_) => {
                let index = COLON_NAMES
                    .iter()
                    .position(|name| name.eq_ignore_ascii_case(text.trim()))?;
                i64::try_from(index).ok()?
            }
        },
        _ => return None,
    };
    if (0..=4).contains(&number) {
        ColonReplacement::from_number(number)
    } else {
        None
    }
}

fn model(resource: &MovieNamingConfigResource) -> Result<MovieNamingConfig, ApiError> {
    let colon = colon_of(&resource.colon_replacement_format).ok_or_else(|| {
        ApiError::BadRequest(format!(
            "Invalid colonReplacementFormat: {}",
            resource.colon_replacement_format
        ))
    })?;
    Ok(MovieNamingConfig {
        rename_movies: resource.rename_movies,
        replace_illegal_characters: resource.replace_illegal_characters,
        colon_replacement: colon,
        standard_movie_format: resource.standard_movie_format.clone().unwrap_or_default(),
        movie_folder_format: resource.movie_folder_format.clone().unwrap_or_default(),
    })
}

/// Radarr's `ValidMovieFormat` and `ValidMovieFolderFormat` rules, in its
/// order; every rule of a property runs.
pub(crate) fn failures(config: &MovieNamingConfig) -> Vec<ValidationFailure> {
    let mut failures = Vec::new();
    let mut common = |property: &str, label: &str, value: &str| {
        if value.trim().is_empty() {
            failures.push(ValidationFailure::rule(
                property,
                "NotEmptyValidator",
                format!("'{label}' must not be empty."),
                json!(value),
            ));
        }
        // .NET's invalid path characters on Linux: only NUL.
        if value.contains('\0') {
            failures.push(ValidationFailure::rule(
                property,
                "IllegalCharactersValidator",
                "Contains illegal characters: \0".to_owned(),
                json!(value),
            ));
        }
    };
    let standard = &config.standard_movie_format;
    common("StandardMovieFormat", "Standard Movie Format", standard);
    let folder = &config.movie_folder_format;
    common("MovieFolderFormat", "Movie Folder Format", folder);
    // The folder's common rules come before its own; put the standard
    // format's own rule back in its place.
    if !is_valid_movie_format(standard) {
        let at = failures
            .iter()
            .position(|failure| failure.property_name == "MovieFolderFormat")
            .unwrap_or(failures.len());
        failures.insert(
            at,
            ValidationFailure::rule(
                "StandardMovieFormat",
                "ValidMovieFormatValidator",
                "Must contain either movie title and release year OR Original Title/Filename"
                    .to_owned(),
                json!(standard),
            ),
        );
    }
    if let Some(tokens) = deprecated_folder_tokens(folder) {
        failures.push(ValidationFailure::rule(
            "MovieFolderFormat",
            "IllegalMovieFolderTokensValidator",
            format!("Must not contain deprecated tokens derived from file properties: {tokens}"),
            json!(folder),
        ));
    }
    if !is_valid_movie_folder_format(folder) {
        failures.push(ValidationFailure::rule(
            "MovieFolderFormat",
            "ValidMovieFolderFormatValidator",
            "Must contain movie title".to_owned(),
            json!(folder),
        ));
    }
    failures
}

pub async fn get(State(api): State<ApiState>) -> Result<Json<MovieNamingConfigResource>, ApiError> {
    Ok(Json(resource(
        &movies::movie_naming_config(&api.pool).await?,
    )))
}

/// Any id answers with the one row, as Radarr.
pub async fn get_by_id(
    State(api): State<ApiState>,
    Path(_id): Path<i32>,
) -> Result<Json<MovieNamingConfigResource>, ApiError> {
    get(State(api)).await
}

/// 202 with the settings saved, the fields sent laid over the stored ones
/// (a field left out keeps its value; D212). The rules first; once they
/// pass, the sample name must parse back (Radarr's `ValidateFormatResult`).
pub async fn update(
    State(api): State<ApiState>,
    Path(_id): Path<i32>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, ApiError> {
    let what = "naming config";
    let sent: Value = read_body(&headers, &body, what)?;
    let current = resource(&movies::movie_naming_config(&api.pool).await?);
    let request: MovieNamingConfigResource = laid_over(&current, &sent, what)?;
    let config = model(&request)?;
    let failures = failures(&config);
    if !failures.is_empty() {
        return Err(ApiError::Validation(failures));
    }
    if !builder::sample_parses(&config) {
        return Err(ApiError::Validation(vec![ValidationFailure::rule(
            "StandardMovieFormat",
            "",
            "Produces invalid file names".to_owned(),
            Value::Null,
        )]));
    }
    movies::save_movie_naming_config(&api.pool, &config).await?;
    Ok((StatusCode::ACCEPTED, Json(resource(&config))).into_response())
}

/// The examples for the settings in the query, or the saved ones when it
/// names no id (as Radarr).
pub async fn examples(
    State(api): State<ApiState>,
    RawQuery(raw): RawQuery,
) -> Result<Json<MovieNamingExampleResource>, ApiError> {
    let query = Query::parse(raw.as_deref())?;
    let config = if query.int("id")?.unwrap_or(0) == 0 {
        movies::movie_naming_config(&api.pool).await?
    } else {
        let colon = query
            .text("colonReplacementFormat")
            .map_or(Value::Null, |text| json!(text));
        model(&MovieNamingConfigResource {
            id: 0,
            rename_movies: query.bool("renameMovies", false)?,
            replace_illegal_characters: query.bool("replaceIllegalCharacters", false)?,
            colon_replacement_format: colon,
            standard_movie_format: query.text("standardMovieFormat").map(str::to_owned),
            movie_folder_format: query.text("movieFolderFormat").map(str::to_owned),
        })?
    };
    Ok(Json(MovieNamingExampleResource {
        movie_example: (!config.standard_movie_format.trim().is_empty())
            .then(|| builder::movie_file_sample(&config)),
        movie_folder_example: (!config.movie_folder_format.trim().is_empty())
            .then(|| builder::movie_folder_sample(&config)),
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn colons_read_names_and_numbers() {
        assert_eq!(colon_of(&json!("Smart")), Some(ColonReplacement::Smart));
        assert_eq!(
            colon_of(&json!("spaceDashSpace")),
            Some(ColonReplacement::SpaceDashSpace)
        );
        assert_eq!(colon_of(&json!(1)), Some(ColonReplacement::Dash));
        assert_eq!(colon_of(&Value::Null), Some(ColonReplacement::Delete));
        assert_eq!(colon_of(&json!(5)), None);
        assert_eq!(colon_of(&json!("custom")), None);
    }

    #[test]
    fn the_defaults_pass_and_empty_formats_fail_each_rule() {
        assert!(
            failures(&MovieNamingConfig::default()).is_empty(),
            "the default naming passes every rule"
        );
        let empty = MovieNamingConfig {
            standard_movie_format: String::new(),
            movie_folder_format: String::new(),
            ..MovieNamingConfig::default()
        };
        let codes: Vec<(String, String)> = failures(&empty)
            .into_iter()
            .map(|failure| (failure.property_name, failure.error_code))
            .collect();
        assert_eq!(
            codes,
            [
                ("StandardMovieFormat", "NotEmptyValidator"),
                ("StandardMovieFormat", "ValidMovieFormatValidator"),
                ("MovieFolderFormat", "NotEmptyValidator"),
                ("MovieFolderFormat", "ValidMovieFolderFormatValidator"),
            ]
            .map(|(property, code)| (property.to_owned(), code.to_owned()))
        );
        let folder = MovieNamingConfig {
            movie_folder_format: "{Movie Title} {Quality Full}".to_owned(),
            ..MovieNamingConfig::default()
        };
        let found = failures(&folder);
        assert_eq!(found.len(), 1);
        assert_eq!(
            found[0].error_message,
            "Must not contain deprecated tokens derived from file properties: {Quality Full}"
        );
    }
}
