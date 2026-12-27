//! What each item from an upstream database would become (D35, D176,
//! D177), worked out before anything is written, and the provider
//! implementations the imports bring over.

use std::collections::BTreeSet;

use serde::Serialize;

use super::upstream_model::UpstreamProvider;

/// What happens to one item.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Action {
    Create,
    Update,
    Skip,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PlanItem {
    pub name: String,
    pub action: Action,
    /// Why it's skipped, or what to know about it.
    pub note: Option<String>,
}

impl PlanItem {
    pub(crate) fn create(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            action: Action::Create,
            note: None,
        }
    }

    pub(crate) fn skip(name: impl Into<String>, note: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            action: Action::Skip,
            note: Some(note.into()),
        }
    }
}

/// What makes two release profiles the same for the import: the name,
/// any case; an unnamed one by its terms.
#[must_use]
pub fn release_profile_key(name: Option<&str>, required: &[String], ignored: &[String]) -> String {
    match name.map(str::trim).filter(|name| !name.is_empty()) {
        Some(name) => format!("name:{}", name.to_lowercase()),
        None => format!("terms:{required:?}{ignored:?}"),
    }
}

/// Indexer implementations Denkeeper has (D23).
pub const INDEXERS: &[&str] = &["Newznab", "Torznab"];
/// Download client implementations Denkeeper has (D22, D80–D82).
pub const DOWNLOAD_CLIENTS: &[&str] = &[
    "Deluge",
    "Nzbget",
    "QBittorrent",
    "RTorrent",
    "Sabnzbd",
    "TorrentBlackhole",
    "Transmission",
    "UsenetBlackhole",
];
/// Connection implementations Denkeeper has (D37, D83, D84).
pub const CONNECTIONS: &[&str] = &["Discord", "MediaBrowser", "Telegram", "Webhook"];

/// The key each import's existing `remote_path_mappings` holds: the host
/// in lower case, the remote path as a folder.
#[must_use]
pub fn remote_path_key(host: &str, remote_path: &str) -> (String, String) {
    (
        host.trim().to_lowercase(),
        denkeeper_download::as_directory(remote_path),
    )
}

/// A provider's item: skipped when Denkeeper has no such implementation
/// (`supported`) or already has one by its name (`existing`, any case).
pub(crate) fn provider_plan(
    provider: &UpstreamProvider,
    supported: &[&str],
    existing: &BTreeSet<String>,
    what: &str,
) -> PlanItem {
    if !supported.contains(&provider.implementation.as_str()) {
        return PlanItem::skip(
            &provider.name,
            format!("Denkeeper has no {} {what} yet", provider.implementation),
        );
    }
    if existing
        .iter()
        .any(|name| name.eq_ignore_ascii_case(&provider.name))
    {
        return PlanItem::skip(
            &provider.name,
            format!("a {what} with this name is already in Denkeeper"),
        );
    }
    PlanItem::create(&provider.name)
}
