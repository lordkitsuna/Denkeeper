//! Applying the plan's providers (D177, 19l3), as the Radarr import's
//! (D176): the music's download clients, then indexers (which may name a
//! client), connections and remote path mappings; then import lists,
//! metadata consumers and auto tagging rules. Lidarr's settings are read
//! and validated with the music's field lists and validators; a copy
//! joins another library's copy of the same provider as one added
//! through Lidarr's API does. Connections come without a test message.
//! Keys and passwords come as they are, never logged.

use std::collections::HashMap;

use denkeeper_db::connections::{self, ConnectionDefinition};
use denkeeper_db::downloads::{self, DownloadClientDefinition};
use denkeeper_db::indexers::{self, IndexerDefinition};
use denkeeper_db::metadata::{self, MetadataDefinition};
use denkeeper_db::music::{self, MusicImportListDefinition};
use denkeeper_db::sqlx::PgPool;
use denkeeper_profiles::Library;

use super::lidarr_model::LidarrData;
use super::lidarr_plan::LidarrPlan;
use super::lidarr_run::LidarrIds;
use crate::api::connection_provider::MusicConnections;
use crate::api::download_client_provider::MusicDownloadClients;
use crate::api::indexer_provider::MusicIndexers;
use crate::auto_tagging::rules::StoredCondition;
use crate::radarr_import::radarr_model::RadarrAutoTag;
use crate::sonarr_import::apply_providers::settings;
use crate::sonarr_import::apply_settings::ImportLog;
use crate::sonarr_import::dry_run::ImportError;
use crate::sonarr_import::import_plan::Action;
use crate::sonarr_import::sonarr_model::SonarrProvider;

/// Adds the providers the plan creates; Lidarr's indexer ids to the
/// music's (imported, or here already by name), for the release
/// profiles.
///
/// # Errors
/// The database's, where nothing can go on.
pub async fn apply_music_providers(
    pool: &PgPool,
    data: &LidarrData,
    plan: &LidarrPlan,
    ids: &LidarrIds,
    log: &mut ImportLog,
) -> Result<HashMap<i32, i32>, ImportError> {
    let mut clients = HashMap::new();
    for (client, item) in data.download_clients.iter().zip(&plan.download_clients) {
        if item.action != Action::Create {
            continue;
        }
        let Some(implementation) = denkeeper_download::find_implementation(&client.implementation)
        else {
            continue;
        };
        let settings = match settings(client, &implementation.fields(Library::Music), |settings| {
            implementation.validate(Library::Music, settings)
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
            priority: client.priority.clamp(1, 50),
            remove_completed_downloads: client.remove_completed_downloads,
            remove_failed_downloads: client.remove_failed_downloads,
            tags: tags(client, ids),
        };
        let link = MusicDownloadClients::link_for(pool, &definition).await?;
        match downloads::insert_download_client(pool, Library::Music, &definition, link).await {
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
    // Indexers may name a client the music already had under that name.
    for row in downloads::download_clients(pool, Library::Music).await? {
        if let Some(client) = data
            .download_clients
            .iter()
            .find(|client| client.name.eq_ignore_ascii_case(&row.definition.name))
        {
            clients.entry(client.id).or_insert(row.id);
        }
    }

    let mut indexer_ids = HashMap::new();
    for (indexer, item) in data.indexers.iter().zip(&plan.indexers) {
        if item.action != Action::Create {
            continue;
        }
        let Some(implementation) = denkeeper_indexers::find_implementation(&indexer.implementation)
        else {
            continue;
        };
        let settings = match settings(
            indexer,
            &implementation.fields(Library::Music),
            |settings| implementation.validate(Library::Music, settings),
        ) {
            Ok(settings) => settings,
            Err(reason) => {
                log.failed(format!("indexer {}: {reason}", indexer.name));
                continue;
            }
        };
        let download_client_id = match indexer.download_client_id {
            None => None,
            Some(lidarr_client) => match clients.get(&lidarr_client) {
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
            priority: indexer.priority.clamp(1, 50),
            season_search_maximum_single_episode_age: 0,
            download_client_id,
            tags: tags(indexer, ids),
        };
        let link = MusicIndexers::link_for(pool, &definition).await?;
        match indexers::insert_indexer(pool, Library::Music, &definition, link).await {
            Ok(id) => {
                indexer_ids.insert(indexer.id, id);
                log.done(format!("Indexer {} added{}", indexer.name, linked(link)));
            }
            Err(error) => log.failed(format!("indexer {}: {error}", indexer.name)),
        }
    }
    for row in indexers::indexers(pool, Library::Music).await? {
        if let Some(indexer) = data
            .indexers
            .iter()
            .find(|indexer| indexer.name.eq_ignore_ascii_case(&row.definition.name))
        {
            indexer_ids.entry(indexer.id).or_insert(row.id);
        }
    }

    for (connection, item) in data.connections.iter().zip(&plan.connections) {
        if item.action != Action::Create {
            continue;
        }
        let Some(implementation) =
            denkeeper_notifications::find_implementation(&connection.implementation)
        else {
            continue;
        };
        let settings = match settings(
            connection,
            &implementation.fields(Library::Music),
            |settings| implementation.validate(Library::Music, settings),
        ) {
            Ok(settings) => settings,
            Err(reason) => {
                log.failed(format!("connection {}: {reason}", connection.name));
                continue;
            }
        };
        let events = connection
            .events
            .iter()
            .filter(|name| {
                denkeeper_notifications::Event::MUSIC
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
            events,
            include_health_warnings: connection.include_health_warnings,
            tags: tags(connection, ids),
        };
        let link = MusicConnections::link_for(pool, &definition).await?;
        match connections::insert_connection(pool, Library::Music, &definition, link).await {
            Ok(_) => log.done(format!(
                "Connection {} added{}",
                connection.name,
                linked(link)
            )),
            Err(error) => log.failed(format!("connection {}: {error}", connection.name)),
        }
    }

    for (mapping, item) in data
        .remote_path_mappings
        .iter()
        .zip(&plan.remote_path_mappings)
    {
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
    Ok(indexer_ids)
}

fn linked(link: Option<i32>) -> &'static str {
    if link.is_some() {
        ", linked with another library's copy"
    } else {
        ""
    }
}

fn tags(provider: &SonarrProvider, ids: &LidarrIds) -> Vec<i32> {
    let mut tags: Vec<i32> = provider
        .tags
        .iter()
        .filter_map(|tag| ids.tags.get(tag).copied())
        .collect();
    tags.sort_unstable();
    tags.dedup();
    tags
}

/// Import lists, metadata consumers and auto tagging rules: lists with
/// the music's fields and validators and the API's root folder and
/// profile rules; each consumer replaces the music's of its kind; rules
/// with Lidarr's tag and profile ids mapped, checked by the music's
/// validators.
///
/// # Errors
/// The database's, where nothing can go on.
pub async fn apply_music_lists_and_rules(
    pool: &PgPool,
    data: &LidarrData,
    plan: &LidarrPlan,
    ids: &LidarrIds,
    log: &mut ImportLog,
) -> Result<(), ImportError> {
    let root_folders: Vec<String> = music::music_root_folders(pool)
        .await?
        .into_iter()
        .map(|folder| folder.path)
        .collect();
    for (list, item) in data.import_lists.iter().zip(&plan.import_lists) {
        if item.action != Action::Create {
            continue;
        }
        let name = &list.provider.name;
        let Some(implementation) =
            denkeeper_importlists::find_music_implementation(&list.provider.implementation)
        else {
            continue;
        };
        let settings = match settings(&list.provider, &implementation.fields(), |settings| {
            implementation.validate(settings)
        }) {
            Ok(settings) => settings,
            Err(reason) => {
                log.failed(format!("import list {name}: {reason}"));
                continue;
            }
        };
        let root = crate::disk::clean_path(&list.root_folder_path);
        if !root_folders.contains(&root) {
            log.failed(format!(
                "import list {name}: its root folder {} isn't one here",
                list.root_folder_path
            ));
            continue;
        }
        let Some(quality_profile_id) = ids.quality_profiles.get(&list.quality_profile_id).copied()
        else {
            log.failed(format!(
                "import list {name}: its quality profile didn't come"
            ));
            continue;
        };
        let Some(metadata_profile_id) = ids
            .metadata_profiles
            .get(&list.metadata_profile_id)
            .copied()
        else {
            log.failed(format!(
                "import list {name}: its metadata profile didn't come"
            ));
            continue;
        };
        let definition = MusicImportListDefinition {
            name: name.clone(),
            implementation: implementation.implementation.to_owned(),
            config_contract: implementation.config_contract.to_owned(),
            settings,
            enable_automatic_add: list.enable_automatic_add,
            should_monitor: list.should_monitor.to_owned(),
            should_monitor_existing: list.should_monitor_existing,
            should_search: list.should_search,
            root_folder_path: root,
            monitor_new_items: list.monitor_new_items.to_owned(),
            quality_profile_id,
            metadata_profile_id,
            tags: tags(&list.provider, ids),
        };
        match music::insert_music_import_list(pool, &definition).await {
            Ok(_) => log.done(format!("Import list {name} added")),
            Err(error) => log.failed(format!("import list {name}: {error}")),
        }
    }

    let consumers = metadata::metadata_consumers(pool, Library::Music).await?;
    let kinds = crate::api::metadata_provider::music_implementations();
    for (consumer, item) in data.metadata.iter().zip(&plan.metadata) {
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
                metadata::update_metadata_consumer(pool, Library::Music, row.id, &definition)
                    .await
                    .map(|_| "Lidarr's settings applied")
            }
            None => metadata::insert_metadata_consumer(pool, Library::Music, &definition)
                .await
                .map(|_| "added"),
        };
        match saved {
            Ok(what) => log.done(format!("Metadata {}: {what}", consumer.name)),
            Err(error) => log.failed(format!("metadata {}: {error}", consumer.name)),
        }
    }

    for (rule, item) in data.auto_tags.iter().zip(&plan.auto_tags) {
        if item.action != Action::Create {
            continue;
        }
        match auto_tag_conditions(rule, ids) {
            Err(reason) => log.failed(format!("auto tagging rule {}: {reason}", item.name)),
            Ok(conditions) => {
                let mut rule_tags: Vec<i32> = rule
                    .tags
                    .iter()
                    .filter_map(|tag| ids.tags.get(tag).copied())
                    .collect();
                rule_tags.sort_unstable();
                rule_tags.dedup();
                let specifications = serde_json::to_value(conditions).unwrap_or_default();
                let new = denkeeper_db::library::NewAutoTag {
                    library: Library::Music,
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
    Ok(())
}

/// A rule's conditions as the API stores them: Lidarr's tag, quality
/// and metadata profile ids made the music's, each condition validated
/// and normalized; an id that didn't come fails the rule.
fn auto_tag_conditions(
    rule: &RadarrAutoTag,
    ids: &LidarrIds,
) -> Result<Vec<StoredCondition>, String> {
    rule.conditions
        .iter()
        .map(|condition| {
            let mut fields = condition.fields.clone();
            let map = match condition.implementation.as_str() {
                "TagSpecification" => Some((&ids.tags, "tag")),
                "QualityProfileSpecification" => Some((&ids.quality_profiles, "quality profile")),
                "MetadataProfileSpecification" => {
                    Some((&ids.metadata_profiles, "metadata profile"))
                }
                _ => None,
            };
            if let Some((map, what)) = map {
                let lidarr = fields
                    .get("value")
                    .and_then(serde_json::Value::as_i64)
                    .and_then(|id| i32::try_from(id).ok())
                    .unwrap_or(0);
                let ours = map.get(&lidarr).ok_or_else(|| {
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
            match ours.failures(Library::Music).into_iter().next() {
                Some((property, message)) => Err(format!(
                    "condition {}: {property}: {message}",
                    condition.name
                )),
                None => Ok(ours.normalized(Library::Music)),
            }
        })
        .collect()
}
