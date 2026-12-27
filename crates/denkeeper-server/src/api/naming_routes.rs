//! `/api/v5/settings/naming` (upstream's v5 `NamingSettingsController`;
//! D42).

use axum::Json;
use axum::body::Bytes;
use axum::extract::{Path, RawQuery, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use denkeeper_api::{NamingExampleResource, NamingSettingsResource, ValidationFailure};
use denkeeper_db::naming_settings;
use denkeeper_organizer::file_name_sample::{self, SampleResult};
use denkeeper_organizer::file_name_validation;
use denkeeper_organizer::{ColonReplacement, MultiEpisodeStyle, NamingConfig};
use serde_json::{Value, json};

use crate::api::api_error::ApiError;
use crate::api::api_state::ApiState;
use crate::api::body::{laid_over, read_body};
use crate::api::query::Query;

/// The settings' one id.
const NAMING_ID: i32 = 1;

fn resource(config: &NamingConfig) -> NamingSettingsResource {
    NamingSettingsResource {
        id: NAMING_ID,
        rename_episodes: config.rename_episodes,
        replace_illegal_characters: config.replace_illegal_characters,
        colon_replacement_format: config.colon_replacement.number(),
        custom_colon_replacement_format: Some(config.custom_colon_replacement.clone()),
        multi_episode_style: config.multi_episode_style.number(),
        standard_episode_format: Some(config.standard_episode_format.clone()),
        daily_episode_format: Some(config.daily_episode_format.clone()),
        anime_episode_format: Some(config.anime_episode_format.clone()),
        series_folder_format: Some(config.series_folder_format.clone()),
        season_folder_format: Some(config.season_folder_format.clone()),
        specials_folder_format: Some(config.specials_folder_format.clone()),
    }
}

/// The resource as settings; enum numbers outside their range fall back to
/// the default (they're refused before a save).
fn model(resource: &NamingSettingsResource) -> NamingConfig {
    let text = |value: &Option<String>| value.clone().unwrap_or_default();
    NamingConfig {
        rename_episodes: resource.rename_episodes,
        replace_illegal_characters: resource.replace_illegal_characters,
        colon_replacement: ColonReplacement::from_number(resource.colon_replacement_format.into())
            .unwrap_or_default(),
        custom_colon_replacement: text(&resource.custom_colon_replacement_format),
        multi_episode_style: MultiEpisodeStyle::from_number(resource.multi_episode_style.into())
            .unwrap_or_default(),
        standard_episode_format: text(&resource.standard_episode_format),
        daily_episode_format: text(&resource.daily_episode_format),
        anime_episode_format: text(&resource.anime_episode_format),
        series_folder_format: text(&resource.series_folder_format),
        season_folder_format: text(&resource.season_folder_format),
        specials_folder_format: text(&resource.specials_folder_format),
    }
}

fn between(property: &str, label: &str, value: i32) -> Option<ValidationFailure> {
    (!(0..=5).contains(&value)).then(|| {
        ValidationFailure::rule(
            property,
            "InclusiveBetweenValidator",
            format!("'{label}' must be between 0 and 5. You entered {value}."),
            json!(value),
        )
    })
}

/// Upstream's validators, in its order: the enum ranges, then the
/// formats' rules and samples.
fn failures(resource: &NamingSettingsResource) -> Vec<ValidationFailure> {
    let mut failures: Vec<ValidationFailure> = Vec::new();
    failures.extend(between(
        "MultiEpisodeStyle",
        "Multi Episode Style",
        resource.multi_episode_style,
    ));
    // Upstream casts any number; the table holds 0 to 5 (D42).
    failures.extend(between(
        "ColonReplacementFormat",
        "Colon Replacement Format",
        resource.colon_replacement_format,
    ));
    let config = model(resource);
    let ranges_failed = !failures.is_empty();
    for found in file_name_validation::config_failures(&config) {
        // The samples are checked only once every rule passes.
        if ranges_failed && found.failure.error_code.is_empty() {
            continue;
        }
        let attempted = match found.property {
            "StandardEpisodeFormat" => &resource.standard_episode_format,
            "DailyEpisodeFormat" => &resource.daily_episode_format,
            "AnimeEpisodeFormat" => &resource.anime_episode_format,
            "SeriesFolderFormat" => &resource.series_folder_format,
            "SeasonFolderFormat" => &resource.season_folder_format,
            "SpecialsFolderFormat" => &resource.specials_folder_format,
            _ => &resource.custom_colon_replacement_format,
        };
        // The sample checks carry no attempted value, as upstream's.
        let attempted = if found.failure.error_code.is_empty() {
            Value::Null
        } else {
            attempted.as_deref().map_or(Value::Null, |text| json!(text))
        };
        failures.push(ValidationFailure::rule(
            found.property,
            found.failure.error_code,
            found.failure.message,
            attempted,
        ));
    }
    failures
}

/// The five samples.
struct Samples {
    single: SampleResult,
    multi: SampleResult,
    daily: SampleResult,
    anime: SampleResult,
    anime_multi: SampleResult,
}

impl Samples {
    fn of(config: &NamingConfig) -> Self {
        Self {
            single: file_name_sample::standard_sample(config),
            multi: file_name_sample::multi_episode_sample(config),
            daily: file_name_sample::daily_sample(config),
            anime: file_name_sample::anime_sample(config),
            anime_multi: file_name_sample::anime_multi_episode_sample(config),
        }
    }
}

pub async fn get(State(api): State<ApiState>) -> Result<Json<NamingSettingsResource>, ApiError> {
    Ok(Json(resource(
        &naming_settings::naming_config(&api.pool).await?,
    )))
}

/// Any id answers with the one row, as upstream.
pub async fn get_by_id(
    State(api): State<ApiState>,
    Path(_id): Path<i32>,
) -> Result<Json<NamingSettingsResource>, ApiError> {
    get(State(api)).await
}

/// 202 with the settings saved, the fields sent laid over the stored ones
/// (a field left out keeps its value).
pub async fn update(
    State(api): State<ApiState>,
    Path(_id): Path<i32>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, ApiError> {
    let sent: Value = read_body(&headers, &body, "naming settings")?;
    let current = resource(&naming_settings::naming_config(&api.pool).await?);
    let request: NamingSettingsResource = laid_over(&current, &sent, "naming settings")?;
    let failures = failures(&request);
    if !failures.is_empty() {
        return Err(ApiError::Validation(failures));
    }
    let config = model(&request);
    naming_settings::save_naming_config(&api.pool, &config).await?;
    Ok((StatusCode::ACCEPTED, Json(resource(&config))).into_response())
}

fn query_resource(query: &Query) -> Result<NamingSettingsResource, ApiError> {
    let text = |name: &str| query.text(name).map(str::to_owned);
    Ok(NamingSettingsResource {
        id: query.int("id")?.unwrap_or(0),
        rename_episodes: query.bool("renameEpisodes", false)?,
        replace_illegal_characters: query.bool("replaceIllegalCharacters", false)?,
        colon_replacement_format: query.int("colonReplacementFormat")?.unwrap_or(0),
        custom_colon_replacement_format: text("customColonReplacementFormat"),
        multi_episode_style: query.int("multiEpisodeStyle")?.unwrap_or(0),
        standard_episode_format: text("standardEpisodeFormat"),
        daily_episode_format: text("dailyEpisodeFormat"),
        anime_episode_format: text("animeEpisodeFormat"),
        series_folder_format: text("seriesFolderFormat"),
        season_folder_format: text("seasonFolderFormat"),
        specials_folder_format: text("specialsFolderFormat"),
    })
}

/// The examples for the settings in the query, or the saved ones when it
/// names no id (as upstream).
pub async fn examples(
    State(api): State<ApiState>,
    RawQuery(raw): RawQuery,
) -> Result<Json<NamingExampleResource>, ApiError> {
    let query = Query::parse(raw.as_deref())?;
    let requested = query_resource(&query)?;
    let config = if requested.id == 0 {
        naming_settings::naming_config(&api.pool).await?
    } else {
        model(&requested)
    };
    Ok(Json(example_resource(&config)))
}

/// The examples for `config`.
fn example_resource(config: &NamingConfig) -> NamingExampleResource {
    let samples = Samples::of(config);
    let keep = |sample: SampleResult, parses: fn(&SampleResult) -> bool| {
        parses(&sample).then_some(sample.file_name)
    };
    let folder = |format: &str, sample: fn(&NamingConfig) -> String| {
        (!format.trim().is_empty()).then(|| sample(config))
    };
    NamingExampleResource {
        single_episode_example: keep(samples.single, file_name_validation::standard_name_parses),
        multi_episode_example: keep(samples.multi, file_name_validation::standard_name_parses),
        daily_episode_example: keep(samples.daily, file_name_validation::daily_name_parses),
        anime_episode_example: keep(samples.anime, file_name_validation::anime_name_parses),
        anime_multi_episode_example: keep(
            samples.anime_multi,
            file_name_validation::anime_name_parses,
        ),
        series_folder_example: folder(
            &config.series_folder_format,
            file_name_sample::series_folder_sample,
        ),
        season_folder_example: folder(
            &config.season_folder_format,
            file_name_sample::season_folder_sample,
        ),
        specials_folder_example: folder(
            &config.specials_folder_format,
            file_name_sample::specials_folder_sample,
        ),
    }
}
