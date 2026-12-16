//! [`NamingConfig`]: upstream's `NamingConfig` with its enums.

/// How a colon in a name is replaced (upstream's `ColonReplacementFormat`;
/// the API sends the number).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ColonReplacement {
    Delete,
    Dash,
    SpaceDash,
    SpaceDashSpace,
    #[default]
    Smart,
    Custom,
}

impl ColonReplacement {
    /// The API's number; `None` outside 0 to 5.
    #[must_use]
    pub fn from_number(number: i64) -> Option<Self> {
        Some(match number {
            0 => Self::Delete,
            1 => Self::Dash,
            2 => Self::SpaceDash,
            3 => Self::SpaceDashSpace,
            4 => Self::Smart,
            5 => Self::Custom,
            _ => return None,
        })
    }

    #[must_use]
    pub fn number(self) -> i32 {
        match self {
            Self::Delete => 0,
            Self::Dash => 1,
            Self::SpaceDash => 2,
            Self::SpaceDashSpace => 3,
            Self::Smart => 4,
            Self::Custom => 5,
        }
    }
}

/// How a file holding several episodes is numbered (upstream's
/// `MultiEpisodeStyle`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum MultiEpisodeStyle {
    /// `S01E01-02-03`.
    Extend,
    /// `S01E01.S01E02`.
    Duplicate,
    /// `S01E01E02E03`.
    Repeat,
    /// `S01E01-E02-E03`.
    Scene,
    /// `S01E01-03`.
    Range,
    /// `S01E01-E03`.
    #[default]
    PrefixedRange,
}

impl MultiEpisodeStyle {
    /// The API's number; `None` outside 0 to 5.
    #[must_use]
    pub fn from_number(number: i64) -> Option<Self> {
        Some(match number {
            0 => Self::Extend,
            1 => Self::Duplicate,
            2 => Self::Repeat,
            3 => Self::Scene,
            4 => Self::Range,
            5 => Self::PrefixedRange,
            _ => return None,
        })
    }

    #[must_use]
    pub fn number(self) -> i32 {
        match self {
            Self::Extend => 0,
            Self::Duplicate => 1,
            Self::Repeat => 2,
            Self::Scene => 3,
            Self::Range => 4,
            Self::PrefixedRange => 5,
        }
    }
}

/// The naming settings.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NamingConfig {
    /// Off: files keep their original name.
    pub rename_episodes: bool,
    pub replace_illegal_characters: bool,
    pub colon_replacement: ColonReplacement,
    pub custom_colon_replacement: String,
    pub multi_episode_style: MultiEpisodeStyle,
    pub standard_episode_format: String,
    pub daily_episode_format: String,
    pub anime_episode_format: String,
    pub series_folder_format: String,
    pub season_folder_format: String,
    pub specials_folder_format: String,
}

impl Default for NamingConfig {
    /// Upstream's `NamingConfig.Default`.
    fn default() -> Self {
        Self {
            rename_episodes: false,
            replace_illegal_characters: true,
            colon_replacement: ColonReplacement::Smart,
            custom_colon_replacement: String::new(),
            multi_episode_style: MultiEpisodeStyle::PrefixedRange,
            standard_episode_format:
                "{Series Title} - S{season:00}E{episode:00} - {Episode Title} {Quality Full}"
                    .to_owned(),
            daily_episode_format: "{Series Title} - {Air-Date} - {Episode Title} {Quality Full}"
                .to_owned(),
            anime_episode_format:
                "{Series Title} - S{season:00}E{episode:00} - {Episode Title} {Quality Full}"
                    .to_owned(),
            series_folder_format: "{Series Title}".to_owned(),
            season_folder_format: "Season {season}".to_owned(),
            specials_folder_format: "Specials".to_owned(),
        }
    }
}
