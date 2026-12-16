//! [`Implementation`]: the import list kinds this build has.

use denkeeper_provider::{FieldDefinition, SettingsFailure};
use serde_json::{Map, Value};

use crate::{custom_list, plex_rss_list, sonarr_list};

/// Upstream's `ImportListType`: how the UI groups lists.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ListType {
    Program,
    Plex,
    Trakt,
    Simkl,
    Tmdb,
    Other,
    Advanced,
}

impl ListType {
    /// The API's spelling.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Program => "program",
            Self::Plex => "plex",
            Self::Trakt => "trakt",
            Self::Simkl => "simkl",
            Self::Tmdb => "tmdb",
            Self::Other => "other",
            Self::Advanced => "advanced",
        }
    }

    /// Upstream's `ListOrder`: the enum's number.
    #[must_use]
    pub fn order(self) -> i32 {
        match self {
            Self::Program => 0,
            Self::Plex => 1,
            Self::Trakt => 2,
            Self::Simkl => 3,
            Self::Tmdb => 4,
            Self::Other => 5,
            Self::Advanced => 6,
        }
    }
}

/// One implementation: what the `schema` route lists and its settings.
#[derive(Debug, Clone, Copy)]
pub struct Implementation {
    /// Upstream's class name, the resource's `implementation`.
    pub implementation: &'static str,
    pub implementation_name: &'static str,
    pub config_contract: &'static str,
    pub list_type: ListType,
    /// Upstream's `MinRefreshInterval`, minutes.
    pub min_refresh_minutes: i64,
    fields: fn() -> Vec<FieldDefinition>,
    validate: fn(&Map<String, Value>) -> Vec<SettingsFailure>,
}

impl Implementation {
    #[must_use]
    pub fn fields(&self) -> Vec<FieldDefinition> {
        (self.fields)()
    }

    /// The settings validator's failures; empty when valid.
    #[must_use]
    pub fn validate(&self, settings: &Map<String, Value>) -> Vec<SettingsFailure> {
        (self.validate)(settings)
    }

    /// Upstream's `InfoLink`.
    #[must_use]
    pub fn info_link(&self) -> String {
        format!(
            "https://wiki.servarr.com/sonarr/supported#{}",
            self.implementation.to_lowercase()
        )
    }
}

const IMPLEMENTATIONS: &[Implementation] = &[
    Implementation {
        implementation: "CustomImport",
        implementation_name: "Custom List",
        config_contract: "CustomSettings",
        list_type: ListType::Advanced,
        min_refresh_minutes: 6 * 60,
        fields: custom_list::fields,
        validate: custom_list::validate,
    },
    Implementation {
        implementation: "PlexRssImport",
        implementation_name: "Plex Watchlist RSS",
        config_contract: "PlexRssImportSettings",
        list_type: ListType::Plex,
        min_refresh_minutes: 6 * 60,
        fields: plex_rss_list::fields,
        validate: plex_rss_list::validate,
    },
    Implementation {
        implementation: "SonarrImport",
        implementation_name: "Sonarr",
        config_contract: "SonarrSettings",
        list_type: ListType::Program,
        min_refresh_minutes: 5,
        fields: sonarr_list::fields,
        validate: sonarr_list::validate,
    },
];

/// Every implementation, by class name.
#[must_use]
pub fn implementations() -> &'static [Implementation] {
    IMPLEMENTATIONS
}

/// The implementation named `name`, in any letter case.
#[must_use]
pub fn find_implementation(name: &str) -> Option<&'static Implementation> {
    IMPLEMENTATIONS
        .iter()
        .find(|implementation| implementation.implementation.eq_ignore_ascii_case(name))
}
