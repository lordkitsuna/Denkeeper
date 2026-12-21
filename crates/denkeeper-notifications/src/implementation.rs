//! [`Implementation`]: the connection kinds this build has.

use denkeeper_profiles::Library;
use denkeeper_provider::{FieldDefinition, SettingsFailure};
use serde_json::{Map, Value};

use crate::events::{Event, Supports};
use crate::{discord, media_browser, movie_connections, telegram, webhook};

/// One implementation: what the `schema` route lists, its settings and the
/// events it handles.
#[derive(Debug, Clone, Copy)]
pub struct Implementation {
    /// Upstream's class name, the resource's `implementation`.
    pub implementation: &'static str,
    pub implementation_name: &'static str,
    pub config_contract: &'static str,
    /// Upstream's `Link`: where to read about the service.
    pub link: &'static str,
    pub supports: Supports,
    fields: fn() -> Vec<FieldDefinition>,
    validate: fn(&Map<String, Value>) -> Vec<SettingsFailure>,
}

impl Implementation {
    /// The library's fields: Sonarr's, or Radarr's for the movies (D131).
    /// Music's are Sonarr's until Lidarr's come (19f; D177).
    #[must_use]
    pub fn fields(&self, library: Library) -> Vec<FieldDefinition> {
        match library {
            Library::Series | Library::Music => (self.fields)(),
            Library::Movies => {
                movie_connections::movie_fields(self.implementation, (self.fields)())
            }
        }
    }

    /// The settings validator's failures; empty when valid.
    #[must_use]
    pub fn validate(
        &self,
        library: Library,
        settings: &Map<String, Value>,
    ) -> Vec<SettingsFailure> {
        match library {
            Library::Series | Library::Music => (self.validate)(settings),
            Library::Movies => movie_connections::movie_failures(
                self.implementation,
                settings,
                (self.validate)(settings),
            ),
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

    /// The settings linked copies share (D131): every field but the
    /// library's own.
    #[must_use]
    pub fn shared_settings(&self) -> Vec<&'static str> {
        (self.fields)()
            .iter()
            .map(|field| field.name)
            .filter(|name| !movie_connections::LIBRARY_SETTINGS.contains(name))
            .collect()
    }
}

/// Discord and Webhook override every hook upstream, Sonarr's and
/// Radarr's.
const EVERY_EVENT: Supports = Supports(&[
    Event::Grab,
    Event::Download,
    Event::Upgrade,
    Event::ImportComplete,
    Event::Rename,
    Event::SeriesAdd,
    Event::SeriesDelete,
    Event::EpisodeFileDelete,
    Event::EpisodeFileDeleteForUpgrade,
    Event::HealthIssue,
    Event::HealthRestored,
    Event::ApplicationUpdate,
    Event::ManualInteractionRequired,
    Event::MovieAdded,
    Event::MovieDelete,
    Event::MovieFileDelete,
    Event::MovieFileDeleteForUpgrade,
]);

/// Emby / Jellyfin overrides every hook but `OnManualInteractionRequired`
/// (D84); in Radarr also not `OnMovieAdded`.
const MEDIA_BROWSER_EVENTS: [Event; 15] = [
    Event::Grab,
    Event::Download,
    Event::Upgrade,
    Event::ImportComplete,
    Event::Rename,
    Event::SeriesAdd,
    Event::SeriesDelete,
    Event::EpisodeFileDelete,
    Event::EpisodeFileDeleteForUpgrade,
    Event::HealthIssue,
    Event::HealthRestored,
    Event::ApplicationUpdate,
    Event::MovieDelete,
    Event::MovieFileDelete,
    Event::MovieFileDeleteForUpgrade,
];

/// Telegram overrides every hook but `OnRename` (D83), in Radarr too.
const TELEGRAM_EVENTS: [Event; 16] = [
    Event::Grab,
    Event::Download,
    Event::Upgrade,
    Event::ImportComplete,
    Event::SeriesAdd,
    Event::SeriesDelete,
    Event::EpisodeFileDelete,
    Event::EpisodeFileDeleteForUpgrade,
    Event::HealthIssue,
    Event::HealthRestored,
    Event::ApplicationUpdate,
    Event::ManualInteractionRequired,
    Event::MovieAdded,
    Event::MovieDelete,
    Event::MovieFileDelete,
    Event::MovieFileDeleteForUpgrade,
];

const IMPLEMENTATIONS: &[Implementation] = &[
    Implementation {
        implementation: "Discord",
        implementation_name: "Discord",
        config_contract: "DiscordSettings",
        link: "https://support.discordapp.com/hc/en-us/articles/228383668-Intro-to-Webhooks",
        supports: EVERY_EVENT,
        fields: discord::fields,
        validate: discord::validate,
    },
    Implementation {
        implementation: "MediaBrowser",
        implementation_name: "Emby / Jellyfin",
        config_contract: "MediaBrowserSettings",
        link: "https://emby.media/",
        supports: Supports(&MEDIA_BROWSER_EVENTS),
        fields: media_browser::fields,
        validate: media_browser::validate,
    },
    Implementation {
        implementation: "Telegram",
        implementation_name: "Telegram",
        config_contract: "TelegramSettings",
        link: "https://telegram.org/",
        supports: Supports(&TELEGRAM_EVENTS),
        fields: telegram::fields,
        validate: telegram::validate,
    },
    Implementation {
        implementation: "Webhook",
        implementation_name: "Webhook",
        config_contract: "WebhookSettings",
        link: "https://wiki.servarr.com/sonarr/settings#connections",
        supports: EVERY_EVENT,
        fields: webhook::fields,
        validate: webhook::validate,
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
