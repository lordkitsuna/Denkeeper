//! [`Implementation`]: the download client kinds this build has.

use denkeeper_profiles::Library;
use denkeeper_provider::FieldDefinition;
use denkeeper_provider::SettingsFailure;
use serde_json::Map;
use serde_json::Value;

use crate::blackhole;
use crate::deluge;
use crate::movie_settings;
use crate::music_settings;
use crate::nzbget;
use crate::qbittorrent;
use crate::rtorrent;
use crate::sabnzbd;
use crate::transmission;

/// Upstream's `DownloadProtocol`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DownloadProtocol {
    Usenet,
    Torrent,
}

impl DownloadProtocol {
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Usenet => "usenet",
            Self::Torrent => "torrent",
        }
    }
}

/// One implementation: what the `schema` route lists and how its settings
/// are declared and validated.
#[derive(Debug, Clone, Copy)]
pub struct Implementation {
    /// Upstream's class name, the resource's `implementation`.
    pub implementation: &'static str,
    pub implementation_name: &'static str,
    pub config_contract: &'static str,
    pub protocol: DownloadProtocol,
    fields: fn() -> Vec<FieldDefinition>,
    validate: fn(&Map<String, Value>) -> Vec<SettingsFailure>,
}

impl Implementation {
    /// The library's fields: Sonarr's, Radarr's for the movies (D130) or
    /// Lidarr's for the music (D177).
    #[must_use]
    pub fn fields(&self, library: Library) -> Vec<FieldDefinition> {
        match library {
            Library::Series => (self.fields)(),
            Library::Movies => movie_settings::movie_fields(self.implementation, (self.fields)()),
            Library::Music => music_settings::music_fields(self.implementation, (self.fields)()),
        }
    }

    /// The settings validator's failures; empty when valid. A movie or
    /// music copy's settings are checked under Sonarr's names and the
    /// failures named back.
    #[must_use]
    pub fn validate(
        &self,
        library: Library,
        settings: &Map<String, Value>,
    ) -> Vec<SettingsFailure> {
        match library {
            Library::Series => (self.validate)(settings),
            Library::Movies => movie_settings::movie_failures((self.validate)(
                &movie_settings::series_settings(settings),
            )),
            Library::Music => music_settings::music_failures((self.validate)(
                &movie_settings::series_settings(settings),
            )),
        }
    }

    /// Upstream's `InfoLink`.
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

    /// The settings linked copies share (D130): every field but the
    /// library's own.
    #[must_use]
    pub fn shared_settings(&self) -> Vec<&'static str> {
        (self.fields)()
            .iter()
            .map(|field| field.name)
            .filter(|name| !movie_settings::is_library_setting(name))
            .collect()
    }
}

const IMPLEMENTATIONS: &[Implementation] = &[
    Implementation {
        implementation: "Deluge",
        implementation_name: "Deluge",
        config_contract: "DelugeSettings",
        protocol: DownloadProtocol::Torrent,
        fields: deluge::fields,
        validate: deluge::validate,
    },
    Implementation {
        implementation: "Nzbget",
        implementation_name: "NZBGet",
        config_contract: "NzbgetSettings",
        protocol: DownloadProtocol::Usenet,
        fields: nzbget::fields,
        validate: nzbget::validate,
    },
    Implementation {
        implementation: "QBittorrent",
        implementation_name: "qBittorrent",
        config_contract: "QBittorrentSettings",
        protocol: DownloadProtocol::Torrent,
        fields: qbittorrent::fields,
        validate: qbittorrent::validate,
    },
    Implementation {
        implementation: "RTorrent",
        implementation_name: "rTorrent",
        config_contract: "RTorrentSettings",
        protocol: DownloadProtocol::Torrent,
        fields: rtorrent::fields,
        validate: rtorrent::validate,
    },
    Implementation {
        implementation: "Sabnzbd",
        implementation_name: "SABnzbd",
        config_contract: "SabnzbdSettings",
        protocol: DownloadProtocol::Usenet,
        fields: sabnzbd::fields,
        validate: sabnzbd::validate,
    },
    Implementation {
        implementation: "TorrentBlackhole",
        implementation_name: "Torrent Blackhole",
        config_contract: "TorrentBlackholeSettings",
        protocol: DownloadProtocol::Torrent,
        fields: blackhole::torrent_fields,
        validate: blackhole::torrent_validate,
    },
    Implementation {
        implementation: "Transmission",
        implementation_name: "Transmission",
        config_contract: "TransmissionSettings",
        protocol: DownloadProtocol::Torrent,
        fields: transmission::fields,
        validate: transmission::validate,
    },
    Implementation {
        implementation: "UsenetBlackhole",
        implementation_name: "Usenet Blackhole",
        config_contract: "UsenetBlackholeSettings",
        protocol: DownloadProtocol::Usenet,
        fields: blackhole::usenet_fields,
        validate: blackhole::usenet_validate,
    },
];

/// Every implementation, ordered by name as upstream's `schema`.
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
