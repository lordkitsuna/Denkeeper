//! [`Implementation`]: the indexer kinds this build has, for `schema`.

use denkeeper_profiles::Library;
use denkeeper_provider::FieldDefinition;
use denkeeper_provider::SettingsFailure;
use serde_json::Map;
use serde_json::Value;
use serde_json::json;

use crate::DownloadProtocol;
use crate::Flavor;
use crate::newznab_settings;

#[derive(Debug, Clone, Copy)]
pub struct Implementation {
    /// Upstream's class name, the resource's `implementation`.
    pub implementation: &'static str,
    pub implementation_name: &'static str,
    pub config_contract: &'static str,
    pub protocol: DownloadProtocol,
    pub flavor: Flavor,
}

impl Implementation {
    /// The library's fields: Sonarr's for the shows, Radarr's for the
    /// movies (D129), Lidarr's for the music (D177).
    #[must_use]
    pub fn fields(&self, library: Library) -> Vec<FieldDefinition> {
        newznab_settings::fields(self.flavor, library)
    }

    /// The settings validator's failures (warnings included); empty when
    /// valid.
    #[must_use]
    pub fn validate(
        &self,
        library: Library,
        settings: &Map<String, Value>,
    ) -> Vec<SettingsFailure> {
        newznab_settings::validate(self.flavor, library, settings)
    }

    #[must_use]
    pub fn info_link(&self, library: Library) -> String {
        let app = match library {
            Library::Series => "sonarr",
            Library::Movies => "radarr",
            Library::Music => "lidarr",
        };
        format!(
            "https://wiki.servarr.com/{app}/supported#{}",
            self.implementation.to_lowercase()
        )
    }

    /// Upstream's presets (`DefaultDefinitions` with a name): name and the
    /// settings that differ from the defaults.
    #[must_use]
    pub fn presets(&self, library: Library) -> Vec<(&'static str, Map<String, Value>)> {
        if self.flavor != Flavor::Newznab {
            return Vec::new();
        }
        let preset = |name: &'static str, base_url: &str, extra: Value| {
            let mut settings = Map::new();
            settings.insert("baseUrl".to_owned(), json!(base_url));
            if let Value::Object(extra) = extra {
                settings.extend(extra);
            }
            (name, settings)
        };
        if library == Library::Music {
            // Lidarr's `Newznab.DefaultDefinitions`.
            return vec![
                preset("DOGnzb", "https://api.dognzb.cr", json!({})),
                preset("DrunkenSlug", "https://drunkenslug.com", json!({})),
                preset("Nzb.su", "https://api.nzb.su", json!({})),
                preset("NZBCat", "https://nzb.cat", json!({})),
                preset("NZBFinder.ws", "https://nzbfinder.ws", json!({})),
                preset("NZBgeek", "https://api.nzbgeek.info", json!({})),
                preset("nzbplanet.net", "https://api.nzbplanet.net", json!({})),
                preset("SimplyNZBs", "https://simplynzbs.com", json!({})),
                preset(
                    "Tabula Rasa",
                    "https://www.tabula-rasa.pw",
                    json!({"apiPath": "/api/v1/api"}),
                ),
                preset("VeryCouch LazyMuch", "https://api.verycouch.com", json!({})),
            ];
        }
        if library == Library::Movies {
            // Radarr's `Newznab.DefaultDefinitions`.
            return vec![
                preset("DOGnzb", "https://api.dognzb.cr", json!({})),
                preset("DrunkenSlug", "https://drunkenslug.com", json!({})),
                preset("Nzb.su", "https://api.nzb.su", json!({})),
                preset("NZBCat", "https://nzb.cat", json!({})),
                preset(
                    "NZBFinder.ws",
                    "https://nzbfinder.ws",
                    json!({"categories": [2030, 2040, 2045, 2050, 2060, 2070]}),
                ),
                preset("NZBgeek", "https://api.nzbgeek.info", json!({})),
                preset("nzbplanet.net", "https://api.nzbplanet.net", json!({})),
                preset("SimplyNZBs", "https://simplynzbs.com", json!({})),
                preset(
                    "Tabula Rasa",
                    "https://www.tabula-rasa.pw",
                    json!({"apiPath": "/api/v1/api"}),
                ),
                preset(
                    "Usenet Crawler",
                    "https://www.usenet-crawler.com",
                    json!({}),
                ),
            ];
        }
        vec![
            preset("DOGnzb", "https://api.dognzb.cr", json!({})),
            preset("DrunkenSlug", "https://drunkenslug.com", json!({})),
            preset("Nzb.life", "https://api.nzb.life", json!({})),
            preset("NZBCat", "https://nzb.cat", json!({})),
            preset(
                "NZBFinder.ws",
                "https://nzbfinder.ws",
                json!({"categories": [5030, 5040, 5045]}),
            ),
            preset("NZBgeek", "https://api.nzbgeek.info", json!({})),
            preset("nzbplanet.net", "https://api.nzbplanet.net", json!({})),
            preset("SimplyNZBs", "https://simplynzbs.com", json!({})),
            preset(
                "Tabula Rasa",
                "https://www.tabula-rasa.pw",
                json!({"apiPath": "/api/v1/api"}),
            ),
        ]
    }
}

const IMPLEMENTATIONS: &[Implementation] = &[
    Implementation {
        implementation: "Newznab",
        implementation_name: "Newznab",
        config_contract: "NewznabSettings",
        protocol: DownloadProtocol::Usenet,
        flavor: Flavor::Newznab,
    },
    Implementation {
        implementation: "Torznab",
        implementation_name: "Torznab",
        config_contract: "TorznabSettings",
        protocol: DownloadProtocol::Torrent,
        flavor: Flavor::Torznab,
    },
];

/// Every implementation, by name as upstream's `schema`.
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
