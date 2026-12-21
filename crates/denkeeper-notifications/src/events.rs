//! [`Event`]: the kinds of thing a connection can be told about (upstream's
//! `NotificationBase` hooks, Sonarr's and Radarr's; D131), and which ones an
//! implementation handles.

use denkeeper_profiles::Library;
use serde::{Deserialize, Serialize};

/// Upstream's notification events, by the `on…` flag that turns each on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Event {
    Grab,
    Download,
    Upgrade,
    ImportComplete,
    Rename,
    SeriesAdd,
    SeriesDelete,
    EpisodeFileDelete,
    EpisodeFileDeleteForUpgrade,
    HealthIssue,
    HealthRestored,
    ApplicationUpdate,
    ManualInteractionRequired,
    /// Radarr's own hooks.
    MovieAdded,
    MovieDelete,
    MovieFileDelete,
    MovieFileDeleteForUpgrade,
}

impl Event {
    /// Radarr's events, in its resource's order (no `ImportComplete`).
    pub const MOVIES: [Event; 12] = [
        Event::Grab,
        Event::Download,
        Event::Upgrade,
        Event::Rename,
        Event::MovieAdded,
        Event::MovieDelete,
        Event::MovieFileDelete,
        Event::MovieFileDeleteForUpgrade,
        Event::HealthIssue,
        Event::HealthRestored,
        Event::ApplicationUpdate,
        Event::ManualInteractionRequired,
    ];

    /// Sonarr's events, in its resource's order.
    pub const ALL: [Event; 13] = [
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
    ];

    /// The library's events: Sonarr's or Radarr's; none for music until
    /// Lidarr's come (19f; D177).
    #[must_use]
    pub fn of(library: Library) -> &'static [Event] {
        match library {
            Library::Series => &Self::ALL,
            Library::Movies => &Self::MOVIES,
            Library::Music => &[],
        }
    }

    /// The resource's flag without `on`/`supportsOn` (`Grab`, `SeriesAdd`).
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            Event::Grab => "Grab",
            Event::Download => "Download",
            Event::Upgrade => "Upgrade",
            Event::ImportComplete => "ImportComplete",
            Event::Rename => "Rename",
            Event::SeriesAdd => "SeriesAdd",
            Event::SeriesDelete => "SeriesDelete",
            Event::EpisodeFileDelete => "EpisodeFileDelete",
            Event::EpisodeFileDeleteForUpgrade => "EpisodeFileDeleteForUpgrade",
            Event::HealthIssue => "HealthIssue",
            Event::HealthRestored => "HealthRestored",
            Event::ApplicationUpdate => "ApplicationUpdate",
            Event::ManualInteractionRequired => "ManualInteractionRequired",
            Event::MovieAdded => "MovieAdded",
            Event::MovieDelete => "MovieDelete",
            Event::MovieFileDelete => "MovieFileDelete",
            Event::MovieFileDeleteForUpgrade => "MovieFileDeleteForUpgrade",
        }
    }
}

/// Which events an implementation handles (upstream's `SupportsOn…`,
/// true where the class overrides the hook).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Supports(pub &'static [Event]);

impl Supports {
    #[must_use]
    pub fn event(self, event: Event) -> bool {
        self.0.contains(&event)
    }
}
