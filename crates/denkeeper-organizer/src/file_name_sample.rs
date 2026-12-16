//! Upstream's `FileNameSampleService`: example names for the settings page
//! and the checks that a format names files the parser reads back.

use crate::file_name_builder::{self, NameInput};
use crate::naming_config::NamingConfig;
use crate::naming_input::{
    NamingEpisode, NamingFile, NamingFormat, NamingSeries, NamingSeriesType,
};

/// A sample's name and what it was built from (upstream's `SampleResult`).
#[derive(Debug, Clone)]
pub struct SampleResult {
    /// Empty when the format is (upstream's `NamingFormatException`).
    pub file_name: String,
    pub episodes: Vec<NamingEpisode>,
}

fn series(series_type: NamingSeriesType) -> NamingSeries {
    NamingSeries {
        title: "The Series Title's!".to_owned(),
        year: 2010,
        series_type,
        imdb_id: Some("tt12345".to_owned()),
        tvdb_id: 12345,
        tvmaze_id: 54321,
        tmdb_id: 11223,
        season_titles: vec![(1, "Part 1".to_owned())],
    }
}

fn episode(number: i32) -> NamingEpisode {
    NamingEpisode {
        season_number: 1,
        episode_number: number,
        absolute_episode_number: Some(number),
        title: format!("Episode Title ({number})"),
        air_date: (number == 1).then(|| "2013-10-30".to_owned()),
    }
}

fn file(scene_name: &str) -> NamingFile {
    NamingFile {
        id: 0,
        scene_name: Some(scene_name.to_owned()),
        relative_path: Some(format!("{scene_name}.mkv")),
        path: None,
        release_group: Some("RlsGrp".to_owned()),
        release_hash: None,
        quality_title: "WEBDL-1080p".to_owned(),
        revision_version: 2,
        revision_real: 0,
    }
}

fn formats() -> Vec<NamingFormat> {
    ["Surround Sound", "x264"]
        .into_iter()
        .map(|name| NamingFormat {
            name: name.to_owned(),
            include_when_renaming: true,
        })
        .collect()
}

fn sample(
    config: &NamingConfig,
    series_type: NamingSeriesType,
    episodes: Vec<NamingEpisode>,
    scene_name: &str,
) -> SampleResult {
    let series = series(series_type);
    let file = file(scene_name);
    let formats = formats();
    let input = NameInput {
        config,
        series: &series,
        episodes: &episodes,
        file: &file,
        formats: &formats,
    };
    SampleResult {
        file_name: file_name_builder::build_file_name(&input, "").unwrap_or_default(),
        episodes,
    }
}

#[must_use]
pub fn standard_sample(config: &NamingConfig) -> SampleResult {
    sample(
        config,
        NamingSeriesType::Standard,
        vec![episode(1)],
        "The.Series.Title's!.S01E01.1080p.WEBDL.x264-EVOLVE",
    )
}

#[must_use]
pub fn multi_episode_sample(config: &NamingConfig) -> SampleResult {
    sample(
        config,
        NamingSeriesType::Standard,
        vec![episode(1), episode(2), episode(3)],
        "The.Series.Title's!.S01E01-E03.1080p.WEBDL.x264-EVOLVE",
    )
}

#[must_use]
pub fn daily_sample(config: &NamingConfig) -> SampleResult {
    sample(
        config,
        NamingSeriesType::Daily,
        vec![episode(1)],
        "The.Series.Title's!.2013.10.30.1080p.WEBDL.x264-EVOLVE",
    )
}

#[must_use]
pub fn anime_sample(config: &NamingConfig) -> SampleResult {
    sample(
        config,
        NamingSeriesType::Anime,
        vec![episode(1)],
        "[RlsGroup] The Series Title's! - 001 [1080P]",
    )
}

#[must_use]
pub fn anime_multi_episode_sample(config: &NamingConfig) -> SampleResult {
    sample(
        config,
        NamingSeriesType::Anime,
        vec![episode(1), episode(2), episode(3)],
        "[RlsGroup] The Series Title's! - 001 - 103 [1080p]",
    )
}

#[must_use]
pub fn series_folder_sample(config: &NamingConfig) -> String {
    file_name_builder::series_folder(config, &series(NamingSeriesType::Standard))
}

#[must_use]
pub fn season_folder_sample(config: &NamingConfig) -> String {
    file_name_builder::season_folder(config, &series(NamingSeriesType::Standard), 1)
}

#[must_use]
pub fn specials_folder_sample(config: &NamingConfig) -> String {
    file_name_builder::season_folder(config, &series(NamingSeriesType::Standard), 0)
}
