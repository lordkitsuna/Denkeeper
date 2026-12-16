//! [`Event`]: the kinds of thing a connection can be told about (upstream's
//! `NotificationBase` hooks), and which ones an implementation handles.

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
}

impl Event {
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
