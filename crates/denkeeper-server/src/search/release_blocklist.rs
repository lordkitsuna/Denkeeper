//! A searched release's blocklist row (upstream's `BlocklistService` for a
//! `RemoteEpisode`): what blocklisting an interactive search result
//! (D191) and a torrent refused for its files' extensions both record.

use denkeeper_db::blocklist::NewBlocklist;
use denkeeper_parser::language::Language;
use serde_json::json;

use crate::search::release_search::ReleaseDecision;

/// The blocklist row for `decision`'s release on `series_id`'s
/// `episode_ids`: its parsed quality (`{}` when unparsed), its languages
/// (`[Unknown]` when none), dates, size, protocol, indexer, flags,
/// release type and info hash, with `message` and `source` (upstream's
/// `BlocklistService` source name, e.g. `InteractiveSearch`).
#[must_use]
pub fn from_decision(
    decision: &ReleaseDecision,
    series_id: i32,
    episode_ids: Vec<i32>,
    message: String,
    source: &str,
) -> NewBlocklist {
    let release = &decision.release;
    let parsed = decision.parsed.as_ref();
    NewBlocklist {
        series_id,
        episode_ids,
        source_title: release.title.clone(),
        quality: parsed.map_or_else(|| json!({}), |parsed| json!(parsed.quality)),
        languages: if decision.languages.is_empty() {
            json!([Language::UNKNOWN])
        } else {
            json!(decision.languages)
        },
        published_date: Some(release.publish_date),
        size: Some(release.size),
        protocol: release.protocol.as_str().to_owned(),
        indexer: Some(decision.indexer.clone()),
        indexer_flags: release.indexer_flags.0,
        release_type: parsed.map(|parsed| {
            crate::import::import_download::release_type_name(parsed.release_type()).to_owned()
        }),
        message: Some(message),
        source: Some(source.to_owned()),
        torrent_info_hash: release.info_hash.clone(),
    }
}
