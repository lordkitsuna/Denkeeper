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
use denkeeper_db::sqlx::PgPool;
use denkeeper_profiles::Library;

use super::radarr_model::RadarrData;
use super::radarr_plan::RadarrPlan;
use super::radarr_run::RadarrIds;
use crate::api::connection_provider::MovieConnections;
use crate::api::download_client_provider::MovieDownloadClients;
use crate::api::indexer_provider::MovieIndexers;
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
        ", linked with the shows' copy"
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
