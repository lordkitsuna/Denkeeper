//! [`Implementation`]: the import list kinds this build has.

use denkeeper_provider::{FieldDefinition, SettingsFailure};
use serde_json::{Map, Value};

use crate::{custom_list, movie_feed_lists, plex_rss_list, radarr_list, sonarr_list, tmdb_lists};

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

    /// Radarr's `ListOrder`: its enum's number, in its own order.
    #[must_use]
    pub fn movie_order(self) -> i32 {
        match self {
            Self::Program => 0,
            Self::Tmdb => 1,
            Self::Trakt => 2,
            Self::Plex => 3,
            Self::Simkl => 4,
            Self::Other => 5,
            Self::Advanced => 6,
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
    /// A movie list (Radarr's; D160).
    radarr: bool,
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
            "https://wiki.servarr.com/{}/supported#{}",
            if self.radarr { "radarr" } else { "sonarr" },
            self.implementation.to_lowercase()
        )
    }

    /// The `listOrder` the API gives: Sonarr's or Radarr's numbering.
    #[must_use]
    pub fn list_order(&self) -> i32 {
        if self.radarr {
            self.list_type.movie_order()
        } else {
            self.list_type.order()
        }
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
        radarr: false,
    },
    Implementation {
        implementation: "PlexRssImport",
        implementation_name: "Plex Watchlist RSS",
        config_contract: "PlexRssImportSettings",
        list_type: ListType::Plex,
        min_refresh_minutes: 6 * 60,
        fields: plex_rss_list::fields,
        validate: plex_rss_list::validate,
        radarr: false,
    },
    Implementation {
        implementation: "SonarrImport",
        implementation_name: "Sonarr",
        config_contract: "SonarrSettings",
        list_type: ListType::Program,
        min_refresh_minutes: 5,
        fields: sonarr_list::fields,
        validate: sonarr_list::validate,
        radarr: false,
    },
];

const MOVIE_IMPLEMENTATIONS: &[Implementation] = &[
    Implementation {
        implementation: "RadarrListImport",
        implementation_name: "Custom Lists",
        config_contract: "RadarrListSettings",
        list_type: ListType::Advanced,
        min_refresh_minutes: 12 * 60,
        fields: movie_feed_lists::custom_fields,
        validate: movie_feed_lists::validate_custom,
        radarr: true,
    },
    Implementation {
        implementation: "PlexRssImport",
        implementation_name: "Plex Watchlist RSS",
        config_contract: "PlexRssImportSettings",
        list_type: ListType::Plex,
        min_refresh_minutes: 6 * 60,
        fields: movie_feed_lists::plex_rss_fields,
        validate: movie_feed_lists::validate_plex,
        radarr: true,
    },
    Implementation {
        implementation: "RadarrImport",
        implementation_name: "Radarr",
        config_contract: "RadarrSettings",
        list_type: ListType::Program,
        min_refresh_minutes: 15,
        fields: radarr_list::fields,
        validate: radarr_list::validate,
        radarr: true,
    },
    Implementation {
        implementation: "RSSImport",
        implementation_name: "RSS List",
        config_contract: "RSSImportSettings",
        list_type: ListType::Advanced,
        min_refresh_minutes: 12 * 60,
        fields: movie_feed_lists::rss_fields,
        validate: movie_feed_lists::validate_link,
        radarr: true,
    },
    Implementation {
        implementation: "StevenLuImport",
        implementation_name: "StevenLu Custom",
        config_contract: "StevenLuSettings",
        list_type: ListType::Advanced,
        min_refresh_minutes: 24 * 60,
        fields: movie_feed_lists::stevenlu_fields,
        validate: movie_feed_lists::validate_link,
        radarr: true,
    },
    Implementation {
        implementation: "TMDbCompanyImport",
        implementation_name: "TMDb Company",
        config_contract: "TMDbCompanySettings",
        list_type: ListType::Tmdb,
        min_refresh_minutes: 12 * 60,
        fields: tmdb_lists::company_fields,
        validate: tmdb_lists::validate_company,
        radarr: true,
    },
    Implementation {
        implementation: "TMDbKeywordImport",
        implementation_name: "TMDb Keyword",
        config_contract: "TMDbKeywordSettings",
        list_type: ListType::Tmdb,
        min_refresh_minutes: 12 * 60,
        fields: tmdb_lists::keyword_fields,
        validate: tmdb_lists::validate_keyword,
        radarr: true,
    },
    Implementation {
        implementation: "TMDbListImport",
        implementation_name: "TMDb List",
        config_contract: "TMDbListSettings",
        list_type: ListType::Tmdb,
        min_refresh_minutes: 12 * 60,
        fields: tmdb_lists::list_fields,
        validate: tmdb_lists::validate_list,
        radarr: true,
    },
    Implementation {
        implementation: "TMDbPersonImport",
        implementation_name: "TMDb Person",
        config_contract: "TMDbPersonSettings",
        list_type: ListType::Tmdb,
        min_refresh_minutes: 12 * 60,
        fields: tmdb_lists::person_fields,
        validate: tmdb_lists::validate_person,
        radarr: true,
    },
    Implementation {
        implementation: "TMDbPopularImport",
        implementation_name: "TMDb Popular",
        config_contract: "TMDbPopularSettings",
        list_type: ListType::Tmdb,
        min_refresh_minutes: 12 * 60,
        fields: tmdb_lists::popular_fields,
        validate: tmdb_lists::validate_popular,
        radarr: true,
    },
];

/// Radarr's movie lists this build has, by name as its schema sorts
/// them (D160).
#[must_use]
pub fn movie_implementations() -> &'static [Implementation] {
    MOVIE_IMPLEMENTATIONS
}

/// The movie list implementation named `name`, in any letter case.
#[must_use]
pub fn find_movie_implementation(name: &str) -> Option<&'static Implementation> {
    MOVIE_IMPLEMENTATIONS
        .iter()
        .find(|implementation| implementation.implementation.eq_ignore_ascii_case(name))
}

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
