//! What the episode PUT routes read.

use serde::Deserialize;

/// The `monitored` field of an `EpisodeResource` body (`PUT /api/v5/episode/{id}`);
/// upstream reads nothing else. Absent means false, as C#'s default.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct MonitoredRequest {
    pub monitored: bool,
}

/// Upstream's `EpisodesMonitoredResource` (`PUT /api/v5/episode/monitor`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct EpisodesMonitoredRequest {
    pub episode_ids: Vec<i32>,
    pub monitored: bool,
}
