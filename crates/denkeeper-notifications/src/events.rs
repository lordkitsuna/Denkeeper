//! [`Event`]: the kinds of thing a connection can be told about (upstream's
//! `NotificationBase` hooks, Sonarr's, Radarr's and Lidarr's; D131, D177),
//! and which ones an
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
    /// Lidarr's own hooks (D177); its import is `ReleaseImport`.
    ReleaseImport,
    ArtistAdd,
    ArtistDelete,
    AlbumDelete,
    DownloadFailure,
    ImportFailure,
    TrackRetag,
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

    /// Lidarr's events, in its resource's order (no manual interaction).
    pub const MUSIC: [Event; 13] = [
        Event::Grab,
        Event::ReleaseImport,
        Event::Upgrade,
        Event::Rename,
        Event::ArtistAdd,
        Event::ArtistDelete,
        Event::AlbumDelete,
        Event::HealthIssue,
        Event::HealthRestored,
        Event::DownloadFailure,
        Event::ImportFailure,
        Event::TrackRetag,
        Event::ApplicationUpdate,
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

    /// The library's events: Sonarr's, Radarr's or Lidarr's.
    #[must_use]
    pub fn of(library: Library) -> &'static [Event] {
        match library {
            Library::Series => &Self::ALL,
            Library::Movies => &Self::MOVIES,
            Library::Music => &Self::MUSIC,
        }
    }

    /// Whether only Lidarr has the event (D177): its notice is a music
    /// one whether or not its artist is still known.
    #[must_use]
    pub fn is_lidarrs_own(self) -> bool {
        !Self::ALL.contains(&self) && !Self::MOVIES.contains(&self)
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
            Event::ReleaseImport => "ReleaseImport",
            Event::ArtistAdd => "ArtistAdd",
            Event::ArtistDelete => "ArtistDelete",
            Event::AlbumDelete => "AlbumDelete",
            Event::DownloadFailure => "DownloadFailure",
            Event::ImportFailure => "ImportFailure",
            Event::TrackRetag => "TrackRetag",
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
