//! What parsing a release title yields: upstream's `ParsedEpisodeInfo`,
//! `SeriesTitleInfo`, `ReleaseType` and `SeasonNumbersFormatter`, ported from
//! Sonarr (GPLv3, Copyright Team Sonarr).

use crate::language::Language;
use crate::quality::QualityModel;

/// The series part of a title.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SeriesTitleInfo {
    pub title: String,
    pub title_without_year: String,
    /// 0 when the title has none.
    pub year: i32,
    /// Every title of `A (B)`, `A | B`, `A AKA B` or `A / B`; `None` for one.
    pub all_titles: Option<Vec<String>>,
}

/// Upstream's `ReleaseType`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReleaseType {
    Unknown,
    SingleEpisode,
    MultiEpisode,
    SeasonPack,
    MultiSeasonPack,
}

impl ReleaseType {
    /// The API's and the stored spelling (`singleEpisode`).
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Unknown => "unknown",
            Self::SingleEpisode => "singleEpisode",
            Self::MultiEpisode => "multiEpisode",
            Self::SeasonPack => "seasonPack",
            Self::MultiSeasonPack => "multiSeasonPack",
        }
    }
}

/// Upstream's `ParsedEpisodeInfo`. Numbers are as the release writes them;
/// mapping them to episodes is the matching step's job (D14).
#[derive(Debug, Clone, PartialEq)]
pub struct ParsedEpisodeInfo {
    pub release_title: String,
    pub series_title: String,
    pub series_title_info: SeriesTitleInfo,
    pub quality: QualityModel,
    pub season_numbers: Vec<i32>,
    pub episode_numbers: Vec<i32>,
    pub absolute_episode_numbers: Vec<i32>,
    /// Fractional absolute numbers (`12.5`), which mark specials.
    pub special_absolute_episode_numbers: Vec<f64>,
    /// `yyyy-MM-dd`, for daily releases.
    pub air_date: Option<String>,
    pub languages: Vec<Language>,
    pub full_season: bool,
    /// One part of a season (`S01 Part 2`); see `season_part`.
    pub is_partial_season: bool,
    pub is_season_extra: bool,
    /// Named after the season's own title, with no numbers (anime packs).
    pub is_season_title: bool,
    pub is_split_episode: bool,
    /// Episodes without a season, read as season 1.
    pub is_mini_series: bool,
    pub special: bool,
    pub release_group: Option<String>,
    /// The CRC-style hash anime releases carry (`[ABCD1234]`); `Some("")`
    /// when the pattern has a hash group that didn't match, as upstream.
    pub release_hash: Option<String>,
    pub season_part: i32,
    /// The title after the season/episode numbers, where language and
    /// quality tags live.
    pub release_tokens: Option<String>,
    pub daily_part: Option<i32>,
}

impl ParsedEpisodeInfo {
    /// Nothing parsed yet: what a name that doesn't parse is taken as when
    /// the user says what it holds (upstream's `new ParsedEpisodeInfo()`).
    #[must_use]
    pub fn new(release_title: &str) -> Self {
        Self {
            release_title: release_title.to_owned(),
            series_title: String::new(),
            series_title_info: SeriesTitleInfo::default(),
            quality: QualityModel::default(),
            season_numbers: Vec::new(),
            episode_numbers: Vec::new(),
            absolute_episode_numbers: Vec::new(),
            special_absolute_episode_numbers: Vec::new(),
            air_date: None,
            languages: Vec::new(),
            full_season: false,
            is_partial_season: false,
            is_season_extra: false,
            is_season_title: false,
            is_split_episode: false,
            is_mini_series: false,
            special: false,
            release_group: None,
            release_hash: None,
            season_part: 0,
            release_tokens: None,
            daily_part: None,
        }
    }

    #[must_use]
    pub fn is_multi_season(&self) -> bool {
        self.season_numbers.len() > 1
    }

    #[must_use]
    pub fn is_daily(&self) -> bool {
        self.air_date
            .as_deref()
            .is_some_and(|date| !date.trim().is_empty())
    }

    #[must_use]
    pub fn is_absolute_numbering(&self) -> bool {
        !self.absolute_episode_numbers.is_empty()
    }

    /// Upstream's `IsPossibleSpecialEpisode`.
    #[must_use]
    pub fn is_possible_special_episode(&self) -> bool {
        let no_title = self.series_title.trim().is_empty();
        (!self.is_daily()
            && no_title
            && (self.episode_numbers.is_empty()
                || self.season_numbers.first().copied().unwrap_or(-1) == 0))
            || (!no_title && self.special)
            || self.episode_numbers == [0]
    }

    /// Upstream's `IsPossibleSceneSeasonSpecial`: episode 0 of a season.
    #[must_use]
    pub fn is_possible_scene_season_special(&self) -> bool {
        self.season_numbers.first().copied().unwrap_or(0) != 0 && self.episode_numbers == [0]
    }

    #[must_use]
    pub fn release_type(&self) -> ReleaseType {
        if self.episode_numbers.len() > 1 || self.absolute_episode_numbers.len() > 1 {
            ReleaseType::MultiEpisode
        } else if self.episode_numbers.len() == 1 || self.absolute_episode_numbers.len() == 1 {
            ReleaseType::SingleEpisode
        } else if self.full_season {
            if self.is_multi_season() {
                ReleaseType::MultiSeasonPack
            } else {
                ReleaseType::SeasonPack
            }
        } else {
            ReleaseType::Unknown
        }
    }
}

/// Upstream's `ToString`: `Title - S01E02-03 SDTV v1`, for logs.
impl std::fmt::Display for ParsedEpisodeInfo {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let first_season = self.season_numbers.first().copied().unwrap_or(0);
        let episodes = if self.is_daily() && self.episode_numbers.is_empty() {
            self.air_date.clone().unwrap_or_default()
        } else if self.full_season {
            if self.season_numbers.is_empty() {
                "[Unknown Season]".to_owned()
            } else {
                format_season_numbers(&self.season_numbers, 2)
            }
        } else if !self.episode_numbers.is_empty() {
            let numbers: Vec<String> = self
                .episode_numbers
                .iter()
                .map(|n| format!("{n:02}"))
                .collect();
            format!("S{first_season:02}E{}", numbers.join("-"))
        } else if !self.absolute_episode_numbers.is_empty() {
            let numbers: Vec<String> = self
                .absolute_episode_numbers
                .iter()
                .map(|n| format!("{n:03}"))
                .collect();
            numbers.join("-")
        } else if self.special {
            if first_season == 0 {
                "[Unknown Special]".to_owned()
            } else {
                format!("[Unknown Season {first_season:02} Special]")
            }
        } else {
            "[Unknown Episode]".to_owned()
        };
        let quality = &self.quality;
        write!(
            formatter,
            "{} - {episodes} {} v{}",
            self.series_title, quality.quality, quality.revision.version
        )?;
        if quality.revision.real > 0 {
            write!(formatter, " Real:{}", quality.revision.real)?;
        }
        Ok(())
    }
}

/// Upstream's `SeasonNumbersFormatter.Format`: `Season 1`, `Seasons 1-3`,
/// `Seasons 1, 3`; `width` pads with zeros (`"00"` upstream is 2).
#[must_use]
pub fn format_season_numbers(seasons: &[i32], width: usize) -> String {
    let mut seasons = seasons.to_vec();
    seasons.sort_unstable();
    seasons.dedup();
    let show = |n: &i32| format!("{n:0width$}");
    match seasons.as_slice() {
        [] => "Seasons ".to_owned(),
        [only] => format!("Season {}", show(only)),
        [first, .., last]
            if usize::try_from(last - first + 1).is_ok_and(|span| span == seasons.len()) =>
        {
            format!("Seasons {}-{}", show(first), show(last))
        }
        _ => format!(
            "Seasons {}",
            seasons.iter().map(show).collect::<Vec<_>>().join(", ")
        ),
    }
}
