//! Applying the plan's providers (D176, 17j3a): the movies' download
//! clients, then indexers (which may name a client), connections and
//! remote path mappings. Radarr's settings are read and validated as the
//! Sonarr import reads Sonarr's (the movies' field lists and validators);
//! a copy joins the shows' copy of the same provider as one added through
//! Radarr's API does (D129–D131). Connections come without a test
//! message. Keys and passwords come as they are, never logged.

use std::collections::HashMap;

use denkeeper_db::connections::{self, ConnectionDefinition};
use denkeeper_db::downloads::{self, DownloadClientDefinition};
use denkeeper_db::indexers::{self, IndexerDefinition};
use denkeeper_db::metadata::{self, MetadataDefinition};
use denkeeper_db::movies::{self, MovieImportListDefinition};
use denkeeper_db::sqlx::PgPool;
use denkeeper_profiles::Library;

use super::radarr_model::{RadarrAutoTag, RadarrData};
use super::radarr_plan::RadarrPlan;
use super::radarr_run::RadarrIds;
use crate::api::connection_provider::MovieConnections;
use crate::api::download_client_provider::MovieDownloadClients;
use crate::api::indexer_provider::MovieIndexers;
use crate::auto_tagging::rules::StoredCondition;
use crate::sonarr_import::apply_providers::settings;
use crate::sonarr_import::apply_settings::ImportLog;
use crate::sonarr_import::dry_run::ImportError;
use crate::sonarr_import::import_plan::Action;
use crate::sonarr_import::sonarr_model::SonarrProvider;

/// Adds the providers the plan creates; Radarr's indexer ids to the
/// movies' (imported, or here already by name), for the release
/// profiles.
pub async fn apply_movie_providers(
    pool: &PgPool,
    data: &RadarrData,
    plan: &RadarrPlan,
    ids: &RadarrIds,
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
        let settings = match settings(
            client,
            &implementation.fields(Library::Movies),
            |settings| implementation.validate(Library::Movies, settings),
        ) {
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
        let link = MovieDownloadClients::link_for(pool, &definition).await?;
        match downloads::insert_download_client(pool, Library::Movies, &definition, link).await {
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
    // Indexers may name a client the movies already had under that name.
    for row in downloads::download_clients(pool, Library::Movies).await? {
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
            &implementation.fields(Library::Movies),
            |settings| implementation.validate(Library::Movies, settings),
        ) {
            Ok(settings) => settings,
            Err(reason) => {
                log.failed(format!("indexer {}: {reason}", indexer.name));
                continue;
            }
        };
        let download_client_id = match indexer.download_client_id {
            None => None,
            Some(radarr_client) => match clients.get(&radarr_client) {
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
        let link = MovieIndexers::link_for(pool, &definition).await?;
        match indexers::insert_indexer(pool, Library::Movies, &definition, link).await {
            Ok(id) => {
                indexer_ids.insert(indexer.id, id);
                log.done(format!("Indexer {} added{}", indexer.name, linked(link)));
            }
            Err(error) => log.failed(format!("indexer {}: {error}", indexer.name)),
        }
    }
    for row in indexers::indexers(pool, Library::Movies).await? {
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
            &implementation.fields(Library::Movies),
            |settings| implementation.validate(Library::Movies, settings),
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
                denkeeper_notifications::Event::MOVIES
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
        let link = MovieConnections::link_for(pool, &definition).await?;
        match connections::insert_connection(pool, Library::Movies, &definition, link).await {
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

fn tags(provider: &SonarrProvider, ids: &RadarrIds) -> Vec<i32> {
    let mut tags: Vec<i32> = provider
        .tags
        .iter()
        .filter_map(|tag| ids.tags.get(tag).copied())
        .collect();
    tags.sort_unstable();
    tags.dedup();
    tags
}

/// Import lists, metadata consumers and auto tagging rules (17j3b):
/// lists with the movies' fields and validators and the API's root
/// folder and profile rules; each consumer replaces the movies' of its
/// kind; rules with Radarr's tag and profile ids mapped, checked by the
/// movies' validators.
pub async fn apply_movie_lists_and_rules(
    pool: &PgPool,
    data: &RadarrData,
    plan: &RadarrPlan,
    ids: &RadarrIds,
    log: &mut ImportLog,
) -> Result<(), ImportError> {
    let root_folders: Vec<String> = denkeeper_db::library::movie_root_folders(pool)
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
            denkeeper_importlists::find_movie_implementation(&list.provider.implementation)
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
        let definition = MovieImportListDefinition {
            name: name.clone(),
            implementation: implementation.implementation.to_owned(),
            config_contract: implementation.config_contract.to_owned(),
            settings,
            enabled: list.enabled,
            enable_auto: list.enable_auto,
            monitor: list.monitor.to_owned(),
            quality_profile_id,
            root_folder_path: list.root_folder_path.clone(),
            search_on_add: list.search_on_add,
            minimum_availability: list.minimum_availability.to_owned(),
            tags: tags(&list.provider, ids),
        };
        match movies::insert_movie_import_list(pool, &definition).await {
            Ok(_) => log.done(format!("Import list {name} added")),
            Err(error) => log.failed(format!("import list {name}: {error}")),
        }
    }

    let consumers = metadata::metadata_consumers(pool, Library::Movies).await?;
    let kinds = crate::api::metadata_provider::movie_implementations();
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
                metadata::update_metadata_consumer(pool, Library::Movies, row.id, &definition)
                    .await
                    .map(|_| "Radarr's settings applied")
            }
            None => metadata::insert_metadata_consumer(pool, Library::Movies, &definition)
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
                    library: Library::Movies,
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

/// A rule's conditions as the API stores them: Radarr's tag and quality
/// profile ids made the movies', each condition validated and
/// normalized; an id that didn't come fails the rule.
fn auto_tag_conditions(
    rule: &RadarrAutoTag,
    ids: &RadarrIds,
) -> Result<Vec<StoredCondition>, String> {
    rule.conditions
        .iter()
        .map(|condition| {
            let mut fields = condition.fields.clone();
            let map = match condition.implementation.as_str() {
                "TagSpecification" => Some((&ids.tags, "tag")),
                "QualityProfileSpecification" => Some((&ids.quality_profiles, "quality profile")),
                _ => None,
            };
            if let Some((map, what)) = map {
                let radarr = fields
                    .get("value")
                    .and_then(serde_json::Value::as_i64)
                    .and_then(|id| i32::try_from(id).ok())
                    .unwrap_or(0);
                let ours = map.get(&radarr).ok_or_else(|| {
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
            match ours.failures(Library::Movies).into_iter().next() {
                Some((property, message)) => Err(format!(
                    "condition {}: {property}: {message}",
                    condition.name
                )),
                None => Ok(ours.normalized(Library::Movies)),
            }
        })
        .collect()
}
