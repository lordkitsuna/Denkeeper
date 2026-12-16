//! [`ParseResource`]: `GET /api/v5/parse`.

use denkeeper_parser::language::Language;
use denkeeper_parser::parsed_episode_info::{ParsedEpisodeInfo, ReleaseType};
use denkeeper_parser::quality::QualityModel;
use serde::Serialize;
use serde_json::Value;

use crate::{EpisodeResource, SeriesResource};

/// Sonarr's `ParseResource` (v5). Custom formats don't exist yet: always
/// empty, score 0.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ParseResource {
    pub id: i32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub parsed_episode_info: Option<ParsedEpisodeInfoResource>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub series: Option<SeriesResource>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub episodes: Option<Vec<EpisodeResource>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub languages: Option<Vec<Language>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub custom_formats: Option<Vec<Value>>,
    pub custom_format_score: i32,
}

impl ParseResource {
    /// A title nothing could be read from.
    #[must_use]
    pub fn unparsed(title: Option<String>) -> Self {
        Self {
            id: 0,
            title,
            parsed_episode_info: None,
            series: None,
            episodes: None,
            languages: None,
            custom_formats: None,
            custom_format_score: 0,
        }
    }
}

/// The v5 `ParsedEpisodeInfo` schema: upstream serializes its model, derived
/// properties included.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ParsedEpisodeInfoResource {
    pub release_title: String,
    pub series_title: String,
    pub series_title_info: SeriesTitleInfoResource,
    pub quality: QualityModel,
    pub season_numbers: Vec<i32>,
    pub episode_numbers: Vec<i32>,
    pub absolute_episode_numbers: Vec<i32>,
    pub special_absolute_episode_numbers: Vec<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub air_date: Option<String>,
    pub languages: Vec<Language>,
    pub full_season: bool,
    pub is_partial_season: bool,
    pub is_multi_season: bool,
    pub is_season_extra: bool,
    pub is_season_title: bool,
    pub is_split_episode: bool,
    pub is_mini_series: bool,
    pub special: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub release_group: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub release_hash: Option<String>,
    pub season_part: i32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub release_tokens: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub daily_part: Option<i32>,
    pub is_daily: bool,
    pub is_absolute_numbering: bool,
    pub is_possible_special_episode: bool,
    pub is_possible_scene_season_special: bool,
    pub release_type: &'static str,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SeriesTitleInfoResource {
    pub title: String,
    pub title_without_year: String,
    pub year: i32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub all_titles: Option<Vec<String>>,
}

impl ParsedEpisodeInfoResource {
    #[must_use]
    pub fn from_parsed(parsed: &ParsedEpisodeInfo) -> Self {
        let info = &parsed.series_title_info;
        Self {
            release_title: parsed.release_title.clone(),
            series_title: parsed.series_title.clone(),
            series_title_info: SeriesTitleInfoResource {
                title: info.title.clone(),
                title_without_year: info.title_without_year.clone(),
                year: info.year,
                all_titles: info.all_titles.clone(),
            },
            quality: parsed.quality,
            season_numbers: parsed.season_numbers.clone(),
            episode_numbers: parsed.episode_numbers.clone(),
            absolute_episode_numbers: parsed.absolute_episode_numbers.clone(),
            special_absolute_episode_numbers: parsed.special_absolute_episode_numbers.clone(),
            air_date: parsed.air_date.clone(),
            languages: parsed.languages.clone(),
            full_season: parsed.full_season,
            is_partial_season: parsed.is_partial_season,
            is_multi_season: parsed.is_multi_season(),
            is_season_extra: parsed.is_season_extra,
            is_season_title: parsed.is_season_title,
            is_split_episode: parsed.is_split_episode,
            is_mini_series: parsed.is_mini_series,
            special: parsed.special,
            release_group: parsed.release_group.clone(),
            release_hash: parsed.release_hash.clone(),
            season_part: parsed.season_part,
            release_tokens: parsed.release_tokens.clone(),
            daily_part: parsed.daily_part,
            is_daily: parsed.is_daily(),
            is_absolute_numbering: parsed.is_absolute_numbering(),
            is_possible_special_episode: parsed.is_possible_special_episode(),
            is_possible_scene_season_special: parsed.is_possible_scene_season_special(),
            release_type: match parsed.release_type() {
                ReleaseType::Unknown => "unknown",
                ReleaseType::SingleEpisode => "singleEpisode",
                ReleaseType::MultiEpisode => "multiEpisode",
                ReleaseType::SeasonPack => "seasonPack",
                ReleaseType::MultiSeasonPack => "multiSeasonPack",
            },
        }
    }
}
