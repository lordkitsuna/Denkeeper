//! What the upstream imports (D35, D176, D177) apply alike, into the
//! library they're given: upstream's ids mapped to Denkeeper's, delay
//! profiles and custom formats; and for the Radarr and Lidarr imports the
//! download clients, indexers, connections, remote path mappings,
//! metadata consumers and auto tagging rules. A provider's copy joins
//! another library's copy of the same provider as one added through the
//! library's API does (D129–D131). Connections come without a test
//! message. Keys and passwords come as they are, never logged.

use std::collections::HashMap;

use denkeeper_db::connections::{self, ConnectionDefinition};
use denkeeper_db::downloads::{self, DownloadClientDefinition};
use denkeeper_db::indexers::{self, IndexerDefinition};
use denkeeper_db::metadata::{self, MetadataDefinition};
use denkeeper_db::profiles::{self, DelayProfile, SaveFormatError};
use denkeeper_db::sqlx::PgPool;
use denkeeper_notifications::Event;
use denkeeper_profiles::Library;
use denkeeper_profiles::custom_format::CustomFormat;

use crate::api::connection_provider::{Connections, MovieConnections, MusicConnections};
use crate::api::download_client_provider::{
    DownloadClients, MovieDownloadClients, MusicDownloadClients,
};
use crate::api::indexer_provider::{Indexers, MovieIndexers, MusicIndexers};
use crate::api::metadata_provider::Consumer;
use crate::auto_tagging::rules::StoredCondition;
use crate::upstream_import::import_error::ImportError;
use crate::upstream_import::import_log::ImportLog;
use crate::upstream_import::plan_item::{Action, PlanItem};
use crate::upstream_import::provider_settings::settings;
use crate::upstream_import::upstream_model::{
    UpstreamAutoTag, UpstreamCustomFormat, UpstreamDelayProfile, UpstreamProvider,
    UpstreamRemotePathMapping,
};

/// Upstream's ids (tags, mostly) as Denkeeper's through `ids`, sorted and
/// without repeats; one `ids` lacks (it didn't come) is left out.
pub(crate) fn mapped_ids(upstream: &[i32], ids: &HashMap<i32, i32>) -> Vec<i32> {
    let mut ours: Vec<i32> = upstream
        .iter()
        .filter_map(|id| ids.get(id).copied())
        .collect();
    ours.sort_unstable();
    ours.dedup();
    ours
}

/// A download client's or indexer's priority as Denkeeper allows it, 1
/// to 50 (upstream's own range); one outside is set to the nearest end,
/// with a warning for `item`.
pub(crate) fn priority(log: &mut ImportLog, item: &str, priority: i32) -> i32 {
    let allowed = priority.clamp(1, 50);
    if allowed != priority {
        log.warned(
            item,
            "priority",
            priority,
            &format!("outside 1 to 50; set to {allowed}"),
        );
    }
    allowed
}

/// Warns, for `item`, of each condition upstream stored without a type
/// or body: it couldn't be read, so it was left out.
pub(crate) fn warn_dropped_conditions(log: &mut ImportLog, item: &str, dropped: &[String]) {
    for condition in dropped {
        log.warned(
            item,
            "condition",
            condition,
            "has no type or body; left out",
        );
    }
}

/// Upstream's delay profile as Denkeeper stores it, its tags mapped
/// through `tag_ids`. Upstream's id 1 is its default: it becomes the
/// library's default, which has no tags.
pub(crate) fn delay_profile(
    profile: &UpstreamDelayProfile,
    tag_ids: &HashMap<i32, i32>,
) -> DelayProfile {
    let default = profile.id == 1;
    let tags = mapped_ids(&profile.tags, tag_ids);
    DelayProfile {
        id: if default {
            profiles::DEFAULT_DELAY_PROFILE
        } else {
            0
        },
        // Upstream requires one; a row with neither keeps usenet on.
        enable_usenet: profile.enable_usenet || !profile.enable_torrent,
        enable_torrent: profile.enable_torrent,
        preferred_protocol: profile.preferred_protocol.to_owned(),
        usenet_delay: profile.usenet_delay,
        torrent_delay: profile.torrent_delay,
        order: 0,
        bypass_if_highest_quality: profile.bypass_if_highest_quality,
        bypass_if_above_custom_format_score: profile.bypass_if_above_custom_format_score,
        minimum_custom_format_score: profile.minimum_custom_format_score,
        tags: if default { Vec::new() } else { tags },
    }
}

/// Saves upstream's custom format among `library`'s, replacing
/// `existing` (the id of the library's format of that name) when there
/// is one. Returns the saved format's id, or why it can't be saved.
pub(crate) async fn save_format(
    pool: &PgPool,
    library: Library,
    format: &UpstreamCustomFormat,
    existing: Option<i32>,
) -> Result<i32, String> {
    let specifications = format
        .specifications
        .iter()
        .map(|specification| specification.to_specification_in(library))
        .collect::<Result<Vec<_>, _>>()?;
    let ours = CustomFormat {
        id: existing.unwrap_or(0),
        name: format.name.clone(),
        include_when_renaming: format.include_when_renaming,
        specifications,
    };
    let saved = match existing {
        Some(id) => profiles::update_format_in(pool, library, &ours)
            .await
            .map(|_| id),
        None => profiles::insert_format_in(pool, library, &ours).await,
    };
    saved.map_err(|error| match error {
        SaveFormatError::NameTaken => "a format with this name already exists".to_owned(),
        SaveFormatError::Database(error) => error.to_string(),
    })
}

/// Adds the download clients the plan creates (`upstream` and `items`
/// side by side) to `library`'s, read with its field lists and
/// validators. Returns upstream's client ids to the library's, for the
/// indexers: the ones added, and the ones the library already had under
/// the same names.
///
/// # Errors
/// The database's, where nothing can go on.
pub(crate) async fn apply_download_clients(
    pool: &PgPool,
    library: Library,
    upstream: &[UpstreamProvider],
    items: &[PlanItem],
    tag_ids: &HashMap<i32, i32>,
    log: &mut ImportLog,
) -> Result<HashMap<i32, i32>, ImportError> {
    let mut clients = HashMap::new();
    for (client, item) in upstream.iter().zip(items) {
        if item.action != Action::Create {
            continue;
        }
        let Some(implementation) = denkeeper_download::find_implementation(&client.implementation)
        else {
            continue;
        };
        let settings = match settings(client, &implementation.fields(library), |settings| {
            implementation.validate(library, settings)
        }) {
            Ok(settings) => settings,
            Err(reason) => {
                log.failed(format!("download client {}: {reason}", client.name));
                continue;
            }
        };
        let definition = DownloadClientDefinition {
            name: client.name.clone(),
            implementation: implementation.implementation.to_owned(),
            config_contract: implementation.config_contract.to_owned(),
            settings,
            enable: client.enable,
            protocol: implementation.protocol.as_str().to_owned(),
            priority: priority(
                log,
                &format!("Download client {}", client.name),
                client.priority,
            ),
            remove_completed_downloads: client.remove_completed_downloads,
            remove_failed_downloads: client.remove_failed_downloads,
            tags: mapped_ids(&client.tags, tag_ids),
        };
        let link = download_client_link(pool, library, &definition).await?;
        match downloads::insert_download_client(pool, library, &definition, link).await {
            Ok(id) => {
                clients.insert(client.id, id);
                log.done(format!(
                    "Download client {} added{}",
                    client.name,
                    linked(link)
                ));
            }
            Err(error) => log.failed(format!("download client {}: {error}", client.name)),
        }
    }
    // Indexers may name a client the library already had under that name.
    for row in downloads::download_clients(pool, library).await? {
        if let Some(client) = upstream
            .iter()
            .find(|client| client.name.eq_ignore_ascii_case(&row.definition.name))
        {
            clients.entry(client.id).or_insert(row.id);
        }
    }
    Ok(clients)
}

/// Adds the indexers the plan creates (`upstream` and `items` side by
/// side) to `library`'s, read with its field lists and validators, each
/// naming its client through `clients` (upstream's ids to the library's).
/// Returns upstream's indexer ids to the library's, for the release
/// profiles: the ones added, and the ones the library already had under
/// the same names.
///
/// # Errors
/// The database's, where nothing can go on.
pub(crate) async fn apply_indexers(
    pool: &PgPool,
    library: Library,
    upstream: &[UpstreamProvider],
    items: &[PlanItem],
    clients: &HashMap<i32, i32>,
    tag_ids: &HashMap<i32, i32>,
    log: &mut ImportLog,
) -> Result<HashMap<i32, i32>, ImportError> {
    let mut indexer_ids = HashMap::new();
    for (indexer, item) in upstream.iter().zip(items) {
        if item.action != Action::Create {
            continue;
        }
        let Some(implementation) = denkeeper_indexers::find_implementation(&indexer.implementation)
        else {
            continue;
        };
        let settings = match settings(indexer, &implementation.fields(library), |settings| {
            implementation.validate(library, settings)
        }) {
            Ok(settings) => settings,
            Err(reason) => {
                log.failed(format!("indexer {}: {reason}", indexer.name));
                continue;
            }
        };
        let download_client_id = match indexer.download_client_id {
            None => None,
            Some(upstream_client) => match clients.get(&upstream_client) {
                Some(id) => Some(*id),
                None => {
                    log.done(format!(
                        "Indexer {}: its download client wasn't imported; it may use any",
                        indexer.name
                    ));
                    None
                }
            },
        };
        let definition = IndexerDefinition {
            name: indexer.name.clone(),
            implementation: implementation.implementation.to_owned(),
            config_contract: implementation.config_contract.to_owned(),
            settings,
            enable_rss: indexer.enable_rss,
            enable_automatic_search: indexer.enable_automatic_search,
            enable_interactive_search: indexer.enable_interactive_search,
            protocol: implementation.protocol.as_str().to_owned(),
            priority: priority(log, &format!("Indexer {}", indexer.name), indexer.priority),
            season_search_maximum_single_episode_age: 0,
            download_client_id,
            tags: mapped_ids(&indexer.tags, tag_ids),
        };
        let link = indexer_link(pool, library, &definition).await?;
        match indexers::insert_indexer(pool, library, &definition, link).await {
            Ok(id) => {
                indexer_ids.insert(indexer.id, id);
                log.done(format!("Indexer {} added{}", indexer.name, linked(link)));
            }
            Err(error) => log.failed(format!("indexer {}: {error}", indexer.name)),
        }
    }
    for row in indexers::indexers(pool, library).await? {
        if let Some(indexer) = upstream
            .iter()
            .find(|indexer| indexer.name.eq_ignore_ascii_case(&row.definition.name))
        {
            indexer_ids.entry(indexer.id).or_insert(row.id);
        }
    }
    Ok(indexer_ids)
}

/// Adds the connections the plan creates (`upstream` and `items` side by
/// side) to `library`'s, read with its field lists and validators, with
/// those of upstream's events that are among `events` (the library's)
/// and that the implementation supports.
///
/// # Errors
/// The database's, where nothing can go on.
pub(crate) async fn apply_connections(
    pool: &PgPool,
    library: Library,
    events: &[Event],
    upstream: &[UpstreamProvider],
    items: &[PlanItem],
    tag_ids: &HashMap<i32, i32>,
    log: &mut ImportLog,
) -> Result<(), ImportError> {
    for (connection, item) in upstream.iter().zip(items) {
        if item.action != Action::Create {
            continue;
        }
        let Some(implementation) =
            denkeeper_notifications::find_implementation(&connection.implementation)
        else {
            continue;
        };
        let settings = match settings(connection, &implementation.fields(library), |settings| {
            implementation.validate(library, settings)
        }) {
            Ok(settings) => settings,
            Err(reason) => {
                log.failed(format!("connection {}: {reason}", connection.name));
                continue;
            }
        };
        let connection_events = connection
            .events
            .iter()
            .filter(|name| {
                events
                    .iter()
                    .any(|event| event.name() == *name && implementation.supports.event(*event))
            })
            .cloned()
            .collect();
        let definition = ConnectionDefinition {
            name: connection.name.clone(),
            implementation: implementation.implementation.to_owned(),
            config_contract: implementation.config_contract.to_owned(),
            settings,
            events: connection_events,
            include_health_warnings: connection.include_health_warnings,
            tags: mapped_ids(&connection.tags, tag_ids),
        };
        let link = connection_link(pool, library, &definition).await?;
        match connections::insert_connection(pool, library, &definition, link).await {
            Ok(_) => log.done(format!(
                "Connection {} added{}",
                connection.name,
                linked(link)
            )),
            Err(error) => log.failed(format!("connection {}: {error}", connection.name)),
        }
    }
    Ok(())
}

/// Adds the remote path mappings the plan creates (`upstream` and
/// `items` side by side); a failure is logged and the rest go on.
pub(crate) async fn apply_remote_path_mappings(
    pool: &PgPool,
    upstream: &[UpstreamRemotePathMapping],
    items: &[PlanItem],
    log: &mut ImportLog,
) {
    for (mapping, item) in upstream.iter().zip(items) {
        if item.action != Action::Create {
            continue;
        }
        match downloads::insert_remote_path_mapping(
            pool,
            mapping.host.trim(),
            &denkeeper_download::as_directory(&mapping.remote_path),
            &denkeeper_download::as_directory(&crate::disk::clean_path(&mapping.local_path)),
        )
        .await
        {
            Ok(_) => log.done(format!("Remote path mapping {} added", item.name)),
            Err(error) => log.failed(format!("remote path mapping {}: {error}", item.name)),
        }
    }
}

/// The library's API's `link_for`: another library's copy of the client
/// to link a new one in `library` to.
async fn download_client_link(
    pool: &PgPool,
    library: Library,
    definition: &DownloadClientDefinition,
) -> Result<Option<i32>, denkeeper_db::sqlx::Error> {
    match library {
        Library::Series => DownloadClients::link_for(pool, definition).await,
        Library::Movies => MovieDownloadClients::link_for(pool, definition).await,
        Library::Music => MusicDownloadClients::link_for(pool, definition).await,
    }
}

/// The library's API's `link_for`: another library's copy of the indexer
/// to link a new one in `library` to.
async fn indexer_link(
    pool: &PgPool,
    library: Library,
    definition: &IndexerDefinition,
) -> Result<Option<i32>, denkeeper_db::sqlx::Error> {
    match library {
        Library::Series => Indexers::link_for(pool, definition).await,
        Library::Movies => MovieIndexers::link_for(pool, definition).await,
        Library::Music => MusicIndexers::link_for(pool, definition).await,
    }
}

/// The library's API's `link_for`: another library's copy of the
/// connection to link a new one in `library` to.
async fn connection_link(
    pool: &PgPool,
    library: Library,
    definition: &ConnectionDefinition,
) -> Result<Option<i32>, denkeeper_db::sqlx::Error> {
    match library {
        Library::Series => Connections::link_for(pool, definition).await,
        Library::Movies => MovieConnections::link_for(pool, definition).await,
        Library::Music => MusicConnections::link_for(pool, definition).await,
    }
}

fn linked(link: Option<i32>) -> &'static str {
    if link.is_some() {
        ", linked with another library's copy"
    } else {
        ""
    }
}

/// Applies upstream's metadata consumers (`upstream` and `items` side by
/// side) to `library`'s: each of a kind in `kinds` (the library's)
/// replaces the library's consumer of that kind, keeping its tags, logged
/// as `applied`; one of a kind the library lacks is added.
///
/// # Errors
/// The database's, where nothing can go on.
pub(crate) async fn apply_metadata_consumers(
    pool: &PgPool,
    library: Library,
    kinds: &[Consumer],
    applied: &'static str,
    upstream: &[UpstreamProvider],
    items: &[PlanItem],
    log: &mut ImportLog,
) -> Result<(), ImportError> {
    let consumers = metadata::metadata_consumers(pool, library).await?;
    for (consumer, item) in upstream.iter().zip(items) {
        if item.action == Action::Skip {
            continue;
        }
        let Some((implementation, _, config_contract, fields)) = kinds
            .iter()
            .find(|(known, ..)| known.eq_ignore_ascii_case(&consumer.implementation))
        else {
            continue;
        };
        let settings = match settings(consumer, fields, |_| Vec::new()) {
            Ok(settings) => settings,
            Err(reason) => {
                log.failed(format!("metadata {}: {reason}", consumer.name));
                continue;
            }
        };
        let here = consumers
            .iter()
            .find(|row| row.definition.implementation == *implementation);
        let definition = MetadataDefinition {
            name: consumer.name.clone(),
            implementation: (*implementation).to_owned(),
            config_contract: (*config_contract).to_owned(),
            settings,
            enable: consumer.enable,
            tags: here
                .map(|row| row.definition.tags.clone())
                .unwrap_or_default(),
        };
        let saved = match here {
            Some(row) => {
                let mut connection = pool.acquire().await?;
                metadata::update_metadata_consumer(&mut connection, library, row.id, &definition)
                    .await
                    .map(|_| applied)
            }
            None => metadata::insert_metadata_consumer(pool, library, &definition)
                .await
                .map(|_| "added"),
        };
        match saved {
            Ok(what) => log.done(format!("Metadata {}: {what}", consumer.name)),
            Err(error) => log.failed(format!("metadata {}: {error}", consumer.name)),
        }
    }
    Ok(())
}

/// The ids one kind of auto tagging condition names, and their map from
/// upstream's to the library's.
pub(crate) struct ConditionIds<'a> {
    /// The condition's implementation, as `TagSpecification`.
    pub(crate) specification: &'static str,
    pub(crate) ids: &'a HashMap<i32, i32>,
    /// What the ids name, for the failure: `tag`, `quality profile`.
    pub(crate) what: &'static str,
}

/// Adds the auto tagging rules the plan creates (`upstream` and `items`
/// side by side) to `library`'s, their tags mapped through `tag_ids` and
/// their conditions' ids through `condition_ids`, each condition checked
/// by the library's validators. A rule that fails is logged and the rest
/// go on.
pub(crate) async fn apply_auto_tags(
    pool: &PgPool,
    library: Library,
    upstream: &[UpstreamAutoTag],
    items: &[PlanItem],
    tag_ids: &HashMap<i32, i32>,
    condition_ids: &[ConditionIds<'_>],
    log: &mut ImportLog,
) {
    for (rule, item) in upstream.iter().zip(items) {
        if item.action != Action::Create {
            continue;
        }
        warn_dropped_conditions(
            log,
            &format!("Auto tagging rule {}", item.name),
            &rule.dropped_conditions,
        );
        match auto_tag_conditions(rule, library, condition_ids) {
            Err(reason) => log.failed(format!("auto tagging rule {}: {reason}", item.name)),
            Ok(conditions) => {
                let rule_tags = mapped_ids(&rule.tags, tag_ids);
                let specifications = serde_json::to_value(conditions).unwrap_or_default();
                let new = denkeeper_db::library::NewAutoTag {
                    library,
                    name: &item.name,
                    remove_tags_automatically: rule.remove_tags_automatically,
                    tags: &rule_tags,
                    specifications: &specifications,
                };
                match denkeeper_db::library::insert_auto_tag(pool, new).await {
                    Ok(_) => log.done(format!("Auto tagging rule {} added", item.name)),
                    Err(error) => {
                        log.failed(format!("auto tagging rule {}: {error}", item.name));
                    }
                }
            }
        }
    }
}

/// A rule's conditions as the API stores them: the ids `condition_ids`
/// covers made the library's, each condition validated and normalized
/// for `library`; an id that didn't come fails the rule.
fn auto_tag_conditions(
    rule: &UpstreamAutoTag,
    library: Library,
    condition_ids: &[ConditionIds<'_>],
) -> Result<Vec<StoredCondition>, String> {
    rule.conditions
        .iter()
        .map(|condition| {
            let mut fields = condition.fields.clone();
            let map = condition_ids
                .iter()
                .find(|known| known.specification == condition.implementation.as_str())
                .map(|known| (known.ids, known.what));
            if let Some((map, what)) = map {
                let upstream = fields
                    .get("value")
                    .and_then(serde_json::Value::as_i64)
                    .and_then(|id| i32::try_from(id).ok())
                    .unwrap_or(0);
                let ours = map.get(&upstream).ok_or_else(|| {
                    format!("condition {}: its {what} didn't come", condition.name)
                })?;
                fields.insert("value".to_owned(), (*ours).into());
            }
            let ours = StoredCondition {
                name: condition.name.clone(),
                implementation: condition.implementation.clone(),
                negate: condition.negate,
                required: condition.required,
                fields,
            };
            match ours.failures(library).into_iter().next() {
                Some((property, message)) => Err(format!(
                    "condition {}: {property}: {message}",
                    condition.name
                )),
                None => Ok(ours.normalized(library)),
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_priority_outside_one_to_fifty_is_set_to_the_nearest_end_and_warned_of() {
        let mut log = ImportLog::default();
        assert_eq!(priority(&mut log, "Indexer A", 25), 25, "inside: as it is");
        assert!(log.lines.is_empty(), "and no warning: {:?}", log.lines);
        assert_eq!(priority(&mut log, "Indexer A", 70), 50, "above: the top");
        assert_eq!(priority(&mut log, "Indexer B", 0), 1, "below: the bottom");
        assert_eq!(
            log.lines,
            [
                "WARNING Indexer A: priority 70: outside 1 to 50; set to 50",
                "WARNING Indexer B: priority 0: outside 1 to 50; set to 1"
            ],
            "each named"
        );
        assert_eq!(log.failures, 0, "warnings, not failures");
    }
}
